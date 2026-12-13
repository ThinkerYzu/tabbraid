// The checkpoint baseline (checkpoint::prepare in src/checkpoint/mod.rs): the bootstrap state of a
// page before its code runs. Runs in the debugger realm. Returns JSON {names, lexicals, symbols,
// hashes}: the global's own property names (with those it makes on first use), its global lexical
// binding names, its count of symbol-keyed properties, and the bootstrap table's hash for each
// seed that exists.
//
// bootstrapTable: the function in bootstrap.js
((bootstrapTable) => {
  const dbg = new Debugger();
  try {
    const global = dbg.addDebuggee(target);
    const names = global.getOwnPropertyNames();
    const { hashes } = bootstrapTable(dbg, global, names, []);
    return JSON.stringify({
      names,
      lexicals: global.asEnvironment().names(),
      symbols: global.getOwnPropertySymbols().length,
      hashes,
    });
  } finally {
    dbg.removeAllDebuggees();
  }
})
