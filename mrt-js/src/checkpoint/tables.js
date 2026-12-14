// The checkpoint loader's step for the runtime's tables keyed by nodes (src/checkpoint/mod.rs, task
// 0f662): put the entries the image saved under the "nodes" rules (bridge.js's form control state,
// element scroll offsets, the sheet objects of <style> and <link> elements) into the fresh runtime's
// tables, after the graph exists, and the event handler tables (task 994bc). Runs in the debugger
// realm; restore.js left the made objects on the page global as `checkpointCells` and the handler
// tables as `checkpointHandlers` (staging names). Calls no page code.
//
// Returns true, or false when a saved name does not find exactly one table of the saved class in
// the fresh runtime, or the event handler tables cannot be put back.
//
// runtimeState: the function in runtime.js; baseline: the fresh page's baseline ({names});
// tables: [[name, class, entries]] as capture.js saved them, validated by mod.rs
((runtimeState, baseline, tables, frame) => {
  const dbg = new Debugger();
  try {
    const global = dbg.addDebuggee(target);
    // (a frame window's, task 5da5c: the handler tables are shared and put back with the page's; its
    // staged cells are dropped here)
    if (frame) {
      const done = putTables(global);
      global.deleteProperty("checkpointCells");
      return done;
    }
    if (!putHandlers(global)) return false;
    return putTables(global);
  } finally {
    dbg.removeAllDebuggees();
  }

  function putTables(global) {
    if (!tables.length) return true;
    const cells = global.getOwnPropertyDescriptor("checkpointCells").value;
    const cell = i => cells.getOwnPropertyDescriptor(String(i)).value.unsafeDereference();
    const { slots } = runtimeState(dbg, global, baseline.names, () => false, () => false);
    // the tables by rule name (a key without its scope's line and depth)
    const found = new Map();
    for (const [key, list] of slots) {
      const name = key.replace(/^([^ :]+):\d+\/\d+ /, "$1 ");
      for (const slot of list) {
        if (!(slot.value instanceof Debugger.Object)) continue;
        if (!found.has(name)) found.set(name, new Set());
        found.get(name).add(slot.value);
      }
    }
    const decode = v => v[0] === "r" ? cell(v[1]) : v[0] === "u" ? undefined : v[0] === "z" ? null :
      v[0] === "n" && typeof v[1] === "string" ? (v[1] === "-0" ? -0 : Number(v[1])) : v[1];
    for (const [name, cls, entries] of tables) {
      const candidates = [...(found.get(name) || [])].filter(c => c.class === cls);
      if (candidates.length !== 1) return false;
      const raw = candidates[0].unsafeDereference();
      const proto = { Map: Map.prototype, WeakMap: WeakMap.prototype, Set: Set.prototype, WeakSet: WeakSet.prototype }[cls];
      for (const [key, kind, payload] of entries) {
        if (cls === "Set" || cls === "WeakSet") {
          proto.add.call(raw, cell(key));
          continue;
        }
        // (task 9f3f1) a "data" table's entry: a string key and a plain object of primitives
        if (kind === "d") {
          const made = global.executeInGlobal("({})").return;
          for (const [property, v] of payload) made.defineProperty(property, { value: decode(v), writable: true, enumerable: true, configurable: true });
          proto.set.call(raw, key, made.unsafeDereference());
          continue;
        }
        // (task cdad1) a "named" table's entry: a string key and a record
        if (kind === "n") {
          proto.set.call(raw, key, cell(payload));
          continue;
        }
        let value;
        if (kind === "v") {
          value = decode(payload);
        } else {
          const made = global.executeInGlobal("({})").return;
          for (const [property, v] of payload) {
            // (a record, in an "objects" table's value: task b7da4)
            const d = decode(v);
            const own = d !== null && (typeof d === "object" || typeof d === "function") ? global.makeDebuggeeValue(d) : d;
            made.defineProperty(property, { value: own, writable: true, enumerable: true, configurable: true });
          }
          value = made.unsafeDereference();
        }
        proto.set.call(raw, cell(key), value);
      }
    }
    return true;
  }

  // The event handler tables restore.js staged as `checkpointHandlers` (task 994bc): each target's
  // table into prelude.js's eventHandlers, found through __mrt.handlerGet's scope as the writer found
  // it, and each raw handler record into rawHandlers. False when the fresh runtime has no such
  // tables, or one already has an entry for a target (none can: no page code ran).
  function putHandlers(global) {
    const staged = global.getOwnPropertyDescriptor("checkpointHandlers");
    if (!staged) return false;
    const mrt = global.getOwnPropertyDescriptor("__mrt");
    const holder = mrt && mrt.value instanceof Debugger.Object && mrt.value.getOwnPropertyDescriptor("handlerGet");
    const scope = holder && holder.value instanceof Debugger.Object && holder.value.environment;
    const handlerTable = scope && scope.find("eventHandlers");
    const rawTable = scope && scope.find("rawHandlers");
    if (!handlerTable || !rawTable) return false;
    const handlers = handlerTable.getVariable("eventHandlers").unsafeDereference();
    const raws = rawTable.getVariable("rawHandlers").unsafeDereference();
    const list = staged.value;
    const count = list.getOwnPropertyDescriptor("length").value;
    for (let i = 0; i < count; i++) {
      const item = list.getOwnPropertyDescriptor(String(i)).value;
      const part = n => item.getOwnPropertyDescriptor(String(n)).value;
      const key = part(0).unsafeDereference();
      if (WeakMap.prototype.has.call(handlers, key)) return false;
      WeakMap.prototype.set.call(handlers, key, part(1).unsafeDereference());
      const recs = part(2);
      for (let j = 0, n = recs.getOwnPropertyDescriptor("length").value; j < n; j++) {
        WeakSet.prototype.add.call(raws, recs.getOwnPropertyDescriptor(String(j)).value.unsafeDereference());
      }
    }
    return true;
  }
})
