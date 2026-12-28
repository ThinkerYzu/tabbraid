// The checkpoint loader's JS graph allocation (src/checkpoint/mod.rs). Runs in the fresh page's
// realm before any page code, so the built-ins it uses are the bootstrap's. The Rust loader has
// validated every record, reference type, binding name and the environment tree, and the
// debugger-realm check has parsed every function source as exactly one function expression, so
// evaluating a source makes a function and runs nothing.
//
// Pass one makes a cell for each record: unique symbols, then plain objects, collections, reflectors
// (through the wrapper cache), dates, regular expressions, errors and wrappers, then views over the
// buffers (task a6bb2); then the functions, by one generated program in which each saved
// environment becomes an arrow function scope declaring its bindings with `let`, nested as the
// saved scopes were, holding the function expressions whose environment it is (a method in an
// object literal of its own, or with the other methods using `super` of its home object, which that
// literal is; a class from its rewritten text, which makes its prototype and members; a scope with
// const bindings a generator resumed in pass two: task a6bb2; one with bindings the source had not
// initialized, a generator that never declares them: task ad7a0); then proxies, bound functions and
// settled promises (task a6bb2), pending promises with their reactions and resolving functions (task
// 06b7b); then the native
// objects, whose makers take reflectors, records and prototypes made before; then the lists and
// declarations, made again for their node and key (task 0f662); a compiled event handler is compiled
// again from its body (task 994bc); then ranges, traversal and XML queries (task 67c73); then abort
// signals, their links and controllers (task e39c6). Pass two assigns
// bindings, properties, prototypes and collection entries, then defines the page's globals and
// global lexical bindings (declared by the Rust loader before this runs). An object a JS-written
// interface made is branded again (prelude.js's brand, with the prototype it had when it was made).
// Last, the listener lists are attached (an event handler's place among them too), the signals follow
// their listeners again, and the wrapper
// cache keeps what the source's kept; the window's Selection gets its saved slots; its session
// history is put back (task 0f663); the page's timers are queued again (task e39c6); the event
// handler tables are staged for tables.js. Last of all (task 15e1b), the built-ins the page changed
// get the properties, prototypes and extensibility it gave them, with every path resolved first.
//
// Module scripts (task 1db3e): after the program, each saved module is made again as a module whose
// text restore.js writes (moduleText), compiled into the module map under its URL by
// checkpointNatives.loadModules with fetching off; a module scope's functions are made inside it.
//
// Native makers come from `checkpointNatives` (glue/native_checkpoint.h), staged for this program on
// each window: a frame window's (task 5da5c) make their objects in its realm, its functions are made
// by its own eval, and its globals, global lexical bindings, Selection, name and timers are its own.
//
// graph: the validated graph; types: the registry's record type IDs
((graph, types) => {
  const { globals, lexicals } = graph;
  // (task 1d903) A binary image's heap image placeholders are not in `graph.records` (handoff.rs
  // Tape::new): `graph.heapRuns` lists them as [first record id, first cell, count], in id order,
  // and `graph.records` holds the other records in id order. They go back at their ids into a sparse
  // `records`, whose holes are the placeholders, and every pass over the records goes over
  // `recordIds`, the ids of the others, so an imaged record costs no pass anything. A placeholder's
  // cell is the heap image's cell, set below.
  const heapRuns = graph.heapRuns || [];
  let records = graph.records, recordIds = null;
  if (heapRuns.length) {
    const others = records;
    records = [];
    recordIds = [];
    let at = 0, id = 0;
    const next = () => { records[id] = others[at++]; recordIds.push(id++); };
    for (const [first, , count] of heapRuns) {
      while (id < first) next();
      id = first + count;
    }
    while (at < others.length) next();
    records.length = id;
  }
  // `records.forEach`, `records.some` and `for ... of records` over the records that are there
  const eachRecord = recordIds ? f => { for (const id of recordIds) f(records[id], id); } : f => records.forEach(f);
  const someRecord = recordIds ? f => recordIds.some(id => f(records[id], id)) : f => records.some(f);
  const presentRecords = recordIds ? recordIds.map(id => records[id]) : records;
  // (task 55c8e) A plain object of a shared shape takes its prototype and extensibility from the
  // shape (mod.rs has checked them; capture.js `compact`). Its values, and a dense array's elements,
  // are defined in pass two straight from the record (task 0dc13: not expanded into properties first).
  for (const entry of presentRecords) {
    if (entry.shape !== undefined) {
      const [proto, extensible] = graph.shapes[entry.shape];
      entry.proto = proto;
      entry.extensible = extensible;
    }
  }
  const indirectEval = eval;
  const { defineProperty, setPrototypeOf, preventExtensions, getOwnPropertyDescriptor, getPrototypeOf, getOwnPropertyNames,
    getOwnPropertySymbols } = Object;
  // (task a6bb2) the bootstrap's, before any page global is defined
  const { bind } = Function.prototype;
  const symbolFor = Symbol.for, makeSymbol = Symbol, makeBigInt = BigInt;
  const transfer = ArrayBuffer.prototype.transfer;
  const resize = ArrayBuffer.prototype.resize;
  const construct = Reflect.construct;
  const { deleteProperty, ownKeys } = Reflect;
  const keyFor = Symbol.keyFor;
  const wellKnownSymbols = new Set(getOwnPropertyNames(Symbol).map(name => Symbol[name]).filter(v => typeof v === "symbol"));
  // The windows (task 5da5c): realm 0 this one, realm i + 1 frame window i (its WindowProxy), made
  // again by the Rust loader before this runs; each with its own natives, which make their objects in
  // its realm. A record names its realm when it is not 0.
  const realmGlobals = [globalThis].concat(globalThis.checkpointWindowList);
  delete globalThis.checkpointWindowList;
  const realmNatives = realmGlobals.map(g => {
    const made = getOwnPropertyDescriptor(g, "checkpointNatives").value;
    delete g.checkpointNatives;
    return made;
  });
  const natives = realmNatives[0];
  const nativesOf = entry => realmNatives[entry.realm || 0];
  const realmOf = entry => realmGlobals[entry.realm || 0];
  // (the runtime's own, which no page code has replaced yet)
  const brand = globalThis.__mrt.brands.brand;
  const restoreTimers = globalThis.__mrt.restoreTimers;
  // (bridge.js's; a page without the bridge has no Blob)
  const makeBlob = globalThis.__mrt.makeBlob;

  // A bootstrap object from its path.
  // (in window `g`, task 5da5c: a frame's hidden built-ins are made by its own eval)
  const hidden = {
    "%GeneratorFunction.prototype%": g => getPrototypeOf(g === globalThis ? function* () {} : g.eval("(function* () {})")),
    "%AsyncFunction.prototype%": g => getPrototypeOf(g === globalThis ? async function () {} : g.eval("(async function () {})")),
    "%AsyncGeneratorFunction.prototype%": g => getPrototypeOf(g === globalThis ? async function* () {} : g.eval("(async function* () {})")),
    "%TypedArray%": g => getPrototypeOf(getOwnPropertyDescriptor(g, "Uint8Array").value),
    // (task 3180d) the getter of a strict call's arguments object's `callee`
    "%ThrowTypeError%": g => getOwnPropertyDescriptor(g.eval("(function () { \"use strict\"; return arguments; })()"), "callee").get,
    // (task ad7a0) the prototypes of new array and string iterators
    "%ArrayIteratorPrototype%": g => getPrototypeOf(getOwnPropertyDescriptor(g.Array.prototype, "values").value.call(new g.Array())),
    "%StringIteratorPrototype%": g => getPrototypeOf(getOwnPropertyDescriptor(g.String.prototype, makeSymbol.iterator).value.call("")),
    "%Window%": g => g,
    // the window's Selection (task 67c73), as bridge.js's getSelection returns it
    "%Selection%": g => {
      const selection = getOwnPropertyDescriptor(g, "getSelection").value.call(g);
      if (selection === null || typeof selection !== "object") throw new Error("bad path");
      return selection;
    },
    // the window's Location and History (task 0f663), as its accessors return them
    "%Location%": g => getOwnPropertyDescriptor(g, "location").get.call(g),
    "%History%": g => getOwnPropertyDescriptor(g, "history").get.call(g),
  };
  // (task b7da4) the objects behind the window's attributes (bootstrap.js lists the same names), as
  // their accessors return them
  const WINDOW_VALUES = ["performance", "navigator", "clientInformation", "screen", "crypto", "localStorage", "sessionStorage"];
  for (const name of WINDOW_VALUES) hidden["%window." + name + "%"] = g => getOwnPropertyDescriptor(g, name).get.call(g);
  // (task cdad1) the objects a window makes once (bootstrap.js MADE_ONCE), made by the check already
  for (const name of ["trustedTypes", "crypto.subtle", "scheduler", "navigator.locks", "navigator.clipboard", "navigator.permissions", "navigator.storage", "navigator.userActivation",
    "cssRuleListHandler", "adoptedHandler"]) {
    hidden["%made." + name + "%"] = g => { const entry = g.__mrt.madeOnce[name]; entry[1](); return entry[0](); };
  }
  // (task 15e1b) each path resolved once: the page's changed built-ins are put back last, and a path
  // names the object the fresh bootstrap has there
  const resolvedPaths = new Map();
  function intrinsic(path, realm = 0) {
    const key = (realm || 0) + JSON.stringify(path);
    if (!resolvedPaths.has(key)) resolvedPaths.set(key, resolvePath(path, realm));
    return resolvedPaths.get(key);
  }
  function resolvePath(path, realm = 0) {
    const g = realmGlobals[realm];
    if (!g) throw new Error("bad path");
    let object = path[0] in hidden ? hidden[path[0]](g) : getOwnPropertyDescriptor(g, path[0]).value;
    for (const segment of path.slice(1)) {
      // (task 15e1b) [part, name] with a part ending "@@": keyed by the well-known symbol `name`
      const symbolKeyed = typeof segment !== "string" && segment[0].endsWith("@@");
      const desc = getOwnPropertyDescriptor(object, typeof segment === "string" ? segment :
        symbolKeyed ? makeSymbol[segment[1]] : segment[1]);
      object = typeof segment === "string" ? desc.value : symbolKeyed ? desc[segment[0] === "@@" ? "value" : segment[0].slice(0, 3)] :
        desc[segment[0]];
    }
    if (object === null || (typeof object !== "object" && typeof object !== "function")) throw new Error("bad path");
    return object;
  }

  // (task ecc1f) The heap image's cells, restored by the engine as raw cells before this ran, in cell
  // order: a placeholder record {type, heap} is its cell, with every value already in place.
  const heapCells = globalThis.checkpointHeapCells || [];
  delete globalThis.checkpointHeapCells;
  // Unique symbols first (task a6bb2): other records' values name them.
  const cells = new Array(records.length).fill(undefined);
  eachRecord((entry, id) => {
    if (entry.type === types.symbol) cells[id] = entry.description === null ? makeSymbol() : makeSymbol(entry.description);
  });
  // (task 1d903) the placeholders' cells
  for (const [first, cell, count] of heapRuns) {
    for (let i = 0; i < count; i++) cells[first + i] = heapCells[cell + i];
  }
  // (task 3180d) An arguments object of window `g`, mapped (a sloppy function's) or not (a strict
  // one's), of a call with no arguments: pass two gives it the saved properties.
  const argumentsMakers = new Map();
  function makeArguments(g, mapped) {
    if (!argumentsMakers.has(g)) {
      const text = "[function () { return arguments; }, function () { \"use strict\"; return arguments; }]";
      argumentsMakers.set(g, g === globalThis ? indirectEval(text) : g.eval(text));
    }
    return argumentsMakers.get(g)[mapped ? 0 : 1]();
  }

  function firstCell(entry) {
    // (made in the record's window, task 5da5c)
    const g = realmOf(entry);
    if (entry.heap !== undefined) return heapCells[entry.heap];
    switch (entry.type) {
    // (a MessagePort, task 5da5c: made again with its state by its window's bridge.js)
    // (task 80601) a CompressionStream or DecompressionStream never used, by its constructor; (task
    // 11b1a) one whose streams the page read made bare, and put over its stream below
    // (task 3180d) an arguments object: one of its kind, made by a call in its window
    case types.object: return entry.arguments !== undefined ? makeArguments(g, entry.arguments) : entry.port ? g.__mrt.makePort(...entry.port) : entry.request ? g.__mrt.makeRequest() :
      entry.compression ? g.__mrt.makeCompression(entry.compression[0], entry.compression[1], entry.compression.length === 3) :
      entry.worker ? g.__mrt.makeWorker(...entry.worker) : entry.sharedWorker ? g.__mrt.makeSharedWorker() :
      entry.nestedWorker ? g.__mrt.makeNestedWorker(...entry.nestedWorker) : new g.Object();
    // (task 64af4) a window's cross-origin view of another window, as its bridge.js makes it
    case types.view: return g.__mrt.windowView(realmGlobals[entry.target]);
    // (task 64af4) a window's proxy of a window of another runtime
    case types.remote: return g.__mrt.restoreRemoteWindow(entry.target, entry.number);
    // the Location of one of the two above, whose record comes first
    case types.location: return g.__mrt.restoreLocation(cells[entry.window], records[entry.window].target === "parent");
    case types.array: return new g.Array();
    case types.node: return natives.node(entry.node, entry.legacy);
    case types.buffer: {
      if (entry.max === undefined) return g.Uint8Array.from(entry.bytes).buffer;
      // (a resizable one, task ad7a0)
      const buffer = new g.ArrayBuffer(entry.bytes.length, { maxByteLength: entry.max });
      new g.Uint8Array(buffer).set(entry.bytes);
      return buffer;
    }
    case types.map: return new g.Map();
    case types.set: return new g.Set();
    case types.weakmap: return new g.WeakMap();
    case types.weakset: return new g.WeakSet();
    // a Blob or File (task e39c6), over its saved bytes
    case types.blob: return (g === globalThis ? makeBlob : g.__mrt.makeBlob)(Uint8Array.from(entry.bytes), entry.contentType,
      entry.name === null ? undefined : entry.name, entry.lastModified === null ? 0 : entry.lastModified, entry.relativePath ?? "");
    // (task a6bb2) dates, regular expressions, errors (made with no stack; their own properties are
    // replaced in pass two) and wrappers
    case types.date: return new g.Date(value(entry.time));
    // (task 602f2) Intl and Temporal objects, by their window's own constructors (no page property is
    // there yet)
    case types.intl: return entry.kind === "Locale" ? new g.Intl.Locale(entry.locale) : new g.Intl[entry.kind](entry.locale, entry.options);
    case types.temporal: return g.Temporal[entry.kind].from(entry.text);
    case types.regexp: return new g.RegExp(entry.source, entry.flags);
    case types.error: return realmNatives[entry.realm || 0].error(entry.kind);
    case types.wrapper:
      switch (entry.kind) {
      case "Number": return new g.Number(value(entry.value));
      case "String": return new g.String(value(entry.value));
      case "Boolean": return new g.Boolean(value(entry.value));
      default: return g.Object(value(entry.value));
      }
    default: return undefined;  // functions, environments, views and native objects: made below
    }
  }
  // Where a record's expandos and prototype are: a legacy reflector, a list and a declaration keep
  // them on their proxy's target.
  const listClass = type => types.listNames[type];
  const holderOf = (entry, cell) =>
    (entry.type === types.node && entry.legacy) || listClass(entry.type) ? natives.legacyTarget(cell) : cell;
  // (task 602f2) the records made after every other object, below, and whether they are made yet
  const deferred = new Set();
  let deferredMade = false;
  const value = v => {
    switch (v[0]) {
    case "u": return undefined;
    case "z": return null;
    case "b": return v[1];
    case "s": return v[1];
    // (task 602f2) a string with a lone surrogate, as its code units
    case "S": {
      let text = "";
      for (let i = 0; i < v[1].length; i += 4) text += String.fromCharCode(parseInt(v[1].slice(i, i + 4), 16));
      return text;
    }
    case "n": return typeof v[1] === "number" ? v[1] : v[1] === "-0" ? -0 : Number(v[1]);
    case "r":
      // (task 602f2: one made late is not there for what is made before it)
      if (cells[v[1]] === undefined && deferred.has(v[1]) && !deferredMade) throw new Error("bad record");
      return cells[v[1]];
    case "i": return intrinsic(v[1], v[2]);
    // (task a6bb2) symbols and BigInts
    case "y": return cells[v[1]];
    case "Y": return symbolFor(v[1]);
    case "W": {
      const symbol = getOwnPropertyDescriptor(makeSymbol, v[1]);
      if (!symbol || typeof symbol.value !== "symbol") throw new Error("bad symbol");
      return symbol.value;
    }
    case "N": return makeBigInt(v[1]);
    // (task 1db3e) a module's namespace, once the modules are made
    case "m": {
      const ns = moduleNamespaces[v[1]];
      if (ns === undefined || ns === null) throw new Error("bad module");
      return ns;
    }
    }
    throw new Error("bad value");
  };
  // (task a6bb2) objects the program makes: a class's prototype, and the home object of methods using
  // `super`, which is the object literal they are made in
  const madeByProgram = new Set();
  // (task 1db3e) the modules' namespaces, and the import.meta objects their made modules give
  const modules = graph.modules || [];
  const moduleNamespaces = [];
  const metaRecords = new Map();
  eachRecord((entry, id) => {
    if (entry.type === types.object && entry.meta !== undefined) {
      metaRecords.set(entry.meta, id);
      madeByProgram.add(id);
    }
  });
  eachRecord(entry => {
    // (a class the page held only through a member has no prototype record: task ad7a0)
    if (entry.type === types.class && entry.prototype !== null) madeByProgram.add(entry.prototype);
    if (entry.type === types.function && entry.home !== undefined) madeByProgram.add(entry.home);
  });
  eachRecord((entry, id) => {
    if (entry.type !== types.symbol && !madeByProgram.has(id)) cells[id] = firstCell(entry);
  });
  // Views over the buffers just made (task a6bb2); a detached buffer is detached after its views. A
  // view over a resizable buffer (task ad7a0) is made with its initial offset and length, or none when
  // it tracks the buffer's length, while its buffer has its maximum length (a view may be out of
  // bounds at the saved one), which the buffer gets back after.
  const grown = new Set();
  eachRecord(entry => {
    if ((entry.type === types.typed || entry.type === types.dataView) && entry.resizable && !grown.has(entry.buffer)) {
      grown.add(entry.buffer);
      resize.call(cells[entry.buffer], records[entry.buffer].max);
    }
  });
  eachRecord((entry, id) => {
    const g = realmOf(entry);
    const make = entry.type === types.typed ? g[entry.kind] : entry.type === types.dataView ? g.DataView : null;
    if (!make) return;
    const [tracking, length, offset] = entry.resizable || [false, entry.length, entry.offset];
    cells[id] = tracking ? new make(cells[entry.buffer], offset) : new make(cells[entry.buffer], offset, length);
  });
  for (const id of grown) resize.call(cells[id], records[id].bytes.length);

  // A method of `holder` made by the program: its value, getter or setter.
  function take(holder, kind, key) {
    const desc = getOwnPropertyDescriptor(holder, key);
    const made = desc && (kind === "method" ? desc.value : kind === "get" ? desc.get : desc.set);
    if (typeof made !== "function") throw new Error("bad method");
    return made;
  }

  // The generated program of each window (task 5da5c: a frame's functions are made by its own eval,
  // so their global scope is its window): functions at the global level, then one nested scope per
  // environment. The Rust loader has declared each window's global `let` bindings (a frame's by a
  // script of its global since task a6bb2: an eval's `let` stays in the eval).
  const children = new Map();
  const functionsOf = new Map();
  eachRecord((entry, id) => {
    const realm = entry.realm || 0;
    if (entry.type === types.environment) {
      const key = entry.parent === null ? "root:" + realm : entry.parent;
      if (!children.has(key)) children.set(key, []);
      children.get(key).push(id);
    } else if (entry.type === types.function || entry.type === types.class) {
      const key = entry.env === null ? (entry.strict ? "strict:" : "sloppy:") + realm : entry.env;
      if (!functionsOf.has(key)) functionsOf.set(key, []);
      functionsOf.get(key).push(id);
    }
  });
  const setters = new Map();
  const resumers = new Map();
  // (task 1db3e) the setters of the modules whose scope no saved function reached, by module
  const moduleSetters = new Map();
  realmGlobals.forEach((g, realm) => {
    const order = [];  // the function and class record IDs of each expression of the program, in order
    const envOrder = [];  // environment record IDs in program order
    const texts = [];  // the text of each expression of `order`
    // (a method, task a6bb2: an object literal of just that method, or of all the methods using
    // `super` of its home object, which the loader takes below; a class: its text)
    const list = key => {
      const ids = functionsOf.get(key) || [];
      const items = [];
      for (const id of ids) {
        const entry = records[id];
        if (entry.home === undefined) {
          order.push([id]);
          texts.push(entry.method ? "({\n" + entry.source + "\n})" : "(\n" + entry.source + "\n)");
          items.push(texts[texts.length - 1]);
        } else if (!order.some(item => records[item[0]].home === entry.home)) {
          const group = ids.filter(other => records[other].home === entry.home);
          order.push(group);
          texts.push("({\n" + group.map(other => records[other].source).join("\n,\n") + "\n})");
          items.push(texts[texts.length - 1]);
        }
      }
      return items.join(",\n");
    };
    // A scope with const bindings (task a6bb2) is a generator: it yields its functions and inner
    // scopes, and pass two resumes it with the const values, which initialize them (by destructuring,
    // which declares no name of the loader's in the scope). Its `this` is the program's, as an arrow
    // function's would be; its "$mrtCheckpointScope" directive tells a later save to take it as one.
    // (task 1db3e) A module's scope is made inside its module, whose top level declares the bindings
    // it exports (`top`, not declared here; the setter assigns them there), and `aliases`, [alias,
    // const] pairs: the top-level bindings that export its consts, assigned once they are initialized.
    function scope(id, top = null, aliases = []) {
      envOrder.push(id);
      const entry = records[id];
      const names = entry.bindings.filter(binding => binding.length === 2).map(([name]) => name);
      const consts = entry.bindings.filter(binding => binding[2] === true).map(([name]) => name);
      // (task ad7a0) bindings the source had not initialized yet: declared after a yield the scope
      // is never resumed past, so they stay uninitialized
      const unset = entry.bindings.filter(binding => binding[2] === "uninitialized").map(([name]) => name);
      const declared = top ? names.filter(name => !top.has(name)) : names;
      const body = (entry.strict ? "\"use strict\";" : "") +
        (declared.length ? "let " + declared.join(", ") + ";\n" : "\n");
      const made = "[($mrtCheckpointValues) => {" + names.map((name, i) => name + " = $mrtCheckpointValues[" + i + "];").join(" ") +
        "},\n[" + list(id) + "],\n[" + (children.get(id) || []).map(child => scope(child)).join(",\n") + "]]";
      if (!consts.length && !unset.length) return "(() => {" + body + "return " + made + ";\n})()";
      return "(($mrtCheckpointScope) => { const $mrtCheckpointMade = $mrtCheckpointScope.next().value; " +
        "$mrtCheckpointMade.push($mrtCheckpointScope); return $mrtCheckpointMade; })((function* () {\"$mrtCheckpointScope\";" + body +
        (consts.length ? "const [" + consts.join(", ") + "] = " : "") + "yield " + made + ";\n" +
        aliases.map(([alias, name]) => alias + " = " + name + ";\n").join("") +
        (unset.length ? "yield;\nlet " + unset.join(", ") + ";\n" : "") + "}).call(this))";
    }
    // (task 1db3e) The text of saved module `i`, made again as a module under its URL: its imports
    // and re-exports as saved (string literals; the specifiers resolve against the saved base URL,
    // to modules of the image), its exported bindings declared at its top level, where importers see
    // them live (a const exported through an alias the scope assigns), and a function the loader
    // calls once every module is made, which makes its scope as any scope's (in the module, so its
    // functions close over the top level and its imports) and returns [scope, import.meta or null,
    // the setter of a module whose scope no saved function reached, for its exports' values].
    const moduleMades = [];
    function moduleText(m, i) {
      const q = JSON.stringify;
      const from = (specifier, type) => " from " + q(specifier) + (type === "json" ? " with { type: \"json\" }" : "") + ";\n";
      let text = "";
      for (const [local, specifier, type, name] of m.imports) {
        text += (name === null ? "import * as " + local : "import { " + q(name) + " as " + local + " }") + from(specifier, type);
      }
      for (const [name, specifier, type, imported] of m.reexports) {
        text += (imported === null ? "export * as " + q(name) : "export { " + q(imported) + " as " + q(name) + " }") + from(specifier, type);
      }
      for (const [specifier, type] of m.stars) text += "export *" + from(specifier, type);
      const entry = m.scope === null ? null : records[m.scope];
      const consts = new Set(entry ? entry.bindings.filter(binding => binding[2] === true).map(([name]) => name) : []);
      const taken = new Set(entry ? entry.bindings.map(([name]) => name) : m.values.map(([name]) => name));
      const top = new Set(), aliases = new Map();
      const exported = m.exports.map(([name, local]) => {
        if (!consts.has(local)) {
          top.add(local);
          return local + " as " + q(name);
        }
        if (!aliases.has(local)) {
          let n = aliases.size;
          while (taken.has("$mrtCheckpointExport" + n)) n++;
          taken.add("$mrtCheckpointExport" + n);
          aliases.set(local, "$mrtCheckpointExport" + n);
        }
        top.add(aliases.get(local));
        return aliases.get(local) + " as " + q(name);
      });
      if (m.scope === null) for (const [name] of m.values) top.add(name);
      if (top.size) text += "let " + [...top].join(", ") + ";\n";
      if (exported.length) text += "export { " + exported.join(", ") + " };\n";
      const made = m.scope === null ? "null" : scope(m.scope, top, [...aliases].map(([name, alias]) => [alias, name]));
      const setter = m.scope === null ?
        "($mrtCheckpointValues) => {" + m.values.map(([name], k) => name + " = $mrtCheckpointValues[" + k + "];").join(" ") + "}" : "null";
      moduleMades.push(i);
      return text + "globalThis.$mrtCheckpointModuleMade[" + i + "] = () => [" + made + ",\n" +
        (metaRecords.has(i) ? "import.meta" : "null") + ",\n" + setter + "];\n";
    }
    // What the import() calls of the functions in `program` use (task 5d91cf8c), as natives.fetchInfos takes
    // it: the lines of each expression whose record has it. The texts are in the program in their order.
    const fetchInfosOf = program => {
      const infos = [];
      if (!order.some(group => group.some(id => records[id].fetch))) return infos;
      let at = 0, line = 1;
      const moveTo = end => {
        line += (program.slice(at, end).match(/\r\n?|[\n\u2028\u2029]/g) || []).length;
        at = end;
      };
      order.forEach((group, i) => {
        const start = program.indexOf(texts[i], at);
        moveTo(start);
        const first = line, id = group.find(id => records[id].fetch);
        moveTo(start + texts[i].length);
        if (id !== undefined) infos.push([first, line, ...records[id].fetch]);
      });
      return infos;
    };
    // (a module's scope is made in its module: task 1db3e)
    // (its last item is any function of it, for natives.fetchInfos)
    const program = "[[" + list("sloppy:" + realm) + "],\n(() => {\"use strict\"; return [" + list("strict:" + realm) + "];})(),\n[" +
      (children.get("root:" + realm) || []).filter(id => records[id].module === undefined).map(id => scope(id)).join(",\n") + "],\n() => {}]";
    const fetchInfos = fetchInfosOf(program);
    // (task 1db3e) the modules, made after the program, in the page's window
    const moduleList = realm === 0 ? modules.map((m, i) => {
      if (m.state === "failed") return [false, m.url, "", "failed", null, null];
      if (m.type === "json") return [false, m.url, m.base, "json", null, value(m.value)];
      return [m.inline, m.url, m.base, "javascript", moduleText(m, i), null, m.withCredentials];
    }) : [];
    if (!order.length && !envOrder.length && !moduleList.length) return;
    // (task ad7a0) the keys the classes' instance fields with computed keys take, queued in the order
    // the program evaluates the classes, which is the order of `order`
    const keys = [];
    for (const group of order) for (const id of group) if (records[id].fieldKeys) keys.push(...records[id].fieldKeys.map(value));
    const queued = keys.length;
    if (queued) defineProperty(g, "$mrtCheckpointFieldKeys", { value: keys, configurable: true });
    const made = g === globalThis ? indirectEval(program) : g.eval(program);
    if (fetchInfos.length) natives.fetchInfos(made[3], fetchInfos);
    const functions = made[0].concat(made[1]);
    let scopes = 0;
    function collect(nested) {
      for (const [setter, fns, inner, resume] of nested) {
        if (resume) resumers.set(envOrder[scopes], resume);
        setters.set(envOrder[scopes++], setter);
        functions.push(...fns);
        collect(inner);
      }
    }
    collect(made[2]);
    // (task 1db3e) the modules: made into the module map with fetching off, then each one's scope,
    // in the order their texts were written, as the program's
    if (moduleList.length) {
      const pending = [];
      defineProperty(g, "$mrtCheckpointModuleMade", { value: pending, configurable: true });
      let namespaces;
      try {
        namespaces = natives.loadModules(moduleList);
      } finally {
        delete g.$mrtCheckpointModuleMade;
      }
      modules.forEach((m, i) => { moduleNamespaces[i] = namespaces[i]; });
      for (const i of moduleMades) {
        if (typeof pending[i] !== "function") throw new Error("bad module");
        const [scopeMade, meta, setter] = pending[i]();
        if (scopeMade !== null) collect([scopeMade]);
        if (metaRecords.has(i)) cells[metaRecords.get(i)] = meta;
        if (setter !== null) moduleSetters.set(i, setter);
      }
    }
    // (a module's classes take theirs when its scope is made, after the program's: task 1db3e)
    if (queued) {
      delete g.$mrtCheckpointFieldKeys;
      // (each class took exactly its own)
      if (keys.length) throw new Error("bad class field keys");
    }
    // `order` lists the records of each expression as the program lists them.
    order.forEach((group, i) => {
      for (const id of group) {
        const entry = records[id];
        if (entry.type === types.class) {
          cells[id] = functions[i];
          if (entry.prototype !== null) cells[entry.prototype] = getOwnPropertyDescriptor(functions[i], "prototype").value;
          continue;
        }
        if (entry.home !== undefined) cells[entry.home] = functions[i];
        if (!entry.method) {
          cells[id] = functions[i];
          continue;
        }
        cells[id] = take(functions[i], entry.method[0] === "init" ? "method" : entry.method[0], entry.method[1]);
      }
    });
  });
  // (task a6bb2) the members of the classes just made, from the class or its prototype
  eachRecord((entry, id) => {
    if (entry.type !== types.member) return;
    const cls = cells[entry.cls];
    const [isStatic, kind, key] = records[entry.cls].members[entry.index];
    cells[id] = take(isStatic ? cls : getOwnPropertyDescriptor(cls, "prototype").value, kind, key);
  });

  // (task ad7a0) Instances of classes with private elements, constructed again by those classes while
  // each window's globalThis.$mrtCheckpointStamping is set, which their rewritten text checks so that
  // no constructor body or field initializer runs (classes.js): the base-most class constructs it when
  // it has no heritage; each derived one stamps it through its constructor's super(), which a loader
  // function returning the object stands for during that call.
  if (someRecord(entry => entry.stamp)) {
    for (const g of realmGlobals) defineProperty(g, "$mrtCheckpointStamping", { value: true, configurable: true });
    eachRecord((entry, id) => {
      if (!entry.stamp) return;
      let object = cells[id];
      entry.stamp.forEach(([cls], i) => {
        const made = cells[cls];
        // (task 602f2) with the arguments that run none of its constructor's defaults or patterns
        const args = records[cls].stampArgs;
        if (!records[cls].derived) {
          if (i !== 0) throw new Error("bad stamp");
          object = construct(made, args, made);
          return;
        }
        const parent = getPrototypeOf(made);
        const target = object;
        setPrototypeOf(made, function () { return target; });
        try {
          construct(made, args, made);
        } finally {
          setPrototypeOf(made, parent);
        }
      });
      cells[id] = object;
    });
    for (const g of realmGlobals) delete g.$mrtCheckpointStamping;
  }

  // Proxies, bound functions and settled promises (task a6bb2), in the order their targets and
  // values need, before the native objects that may take them. Every object they take is still as
  // pass one made it, with no property or prototype of the page's yet, so no trap, getter or `then`
  // of the page's runs.
  // (task ad7a0) a revocable proxy's revoke function, by the proxy's record
  const revokes = new Map();
  // (task 06b7b) a pending promise `new Promise` made: its pair of resolving functions, by its record;
  // the promise whose reaction makes one, by its record; the names whenDefined makes ones for
  const pairs = new Map();
  const promiseParents = new Map();
  eachRecord((entry, id) => {
    if (entry.type === types.promise && entry.pending) {
      entry.reactions.forEach(reaction => reaction[3] === null || promiseParents.set(reaction[3], id));
    }
  });
  const whenDefinedNames = new Map(graph.customElements.whenDefined.map(([name, id]) => [id, name]));
  const later = new Set([types.proxy, types.bound, types.promise, types.revoke, types.resolver, types.step]);
  // (task 602f2) Those that take a native object, or another such one, are made after every other
  // object (capture.js computes the same set and refuses a native object that takes one of them). A
  // pending promise is made with the promises its reactions make, and with their handlers.
  const earlyTypes = new Set([types.object, types.array, types.node, types.buffer, types.map, types.set, types.weakmap,
    types.weakset, types.blob, types.symbol, types.date, types.regexp, types.error, types.wrapper, types.typed,
    types.dataView, types.function, types.proxy, types.bound, types.promise, types.class, types.member, types.step]);
  const takenBy = (entry, id) => entry.type === types.proxy ? [entry.target, entry.handler] :
    entry.type === types.bound ? [entry.target, entry.this, ...entry.args] :
    entry.type === types.promise && !entry.pending ? [entry.value] :
    entry.type === types.promise ? entry.reactions.flatMap(r => [r[1], r[2], r[3] === null ? null : ["r", r[3]]])
      .concat(promiseParents.has(id) ? [["r", promiseParents.get(id)]] : []) :
    entry.type === types.resolver && entry.promise !== null ? [["r", entry.promise]] :
    entry.type === types.revoke && entry.proxy !== null ? [["r", entry.proxy]] : [];
  // (task 55c8e: a worklist over who takes whom, not passes until nothing changes, which a chain of
  // records in reverse order makes quadratic in the records)
  const takers = new Map();
  const pending = [];
  eachRecord((entry, id) => {
    if (!later.has(entry.type)) return;
    for (const v of takenBy(entry, id)) {
      if (!v || v[0] !== "r" || typeof v[1] !== "number" || !records[v[1]]) continue;
      if (!earlyTypes.has(records[v[1]].type) && !later.has(records[v[1]].type)) {
        if (!deferred.has(id)) pending.push(id);
        deferred.add(id);
      } else {
        if (!takers.has(v[1])) takers.set(v[1], []);
        takers.get(v[1]).push(id);
      }
    }
  });
  while (pending.length) {
    for (const taker of takers.get(pending.pop()) || []) {
      if (!deferred.has(taker)) {
        deferred.add(taker);
        pending.push(taker);
      }
    }
  }
  const making = new Set();
  function make(id) {
    const entry = records[id];
    if (cells[id] !== undefined || !later.has(entry.type)) return cells[id];
    if (deferred.has(id) && !deferredMade) throw new Error("bad record");
    if (making.has(id)) throw new Error("cycle");
    making.add(id);
    const g = realmOf(entry);
    const of = v => {
      if (v[0] === "r" && make(v[1]) === undefined) throw new Error("bad record");
      return value(v);
    };
    switch (entry.type) {
    case types.proxy: {
      if (entry.target === null) {
        const revocable = g.Proxy.revocable(entry.callable ? function () {} : {}, {});
        revocable.revoke();
        cells[id] = revocable.proxy;
        break;
      }
      if (entry.revocable) {
        const revocable = g.Proxy.revocable(of(entry.target), of(entry.handler));
        revokes.set(id, revocable.revoke);
        cells[id] = revocable.proxy;
        break;
      }
      cells[id] = new g.Proxy(of(entry.target), of(entry.handler));
      break;
    }
    // (task ad7a0) a revoke function: its proxy's, or one that already ran
    case types.revoke: {
      if (entry.proxy !== null) {
        make(entry.proxy);
        cells[id] = revokes.get(entry.proxy);
        break;
      }
      const revocable = g.Proxy.revocable({}, {});
      revocable.revoke();
      cells[id] = revocable.revoke;
      break;
    }
    case types.bound:
      cells[id] = bind.call(of(entry.target), of(entry.this), ...entry.args.map(of));
      break;
    // (task 11b1a) a stream's step, made by its window's streams piece from its kind; its args are
    // given once every object exists (below)
    case types.step:
      cells[id] = g.__mrt.makeStreamStep(entry.kind);
      break;
    // (task 06b7b) a resolving function: of its promise's pair, or of a pair that already ran
    case types.resolver: {
      if (entry.promise !== null) {
        make(entry.promise);
        cells[id] = pairs.get(entry.promise)[entry.kind];
        break;
      }
      let spent;
      new g.Promise((resolve, reject) => { spent = { resolve, reject }; });
      spent.resolve();
      cells[id] = spent[entry.kind];
      break;
    }
    case types.promise: {
      if (entry.pending) {
        // (task 06b7b) made by the reaction of the promise it comes from, which makes it with the rest
        // of that promise's reactions, in order
        if (entry.made === "reaction") {
          make(promiseParents.get(id));
          break;
        }
        // (the registry's own whenDefined: the page's properties are not there yet)
        cells[id] = entry.made === "whenDefined" ? g.customElements.whenDefined(whenDefinedNames.get(id)) :
          new g.Promise((resolve, reject) => pairs.set(id, { resolve, reject }));
        // Each reaction in order, by the bootstrap's `then`. The promise is as pass one made it, so
        // `then` finds the bootstrap's Promise as its constructor. A promise resolved to this one
        // ("follows") is made as `then` with no handlers makes one: it takes this one's state.
        const react = parent => {
          const then = realmOf(records[parent]).Promise.prototype.then;
          for (const [kind, onFulfilled, onRejected, child] of records[parent].reactions) {
            const made = kind === "follows" ? then.call(cells[parent]) :
              then.call(cells[parent], onFulfilled === null ? undefined : of(onFulfilled), onRejected === null ? undefined : of(onRejected));
            // (task 602f2) a `then` whose result the script dropped: its promise is dropped again
            if (child === null) continue;
            cells[child] = made;
            react(child);
          }
        };
        react(id);
        break;
      }
      const v = of(entry.value);
      if (entry.rejected) {
        cells[id] = realmNatives[entry.realm || 0].rejected(v, entry.handled);
        break;
      }
      for (let p = v; p !== null && (typeof p === "object" || typeof p === "function"); p = getPrototypeOf(p)) {
        if (getOwnPropertyDescriptor(p, "then")) throw new Error("thenable promise value");
      }
      cells[id] = g.Promise.resolve(v);
      break;
    }
    }
    if (cells[id] === undefined) throw new Error("bad record");
    making.delete(id);
    return cells[id];
  }
  eachRecord((entry, id) => deferred.has(id) || make(id));

  // The native objects, now that the cells they take exist.
  const ref = id => id === null ? null : cells[id];
  eachRecord((entry, id) => {
    const natives = nativesOf(entry);
    // (["d"]: the maker's own prototype)
    const proto = () => entry.proto[0] === "d" ? undefined : value(entry.proto);
    switch (entry.type) {
    case types.attr:
      cells[id] = natives.attr(ref(entry.element), ref(entry.document), entry.ns, entry.prefix, entry.local, entry.value,
        entry.order === null ? undefined : entry.order);
      break;
    case types.implementation: cells[id] = natives.implementation(cells[entry.document]); break;
    case types.DOMParser: cells[id] = natives.platform("DOMParser", proto()); break;
    case types.XMLSerializer: cells[id] = natives.platform("XMLSerializer", proto()); break;
    case types.EventTarget: cells[id] = natives.platform("EventTarget", proto()); break;
    case types.validity: cells[id] = natives.validity(cells[entry.element], proto()); break;
    case types.event: cells[id] = natives.event(entry.iface, cells[entry.record], proto()); break;
    case types.part: cells[id] = natives.part(entry.part, entry.values[0], entry.values[1], entry.values[2], proto()); break;
    case types.exception: cells[id] = natives.exception(entry.name, entry.message, entry.quota, entry.requested, proto()); break;
    // a compiled event handler content attribute (task 994bc), compiled again as the runtime does
    case types.handlerFunction: {
      const element = entry.element === null ? realmOf(entry).document : cells[entry.element];
      cells[id] = natives.compileHandler(element, entry.scope.map(ref), entry.name, entry.args, entry.body, entry.url);
      if (typeof cells[id] !== "function") throw new Error("event handler");
      break;
    }
    }
  });
  // Lists and declarations (task 0f662), now that the nodes and the values they take exist: a list
  // the runtime keeps for a node and key through its own path for them; a bridge query list through
  // the getter its key names, found on the node's prototype chain as the bootstrap made it (pass two
  // sets changed prototypes later); a static list from its members.
  const getterOf = (object, name) => {
    for (let p = getPrototypeOf(object); p; p = getPrototypeOf(p)) {
      const desc = getOwnPropertyDescriptor(p, name);
      if (desc) {
        if (!desc.get) break;
        return desc.get;
      }
    }
    throw new Error("no getter " + name);
  };
  eachRecord((entry, id) => {
    const natives = nativesOf(entry);
    const cls = listClass(entry.type);
    if (!cls) return;
    const node = entry.node === null ? null : cells[entry.node];
    const list = entry.list || [];
    switch (entry.make) {
    case "keyed": cells[id] = natives.keyed(node, cls, entry.key, list[0], list[1], list[2], list[3], list[4], entry.supported); break;
    case "arena": cells[id] = natives.arena(node, list[0], list[1], list[2], list[3], list[4]); break;
    case "computed": cells[id] = natives.computed(node, entry.pseudo); break;
    // (task cdad1) a form's RadioNodeList, below, once its collection is made
    case "radio": break;
    case "images": cells[id] = realmOf(entry).__mrt.imageRadioList(node, entry.key); break;
    // (task cdad1) a CSS rule's declaration, for its rule (made, its properties not set yet)
    case "rule": cells[id] = realmOf(entry).__mrt.ruleDeclaration(cells[entry.rule]); break;
    case "static":
      cells[id] = natives.staticList(entry.iface, entry.items.map(value), entry.iface < 0 ? value(entry.proto) : undefined);
      break;
    case "query": {
      const made = getterOf(node, entry.key).call(node);
      if (made !== natives.cached(node, entry.key)) throw new Error("query list " + entry.key);
      cells[id] = made;
      break;
    }
    }
  });
  eachRecord((entry, id) => {
    if (entry.make === "radio" && listClass(entry.type)) cells[id] = realmOf(entry).__mrt.radioList(cells[entry.collection], entry.key);
  });
  eachRecord((entry, id) => {
    const natives = nativesOf(entry);
    if (entry.type === types.attr && entry.childNodes !== null) natives.attrChildNodes(cells[id], cells[entry.childNodes]);
  });
  // Ranges, traversal and XML queries (task 67c73), now that the nodes, Attrs and filters exist: a
  // range boundary is a node ID or an Attr; an expression is compiled again from its source with the
  // saved namespace answers; an XSLTProcessor last, since a parameter may be an XPathResult.
  const point = v => v[0] === "n" ? v[1] : value(v);
  eachRecord((entry, id) => {
    const natives = nativesOf(entry);
    const proto = () => entry.proto[0] === "d" ? undefined : value(entry.proto);
    switch (entry.type) {
    case types.Range:
      cells[id] = natives.range(point(entry.start), entry.startOffset, point(entry.end), entry.endOffset, proto());
      break;
    case types.StaticRange:
      cells[id] = natives.staticRange(cells[entry.start], entry.startOffset, cells[entry.end], entry.endOffset, proto());
      break;
    case types.NodeIterator:
      cells[id] = natives.iterator(value(entry.root), entry.whatToShow, value(entry.filter), entry.reference, entry.before, proto());
      break;
    case types.TreeWalker:
      cells[id] = natives.walker(value(entry.root), entry.whatToShow, value(entry.filter), value(entry.current), proto());
      break;
    case types.XPathEvaluator: cells[id] = natives.platform("XPathEvaluator", proto()); break;
    case types.XPathExpression:
      cells[id] = natives.xpathExpression(entry.source, entry.document, entry.namespaces === null ? undefined : entry.namespaces, proto());
      break;
    case types.XPathResult:
      cells[id] = natives.xpathResult(entry.resultType, value(entry.value), entry.nodes === null ? undefined : entry.nodes.map(value),
        entry.position, entry.watch, proto());
      break;
    }
  });
  eachRecord((entry, id) => {
    const natives = nativesOf(entry);
    if (entry.type !== types.XSLTProcessor) return;
    const params = entry.params.map(([ns, local, kind, v]) => [ns, local, kind, kind === 4 ? v.map(value) : value(v)]);
    cells[id] = natives.xslt(ref(entry.document), ref(entry.root), params, entry.proto[0] === "d" ? undefined : value(entry.proto));
  });

  // Abort graphs (task e39c6), now that a reason's object exists: the signals, then the links between
  // them (AbortSignal.any's sources and dependents), then the controllers over them. Their
  // listeners' followers are made after the lists, below.
  eachRecord((entry, id) => {
    const natives = nativesOf(entry);
    if (entry.type !== types.AbortSignal) return;
    cells[id] = natives.signal(entry.aborted, entry.lazy, entry.lazy || !entry.aborted ? undefined : value(entry.reason), entry.dependent,
      entry.proto[0] === "d" ? undefined : value(entry.proto));
  });
  eachRecord((entry, id) => {
    const natives = nativesOf(entry);
    if (entry.type === types.AbortSignal) natives.abortLinks(cells[id], entry.sources.map(ref), entry.dependents.map(ref));
    if (entry.type === types.AbortController) {
      cells[id] = natives.controller(cells[entry.signal], entry.proto[0] === "d" ? undefined : value(entry.proto));
    }
  });

  // Mutation observers and records (task e39c6): observers in the order the source made them (delivery
  // follows it), each with its registrations; a record with its slots.
  for (const id of graph.observers) {
    const entry = records[id];
    const natives = nativesOf(entry);
    cells[id] = natives.mutationObserver(value(entry.callback), entry.proto[0] === "d" ? undefined : value(entry.proto));
  }
  for (const id of graph.observers) {
    for (const [target, ...options] of records[id].receivers) natives.observe(cells[id], target, ...options);
  }
  eachRecord((entry, id) => {
    const natives = nativesOf(entry);
    if (entry.type !== types.MutationRecord) return;
    cells[id] = natives.mutationRecord(...entry.slots.map(value), entry.proto[0] === "d" ? undefined : value(entry.proto));
  });

  // Custom element definitions (task e39c6), in order, and the elements that have one; the
  // constructors and callbacks exist, and nothing reads them.
  for (const [name, constructor, ...rest] of graph.customElements.definitions) {
    natives.defineElement(name, value(constructor), ...rest.slice(0, 5).map(value), rest[5], rest[6], rest[7], rest[8], ...rest.slice(9).map(value));
  }
  for (const [node, index, key] of graph.customElements.elements) natives.elementDefinition(node, index, key);
  for (const [node, key, flags] of graph.customElements.keyed) natives.keyedElement(node, key, flags);

  // (task ad7a0) Weak references and array and string iterators, now that every object exists: an
  // iterator made by the bootstrap's own method of its kind over its target, then moved to its saved
  // position (a done Array Iterator to none).
  eachRecord((entry, id) => {
    const g = realmOf(entry);
    if (entry.type === types.weakRef) {
      // (a cleared one: over an object nothing holds, which the next collection clears)
      cells[id] = new g.WeakRef(entry.target === null ? new g.Object() : value(entry.target));
    } else if (entry.type === types.listIterator) {
      if (entry.kind === "array") {
        const method = getOwnPropertyDescriptor(g.Array.prototype, ["keys", "values", "entries"][entry.item]).value;
        cells[id] = method.call(entry.target === null ? new g.Array() : value(entry.target));
      } else {
        cells[id] = getOwnPropertyDescriptor(g.String.prototype, makeSymbol.iterator).value.call(entry.target);
      }
      nativesOf(entry).iteratorIndex(cells[id], entry.index, entry.target === null);
    }
  });

  // (task 602f2) The proxies, bound functions and promises that take a native object, now that every
  // other object exists. They still have no property or prototype of the page's.
  deferredMade = true;
  eachRecord((entry, id) => deferred.has(id) && make(id));
  // (task 11b1a) The streams' steps' args, now that every object exists (an iterator ReadableStream.from
  // reads, a native object). Nothing has called a step yet: they are reactions and sources' methods.
  eachRecord((entry, id) => {
    if (entry.type === types.step) realmOf(entry).__mrt.fillStreamStep(cells[id], realmOf(entry).Array.from(entry.args, value));
  });

  // (task ad7a0) The private fields' saved values, by each class's helpers, before pass two replaces
  // the classes' own properties (the helpers among them).
  const helperOf = (made, name) => {
    const desc = getOwnPropertyDescriptor(made, name);
    if (!desc || typeof desc.value !== "function") throw new Error("bad class");
    return desc.value;
  };
  eachRecord((entry, id) => {
    if (entry.type === types.class && entry.statics) helperOf(cells[id], "$mrtCheckpointStatic").call(cells[id], entry.statics.map(value));
    if (entry.stamp) {
      for (const [cls, values] of entry.stamp) helperOf(cells[cls], "$mrtCheckpointPrivate").call(cells[cls], cells[id], values.map(value));
    }
  });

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
    defineProperty(object, typeof key === "string" ? key : value(key), desc);
  };
  const dataDesc = { value: undefined, writable: true, enumerable: true, configurable: true };
  const defineData = (object, key, v) => {
    dataDesc.value = typeof v === "object" ? value(v) : v;
    defineProperty(object, key, dataDesc);
    dataDesc.value = undefined;
  };
  // (task 1db3e) the exports of the modules whose scope no saved function reached
  for (const [i, setter] of moduleSetters) setter(modules[i].values.map(([, v]) => value(v)));
  eachRecord((entry, id) => {
    if (entry.type === types.listener || entry.type === types.symbol || entry.type === types.proxy) return;
    const cell = holderOf(entry, cells[id]);
    if (entry.type === types.environment) {
      setters.get(id)(entry.bindings.filter(binding => binding.length === 2).map(([, v]) => v === null ? undefined : value(v)));
      // (a scope with const bindings, task a6bb2: resumed with their values, which initializes them)
      if (resumers.has(id)) resumers.get(id).next(entry.bindings.filter(binding => binding[2] === true).map(([, v]) => value(v)));
      return;
    }
    // (an error's own properties are the saved ones only: task a6bb2; so are a class's, its
    // prototype's and a home object's, which the program made with its members)
    // (and a stamped instance's, whose classes' construction defined their public fields: task ad7a0)
    // (but import.meta's, which its made module gave the runtime's url and resolve: task 1db3e)
    if (entry.type === types.error || entry.type === types.class || (madeByProgram.has(id) && entry.meta === undefined) || entry.stamp) {
      for (const key of [...getOwnPropertyNames(cell), ...getOwnPropertySymbols(cell)]) delete cell[key];
    }
    // (task 3180d) an arguments object's too, but an unmapped one's callee, which cannot be deleted
    // and is saved as it was made
    if (entry.arguments !== undefined) for (const key of ownKeys(cell)) deleteProperty(cell, key);
    // (task 0dc13) a dense array's elements, then its other properties; a shaped object's values, in
    // its shape's order: writable, enumerable, configurable data properties. The loader (slots.rs)
    // gives a number, a string or a boolean bare, and any other value tagged. (task 6284c) A binary
    // image's record holds neither: `held` says which the loader holds (true: a shaped object's
    // values), and fill defines them from its slots (handoff.rs).
    if (entry.held !== undefined) {
      natives.fill(id, cell, cells, value, entry.held ? graph.shapes[entry.shape][2] : null);
    } else if (entry.elements) {
      for (let i = 0; i < entry.elements.length; i++) defineData(cell, String(i), entry.elements[i]);
    } else if (entry.data) {
      const names = graph.shapes[entry.shape][2];
      for (let i = 0; i < names.length; i++) defineData(cell, names[i], entry.data[i]);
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
    if (entry.brand) {
      const branded = value(entry.brand);
      setPrototypeOf(cell, branded);
      brand(cell);
    }
    // a Request's internal request (task b7da4)
    if (entry.request) realmOf(entry).__mrt.setRequestState(cell, value(entry.request));
    // a MessageChannel's ports (task 5da5c), kept by its window's bridge.js
    if (entry.channel) realmOf(entry).__mrt.makeChannel(cell, value(entry.channel[0]), value(entry.channel[1]));
    if ("proto" in entry && entry.proto[0] !== "d") {
      const proto = value(entry.proto);
      if (getPrototypeOf(cell) !== proto) setPrototypeOf(cell, proto);
    }
    if (entry.extensible === false) preventExtensions(cell);
  });
  // (task 11b1a) Each CompressionStream or DecompressionStream whose streams the page read, over its
  // saved TransformStream, whose properties are all set now
  eachRecord((entry, id) => {
    if (entry.type !== types.object || !entry.compression || entry.compression.length !== 3) return;
    realmOf(entry).__mrt.setCompressionStream(cells[id], entry.compression[0], entry.compression[1], value(["r", entry.compression[2]]));
  });
  // Each window's globals and global lexical bindings (task 5da5c: the frames' too), after its name,
  // set through its runtime's setter when it is not the one the window was made with.
  const windowStates = [{ globals, lexicals, selection: graph.selection, name: graph.name, history: graph.history, focus: graph.focus,
    builtins: graph.builtins }].concat(graph.frames || []);
  windowStates.forEach((state, realm) => {
    const g = realmGlobals[realm];
    if (typeof state.name === "string" && g.name !== state.name) g.name = state.name;
  });
  windowStates.forEach((state, realm) => {
    const g = realmGlobals[realm];
    for (const property of state.globals) define(g, property);
    const lets = state.lexicals.filter(binding => binding.length === 2);
    if (lets.length) {
      const assign = (g === globalThis ? indirectEval : g.eval)("($mrtCheckpointValues) => {" +
        lets.map(([name], i) => name + " = $mrtCheckpointValues[" + i + "];").join(" ") + "}");
      assign(lets.map(([, v]) => value(v)));
    }
    // (task a6bb2) global const bindings: their values, staged for the Rust loader, which declares
    // them by a script of the window's own and deletes the staging name
    const consts = state.lexicals.filter(binding => binding[2] === true);
    if (consts.length) defineProperty(g, "$mrtCheckpointConsts", { value: consts.map(([, v]) => value(v)), configurable: true });
  });
  // (task cdad1) Branded proxies (a CSSRuleList's), now that their targets have their prototypes.
  eachRecord((entry, id) => {
    if (entry.type === types.proxy && entry.brand) brand(cells[id]);
  });
  // Detached buffers (task a6bb2), now that their views exist.
  eachRecord((entry, id) => {
    if (entry.type === types.buffer && entry.detached) transfer.call(cells[id]);
  });
  for (const entry of presentRecords) {
    if (entry.type !== types.listener) continue;
    natives.listeners(value(entry.target),
      entry.entries.map(([type, callback, flags, id, incumbent]) => [type, value(callback), flags, id, incumbent]), entry.nextId);
  }
  // Each signal's listener followers (task e39c6), in the signal's order.
  eachRecord((entry, id) => {
    const natives = nativesOf(entry);
    if (entry.type !== types.AbortSignal) return;
    for (const [list, entryId] of entry.followers) natives.follow(cells[id], value(records[list].target), entryId);
  });
  eachRecord((entry, id) => {
    const natives = nativesOf(entry);
    if (entry.preserved) natives.preserve(cells[id]);
  });
  // The event handler tables (task 994bc): per target a null-prototype object of the runtime's shape
  // (prelude.js setEventHandlerOf), with each uncompiled content attribute's raw handler record
  // (rawHandler); tables.js puts them in the runtime's tables. The places in the lists are made above.
  const handlerTables = graph.handlers.map(([target, entries]) => {
    const table = { __proto__: null };
    const raws = [];
    for (const [name, kind, payload] of entries) {
      if (kind === "raw") {
        const raw = { __proto__: null, body: payload[0], element: cells[payload[1]] };
        raws.push(raw);
        table[name] = raw;
      } else {
        table[name] = value(payload);
      }
    }
    return [value(target), table, raws];
  });
  defineProperty(globalThis, "checkpointHandlers", { value: handlerTables, configurable: true });
  // The window's Selection (task 67c73): its slots as the source's calls left them.
  windowStates.forEach((state, realm) => {
    if (!state.selection) return;
    const { type, text, anchor, anchorOffset, focus, focusOffset, range } = state.selection;
    realmNatives[realm].selection(intrinsic(["%Selection%"], realm), value(type), value(anchor), value(anchorOffset), value(focus),
      value(focusOffset), value(text), value(range));
  });
  // Each window's session history (task 0f663): its document's URL and entries, and the object of
  // the current state, a value made above (bridge.js's restoreHistory, which refuses entries its document could not have).
  windowStates.forEach((state, realm) => {
    const saved = state.history;
    if (!saved) return;
    realmGlobals[realm].__mrt.restoreHistory(saved.url, saved.index, saved.scrollRestoration,
      saved.entries, saved.made && { state: value(saved.made) });
  });
  // (task 9f3f1) Each window's focused element (or null after a blur) and its number (bridge.js's
  // restoreFocus), now that its nodes exist
  windowStates.forEach((state, realm) => {
    if (state.focus) realmGlobals[realm].__mrt.restoreFocus(value(state.focus[0]), state.focus[1]);
  });
  // (task 80601) The ResizeObservers and IntersectionObservers each window's document registered, in
  // its order (their states are put in the runtime's tables by the tables step, after this).
  for (const [realm, list] of graph.resizeObservers) realmGlobals[realm].__mrt.restoreResizeObservers(list.map(id => cells[id]));
  for (const [realm, list] of graph.intersectionObservers) realmGlobals[realm].__mrt.restoreIntersectionObservers(list.map(id => cells[id]));
  // (task 40d2c) The media query lists with a `change` listener that each window's runtime watches.
  for (const [realm, list] of graph.mediaQueries) realmGlobals[realm].__mrt.restoreMediaQueries(list.map(id => cells[id]));
  // (task 80601) The scheduler's queued postTask tasks, made again by each one's window in the loop's
  // order, following their signals; their runnables and delay timers are put back with the timers.
  const webTasks = [];
  realmGlobals.forEach((g, realm) => {
    const indexes = [];
    graph.webTasks.list.forEach((task, i) => { if (task[0] === realm) indexes.push(i); });
    if (!indexes.length) return;
    const made = g.__mrt.restoreWebTasks(indexes.map(i => {
      const [, order, priority, scheduled, callback, signal, promise] = graph.webTasks.list[i];
      // (task cdad1: a priority, or the task's TaskSignal, whose record it names)
      // (task 750b8: the task's promise the page sees, made with `new Promise` above, and its pair)
      const seen = promise === null ? null : [cells[promise[1]], pairs.get(promise[1]).resolve, pairs.get(promise[1]).reject];
      return [order, typeof priority === "string" ? priority : value(priority), scheduled, value(callback), signal === null ? null : value(signal), seen];
    }), graph.webTasks.order);
    indexes.forEach((i, j) => { webTasks[i] = made[j]; });
  });
  // (task 7858b) The animations in effect, in their order (prelude.js's set, which the windows share;
  // their states are put in the runtime's tables by the tables step, after this).
  if (graph.animations.length) globalThis.__mrt.restoreAnimations(graph.animations.map(id => cells[id]));
  // The page's timers (task e39c6), with their ids, due times and order; the clock is moved to the
  // saved time before this runs, so each has the time it had left.
  // (task 5da5c: a frame window's clock, as the Rust loader moves the page's)
  (graph.frames || []).forEach((frame, i) => {
    if (frame.clock !== null) realmGlobals[i + 1].__mrt.setClock(frame.clock);
  });
  // (task 5da5c: each by its own window's prelude.js, whose timers it is)
  realmGlobals.forEach((g, realm) => {
    const list = graph.timers.list.filter(([, saved]) => (saved.realm || 0) === realm);
    if (realm && !list.length) return;
    (realm ? g.__mrt.restoreTimers : restoreTimers)(graph.timers.next, list.map(([id, saved]) => [id, {
      kind: saved.kind, args: saved.args.map(value), source: saved.source, at: saved.at, delay: saved.delay, every: saved.every,
      nesting: saved.nesting, timeout: saved.timeout, priority: saved.priority, order: saved.order,
      callback: saved.kind === "native" ? realmNatives[realm].abortTimeout(cells[saved.signal]) :
        // (task 355af) a message between the page and a worker, its task made again by bridge.js
        saved.kind === "workerMessage" ? g.__mrt.workerMessageTask(saved.message) :
        saved.kind === "workerItem" ? g.__mrt.workerItemTask(cells[saved.worker], saved.item) :
        saved.kind === "windowMessage" ? g.__mrt.windowMessageTask(saved.message, saved.origins[0], saved.origins[1], value(saved.caller)) :
        saved.kind === "portMessage" ? realmOf(records[saved.port]).__mrt.portMessageTask(cells[saved.port], saved.message) :
        saved.kind === "portDelivery" ? realmOf(records[saved.port]).__mrt.portDeliveryTask(cells[saved.port]) :
        // (task 64af4) a message of another runtime, routed again when it runs
        saved.kind === "frameMessage" ? g.__mrt.frameMessageTask(saved.message, saved.arrived) :
        saved.kind === "framePort" ? g.__mrt.framePortTask(saved.message) :
        // (task 80601) an idle request's idle task or its timeout's, registered under this timer
        saved.kind === "idle" ? g.__mrt.idleTask(saved.handle, value(saved.callback), id, !saved.idle) :
        // (task 80601) a document's IntersectionObserver entries queued for delivery
        saved.kind === "intersections" ? g.__mrt.intersectionDelivery :
        // (task 80601) a dispatched postTask task's runnable, a delayed task's timer
        saved.kind === "webTask" ? g.__mrt.webTaskRunner() :
        saved.kind === "webTaskDelay" ? g.__mrt.webTaskDelay(webTasks[saved.task]) :
        // (task 7858b) an animation's finish task, its finish or cancel event's task
        saved.kind === "animationFinish" ? realmOf(records[saved.animation]).__mrt.animationTask(cells[saved.animation]) :
        saved.kind === "animationEvent" ? realmOf(records[saved.animation]).__mrt.animationEventTask(cells[saved.animation], saved.type,
          saved.init === null ? null : { currentTime: saved.init[0], timelineTime: saved.init[1] }) :
        // (task 750b8) an event the runtime fires, a promise it settles, a page callback it calls
        saved.kind === "event" ? g.__mrt.savedTask("event", value(saved.event[0]), saved.event[1],
          saved.event[2] === null ? null : saved.event[2].reduce((init, [key, v]) => { defineProperty(init, key, { value: value(v), writable: true, enumerable: true, configurable: true }); return init; }, {}),
          saved.event[3]) :
        saved.kind === "settle" ? g.__mrt.savedTask("settle", value(saved.settle[0]), value(saved.settle[1])) :
        saved.kind === "call" ? g.__mrt.savedTask("call", value(saved.call[0]), saved.call[1].map(value)) :
        // (task 3c5e4) an image's load or error, a details toggle, a text control's selectionchange
        saved.kind === "image" ? g.__mrt.savedTask("image", value(saved.image[0]), value(saved.image[1]), saved.image[2]) :
        saved.kind === "toggle" ? g.__mrt.savedTask("toggle", value(saved.toggle[0]), saved.toggle[1], saved.toggle[2], saved.toggle[3], saved.toggle[4], value(saved.toggle[5])) :
        saved.kind === "selectionchange" ? g.__mrt.savedTask("selectionchange", value(saved.selectionchange[0])) :
        // (task 9f3f1) a storage event, an inserted module script's run, a frame's load, a navigation
        saved.kind === "storage" ? g.__mrt.savedTask("storage", ...saved.storage) :
        saved.kind === "sourceBufferAppend" ? g.__mrt.savedTask("sourceBufferAppend", value(saved.sourceBufferAppend[0]), value(saved.sourceBufferAppend[1])) :
        saved.kind === "sourceBufferRemove" ? g.__mrt.savedTask("sourceBufferRemove", value(saved.sourceBufferRemove[0])) :
        saved.kind === "insertedModule" ? g.__mrt.savedTask("insertedModule", value(saved.insertedModule[0])) :
        // (task 30f05) a written document's load events; an inserted module script's run without the bridge
        saved.kind === "writtenLoad" ? g.__mrt.writtenLoadTask(value(saved.writtenLoad[0])) :
        saved.kind === "moduleRun" ? g.__mrt.moduleRunTask(value(saved.moduleRun[0])) :
        saved.kind === "frameLoad" ? g.__mrt.savedTask("frameLoad", value(saved.frameLoad[0]), saved.frameLoad[1], saved.frameLoad[2], saved.frameLoad[3]) :
        // (task 30f05) a permission or geolocation answer
        saved.kind === "permission" ? g.__mrt.savedTask("permission", saved.permission[0], saved.permission[1], saved.permission[2].map(value)) :
        saved.kind === "navigate" ? g.__mrt.savedTask("navigate", saved.navigate === null ? null :
          Object.fromEntries(saved.navigate.map(([key, v]) => [key, value(v)]))) :
        // (task 3c5e4) a FileReader's step, a Blob read's hop
        saved.kind === "readerStep" ? g.__mrt.savedTask("readerStep", value(saved.readerStep[0]), saved.readerStep[1], saved.readerStep[2]) :
        saved.kind === "blobRead" ? g.__mrt.savedTask("blobRead", value(saved.blobRead[0]), saved.blobRead[1], value(saved.blobRead[2]), saved.blobRead[3]) :
        value(saved.callback),
      idle: saved.kind === "idle" && saved.idle, idleTimeout: saved.kind === "idle" && !saved.idle,
    }]).map(([id, saved]) => [id, ["workerMessage", "workerItem", "windowMessage", "portMessage", "portDelivery", "frameMessage", "framePort", "idle", "intersections", "webTask", "webTaskDelay",
      "animationFinish", "animationEvent", "event", "settle", "call", "image", "toggle", "selectionchange", "readerStep", "blobRead",
      "storage", "navigate", "insertedModule", "frameLoad", "sourceBufferAppend", "sourceBufferRemove", "permission", "writtenLoad", "moduleRun"].includes(saved.kind) ? { ...saved, kind: "runtime" } : saved]));
  // (task 64af4) each window's frames whose documents run in other runtimes, under the driver's ids
  for (const [id, el, size, realm] of graph.remoteFrames) realmGlobals[realm].__mrt.restoreRemoteFrame(id, value(el), size);
  // (task 64af4) the root windows, under their embedders' frame ids
  for (const [frame, realm, context] of graph.rootWindows) globalThis.__mrt.restoreRootWindow(frame, realmGlobals[realm], context);
  });
  // (task 355af) the hub's nested workers, registered again under their ids
  for (const [tag, id, parent, ended] of graph.nestedWorkers) globalThis.__mrt.restoreNested(tag, id, parent, ended);
  // (task 355af) each SharedWorker's port and shared worker, now that its port exists
  eachRecord((entry, id) => {
    if (!entry.sharedWorker) return;
    const [port, key, worker, type, credentials, tag] = entry.sharedWorker;
    realmOf(entry).__mrt.attachSharedWorker(cells[id], cells[port], key, key === null ? -1 : worker, type, credentials, tag);
  });
  // (task 355af) where the ports are, as the page's hub knew, and the ports a worker sent out
  for (const [id, where] of graph.portRoutes) globalThis.__mrt.setPortRoute(id, where);
  for (const id of graph.portsOut) globalThis.__mrt.setPortShippedOut(id);
  // (task 64af4) the ports whose other end is in another runtime
  for (const id of graph.remotePorts) globalThis.__mrt.setRemotePort(id);
  // The window's blob: URLs (task e39c6), in the process's table.
  for (const [url, bytes, type, origin, name, lastModified] of graph.blobURLs) natives.blobURL(url, bytes, type, origin, name, lastModified);
  // The tab's sessionStorage (task 0f662).
  for (const [origin, items] of graph.session) natives.sessionStorage(origin, items);
  // Recover external services after the page's objects and listeners exist. Keys are checked
  // before opening database handles, and the socket events run once the restored page takes a turn.
  const services = [];
  eachRecord((entry, id) => {
    if (!entry.service) return;
    const [kind, ...data] = entry.service;
    const g = realmOf(entry);
    const iface = {socket: "WebSocket", database: "IDBDatabase", key: "CryptoKey"}[kind];
    if (!iface || value(entry.brand) !== g[iface].prototype) throw new Error("invalid checkpoint service brand");
    services.push({kind, data, mrt: g.__mrt, object: cells[id]});
  });
  for (const {kind, data, mrt, object} of services) {
    if (kind === "key") mrt.restoreCheckpointKey(object, ...data.slice(0, 3), value(data[3]), value(data[4]));
  }
  const releaseDatabases = [];
  try {
    for (const {kind, data, mrt, object} of services) {
      if (kind === "socket") mrt.restoreCheckpointSocket(object, data);
      if (kind === "database") {
        const release = mrt.restoreCheckpointDatabase(object, ...data);
        if (release) releaseDatabases.push(release);
      }
    }
  } catch (error) {
    for (const release of releaseDatabases) {
      try { release(); } catch {}
    }
    throw error;
  }
  // The made objects, for the runtime tables' step (tables.js), which the Rust loader runs next and
  // which deletes this staging name.
  defineProperty(globalThis, "checkpointCells", { value: cells, configurable: true });
  // (and on each frame window, for its own tables: task 5da5c)
  for (const g of realmGlobals.slice(1)) defineProperty(g, "checkpointCells", { value: cells, configurable: true });

  // (task 15e1b) Last, the built-ins each window's page changed (capture.js builtinChanges), so the
  // loader's own work above ran on the fresh bootstrap. Every target, key and value is resolved
  // before any is changed: a value may be a built-in the page took off its place, which its path
  // still names on the fresh page. A changed object gets exactly the saved own properties (a unique
  // symbol's key the runtime made is left as it is; with `types`, a primitive the fresh window holds
  // with the same type and flags is left too), then its prototype and extensibility; the window gets
  // its changed seed properties, and loses those deleted.
  const changes = [];
  windowStates.forEach((state, realm) => {
    for (const change of state.builtins) {
      const window = change.path.length === 1 && change.path[0] === "%Window%";
      const target = window ? realmGlobals[realm] : intrinsic(change.path, realm);
      const props = change.props.map(([key, kind, a, b, flags]) => {
        const f = kind === "d" ? b : flags;
        const desc = { enumerable: !!(f & 2), configurable: !!(f & 4) };
        if (kind === "d") {
          desc.value = value(a);
          desc.writable = !!(f & 1);
        } else {
          desc.get = value(a);
          desc.set = value(b);
        }
        return [typeof key === "string" ? key : value(key), desc];
      });
      changes.push({ window, target, props, deleted: change.deleted, types: change.types === true,
        proto: window ? undefined : value(change.proto), extensible: change.extensible });
    }
  });
  const runtimeSymbol = key => typeof key === "symbol" && keyFor(key) === undefined && !wellKnownSymbols.has(key);
  for (const { window, target, props, deleted, types: byType, proto, extensible } of changes) {
    const saved = new Set(props.map(([key]) => key));
    const gone = window ? deleted : ownKeys(target).filter(key => !saved.has(key) && !runtimeSymbol(key));
    for (const key of gone) {
      if (!deleteProperty(target, key)) throw new Error("bad built-in change");
    }
    for (const [key, desc] of props) {
      if (byType && "value" in desc && (desc.value === null || (typeof desc.value !== "object" && typeof desc.value !== "function"))) {
        const fresh = getOwnPropertyDescriptor(target, key);
        if (fresh && "value" in fresh && typeof fresh.value === typeof desc.value && fresh.writable === desc.writable &&
            fresh.enumerable === desc.enumerable && fresh.configurable === desc.configurable) {
          continue;
        }
      }
      defineProperty(target, key, desc);
    }
    if (window) continue;
    if (getPrototypeOf(target) !== proto) setPrototypeOf(target, proto);
    if (!extensible) preventExtensions(target);
  }
})
