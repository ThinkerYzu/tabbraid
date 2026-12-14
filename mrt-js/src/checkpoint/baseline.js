// The checkpoint baseline (checkpoint::prepare in src/checkpoint/mod.rs): the bootstrap state of a
// page before its code runs. Runs in the debugger realm. Returns JSON {base, runtime}. `base` is the
// global's own property names (with those it makes on first use), its global lexical binding names,
// its count of symbol-keyed properties, and the bootstrap table's hash for each seed that exists:
// pages made the same way by the same build have the same one. `runtime` is the fingerprint of the
// runtime's own JS state (runtime.js), which a save compares the page's against.
//
// (task 15e1b) It also keeps, in the global's checkpoint store (checkpointStore, out of the page's
// reach), what a save needs to say how the page changed its built-ins and to name a built-in the page
// took off its place: the bootstrap table's objects in walk order, each with its path and the hash of
// its lines (bootstrapTable.lines: by property, object values named by their index here), the lines
// of the window's own seed properties, and the unique symbols those lines name. The store's layout:
// [meta JSON {entries: [[parent, segment, hash(, 1 when hashed by types)]], window: lines, symbols:
// count}, the entries' objects in order, then the symbols]; an entry's path is its parent entry's
// path and `segment`, a parent of -1 a seed (["Math"]) and -2 the window (["%Window%", "fetch"]); a
// segment ["@@", name] (or "get@@", "set@@") is a property keyed by a well-known symbol.
// About 100 KB on a bridge page. Only `base` goes into the image; the store stays with the process.
//
// bootstrapTable, runtimeState: the functions in bootstrap.js and runtime.js
((bootstrapTable, runtimeState) => {
  const dbg = new Debugger();
  try {
    const global = dbg.addDebuggee(target);
    const names = global.getOwnPropertyNames();
    const { table, hashes, seedOf } = bootstrapTable(dbg, global, names, []);
    const base = {
      names,
      lexicals: global.asEnvironment().names(),
      symbols: global.getOwnPropertySymbols().length,
      hashes,
    };
    keep(global, table, seedOf, hashes);
    return JSON.stringify({ base, runtime: runtimeState(dbg, global, names, () => false, object => table.has(object)).tags });
  } finally {
    dbg.removeAllDebuggees();
  }

  function keep(global, table, seedOf, hashes) {
    const objects = Array.from(table.keys());
    const paths = Array.from(table.values());
    const index = new Map(objects.map((object, i) => [object, i]));
    // the window's seed properties, and their values or accessors the table does not hold (a seed
    // global's accessor, or a primitive seed's), named by their place on the window
    const windowKeys = Object.keys(hashes).filter(name => !name.startsWith("%"));
    for (const name of windowKeys) {
      const desc = global.getOwnPropertyDescriptor(name);
      if (!desc) continue;
      for (const [part, value] of [["value", desc.value], ["get", desc.get], ["set", desc.set]]) {
        if (!(value instanceof Debugger.Object) || index.has(value)) continue;
        index.set(value, objects.length);
        objects.push(value);
        paths.push(part === "value" ? ["%Window%", name] : ["%Window%", [part, name]]);
      }
    }
    // the values and accessors of the table's objects under well-known symbol keys
    // (Function.prototype[Symbol.hasInstance], Array's Symbol.species getter), which the table's
    // walk does not follow: segments ["@@", name], ["get@@", name] and ["set@@", name]
    const wellKnown = new Map(Object.getOwnPropertyNames(Symbol).filter(name => typeof Symbol[name] === "symbol")
      .map(name => [Symbol[name], name]));
    for (const object of objects.slice()) {
      if (object.isProxy) continue;
      for (const key of object.getOwnPropertySymbols()) {
        if (!wellKnown.has(key)) continue;
        const desc = object.getOwnPropertyDescriptor(key);
        for (const [part, value] of [["@@", desc.value], ["get@@", desc.get], ["set@@", desc.set]]) {
          if (!(value instanceof Debugger.Object) || index.has(value)) continue;
          index.set(value, objects.length);
          objects.push(value);
          paths.push(paths[index.get(object)].concat([[part, wellKnown.get(key)]]));
        }
      }
    }
    const symbols = [];
    const symbolKey = key => bootstrapTable.symbolKey(key, symbols, true);
    const identity = value => index.has(value) ? "#" + index.get(value) : "?";
    // Each path as [the index of the entry it extends, its last segment]: -1 a seed's, -2 the window's.
    const at = new Map(paths.map((path, i) => [JSON.stringify(path), i]));
    const entries = objects.map((object, i) => {
      const path = paths[i];
      const seed = seedOf.get(object);
      const typesOnly = !!seed && (seed.startsWith("%window.") || seed.startsWith("%made."));
      const parent = path.length === 1 ? -1 : path[0] === "%Window%" && path.length === 2 ? -2 : at.get(JSON.stringify(path.slice(0, -1)));
      if (parent === undefined) throw new Error("bootstrap path");
      const entry = [parent, path[path.length - 1], bootstrapTable.linesHash(bootstrapTable.lines(object, identity, typesOnly, symbolKey))];
      if (typesOnly) entry.push(1);
      return entry;
    });
    const windowLines = bootstrapTable.lines(global, identity, false, symbolKey, windowKeys);
    const store = checkpointStore(global.unsafeDereference(), true);
    store[0] = JSON.stringify({ entries, window: windowLines, symbols: symbols.length });
    objects.forEach((object, i) => { store[i + 1] = object.unsafeDereference(); });
    symbols.forEach((symbol, i) => { store[objects.length + 1 + i] = symbol; });
  }
})
