// The checkpoint loader's step for the runtime's tables keyed by nodes (src/checkpoint/mod.rs, task
// 0f662): put the entries the image saved under the "nodes" rules (bridge.js's form control state,
// element scroll offsets, the sheet objects of <style> and <link> elements) into the fresh runtime's
// tables, after the graph exists. Runs in the debugger realm; restore.js left the made objects on
// the page global as `checkpointCells` (a staging name). Calls no page code.
//
// Returns true, or false when a saved name does not find exactly one table of the saved class in
// the fresh runtime.
//
// runtimeState: the function in runtime.js; baseline: the fresh page's baseline ({names});
// tables: [[name, class, entries]] as capture.js saved them, validated by mod.rs
((runtimeState, baseline, tables) => {
  if (!tables.length) return true;
  const dbg = new Debugger();
  try {
    const global = dbg.addDebuggee(target);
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
        let value;
        if (kind === "v") {
          value = decode(payload);
        } else {
          const made = global.executeInGlobal("({})").return;
          for (const [property, v] of payload) {
            made.defineProperty(property, { value: decode(v), writable: true, enumerable: true, configurable: true });
          }
          value = made.unsafeDereference();
        }
        proto.set.call(raw, cell(key), value);
      }
    }
    return true;
  } finally {
    dbg.removeAllDebuggees();
  }
})
