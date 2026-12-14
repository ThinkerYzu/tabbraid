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
//
// Mutation observers: one the page does not hold (the runtime keeps it: it observes the box's title,
// with old values), then one it holds (child list of the box's subtree and its text's character data,
// with old values); the records the held one's first delivery got, one of whose node lists was read
// (a static NodeList) and one not (an array in its slot). Delivery logs "<observer>:<type>:..." in
// creation order.
//
// Custom elements: <x-counter>, defined with a function constructor (a class waits on task a6bb2)
// whose prototype has connected and attributeChanged callbacks and which observes "n"; the one in the
// document is upgraded by define(), and one made by createElement is detached; a third name is used
// in the document but never defined (it stays undefined).
//
// Blobs (with the bridge only: a page without it has no Blob): a Blob with an expando, a File over it
// with a name and date, a slice, an empty File, and blob: URLs: one of the File, one revoked, and one
// whose Blob only the URL table keeps.
//
// Timers (scheduled.arm, called once the document has loaded, so the load's timer runs leave them
// pending): an animation frame, an interval that clears itself after two runs, two timeouts with one
// delay (queue order), one with an argument, one to be cleared by its id, a string handler,
// AbortSignal.timeout (its signal's abort listener logs the reason's name), and a later timeout. Their
// order on the clock: frame, interval, interval, t2:a, t2b, timeout:TimeoutError, string, t1.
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

  box.setAttribute("title", "t0");
  new MutationObserver(records => {
    for (const r of records) log("A:" + r.type + ":" + r.attributeName + ":" + r.oldValue);
  }).observe(box, { attributeFilter: ["title"], attributeOldValue: true });
  scheduled.observer = new MutationObserver(records => {
    for (const r of records) log("B:" + r.type + ":" + r.addedNodes.length + ":" + r.oldValue);
    if (!scheduled.records) scheduled.records = records;
  });
  scheduled.observer.observe(box, { childList: true, subtree: true });
  scheduled.observer.observe(box.firstChild, { characterData: true, characterDataOldValue: true });
  scheduled.observer.note = "observer expando";
  box.setAttribute("title", "t1");
  scheduled.added = box.appendChild(document.createElement("i"));
  box.firstChild.data = "box text";
  // (delivered at this script's microtask checkpoint: A's record, then B's two)

  scheduled.Counter = function XCounter() { return Reflect.construct(HTMLElement, [], new.target); };
  scheduled.Counter.prototype = Object.create(HTMLElement.prototype, { constructor: { value: scheduled.Counter, writable: true, configurable: true } });
  scheduled.Counter.prototype.connectedCallback = function () { log("connected:" + this.id); };
  scheduled.Counter.prototype.attributeChangedCallback = function (name, before, after) { log("changed:" + this.id + ":" + name + ":" + before + ":" + after); };
  scheduled.Counter.observedAttributes = ["n"];
  customElements.define("x-counter", scheduled.Counter);
  scheduled.detached = document.createElement("x-counter");
  scheduled.detached.setAttribute("id", "made");

  if (scheduled.bridged) {
    // (byte parts: a string part is encoded by TextEncoder, whose first use makes prelude.js's lazy
    // group, which the runtime rules refuse: task b7da4)
    const bytes = text => Uint8Array.from(text, c => c.charCodeAt(0));
    scheduled.blob = new Blob([bytes("hello "), bytes("blob")], { type: "Text/Plain" });
    scheduled.blob.note = "blob expando";
    scheduled.file = new File([scheduled.blob, bytes("!")], "a.txt", { type: "text/plain", lastModified: 1234567 });
    scheduled.slice = scheduled.blob.slice(6);
    scheduled.empty = new File([], "empty.bin");
    scheduled.url = URL.createObjectURL(scheduled.file);
    scheduled.revoked = URL.createObjectURL(scheduled.blob);
    URL.revokeObjectURL(scheduled.revoked);
    scheduled.urlOnly = URL.createObjectURL(new Blob([bytes("only in the table")], { type: "text/x-only" }));
  }
}
scheduled.arm = () => {
  const log = what => scheduled.log.push(what);
  scheduled.frame = requestAnimationFrame(time => log("frame:" + typeof time));
  let runs = 0;
  scheduled.interval = setInterval(() => {
    log("interval");
    if (++runs === 2) clearInterval(scheduled.interval);
  }, 400);
  scheduled.t2 = setTimeout(arg => log("t2:" + arg), 1000, "a");
  scheduled.t2b = setTimeout(() => log("t2b"), 1000);
  scheduled.cancelled = setTimeout(() => log("cancelled"), 1200);
  scheduled.timeoutSignal = AbortSignal.timeout(1300);
  scheduled.timeoutSignal.addEventListener("abort", () => log("timeout:" + scheduled.timeoutSignal.reason.name));
  scheduled.string = setTimeout("scheduled.log.push('string')", 1500);
  scheduled.t1 = setTimeout(() => log("t1"), 2000);
  // (task 30f05) an inserted module script, which runs in a task of the runtime's: prelude.js's own
  // on the page without the bridge, bridge.js's on the other
  const module = document.createElement("script");
  module.setAttribute("type", "module");
  module.textContent = "scheduled.log.push('module:ran')";
  document.body.appendChild(module);
};
