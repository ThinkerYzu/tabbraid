// The names each piece of bridge.js or prelude.js reads from the scopes around it. The build runs this
// (mrt-js/pieces: build.rs, scope.cpp) with the file's text, its parts in place, as the global `source`.
//
// A piece is the text between a "// @PIECE name" line and its "// @END name" line, inside a
// function (its maker) somewhere in bridge.js's IIFE. The build compiles it as a function of its
// own, so every binding of the scopes around it that it names must be passed in: those are its
// parameters. They are found by name, not by full scope analysis: every identifier in the piece
// that names a binding of a scope around it (the IIFE's top level, its parameter `global`, and the
// blocks and functions between that and the piece), less the piece's own top-level declarations,
// which would clash with a parameter. Taking a name that the piece shadows deeper inside costs a
// parameter it does not use, never a wrong binding; a binding the piece names is never missed.
// (Names in positions that are no reference, as `o.name` or `{ name: v }`, are left out.)
//
// What a parameter cannot carry is reported, and the build fails on it: an assignment to one
// (the piece would change its copy, not the binding), and a `let` or `var` binding of the scopes
// around, whose later changes the piece would not see.
//
// Not seen: a declaration in the maker's own body before the piece (task c395e: a box declared
// there was not passed, and the piece threw a ReferenceError). Declare what a piece shares with its
// maker at the file's top level.
//
// The script's value is the table: a line "name parameter..." for each piece.
"use strict";
const lines = source.split("\n");
const ast = Reflect.parse(source, { loc: true });

const markers = [];
for (let i = 0; i < lines.length; i++) {
  const m = /^\s*\/\/ @PIECE (\S+)\s*$/.exec(lines[i]);
  if (!m) continue;
  const end = lines.findIndex((l, j) => j > i && l.trim() === `// @END ${m[1]}`);
  if (end < 0) throw new Error(`piece ${m[1]} has no end`);
  markers.push({ name: m[1], start: i + 1, end: end + 1 });  // 1-based lines of the two markers
}

const within = (node, p) => node.loc && node.loc.start.line > p.start && node.loc.end.line < p.end;
const encloses = (node, p) => node.loc && node.loc.start.line <= p.start && node.loc.end.line >= p.end;

function patternNames(p, out) {
  if (!p) return out;
  switch (p.type) {
    case "Identifier": out.push(p.name); break;
    case "ObjectPattern": for (const q of p.properties) patternNames(q.type === "Property" ? q.value : q, out); break;
    case "ArrayPattern": for (const q of p.elements) patternNames(q, out); break;
    case "AssignmentExpression": patternNames(p.left, out); break;
    case "SpreadExpression": patternNames(p.expression, out); break;
    default: break;
  }
  return out;
}
// the bindings a statement list declares at its own level: name -> kind
function declarations(stmts, out = new Map()) {
  for (const st of stmts) {
    if (st.type === "VariableDeclaration") for (const d of st.declarations) for (const n of patternNames(d.id, [])) out.set(n, st.kind);
    else if (st.type === "FunctionDeclaration" && st.id) out.set(st.id.name, "function");
    else if ((st.type === "ClassStatement" || st.type === "ClassDeclaration") && st.id) out.set(st.id.name, "class");
  }
  return out;
}
// a node's children, less the identifiers that name no binding: a property's or class member's
// name, a member expression's property, a function expression's own name, a label
const NOT_REFERENCES = {
  Property: ["key"], ClassMethod: ["name"], ClassField: ["name"], FunctionExpression: ["id"],
  LabeledStatement: ["label"], BreakStatement: ["label"], ContinueStatement: ["label"],
};
const children = node => {
  const out = [];
  const skip = NOT_REFERENCES[node.type] || (node.type === "MemberExpression" && !node.computed ? ["property"] : []);
  for (const k in node) {
    if (k === "loc" || skip.includes(k)) continue;
    const v = node[k];
    if (Array.isArray(v)) { for (const c of v) if (c && typeof c === "object" && c.type) out.push(c); }
    else if (v && typeof v === "object" && v.type) out.push(v);
  }
  return out;
};

const result = [], failures = [];
for (const p of markers) {
  // the scopes from the program down to the piece's maker: each one's bindings
  const around = new Map();
  let piece = null;  // the statement list the piece's statements are in
  (function descend(node) {
    if (node.type === "FunctionExpression" || node.type === "ArrowFunctionExpression" || node.type === "FunctionDeclaration") {
      for (const q of node.params) for (const n of patternNames(q, [])) around.set(n, "param");
    }
    const stmts = node.type === "BlockStatement" || node.type === "Program" ? node.body : null;
    if (stmts) {
      if (stmts.some(st => within(st, p))) { piece = stmts; return; }
      for (const [n, k] of declarations(stmts)) around.set(n, k);
    }
    for (const c of children(node)) if (encloses(c, p)) return descend(c);
  })(ast);
  if (!piece) throw new Error(`piece ${p.name}: no statement list holds it`);
  const own = declarations(piece.filter(st => within(st, p)));
  const named = new Set(), errors = [];
  (function walk(node) {
    if (node.type === "Identifier" && around.has(node.name) && !own.has(node.name)) named.add(node.name);
    if ((node.type === "AssignmentExpression" && node.left.type === "Identifier") || (node.type === "UpdateExpression" && node.argument.type === "Identifier")) {
      const n = (node.left || node.argument).name;
      if (around.has(n) && !own.has(n)) errors.push(`line ${node.loc.start.line}: assigns ${n}, a binding of the scopes around`);
    }
    for (const c of children(node)) walk(c);
  })({ type: "List", body: piece.filter(st => within(st, p)) });
  const params = [...named].sort();
  for (const n of params) if (around.get(n) === "let" || around.get(n) === "var") errors.push(`reads ${n}, a ${around.get(n)} binding`);
  result.push([p.name, ...params].join(" ") + "\n");
  for (const e of errors) failures.push(`piece ${p.name}: ${e}`);
}
if (failures.length) throw new Error(failures.join("\n"));
result.join("");
