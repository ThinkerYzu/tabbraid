// Checks the scheduled fixture (scheduled.js) on a page; `last` (the last check of a page, set by the
// test before this runs as `checkLast`) also aborts the signals and checks what follows, and clears
// one timer by its id; the test then runs the timers and checks their order (scheduled_timers.js).
// Throws on a difference. Read only otherwise: the listeners it calls only log, and no timer runs.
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

  // Mutation observers: each record was delivered once, on the source; the held records keep their slots
  const delivered = s.log.filter(entry => /^[AB]:/.test(entry)).join(",");
  if (delivered !== "A:attributes:title:t0,B:childList:1:null,B:characterData:0:box") fail("deliveries " + delivered);
  const [added, text] = s.records;
  if (s.records.length !== 2 || added.type !== "childList" || added.target !== box || added.addedNodes[0] !== s.added ||
      added.addedNodes !== added.addedNodes || Array.isArray(added.addedNodes) || added.removedNodes.length !== 0 ||
      added.previousSibling !== box.firstChild || added.nextSibling !== null || added.attributeName !== null) {
    fail("childList record");
  }
  if (text.type !== "characterData" || text.target !== box.firstChild || text.oldValue !== "box" ||
      Object.getPrototypeOf(text) !== Object.getPrototypeOf(added)) {
    fail("characterData record");
  }
  if (s.observer.note !== "observer expando" || typeof s.observer.observe !== "function" || s.observer.takeRecords().length) fail("observer");
  if (checkLast) {
    // delivered after this check's microtask checkpoint, in creation order (scheduled_timers.js)
    s.mutationsFrom = s.log.length;
    box.setAttribute("title", "t2");
    box.removeChild(s.added);
    box.firstChild.data = "box again";
  }

  // Timers: none ran yet; ids are the source's
  if (s.log.some(entry => /^(frame|interval|t\d|timeout|string|cancelled)/.test(entry))) fail("a timer ran");
  const ids = [s.frame, s.interval, s.t2, s.t2b, s.cancelled, s.string, s.t1];
  if (!ids.every(Number.isInteger) || new Set(ids).size !== ids.length || s.timeoutSignal.aborted) fail("timer ids");
  if (checkLast) {
    clearTimeout(s.cancelled);
    s.timersFrom = s.log.length;
    // a new timer gets an id the source's did not have
    const fresh = setTimeout(() => {}, 0);
    clearTimeout(fresh);
    if (ids.includes(fresh) || fresh <= Math.max(...ids)) fail("new timer id " + fresh);
  }
}
