// The checkpoint writer's JS realm walk (src/checkpoint/mod.rs). Runs in the debugger realm
// through __mrtDebuggerEval, after the native admission checks, with the page paused at a task
// boundary. Never calls page code: it reads the page through Debugger descriptors and
// environments, and reads collections with this realm's built-ins.
//
// Roots: the global properties and global lexical bindings the page added after the baseline,
// the preserved node reflectors and Attrs, the DOMImplementations of live documents, and the
// window's listeners. Everything reachable from them is saved as typed records, except built-in
// objects, which are saved as paths into the bootstrap table, and the window, saved as the path
// ["%Window%"]. Native objects (reflectors, Attrs, events, listener lists...) are read through
// nativeState (glue/native_checkpoint.h). Returns JSON {graph, bootstrap, counts} or {error} naming
// the first state it cannot save; `counts` is how many objects of each native class it saved.
//
// spec: {types, limits, task, tasks, staging, preserved: [node IDs]}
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

    // Node IDs of the live reflectors and the preserved Attrs, staged by the native writer hook.
    const nodeIds = new Map();
    const reflectors = new Map();
    const pairs = own(global, "checkpointReflectors");
    const preservedAttrs = own(global, "checkpointAttrs");
    if (!(pairs instanceof Debugger.Object) || !(preservedAttrs instanceof Debugger.Object)) {
      throw new Error("reflectors not staged");
    }
    const pairCount = own(pairs, "length");
    for (let i = 0; i < pairCount; i++) {
      const pair = own(pairs, String(i));
      nodeIds.set(own(pair, "1"), own(pair, "0"));
      reflectors.set(own(pair, "0"), own(pair, "1"));
    }

    // Native state, read through the debugger realm's native (no page code runs).
    const natives = new Map();
    const nativeOf = object => {
      if (!natives.has(object)) natives.set(object, nativeState(object.unsafeDereference()));
      return natives.get(object);
    };
    const tasks = spec.tasks;
    const counts = {};
    const counted = name => { counts[name] = (counts[name] || 0) + 1; };
    const windowValue = ["i", ["%Window%"]];
    const lists = [];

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
      // A reflector the graph reaches (ordinary or legacy): a node record, found again by node ID.
      if (nodeIds.has(object)) return ["r", nodeRecord(nodeIds.get(object), object)];
      if (object === global || ((object.class === "Window" || object.class === "Proxy") &&
          (nativeOf(object) || {}).kind === "window")) {
        return windowValue;
      }
      if (object.isProxy) throw later("scripted Proxy");
      const id = add(null);
      ids.set(object, id);
      records[id] = record(object);
      return ["r", id];
    }

    // Own properties as [key, "d", value, flags] or [key, "a", getter, setter, flags]. `native`
    // is the object's nativeState: its listener list's symbol is the list record's, not a property.
    // `skip` filters names a native record owns (an event's isTrusted).
    function properties(object, native, skip) {
      const names = object.getOwnPropertyNames().filter(name => !skip || !skip(object, name));
      if (names.length > limits.properties) throw new Error("too many properties");
      const symbols = object.getOwnPropertySymbols();
      const key = native && native.listeners ? native.listenersKey : undefined;
      for (const symbol of symbols) {
        const desc = symbol === key && object.getOwnPropertyDescriptor(symbol);
        if (!desc || !(desc.value instanceof Debugger.Object) || desc.value.class !== "ListenerList") {
          throw later("symbol-keyed property");
        }
      }
      return names.map(name => {
        if (name.length > limits.name) throw new Error("property name too long");
        const desc = object.getOwnPropertyDescriptor(name);
        const flags = (desc.writable ? 1 : 0) | (desc.enumerable ? 2 : 0) | (desc.configurable ? 4 : 0);
        if ("value" in desc) return [name, "d", value(desc.value), flags];
        return [name, "a", value(desc.get), value(desc.set), flags];
      });
    }

    // A native object's prototype is ["d"] when it is the one the loader's maker gives it, which
    // may have no path (an interface without a global name).
    function common(object, type, native, skip) {
      const proto = native && native.defaultProto && object.proto === debuggee(native.defaultProto) ? ["d"] : value(object.proto);
      return { type, proto, extensible: object.isExtensible(), props: properties(object, native, skip) };
    }

    // A native object's record: its JS side (prototype, extensibility, own properties) and the
    // fields `fill` reads from its nativeState. Counted under its census class. (reference() has
    // given the object its record ID.)
    function nativeRecord(object, type, census, fill, skip) {
      const native = nativeOf(object);
      if (!native) throw later(object.class);
      counted(census);
      const result = Object.assign(common(object, type, native, skip), fill(native));
      if (native.listeners) listRecord(["r", ids.get(object)], native);
      return result;
    }

    // A reference to a node a native object holds: its node record (null for none).
    function nodeField(v, what) {
      if (v === null || v === undefined) return null;
      const ref = value(debuggee(v));
      if (ref[0] !== "r" || records[ref[1]].type !== types.node) throw new Error(what + " is not a node");
      return ref[1];
    }

    // The listener list of a target (`target` its value) as a record. An event handler's place, a
    // listener with an AbortSignal and one another window added are refused by name.
    function listRecord(target, native) {
      const list = native.listeners;
      counted("ListenerList");
      const result = { type: types.listener, target, nextId: list.nextId, entries: null };
      add(result);
      lists.push(result);
      result.entries = Array.from(list.entries, ([type, callback, flags, id, incumbent, signal]) => {
        if (flags & 4) throw new Error("event handler property (task " + tasks.handlers + ")");
        if (signal) throw new Error("listener with an AbortSignal (task " + tasks.abort + ")");
        if (incumbent === "other") throw new Error("listener of another window (task " + tasks.frames + ")");
        if (type.length > limits.name) throw new Error("event type too long");
        const cb = value(debuggee(callback));
        if (cb[0] !== "r" && cb[0] !== "i") throw new Error("listener callback is not an object");
        return [type, cb, flags, id, incumbent === "window"];
      });
    }

    const finiteOrNull = v => {
      if (v !== null && !Number.isFinite(v)) throw new Error("native number field");
      return v;
    };

    // An event's own isTrusted: the [LegacyUnforgeable] accessor its native record makes again.
    const isTrustedAccessor = (object, name) => {
      if (name !== "isTrusted") return false;
      const desc = object.getOwnPropertyDescriptor(name);
      if (!desc.get || desc.get.script || desc.get.name !== "get isTrusted" || desc.set || desc.configurable) {
        throw later("changed isTrusted");
      }
      return true;
    };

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
      case "Node": throw new Error("node reflector without a node ID");
      case "Attr":
        return nativeRecord(object, types.attr, "Attr", native => {
          if (native.childNodes !== undefined) throw new Error("Attr childNodes (task " + tasks.collections + ")");
          const string = v => {
            if (v !== null && typeof v !== "string") throw new Error("Attr field");
            return v;
          };
          return { element: nodeField(native.element, "Attr element"), document: nodeField(native.document, "Attr document"),
            ns: string(native.ns), prefix: string(native.prefix), local: string(native.local),
            value: string(native.value) ?? "", order: typeof native.order === "number" ? native.order : null,
            preserved: native.preserved };
        });
      case "DOMImplementation":
        return nativeRecord(object, types.implementation, "DOMImplementation",
          native => ({ document: nodeField(native.document, "DOMImplementation document") }));
      case "DOMParser": case "XMLSerializer": case "EventTarget":
        return nativeRecord(object, types[object.class], object.class, () => ({}));
      case "ValidityState":
        return nativeRecord(object, types.validity, "ValidityState",
          native => ({ element: nodeField(native.element, "ValidityState element") }));
      case "Event":
        return nativeRecord(object, types.event, "Event", native => {
          const ref = value(debuggee(native.record));
          if (ref[0] !== "r" || records[ref[1]].type !== types.object) throw new Error("event record");
          return { iface: native.iface, record: ref[1] };
        }, isTrustedAccessor);
      case "DevicePart":
        return nativeRecord(object, types.part, "DevicePart", native => ({ part: native.part,
          values: Array.from(native.values, finiteOrNull) }));
      case "Error": {
        const native = nativeOf(object);
        if (!native || native.kind !== "exception") throw later("Error");
        return nativeRecord(object, types.exception, "DOMExceptionState", () => {
          const result = { name: native.name, message: native.message };
          if (native.quota !== undefined) Object.assign(result, { quota: finiteOrNull(native.quota), requested: finiteOrNull(native.requested) });
          return result;
        });
      }
      case "ListenerList": throw new Error("listener list without its target");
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

    // A reflector's record: its node ID, whether it is a legacy (proxy) one and preserved by the
    // wrapper cache, and its expandos and prototype (a legacy one's are on its target). A document's
    // DOMImplementation and the node's listener list come with it.
    function nodeRecord(id, reflector) {
      const native = nativeOf(reflector);
      if (!native || native.kind !== "node" || native.node !== id) throw new Error("node reflector " + id);
      const result = { type: types.node, node: id, legacy: native.legacy, preserved: native.preserved };
      const index = add(result);
      ids.set(reflector, index);
      const holder = native.legacy ? global.makeDebuggeeValue(native.target) : reflector;
      Object.assign(result, common(holder, types.node, native));
      if (native.listeners) listRecord(["r", index], native);
      if (native.implementation) reference(global.makeDebuggeeValue(native.implementation));
      return index;
    }
    for (const id of spec.preserved) {
      const reflector = reflectors.get(id);
      if (!reflector) throw new Error("preserved node " + id + " without a reflector");
      nodeRecord(id, reflector);
    }
    // The Attrs the Attr cache keeps, and the DOMImplementations of live documents.
    for (let i = 0, n = own(preservedAttrs, "length"); i < n; i++) reference(own(preservedAttrs, String(i)));
    for (const [reflector] of nodeIds) {
      if (!ids.has(reflector) && (nativeOf(reflector) || {}).implementation) reference(reflector);
    }
    // The window's listeners: the only symbol-keyed global the page may add is their holder.
    const windowNative = nativeOf(global);
    if (!windowNative || windowNative.kind !== "window") throw new Error("window not found");
    const windowSymbols = global.getOwnPropertySymbols();
    if (windowSymbols.length !== baseline.symbols + (windowNative.listeners ? 1 : 0) ||
        (windowNative.listeners && !windowSymbols.includes(windowNative.listenersKey))) {
      throw new Error("symbol-keyed global");
    }
    if (windowNative.listeners) listRecord(windowValue, windowNative);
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
      graph: { records, globals, lexicals },
      bootstrap: { lazy, hashes: Object.fromEntries(lazy.map(name => [name, hashes[name]])) },
      counts,
    };
  }
})
