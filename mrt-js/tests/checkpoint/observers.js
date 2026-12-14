// The observers fixture's page script (task 80601): ordinary page code on a bridge page with work the
// runtime keeps for it between tasks. Idle callbacks requested and not run yet: one without a
// timeout, one whose timeout is far off (its idle task runs first and cancels it), one whose timeout
// is due now (it runs first, timed out), and one cancelled; the page keeps their handles.
var observersFixture = (() => {
  const log = [];
  const idle = name => deadline => {
    const remaining = deadline.timeRemaining();
    log.push(name + ":" + deadline.didTimeout + ":" + (typeof remaining === "number" && remaining >= 0));
  };
  const handles = {
    a: requestIdleCallback(idle("a")),
    b: requestIdleCallback(idle("b"), { timeout: 30000 }),
    c: requestIdleCallback(idle("c")),
    d: requestIdleCallback(idle("d"), { timeout: 0 }),
  };
  cancelIdleCallback(handles.c);
  return { log, handles };
})();
