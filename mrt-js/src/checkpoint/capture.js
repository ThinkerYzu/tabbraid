// The checkpoint writer's JS realm walk (src/checkpoint/mod.rs). Runs in the debugger realm
// through __mrtDebuggerEval, after the native admission checks, with the page paused at a task
// boundary. Never calls page code: it reads the page through Debugger descriptors and
// environments, and reads collections with this realm's built-ins.
//
// Roots: the global properties and global lexical bindings the page added after the baseline,
// the preserved node reflectors, and the native listener's callback. Everything reachable from
// them is saved as typed records, except built-in objects, which are saved as paths into the
// bootstrap table. Returns JSON {graph} or {error} naming the first state it cannot save.
//
// spec: {types, limits, task, staging, preserved: [node IDs], listener: record or null}
// baseline: what checkpoint::prepare recorded ({names, lexicals, hashes})
// bootstrapTable: the function in bootstrap.js
((spec, baseline, bootstrapTable) => {
  const dbg = new Debugger();
  try {
    return JSON.stringify(capture());
  } catch (error) {
    return JSON.stringify({ error: String(error && error.message || error) });
  } finally {
    dbg.removeAllDebuggees();
  }

  function capture() {
    const global = dbg.addDebuggee(target);
    const types = spec.types;
    const limits = spec.limits;
    const later = name => new Error(name + " (task " + spec.task + ")");
    const own = (object, name) => {
      const desc = object.getOwnPropertyDescriptor(name);
      return desc ? desc.value : undefined;
    };

    // Built-ins: unchanged since the baseline, and named by path.
    const baselineNames = new Set(baseline.names);
    const staging = new Set(spec.staging);
    const isLazy = name => {
      // A name the global resolves on first use, an interface the page touched since the baseline.
      const desc = global.getOwnPropertyDescriptor(name);
      return desc && desc.value instanceof Debugger.Object && desc.value.callable && !desc.value.script &&
        desc.value.name === name && desc.writable && !desc.enumerable && desc.configurable;
    };
    const added = global.getOwnPropertyNames().filter(name => !baselineNames.has(name) && !staging.has(name));
    // Seeds: those the baseline hashed, in its order, then those made since (standard classes the
    // page first used, interfaces it resolved). The image lists the latter; restore makes them on
    // the fresh page and compares their hashes.
    const seeds = baseline.names.filter(name => name in baseline.hashes);
    const raw = global.unsafeDereference();
    const late = baseline.names.filter(name => !(name in baseline.hashes) && isDefined(raw, name))
      .concat(added.filter(isLazy));
    const { table, hashes } = bootstrapTable(dbg, global, seeds.concat(late), late);
    for (const name of seeds) {
      if (hashes[name] !== baseline.hashes[name]) throw new Error("modified built-in: " + name);
    }
    const lazy = late.filter(name => name in hashes);
    if (global.getOwnPropertySymbols().length !== baseline.symbols) throw new Error("symbol-keyed global");

    // Node IDs of the live reflectors, staged by the native writer hook.
    const nodeIds = new Map();
    const reflectors = new Map();
    const pairs = own(global, "checkpointReflectors");
    if (!(pairs instanceof Debugger.Object)) throw new Error("reflectors not staged");
    const pairCount = own(pairs, "length");
    for (let i = 0; i < pairCount; i++) {
      const pair = own(pairs, String(i));
      nodeIds.set(own(pair, "1"), own(pair, "0"));
      reflectors.set(own(pair, "0"), own(pair, "1"));
    }

    const callerGetter = Object.getOwnPropertyDescriptor(Function.prototype, "caller").get;
    const resizable = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "resizable").get;
    const ids = new Map();
    const records = [];
    const envIds = new Map();
    const weak = [];
    let strings = 0;

    // A value this realm read from the page through its built-ins, as the Debugger sees it.
    const debuggee = v => v !== null && (typeof v === "object" || typeof v === "function") ?
      global.makeDebuggeeValue(v) : v;

    function add(record) {
      if (records.length >= limits.records) throw new Error("too many records");
      records.push(record);
      return records.length - 1;
    }

    function value(v) {
      switch (typeof v) {
      case "undefined": return ["u"];
      case "boolean": return ["b", v];
      case "number": return Number.isFinite(v) && !Object.is(v, -0) ? ["n", v] : ["n", Object.is(v, -0) ? "-0" : String(v)];
      case "string":
        if (v.length > limits.string) throw new Error("string too long");
        strings += v.length;
        return ["s", v];
      case "object":
        if (v === null) return ["z"];
        if (v instanceof Debugger.Object) return reference(v);
        break;
      }
      throw later("unsupported value: " + typeof v);
    }

    function reference(object) {
      if (ids.has(object)) return ["r", ids.get(object)];
      if (table.has(object)) return ["i", table.get(object)];
      // A reflector the graph reaches: a node record, staged again by node ID on restore.
      if (object.class === "Node" && !object.isProxy && nodeIds.has(object)) {
        return ["r", nodeRecord(nodeIds.get(object), object)];
      }
      if (object.isProxy) throw later("scripted Proxy");
      const id = add(null);
      ids.set(object, id);
      records[id] = record(object);
      return ["r", id];
    }

    // Own properties as [key, "d", value, flags] or [key, "a", getter, setter, flags].
    function properties(object, skipSymbol) {
      const names = object.getOwnPropertyNames();
      if (names.length > limits.properties) throw new Error("too many properties");
      const symbols = object.getOwnPropertySymbols();
      if (symbols.length > (skipSymbol ? 1 : 0)) throw later("symbol-keyed property");
      return names.map(name => {
        if (name.length > limits.name) throw new Error("property name too long");
        const desc = object.getOwnPropertyDescriptor(name);
        const flags = (desc.writable ? 1 : 0) | (desc.enumerable ? 2 : 0) | (desc.configurable ? 4 : 0);
        if ("value" in desc) return [name, "d", value(desc.value), flags];
        return [name, "a", value(desc.get), value(desc.set), flags];
      });
    }

    function common(object, type) {
      return { type, proto: value(object.proto), extensible: object.isExtensible(), props: properties(object) };
    }

    function record(object) {
      switch (object.class) {
      case "Object": return common(object, types.object);
      case "Array": return common(object, types.array);
      case "Function": return functionRecord(object);
      case "ArrayBuffer": {
        if (object.getOwnPropertyNames().length || object.getOwnPropertySymbols().length ||
            object.proto !== own(own(global, "ArrayBuffer"), "prototype") || !object.isExtensible()) {
          throw later("ArrayBuffer properties");
        }
        const buffer = object.unsafeDereference();
        if (resizable.call(buffer)) throw later("resizable ArrayBuffer");
        const view = new Uint8Array(buffer);
        if (view.byteLength > limits.buffer) throw new Error("buffer too large");
        return { type: types.buffer, bytes: Array.from(view) };
      }
      case "Map": case "Set": {
        const result = common(object, object.class === "Map" ? types.map : types.set);
        const collected = [];
        const each = object.class === "Map" ? Map.prototype.forEach : Set.prototype.forEach;
        each.call(object.unsafeDereference(), (v, k) => collected.push([k, v]));
        if (collected.length > limits.entries) throw new Error("too many entries");
        result.entries = collected.map(([k, v]) =>
          object.class === "Map" ? [value(debuggee(k)), value(debuggee(v))] : value(debuggee(k)));
        return result;
      }
      case "WeakMap": case "WeakSet": {
        const isMap = object.class === "WeakMap";
        const result = common(object, isMap ? types.weakmap : types.weakset);
        const raw = object.unsafeDereference();
        const keys = weakKeys(raw);
        if (keys.length > limits.entries) throw new Error("too many entries");
        result.entries = [];
        // Saved in the fixpoint below, for keys the walk reaches.
        weak.push({
          result,
          pending: Array.from(keys, key => {
            if (typeof key === "symbol") throw later("symbol weak key");
            return [global.makeDebuggeeValue(key), isMap ? WeakMap.prototype.get.call(raw, key) : undefined];
          }),
          isMap,
        });
        return result;
      }
      case "BoundFunctionObject": throw later("bound function");
      case "Node": {
        if (object.isProxy) throw later("legacy node reflector");
        throw new Error("node reflector without a node ID");
      }
      default:
        throw later(object.class);
      }
    }

    // A script function: its source text, environment and own properties.
    function functionRecord(object) {
      if (object.isBoundFunction) throw later("bound function");
      if (object.isClassConstructor) throw later("class");
      if (!object.script) throw later("native function " + object.name);
      const source = Function.prototype.toString.call(object.unsafeDereference());
      if (source.length > limits.source) throw new Error("function source too long");
      if (!isFunctionExpression(source)) throw later("method or accessor function " + object.name);
      const env = environment(object.environment, scriptStrict(object.script));
      const strict = env === null ? scriptStrict(object.script) : records[env].strict;
      // `this` and its relatives in an arrow function come from the enclosing function, which is
      // not restored as a function: refuse them under one.
      if (object.isArrowFunction && /\b(this|arguments|super)\b|\bnew\s*\.\s*target\b|\beval\b/.test(source) &&
          underFunction(object.environment)) {
        throw later("arrow function using this or arguments");
      }
      // Strictness is inferred from directives; check it where the engine tells (ordinary functions).
      if (!object.isArrowFunction && !object.isAsyncFunction && !object.isGeneratorFunction) {
        let actual;
        try {
          callerGetter.call(object.unsafeDereference());
          actual = false;
        } catch {
          actual = true;
        }
        if (actual !== (strict || ownDirective(source))) throw later("strict-mode context");
      }
      return { type: types.function, source, env, strict, proto: value(object.proto),
        extensible: object.isExtensible(), props: properties(object) };
    }

    function isFunctionExpression(source) {
      try {
        const program = Reflect.parse("(\n" + source + "\n)");
        return program.body.length === 1 && program.body[0].type === "ExpressionStatement" &&
          ["FunctionExpression", "ArrowFunctionExpression"].includes(program.body[0].expression.type);
      } catch {
        return false;
      }
    }

    // Whether the function body or program `body` starts with a "use strict" directive.
    function directive(body) {
      for (const statement of body) {
        if (statement.type !== "ExpressionStatement" || statement.expression.type !== "Literal" ||
            typeof statement.expression.value !== "string") {
          return false;
        }
        if (statement.expression.value === "use strict") return true;
      }
      return false;
    }

    function ownDirective(source) {
      const expression = Reflect.parse("(\n" + source + "\n)").body[0].expression;
      return expression.body.type === "BlockStatement" && directive(expression.body.body);
    }

    const scriptStrictness = new Map();
    function scriptStrict(script) {
      const text = script.source.text;
      if (!scriptStrictness.has(text)) {
        let strict = false;
        try {
          strict = directive(Reflect.parse(text).body);
        } catch {}
        scriptStrictness.set(text, strict);
      }
      return scriptStrictness.get(text);
    }

    // The function a function environment belongs to, parsed: a FunctionExpression or an
    // ArrowFunctionExpression node, or null for scopes with no callee. Throws for a callee that is
    // not restorable as a function expression (a method, a class constructor).
    const callees = new Map();
    function callee(env) {
      const script = env.calleeScript;
      if (!script) return null;
      if (callees.has(script)) return callees.get(script);
      const text = script.source.text;
      const start = script.sourceStart;
      const body = text.slice(start, start + script.sourceLength);
      const before = text.slice(Math.max(0, start - 200), start);
      const parse = source => {
        try {
          const program = Reflect.parse(source);
          return program.body.length === 1 ? program.body[0].expression : null;
        } catch {
          return null;
        }
      };
      let expression = null;
      if (/\bfunction\s*\*?\s*[\w$]*\s*$/.test(before)) expression = parse("(function" + body + ")");
      if (!expression || expression.type !== "FunctionExpression") {
        expression = parse("(" + body + ")");
        if (!expression || expression.type !== "ArrowFunctionExpression") throw later("closure of a method or class");
      }
      callees.set(script, expression);
      return expression;
    }

    function calleeStrict(env) {
      const expression = callee(env);
      return !!expression && expression.body.type === "BlockStatement" && directive(expression.body.body);
    }

    // Whether a non-arrow function encloses `env`: it gives `this`, `arguments` and `new.target`.
    function underFunction(env) {
      for (; env && env.type === "declarative"; env = env.parent) {
        const expression = callee(env);
        if (expression && expression.type === "FunctionExpression") return true;
      }
      return false;
    }

    // The record of a function's environment, or null at the global level. Empty scopes are
    // skipped: a restored function gets scopes with the same bindings, not the same scope objects.
    const allowedScopes = new Set(["function", "function body var", "lexical", "catch", "named lambda",
      "strict named lambda", "function lexical", "eval", "strict eval"]);
    const identifier = /^[A-Za-z_$][A-Za-z0-9_$]*$/;
    function environment(env, topStrict) {
      if (!env) return null;
      if (env.type === "declarative" && env.scopeKind === "global") return null;
      if (env.type !== "declarative" || !allowedScopes.has(env.scopeKind)) {
        throw later((env.scopeKind || env.type) + " scope");
      }
      if (envIds.has(env)) return envIds.get(env);
      const names = env.names().filter(name => {
        if (name !== "arguments") return true;
        const bound = env.getVariable(name);
        if (bound && typeof bound === "object" && !(bound instanceof Debugger.Object) &&
            (bound.missingArguments || bound.optimizedOut)) {
          return false;
        }
        throw later("arguments object");
      });
      const parent = environment(env.parent, topStrict);
      const strict = (parent === null ? topStrict : records[parent].strict) || calleeStrict(env);
      // An empty scope is left out unless it makes its functions strict.
      if (!names.length && strict === (parent === null ? topStrict : records[parent].strict)) {
        envIds.set(env, parent);
        return parent;
      }
      if (names.length > limits.bindings) throw new Error("too many bindings");
      const result = { type: types.environment, parent, strict, bindings: null };
      const id = add(result);
      envIds.set(env, id);
      result.bindings = names.map(name => {
        if (!identifier.test(name) || name.startsWith("$mrtCheckpoint")) throw later("binding name " + name);
        const bound = env.getVariable(name);
        if (bound && typeof bound === "object" && !(bound instanceof Debugger.Object)) {
          if (bound.uninitialized) throw later("uninitialized binding " + name);
          return [name, null];  // optimized out: no closure reads it
        }
        return [name, value(bound)];
      });
      return id;
    }

    // Node records for the preserved reflectors: their expandos are page state.
    function nodeRecord(id, reflector) {
      const result = { type: types.node, node: id, props: null };
      const index = add(result);
      ids.set(reflector, index);
      const holder = spec.listener && spec.listener.node === id;
      if (!reflector.isExtensible()) throw later("non-extensible node reflector");
      result.props = properties(reflector, holder);
      return index;
    }
    for (const id of spec.preserved) {
      const reflector = reflectors.get(id);
      if (!reflector) throw new Error("preserved node " + id + " without a reflector");
      nodeRecord(id, reflector);
    }
    const globals = added.filter(name => !late.includes(name)).map(name => {
      if (name.length > limits.name) throw new Error("global name too long");
      const desc = global.getOwnPropertyDescriptor(name);
      const flags = (desc.writable ? 1 : 0) | (desc.enumerable ? 2 : 0) | (desc.configurable ? 4 : 0);
      if ("value" in desc) return [name, "d", value(desc.value), flags];
      return [name, "a", value(desc.get), value(desc.set), flags];
    });
    const lexicalEnv = global.asEnvironment();
    const baselineLexicals = new Set(baseline.lexicals);
    const lexicals = lexicalEnv.names().filter(name => !baselineLexicals.has(name)).map(name => {
      if (!identifier.test(name) || name.startsWith("$mrtCheckpoint")) throw later("binding name " + name);
      const bound = lexicalEnv.getVariable(name);
      if (bound && typeof bound === "object" && !(bound instanceof Debugger.Object)) {
        throw later("uninitialized binding " + name);
      }
      return [name, value(bound)];
    });
    let listener = null;
    if (spec.listener) {
      const callback = own(global, "checkpointListener");
      if (!(callback instanceof Debugger.Object)) throw new Error("listener not staged");
      const target = value(reflectors.get(spec.listener.node));
      listener = { type: types.listener, ...spec.listener, target: target[1], callback: value(callback)[1],
        incumbent: "page-window", eventType: "click" };
      if (value(callback)[0] !== "r") throw later("built-in listener callback");
    }

    // Weak entries whose key the walk reached, until no entry adds a key.
    for (let progress = true; progress;) {
      progress = false;
      for (const collection of weak) {
        collection.pending = collection.pending.filter(([key, v]) => {
          if (!ids.has(key) && !table.has(key)) return true;
          const k = reference(key);
          collection.result.entries.push(collection.isMap ? [k, value(debuggee(v))] : k);
          progress = true;
          return false;
        });
      }
    }
    if (strings > limits.strings) throw new Error("too much string data");
    return {
      graph: { records, globals, lexicals, listener },
      bootstrap: { lazy, hashes: Object.fromEntries(lazy.map(name => [name, hashes[name]])) },
    };
  }
})
