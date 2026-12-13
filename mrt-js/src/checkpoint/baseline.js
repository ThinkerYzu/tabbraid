// The checkpoint baseline (checkpoint::prepare in src/checkpoint/mod.rs): the bootstrap state of a
// page before its code runs. Runs in the debugger realm. Returns JSON {base, runtime}. `base` is the
// global's own property names (with those it makes on first use), its global lexical binding names,
// its count of symbol-keyed properties, and the bootstrap table's hash for each seed that exists:
// pages made the same way by the same build have the same one. `runtime` is the fingerprint of the
// runtime's own JS state (runtime.js), which a save compares the page's against.
//
// bootstrapTable, runtimeState: the functions in bootstrap.js and runtime.js
((bootstrapTable, runtimeState) => {
  const dbg = new Debugger();
  try {
    const global = dbg.addDebuggee(target);
    const names = global.getOwnPropertyNames();
    const { table, hashes } = bootstrapTable(dbg, global, names, []);
    const base = {
      names,
      lexicals: global.asEnvironment().names(),
      symbols: global.getOwnPropertySymbols().length,
      hashes,
    };
    return JSON.stringify({ base, runtime: runtimeState(dbg, global, names, () => false, object => table.has(object)).tags });
  } finally {
    dbg.removeAllDebuggees();
  }
})
