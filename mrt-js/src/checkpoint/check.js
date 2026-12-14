// The checkpoint loader's check of an image against the fresh page (src/checkpoint/mod.rs). Runs
// in the debugger realm before any saved state is made.
//
// The interfaces the source page resolved or named by script after its baseline must hash as the
// fresh page's do, so a saved path into one names an unchanged object (mod.rs has the loader make
// the ones named by script first, with the debugger global's makeInterface). Every function source must parse as exactly one
// function or arrow expression in the form restore.js embeds it, so evaluating it only makes the
// function; a method's (task a6bb2) as an object literal of just that method, with the saved kind and
// key, which is not computed but for the writer's placeholder string; a class's as classes.js reads it,
// with the saved members (and since task ad7a0 the saved `derived` of a class with private elements,
// null for any other, which the loader then never constructs). Returns "ok", "bootstrap" or "source".
//
// bootstrapTable: the function in bootstrap.js; baseline: the fresh page's baseline; lazy, hashes:
// the globals the source made after its baseline, in order, and their hashes; made (task b9d00): those
// of them the source recorded as made (CheckpointMade), with the hash each had then, which the fresh window's
// own record of it, taken as the loader makes it, must equal (the source's changes to them are in the
// graph's built-ins, which the loader applies later); sources: the function sources
// classes: the functions in classes.js (task a6bb2); files: the runtime's own scripts (mod.rs
// RUNTIME_FILES)
((bootstrapTable, baseline, lazy, hashes, made, sources, classes, files) => {
  const dbg = new Debugger();
  try {
    const global = dbg.addDebuggee(target);
    if (lazy.length) {
      // (task b7da4) a name of a group prelude.js's lazyGlobals makes, which makeInterface does not
      // know, is made by reading it through the fresh window's own lazy getter: runtime code that
      // makes the whole group, before any page state exists
      for (const name of lazy) {
        // (task cdad1) an object the window makes once, made through its entry in the fresh
        // window's __mrt.madeOnce (runtime script only)
        if (name.startsWith("%made.")) {
          const mrt = global.getOwnPropertyDescriptor("__mrt");
          const table = mrt && mrt.value instanceof Debugger.Object && mrt.value.getOwnPropertyDescriptor("madeOnce");
          const entry = table && table.value instanceof Debugger.Object && table.value.getOwnPropertyDescriptor(name.slice(6, -1));
          const make = entry && entry.value instanceof Debugger.Object && entry.value.getOwnPropertyDescriptor("1");
          if (!make || !(make.value instanceof Debugger.Object) || !make.value.script || !files.includes(make.value.script.url)) return "bootstrap";
          make.value.call(undefined);
          continue;
        }
        const desc = global.getOwnPropertyDescriptor(name);
        if (desc && desc.get && desc.get.script && files.includes(desc.get.script.url)) desc.get.call(global);
      }
      // (a name that was an accessor at the baseline, its lazy name, is made by the loader: task 67c73)
      const seeds = baseline.names.filter(name => name in baseline.hashes && !String(baseline.hashes[name]).startsWith("lazy:"));
      if (lazy.some(name => seeds.includes(name))) return "bootstrap";
      const fresh = bootstrapTable(dbg, global, seeds.concat(lazy), lazy).hashes;
      if (lazy.some(name => !(name in made) && fresh[name] !== hashes[name])) return "bootstrap";
      const names = Object.keys(made);
      if (names.length) {
        const recorded = new Map(bootstrapTable.readMade(checkpointMade(target), global).map(record => [record.name, record.hash]));
        if (names.some(name => recorded.get(name) !== made[name])) return "bootstrap";
      }
    }
    for (const [source, kind, key, derived, stampArgs] of sources) {
      // (a class, task a6bb2: text whose evaluation runs no page code, with the saved members; one
      // with private elements, task ad7a0, is also safe to construct while the loader stamps, and is
      // saved as derived or not as its text says)
      if (kind === "class") {
        const members = classes.members(source);
        if (!members || JSON.stringify(members) !== JSON.stringify(key)) return "source";
        if ((members.privates ? members.privates.derived : null) !== derived) return "source";
        // (task 602f2) and its stamping arguments are those its constructor's parameters take (keys
        // compared sorted: the image's JSON has them sorted)
        const sorted = v => JSON.stringify(v, (k, x) => x && typeof x === "object" && !Array.isArray(x) ?
          Object.fromEntries(Object.keys(x).sort().map(key => [key, x[key]])) : x);
        if (sorted(members.privates ? members.privates.args : null) !== sorted(stampArgs)) return "source";
        continue;
      }
      let program;
      const text = kind === undefined ? "(\n" + source + "\n)" : "({\n" + source + "\n})";
      try {
        program = Reflect.parse(text);
      } catch {
        // (a module's function, task 1db3e: one naming import.meta parses only with the module goal,
        // which is still one expression that only makes it)
        try {
          program = Reflect.parse(text, { target: "module" });
        } catch {
          return "source";
        }
      }
      if (program.body.length !== 1 || program.body[0].type !== "ExpressionStatement") return "source";
      const expression = program.body[0].expression;
      if (kind === undefined) {
        if (!["FunctionExpression", "ArrowFunctionExpression"].includes(expression.type)) return "source";
        continue;
      }
      // (a method, task a6bb2: an object literal of exactly that method, its key not computed)
      const property = expression.type === "ObjectExpression" && expression.properties.length === 1 && expression.properties[0];
      // (a computed key only as the placeholder string the writer put there)
      const computed = property && property.key.type === "ComputedName" ? property.key.name : null;
      const name = !property ? null : computed ? (computed.type === "Literal" && typeof computed.value === "string" &&
        computed.value.startsWith("$mrtCheckpointKey") ? computed.value : null) :
        property.key.type === "Identifier" ? property.key.name : String(property.key.value);
      if (!property || property.type !== "Property" || property.value.type !== "FunctionExpression" || property.kind !== kind ||
          (kind === "init" && !property.method) || name !== key) {
        return "source";
      }
    }
    return "ok";
  } finally {
    dbg.removeAllDebuggees();
  }
})
