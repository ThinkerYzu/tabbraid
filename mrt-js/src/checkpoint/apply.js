// The checkpoint loader's step for the runtime's own state (src/checkpoint/mod.rs, task c280b): set
// the scope bindings and object properties the image saved under the runtime's "save" rules
// (bridge.js's readyState, rootScroll.x, ...)
// on the fresh page's runtime, which loading the bridge made. Runs in the debugger realm after the
// image check and before any page state is made. Calls no page code.
//
// Returns true, or false when a saved key names no single binding or property of the fresh runtime.
//
// runtimeState: the function in runtime.js; baseline: the fresh page's baseline ({names});
// saved: [key, value] pairs, validated by mod.rs
((runtimeState, baseline, saved) => {
  if (!saved.length) return true;
  const dbg = new Debugger();
  try {
    const global = dbg.addDebuggee(target);
    const { slots } = runtimeState(dbg, global, baseline.names, () => false, () => false);
    for (const [key, value] of saved) {
      const list = slots.get(key);
      if (!list || list.length !== 1) return false;
      if (list[0].env) list[0].env.setVariable(list[0].name, value);
      else if (list[0].object && list[0].object.getOwnPropertyDescriptor(list[0].name)) list[0].object.defineProperty(list[0].name, { value });
      else return false;
    }
    return true;
  } finally {
    dbg.removeAllDebuggees();
  }
})
