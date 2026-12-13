// The checkpoint loader's check of an image against the fresh page (src/checkpoint/mod.rs). Runs
// in the debugger realm before any saved state is made.
//
// The interfaces the source page resolved or named by script after its baseline must hash as the
// fresh page's do, so a saved path into one names an unchanged object (mod.rs has the loader make
// the ones named by script first, with the debugger global's makeInterface). Every function source must parse as exactly one
// function or arrow expression in the form restore.js embeds it, so evaluating it only makes the
// function. Returns "ok", "bootstrap" or "source".
//
// bootstrapTable: the function in bootstrap.js; baseline: the fresh page's baseline; lazy, hashes:
// the globals the source made after its baseline, in order, and their hashes; sources: the
// function sources
((bootstrapTable, baseline, lazy, hashes, sources) => {
  const dbg = new Debugger();
  try {
    const global = dbg.addDebuggee(target);
    if (lazy.length) {
      // (a name that was an accessor at the baseline, its lazy name, is made by the loader: task 67c73)
      const seeds = baseline.names.filter(name => name in baseline.hashes && !String(baseline.hashes[name]).startsWith("lazy:"));
      if (lazy.some(name => seeds.includes(name))) return "bootstrap";
      const fresh = bootstrapTable(dbg, global, seeds.concat(lazy), lazy).hashes;
      if (lazy.some(name => fresh[name] !== hashes[name])) return "bootstrap";
    }
    for (const source of sources) {
      let program;
      try {
        program = Reflect.parse("(\n" + source + "\n)");
      } catch {
        return "source";
      }
      if (program.body.length !== 1 || program.body[0].type !== "ExpressionStatement" ||
          !["FunctionExpression", "ArrowFunctionExpression"].includes(program.body[0].expression.type)) {
        return "source";
      }
    }
    return "ok";
  } finally {
    dbg.removeAllDebuggees();
  }
})
