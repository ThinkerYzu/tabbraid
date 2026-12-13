// The scheduled fixture's page script (task e39c6): ordinary page code that holds abort graphs for
// the checkpoint to save, on a page with the bridge (`scheduled.bridged`) and on one without it. The
// document is SCHEDULED_HTML in tests/checkpoint_restore.rs; scheduled_check.js checks it.
//
// Abort graphs: a controller whose signal three listeners follow (on an element, on the window and
// on an EventTarget), with an `abort` listener and an onabort handler of its own and an expando; a
// signal aborted with a reason; a controller aborted without one whose reason was never read (made
// on its first read after restore); AbortSignal.any over two controllers' signals, and over that
// dependent signal (whose sources are the first two); and a listener whose signal is already
// aborted (never added).
// (a bridge page has getSelection; a lazy name such as TaskController would be resolved by asking)
var scheduled = { bridged: typeof getSelection === "function", log: [] };
{
  const log = what => scheduled.log.push(what);
  const box = document.getElementById("box");
  scheduled.target = new EventTarget();

  scheduled.main = new AbortController();
  scheduled.main.signal.note = "signal expando";
  scheduled.onBox = () => log("box");
  scheduled.onWindow = () => log("window");
  scheduled.onTarget = () => log("target");
  box.addEventListener("ping", scheduled.onBox, { signal: scheduled.main.signal });
  addEventListener("ping", scheduled.onWindow, { signal: scheduled.main.signal });
  scheduled.target.addEventListener("ping", scheduled.onTarget, { signal: scheduled.main.signal });
  scheduled.main.signal.addEventListener("abort", event => log("abort:" + event.isTrusted + ":" + scheduled.main.signal.reason));
  scheduled.main.signal.onabort = () => log("onabort");

  scheduled.aborted = AbortSignal.abort("why");
  // a listener with an aborted signal is never added
  box.addEventListener("ping", () => log("never"), { signal: scheduled.aborted });
  scheduled.lazy = new AbortController();
  scheduled.lazy.abort();

  scheduled.left = new AbortController();
  scheduled.right = new AbortController();
  scheduled.any = AbortSignal.any([scheduled.left.signal, scheduled.right.signal]);
  scheduled.anyOfAny = AbortSignal.any([scheduled.any]);
  scheduled.any.addEventListener("abort", () => log("any:" + scheduled.any.reason));
  scheduled.anyOfAny.addEventListener("abort", () => log("anyOfAny:" + scheduled.anyOfAny.reason));
  scheduled.target.addEventListener("ping", () => log("target-any"), { signal: scheduled.anyOfAny });
}
