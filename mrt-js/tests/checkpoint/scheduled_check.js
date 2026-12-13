// Checks the scheduled fixture (scheduled.js) on a page; `last` (the last check of a page, set by the
// test before this runs as `checkLast`) also aborts the signals and checks what follows. Throws on a
// difference. Read only otherwise: the listeners it calls only log.
{
  const fail = what => { throw Error("scheduled fixture: " + what); };
  const s = scheduled;
  const box = document.getElementById("box");
  const since = s.log.length;
  const logged = () => s.log.slice(since).join(",");

  // Abort graphs
  const sig = s.main.signal;
  if (sig !== s.main.signal || sig.note !== "signal expando" || !(sig instanceof AbortSignal) || sig.aborted) fail("main signal");
  if (!s.aborted.aborted || s.aborted.reason !== "why") fail("aborted signal");
  const lazy = s.lazy.signal.reason;
  if (!(lazy instanceof DOMException) || lazy.name !== "AbortError" || s.lazy.signal.reason !== lazy) fail("lazy reason");
  if (s.any.aborted || s.anyOfAny.aborted) fail("dependent signals");
  box.dispatchEvent(new Event("ping"));
  dispatchEvent(new Event("ping"));
  s.target.dispatchEvent(new Event("ping"));
  if (logged() !== "box,window,target,target-any") fail("listeners before abort: " + logged());
  if (checkLast) {
    s.main.abort("done");
    if (logged() !== "box,window,target,target-any,abort:true:done,onabort") fail("abort steps: " + logged());
    box.dispatchEvent(new Event("ping"));
    dispatchEvent(new Event("ping"));
    s.target.dispatchEvent(new Event("ping"));
    if (logged() !== "box,window,target,target-any,abort:true:done,onabort,target-any") fail("listeners after abort: " + logged());
    // the second source aborts both dependents, in order, and removes the dependent's listener
    s.right.abort("r");
    if (!s.any.aborted || s.any.reason !== "r" || s.anyOfAny.reason !== "r" || s.left.signal.aborted) fail("any");
    s.target.dispatchEvent(new Event("ping"));
    if (logged() !== "box,window,target,target-any,abort:true:done,onabort,target-any,any:r,anyOfAny:r") fail("any steps: " + logged());
  }
}
