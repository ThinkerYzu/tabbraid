// The checkpoint loader's JS graph allocation (src/checkpoint/mod.rs). Runs in the fresh page's
// realm before any page code, so the built-ins it uses are the bootstrap's. The Rust loader has
// validated every record, reference type, binding name and the environment tree, and the
// debugger-realm check has parsed every function source as exactly one function expression, so
// evaluating a source makes a function and runs nothing.
//
// Pass one makes a cell for each record. Functions are made by one generated program: each saved
// environment becomes an arrow function scope declaring its bindings with `let`, nested as the
// saved scopes were, holding the function expressions whose environment it is. Pass two assigns
// bindings, properties, prototypes and collection entries, then defines the page's globals and
// global lexical bindings (declared by the Rust loader before this runs). The listener callback is
// left in `checkpointListener` for the native hook.
//
// graph: the validated graph; types: the registry's record type IDs
((graph, types) => {
  const { records, globals, lexicals, listener } = graph;
  const indirectEval = eval;
  const { defineProperty, setPrototypeOf, preventExtensions, getOwnPropertyDescriptor, getPrototypeOf } = Object;
  const nodes = globalThis.checkpointNodes;
  delete globalThis.checkpointNodes;

  // A bootstrap object from its path.
  const hidden = {
    "%GeneratorFunction.prototype%": () => getPrototypeOf(function* () {}),
    "%AsyncFunction.prototype%": () => getPrototypeOf(async function () {}),
    "%AsyncGeneratorFunction.prototype%": () => getPrototypeOf(async function* () {}),
    "%TypedArray%": () => getPrototypeOf(Uint8Array),
  };
  function intrinsic(path) {
    let object = path[0] in hidden ? hidden[path[0]]() : getOwnPropertyDescriptor(globalThis, path[0]).value;
    for (const segment of path.slice(1)) {
      const desc = getOwnPropertyDescriptor(object, typeof segment === "string" ? segment : segment[1]);
      object = typeof segment === "string" ? desc.value : desc[segment[0]];
    }
    if (object === null || (typeof object !== "object" && typeof object !== "function")) throw new Error("bad path");
    return object;
  }

  let nextNode = 0;
  const cells = records.map(entry => {
    switch (entry.type) {
    case types.object: return {};
    case types.array: return [];
    case types.node: return nodes[nextNode++];
    case types.buffer: return Uint8Array.from(entry.bytes).buffer;
    case types.map: return new Map();
    case types.set: return new Set();
    case types.weakmap: return new WeakMap();
    case types.weakset: return new WeakSet();
    default: return undefined;  // functions and environments: made below
    }
  });
  const value = v => {
    switch (v[0]) {
    case "u": return undefined;
    case "z": return null;
    case "b": return v[1];
    case "s": return v[1];
    case "n": return typeof v[1] === "number" ? v[1] : v[1] === "-0" ? -0 : Number(v[1]);
    case "r": return cells[v[1]];
    case "i": return intrinsic(v[1]);
    }
    throw new Error("bad value");
  };

  // The generated program: functions at the global level, then one nested scope per environment.
  const children = new Map();
  const functionsOf = new Map();
  records.forEach((entry, id) => {
    if (entry.type === types.environment) {
      if (!children.has(entry.parent)) children.set(entry.parent, []);
      children.get(entry.parent).push(id);
    } else if (entry.type === types.function) {
      const key = entry.env === null ? (entry.strict ? "strict" : "sloppy") : entry.env;
      if (!functionsOf.has(key)) functionsOf.set(key, []);
      functionsOf.get(key).push(id);
    }
  });
  const order = [];  // function record IDs in the order the program lists them
  const envOrder = [];  // environment record IDs in program order
  const list = key => (functionsOf.get(key) || []).map(id => {
    order.push(id);
    return "(\n" + records[id].source + "\n)";
  }).join(",\n");
  function scope(id) {
    envOrder.push(id);
    const entry = records[id];
    const names = entry.bindings.map(([name]) => name);
    return "(() => {" + (entry.strict ? "\"use strict\";" : "") +
      (names.length ? "let " + names.join(", ") + ";\n" : "\n") +
      "return [($mrtCheckpointValues) => {" + names.map((name, i) => name + " = $mrtCheckpointValues[" + i + "];").join(" ") +
      "},\n[" + list(id) + "],\n[" + (children.get(id) || []).map(scope).join(",\n") + "]];\n})()";
  }
  const program = "[[" + list("sloppy") + "],\n(() => {\"use strict\"; return [" + list("strict") + "];})(),\n[" +
    (children.get(null) || []).map(scope).join(",\n") + "]]";
  const made = indirectEval(program);
  const functions = made[0].concat(made[1]);
  const setters = new Map();
  (function collect(scopes) {
    for (const [setter, fns, nested] of scopes) {
      setters.set(envOrder[setters.size], setter);
      functions.push(...fns);
      collect(nested);
    }
  })(made[2]);
  // `order` lists the function records as the program lists their functions.
  order.forEach((id, i) => { cells[id] = functions[i]; });

  // Pass two.
  const define = (object, [key, kind, a, b, flags]) => {
    const f = kind === "d" ? b : flags;
    const desc = { enumerable: !!(f & 2), configurable: !!(f & 4) };
    if (kind === "d") {
      desc.value = value(a);
      desc.writable = !!(f & 1);
    } else {
      desc.get = value(a);
      desc.set = value(b);
    }
    defineProperty(object, key, desc);
  };
  records.forEach((entry, id) => {
    const cell = cells[id];
    if (entry.type === types.environment) {
      setters.get(id)(entry.bindings.map(([, v]) => v === null ? undefined : value(v)));
      return;
    }
    if (entry.props) for (const property of entry.props) define(cell, property);
    if (entry.entries) {
      for (const item of entry.entries) {
        if (entry.type === types.map) cell.set(value(item[0]), value(item[1]));
        else if (entry.type === types.weakmap) WeakMap.prototype.set.call(cell, value(item[0]), value(item[1]));
        else if (entry.type === types.set) cell.add(value(item));
        else WeakSet.prototype.add.call(cell, value(item));
      }
    }
    if ("proto" in entry) {
      const proto = value(entry.proto);
      if (getPrototypeOf(cell) !== proto) setPrototypeOf(cell, proto);
    }
    if (entry.extensible === false) preventExtensions(cell);
  });
  for (const property of globals) define(globalThis, property);
  if (lexicals.length) {
    const assign = indirectEval("($mrtCheckpointValues) => {" +
      lexicals.map(([name], i) => name + " = $mrtCheckpointValues[" + i + "];").join(" ") + "}");
    assign(lexicals.map(([, v]) => value(v)));
  }
  if (listener) {
    defineProperty(globalThis, "checkpointListener", { value: cells[listener.callback], configurable: true, writable: true });
  }
})
