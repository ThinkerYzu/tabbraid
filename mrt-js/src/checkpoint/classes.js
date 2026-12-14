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
// a static initializer, a static block with statements, a private name, or anything else.
(() => {
  const PLACEHOLDER = "$mrtCheckpointKey";

  // The class expression of `source` and the offset of a location in it, or null.
  function parse(source) {
    let program;
    try {
      program = Reflect.parse("(\n" + source + "\n)");
    } catch {
      return null;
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
    for (const member of expression.body) {
      if (member.type === "ClassMethod") {
        const key = member.name.type === "ComputedName" ? null : keyOf(member.name);
        if (key !== null && key.startsWith("#")) return { error: "class with private elements" };
        if (key === "constructor" && !member.static && member.kind === "method") continue;
        if (member.name.type === "ComputedName") edits.push([...range(member.name), "[\"" + PLACEHOLDER + placeholders++ + "\"]"]);
        else if (key === null) return { error: "class member " + member.name.type };
        // (a member's script starts at its parameters, after the name)
        offsets.push(source.indexOf("(", offset(member.name.loc.end)));
      } else if (member.type === "ClassField") {
        if (member.name.type === "ComputedName") return { error: "class field with a computed key" };
        const key = keyOf(member.name);
        if (key === null || key.startsWith("#")) return { error: key === null ? "class field " + member.name.type : "class with private elements" };
        if (member.init && isStatic(source, offset(member.loc.start))) edits.push([offset(member.name.loc.end), offset(member.loc.end), ""]);
      } else if (member.type === "StaticClassBlock") {
        edits.push([...range(member), "static {}"]);
      } else {
        return { error: "class member " + member.type };
      }
    }
    let text = source;
    for (const [start, end, replacement] of edits.sort((a, b) => b[0] - a[0])) text = text.slice(0, start) + replacement + text.slice(end);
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
    return { source: text, members: listed, offsets };
  }

  function members(source) {
    const parsed = parse(source);
    if (!parsed) return null;
    const { expression, offset } = parsed;
    if (expression.superClass && !(expression.superClass.type === "Literal" && expression.superClass.value === null)) return null;
    const list = [];
    let placeholders = 0;
    for (const member of expression.body) {
      if (member.type === "ClassMethod") {
        let key;
        if (member.name.type === "ComputedName") {
          const inner = member.name.name;
          if (!inner || inner.type !== "Literal" || inner.value !== PLACEHOLDER + placeholders++) return null;
          key = inner.value;
        } else {
          key = keyOf(member.name);
        }
        if (key === null || key.startsWith("#") || !["method", "get", "set"].includes(member.kind)) return null;
        if (key === "constructor" && !member.static && member.kind === "method") continue;
        list.push([!!member.static, member.kind, key]);
      } else if (member.type === "ClassField") {
        if (member.name.type !== "Identifier" && member.name.type !== "Literal") return null;
        const key = keyOf(member.name);
        if (key === null || key.startsWith("#")) return null;
        if (member.init && isStatic(source, offset(member.loc.start))) return null;
      } else if (member.type === "StaticClassBlock") {
        if (!Array.isArray(member.body) ? member.body.body.length : member.body.length) return null;
      } else {
        return null;
      }
    }
    return list;
  }

  return { rewrite, members };
})()
