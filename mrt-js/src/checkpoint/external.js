// The checkpoint's check for live work in the runtime (src/checkpoint/mod.rs, task c280b): open
// connections and requests in flight, which the runtime's busy rules name (RUNTIME_RULES "busy:").
// Runs in the debugger realm when the census refuses the page as "pending-tasks", since such work
// polls with timers, so that the refusal names it. Reads the runtime through runtime.js; calls no
// page code.
//
// Returns "ok", or the first busy rule's reason whose slots are not empty: a collection with
// entries, a flag that is true.
//
// runtimeState: the function in runtime.js; baseline: the page's baseline ({names});
// spec: {files, rules} (mod.rs runtime_spec)
((runtimeState, baseline, spec) => {
  const dbg = new Debugger();
  try {
    const global = dbg.addDebuggee(target);
    const busy = Object.entries(spec.rules).filter(([, rule]) => rule.startsWith("busy:"));
    const { tags } = runtimeState(dbg, global, baseline.names, () => false, () => false);
    for (const [key, list] of Object.entries(tags)) {
      const name = key.replace(/^([^ :]+):\d+\/\d+ /, "$1 ");
      // (the shared table holder is one object, reached from either file: task 355af)
      const other = name.startsWith("prelude.js shared.") ? "bridge.js" + name.slice(10) :
        name.startsWith("bridge.js shared.") ? "prelude.js" + name.slice(9) : null;
      for (const [rule, why] of busy) {
        if (name !== rule && other !== rule) continue;
        const live = list.split(",").some(tag => !/#0$/.test(tag) && tag !== "boolean:false" && tag !== "undefined:undefined");
        if (live) return why.slice(5);
      }
    }
    return "ok";
  } finally {
    dbg.removeAllDebuggees();
  }
})
