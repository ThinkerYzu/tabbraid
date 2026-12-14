// The checkpoint's reading of a class's source text (task a6bb2), shared by the writer
// (capture.js) and the image check (check.js). Runs in the debugger realm, which has Reflect.parse.
//
// rewrite(source): the class text with what would run page code when the class is evaluated taken
// out: the heritage expression becomes `null` (a restored class gets its prototypes from the saved
// properties, and `super()` reads the constructor's prototype when it is called), a computed method
// key becomes the placeholder string "$mrtCheckpointKey<n>", a static field loses its initializer
// (its value is a saved property) and a static block is emptied. Returns {source, members, offsets}
// or {error}: a reason the class cannot be saved. `offsets` are where each member's function starts
// in the original text (at its parameters), which tells a member function its index.
//
// members(source): for text rewrite() made, the members [static, kind, key] in order (kind "method",
// "get" or "set"; the constructor is the class itself and not listed), or null when evaluating the
// text could run page code: a heritage other than `null`, a computed key other than a placeholder,
// a static initializer, a static block with statements, or anything else.
//
// Private elements (task ad7a0): a class with any is made so the loader can construct its instances
// again without running page code, with globalThis.$mrtCheckpointStamping set: each instance field
// initializer E becomes `globalThis.$mrtCheckpointStamping ? void 0 : (E)`, an explicit constructor
// (since task 602f2 with any parameters: the loader passes arguments that run none of their defaults
// or patterns, `privates.args`) starts with `if (globalThis.$mrtCheckpointStamping) return;`
// (`{ super(); return; }` in a derived class), static private fields lose their initializers, and
// two static methods are appended: $mrtCheckpointPrivate(o, v), which assigns the instance private
// fields of `o` from `v` in order, and $mrtCheckpointStatic(v), the static ones of the class.
// rewrite() returns them as `privates`: {fields, statics, elements, derived, args}, the instance private
// fields, the static private fields, the instance private names (accessors and fields, as the engine
// lists them on an instance), whether the class had a heritage and the stamping arguments (stampArgs,
// task 602f2); members() accepts exactly these
// shapes and returns the same `privates` on its result's `privates` property.
(() => {
  const PLACEHOLDER = "$mrtCheckpointKey";

  // The class expression of `source` and the offset of a location in it, or null.
  function parse(source) {
    let program;
    try {
      program = Reflect.parse("(\n" + source + "\n)");
    } catch {
      // (a module's class, task 1db3e: one naming import.meta parses only with the module goal)
      try {
        program = Reflect.parse("(\n" + source + "\n)", { target: "module" });
      } catch {
        return null;
      }
    }
    const statement = program.body.length === 1 && program.body[0];
    if (!statement || statement.type !== "ExpressionStatement" || statement.expression.type !== "ClassExpression") return null;
    // (Reflect.parse's columns count from 1; the text starts after "(\n")
    const starts = [0];
    for (let i = 0; i < source.length; i++) if (source[i] === "\n") starts.push(i + 1);
    const offset = position => starts[position.line - 2] + position.column - 1;
    return { expression: statement.expression, offset };
  }

  // Whether the field at `start` is static: the word before its name.
  const isStatic = (source, start) => /(^|[^\w$])static\s*$/.test(source.slice(0, start));

  const keyOf = name => name.type === "Identifier" ? name.name : name.type === "Literal" ? String(name.value) : null;
  const FLAG = "globalThis.$mrtCheckpointStamping";
  // (an instance field's computed key: the loader's queue of saved keys, in the order the program
  // evaluates the classes: task ad7a0)
  const KEYS = "globalThis.$mrtCheckpointFieldKeys.shift()";
  const isKeys = node => node && node.type === "CallExpression" && node.arguments.length === 0 &&
    node.callee.type === "MemberExpression" && !node.callee.computed && node.callee.property.type === "Identifier" &&
    node.callee.property.name === "shift" && node.callee.object.type === "MemberExpression" && !node.callee.object.computed &&
    node.callee.object.object.type === "Identifier" && node.callee.object.object.name === "globalThis" &&
    node.callee.object.property.type === "Identifier" && node.callee.object.property.name === "$mrtCheckpointFieldKeys";
  const HELPERS = ["$mrtCheckpointPrivate", "$mrtCheckpointStatic"];
  // (the helpers' text, from the private field names)
  const helpers = (fields, statics) => " static [\"" + HELPERS[0] + "\"](o, v) {" + fields.map((name, i) => " o." + name + " = v[" + i + "];").join("") +
    " } static [\"" + HELPERS[1] + "\"](v) {" + statics.map((name, i) => " this." + name + " = v[" + i + "];").join("") + " } ";
  // Whether the class expression declares a private name.
  const hasPrivate = expression => expression.body.some(member => member.name && member.name.type !== "ComputedName" &&
    String(keyOf(member.name)).startsWith("#"));
  // Whether `node` is the stamping flag's test, `globalThis.$mrtCheckpointStamping`.
  const isFlag = node => node && node.type === "MemberExpression" && !node.computed && node.object.type === "Identifier" &&
    node.object.name === "globalThis" && node.property.type === "Identifier" && node.property.name === "$mrtCheckpointStamping";

  function rewrite(source) {
    const parsed = parse(source);
    if (!parsed) return { error: "class source" };
    const { expression, offset } = parsed;
    const edits = [];
    const range = node => [offset(node.loc.start), offset(node.loc.end)];
    if (expression.superClass && !(expression.superClass.type === "Literal" && expression.superClass.value === null)) {
      edits.push([...range(expression.superClass), "null"]);
    }
    const offsets = [];
    let placeholders = 0;
    // (task ad7a0) a class with private elements: what its instances and the class itself hold
    const stamped = hasPrivate(expression);
    const privates = { fields: [], statics: [], elements: [], derived: !!expression.superClass, args: [] };
    const accessors = [];
    let fieldKeys = 0;
    for (const member of expression.body) {
      if (member.type === "ClassMethod") {
        const key = member.name.type === "ComputedName" ? null : keyOf(member.name);
        if (key !== null && key.startsWith("#")) {
          // (a private method or accessor: made by the class, an instance's by its construction)
          if (!member.static && member.kind !== "method" && !accessors.includes(key)) accessors.push(key);
          continue;
        }
        if (key === "constructor" && !member.static && member.kind === "method") {
          if (stamped) {
            const fn = member.body;
            // (task 602f2) its parameters get arguments that run none of their defaults or patterns
            privates.args = stampArgs(fn);
            if (!privates.args) return { error: "class with private elements whose constructor has a computed key in a parameter pattern" };
            const at = offset(fn.body.loc.start) + 1;
            edits.push([at, at, " if (" + FLAG + ") " + (privates.derived ? "{ super(); return; }" : "return;")]);
          }
          continue;
        }
        if (member.name.type === "ComputedName") edits.push([...range(member.name), "[\"" + PLACEHOLDER + placeholders++ + "\"]"]);
        else if (key === null) return { error: "class member " + member.name.type };
        // (a member's script starts at its parameters, after the name)
        offsets.push(source.indexOf("(", offset(member.name.loc.end)));
      } else if (member.type === "ClassField") {
        const isStaticField = isStatic(source, offset(member.loc.start));
        // (task ad7a0) a computed key: a static field's, whose value is a saved property, becomes a
        // placeholder and loses its initializer; an instance field's is the key the class evaluated,
        // which the writer saves (fieldKeys) and the loader queues
        if (member.name.type === "ComputedName") {
          if (isStaticField) {
            edits.push([...range(member.name), "[\"" + PLACEHOLDER + placeholders++ + "\"]"]);
            if (member.init) edits.push([offset(member.name.loc.end), offset(member.loc.end), ""]);
            continue;
          }
          edits.push([...range(member.name), "[" + KEYS + "]"]);
          fieldKeys++;
          if (member.init && stamped) {
            const [start, end] = [offset(member.init.loc.start), offset(member.init.loc.end)];
            edits.push([start, start, FLAG + " ? void 0 : ("], [end, end, ")"]);
          }
          continue;
        }
        const key = keyOf(member.name);
        if (key === null) return { error: "class field " + member.name.type };
        if (key.startsWith("#")) (isStaticField ? privates.statics : privates.fields).push(key);
        if (member.init && isStaticField) edits.push([offset(member.name.loc.end), offset(member.loc.end), ""]);
        // (an instance field's initializer runs at construction: not while the loader stamps)
        else if (member.init && stamped) {
          const [start, end] = [offset(member.init.loc.start), offset(member.init.loc.end)];
          edits.push([start, start, FLAG + " ? void 0 : ("], [end, end, ")"]);
        }
      } else if (member.type === "StaticClassBlock") {
        edits.push([...range(member), "static {}"]);
      } else {
        return { error: "class member " + member.type };
      }
    }
    if (stamped) {
      privates.elements = accessors.concat(privates.fields);
      // (the helpers go before the class body's closing brace)
      const end = offset(expression.loc.end) - 1;
      if (source[end] !== "}") return { error: "class source" };
      edits.push([end, end, helpers(privates.fields, privates.statics)]);
    }
    let text = source;
    // (edits at one place apply in the order made: sorted stably, last place first)
    edits.forEach((edit, i) => edit.push(i));
    for (const [start, end, replacement] of edits.sort((a, b) => b[0] - a[0] || b[3] - a[3])) text = text.slice(0, start) + replacement + text.slice(end);
    const listed = members(text);
    if (!listed || listed.length !== offsets.length) return { error: "class source" };
    // (a member defined twice: the first is gone from the class, and cannot be found again)
    const seen = new Set();
    for (const [isStaticMember, kind, key] of listed) {
      const slot = (isStaticMember ? "s " : "p ") + key;
      if (seen.has(slot + " " + kind) || (kind === "method" ? seen.has(slot + " get") || seen.has(slot + " set") : seen.has(slot + " method"))) {
        return { error: "class with a member defined twice" };
      }
      seen.add(slot + " " + kind);
    }
    if (stamped && JSON.stringify(listed.privates) !== JSON.stringify(privates)) return { error: "class source" };
    if (listed.fieldKeys !== fieldKeys) return { error: "class source" };
    return { source: text, members: listed, offsets, privates: stamped ? privates : null, fieldKeys };
  }

  function members(source) {
    const parsed = parse(source);
    if (!parsed) return null;
    const { expression, offset } = parsed;
    if (expression.superClass && !(expression.superClass.type === "Literal" && expression.superClass.value === null)) return null;
    const list = [];
    // (task ad7a0) how many instance fields take a queued key
    list.fieldKeys = 0;
    let placeholders = 0;
    // (task ad7a0) a class with private elements: the shapes rewrite() gives it, and its helpers
    const stamped = hasPrivate(expression);
    const privates = { fields: [], statics: [], elements: [], derived: !!expression.superClass, args: [] };
    const accessors = [];
    const helpersSeen = [];
    const isVoid = node => node && node.type === "UnaryExpression" && node.operator === "void" && node.argument.type === "Literal" &&
      node.argument.value === 0;
    for (const member of expression.body) {
      if (member.type === "ClassMethod") {
        let key;
        if (member.name.type === "ComputedName") {
          const inner = member.name.name;
          const helper = stamped && inner && inner.type === "Literal" ? HELPERS.indexOf(inner.value) : -1;
          if (helper >= 0) {
            if (!member.static || member.kind !== "method" || helpersSeen.includes(helper)) return null;
            helpersSeen.push(helper);
            continue;
          }
          if (!inner || inner.type !== "Literal" || inner.value !== PLACEHOLDER + placeholders++) return null;
          key = inner.value;
        } else {
          key = keyOf(member.name);
        }
        if (key === null || !["method", "get", "set"].includes(member.kind)) return null;
        if (key.startsWith("#")) {
          if (!member.static && member.kind !== "method" && !accessors.includes(key)) accessors.push(key);
          continue;
        }
        if (key === "constructor" && !member.static && member.kind === "method") {
          if (stamped && !stampedConstructor(member.body, privates.derived)) return null;
          if (stamped && !(privates.args = stampArgs(member.body))) return null;
          continue;
        }
        list.push([!!member.static, member.kind, key]);
      } else if (member.type === "ClassField") {
        const isStaticField = isStatic(source, offset(member.loc.start));
        if (member.init && isStaticField) return null;
        // (task ad7a0) a computed key: a static field's placeholder, or an instance field's queued key
        if (member.name.type === "ComputedName") {
          const inner = member.name.name;
          if (isStaticField ? !(inner && inner.type === "Literal" && inner.value === PLACEHOLDER + placeholders++) : !isKeys(inner)) return null;
          if (!isStaticField) list.fieldKeys++;
          if (member.init && stamped && !(member.init.type === "ConditionalExpression" && isFlag(member.init.test) &&
              isVoid(member.init.consequent))) {
            return null;
          }
          continue;
        }
        if (member.name.type !== "Identifier" && member.name.type !== "Literal") return null;
        const key = keyOf(member.name);
        if (key === null) return null;
        if (key.startsWith("#")) (isStaticField ? privates.statics : privates.fields).push(key);
        // (an instance field of a class with private elements: its initializer does not run while
        // the loader stamps)
        if (member.init && stamped && !(member.init.type === "ConditionalExpression" && isFlag(member.init.test) &&
            isVoid(member.init.consequent))) {
          return null;
        }
      } else if (member.type === "StaticClassBlock") {
        if (!Array.isArray(member.body) ? member.body.body.length : member.body.length) return null;
      } else {
        return null;
      }
    }
    if (stamped) {
      privates.elements = accessors.concat(privates.fields);
      // the helpers, exactly as rewrite() wrote them for these fields
      const helpersText = helpers(privates.fields, privates.statics);
      if (helpersSeen.length !== 2 || !source.includes(helpersText)) return null;
      const end = offset(expression.loc.end) - 1;
      if (source.slice(end - helpersText.length, end) !== helpersText) return null;
      list.privates = privates;
    }
    return list;
  }

  // Whether a constructor of a class with private elements does nothing while the loader stamps
  // (task ad7a0): plain parameters, and first `if (FLAG) return;`, or `{ super(); return; }` in a
  // derived class.
  function stampedConstructor(fn, derived) {
    const first = fn.body.type === "BlockStatement" && fn.body.body[0];
    if (!first || first.type !== "IfStatement" || !isFlag(first.test) || first.alternate) return false;
    const isReturn = node => node && node.type === "ReturnStatement" && !node.argument;
    if (!derived) return isReturn(first.consequent);
    const block = first.consequent.type === "BlockStatement" && first.consequent.body;
    return !!block && block.length === 2 && block[0].type === "ExpressionStatement" && block[0].expression.type === "CallExpression" &&
      block[0].expression.callee.type === "Super" && block[0].expression.arguments.length === 0 && isReturn(block[1]);
  }

  // The arguments the loader constructs a class with private elements with while it stamps (task
  // 602f2), as a template: 0 for a name, an array or an object (own keys, made with defineProperty) for
  // a pattern. None is undefined, so no default runs, and a pattern finds every key it reads on the
  // template itself, before any page property exists. A rest parameter that is an array pattern takes
  // its elements' templates as further arguments. Null for a computed key in a pattern, whose key is
  // the page's code, or an object pattern as a rest parameter.
  function stampArgs(fn) {
    let ok = true;
    const template = node => {
      if (!node) return 0;
      switch (node.type) {
      case "Identifier": return 0;
      case "AssignmentExpression": return template(node.left);
      case "ArrayPattern": return node.elements.flatMap(element => {
        if (element && element.type === "SpreadExpression") {
          if (element.expression.type === "ArrayPattern") return template(element.expression);
          if (element.expression.type !== "Identifier") ok = false;
          return [];
        }
        return [template(element)];
      });
      case "ObjectPattern": {
        const object = {};
        for (const property of node.properties) {
          if (property.type === "SpreadExpression") continue;
          const key = property.key;
          if (property.type !== "Property" || key.type === "ComputedName" ||
              !(key.type === "Identifier" || (key.type === "Literal" && (typeof key.value === "string" || typeof key.value === "number")))) {
            ok = false;
            continue;
          }
          Object.defineProperty(object, key.type === "Identifier" ? key.name : String(key.value),
            { value: template(property.value), enumerable: true, writable: true, configurable: true });
        }
        return object;
      }
      }
      ok = false;
      return 0;
    };
    const args = fn.params.map(template);
    if (fn.rest && fn.rest.type === "ArrayPattern") args.push(...template(fn.rest));
    else if (fn.rest && fn.rest.type !== "Identifier") ok = false;
    return ok ? args : null;
  }

  return { rewrite, members };
})()
