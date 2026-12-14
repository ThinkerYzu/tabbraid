// The observers fixture's check (task 80601), on the source page and on each restored one, before any
// of the page's work ran: the idle requests are pending, nothing ran. `checkLast` (the last check of
// a page) is set by the test, which then runs the page's tasks and calls observersFixture.finish().
{
  const fx = observersFixture;
  const fail = what => { throw Error("observers fixture: " + what); };
  if (fx.log.length !== 0) fail("ran before its time: " + fx.log.join(" "));
  const { a, b, c, d } = fx.handles;
  if (!(a >= 1 && b === a + 1 && c === a + 2 && d === a + 3)) fail("handles " + [a, b, c, d]);
  // (after the tasks ran, called by the test: each request ran once, the timed-out one first, the
  // cancelled one never; the far timeout was cancelled with its request; handles go on)
  fx.finish = () => {
    if (fx.log.join(" ") !== "d:true:true a:false:true b:false:true") fail("idle callbacks " + fx.log.join(" "));
    const next = requestIdleCallback(() => {});
    cancelIdleCallback(next);
    if (next !== d + 1) fail("next idle handle " + next);
    return true;
  };
}
