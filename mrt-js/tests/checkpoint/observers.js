// The observers fixture's page script (task 80601): ordinary page code on a bridge page with work the
// runtime keeps for it between tasks. The test runs it in phases:
// - A (this script, then the page's ticks until `phaseA()` holds): ResizeObserver ro1 (held) observes
//   #one (content box) and #two (border box), ro2 (held by the runtime only) observes #three, and
//   IntersectionObserver io1 (held; thresholds 0 and 1, a root margin) observes #one: each delivers
//   its first entries; the page keeps an entry of each.
// - B (`phaseB()`, then one task at a time until io2's entries are queued): io2 (runtime only)
//   observes #two; the save finds its entries waiting for their delivery task.
// - C (`phaseC()`): a media query list (runtime only, kept by its `change` listener); ro3 (runtime only) observes #four, not looked at yet (a tick is asked for); and
//   idle callbacks requested and not run yet: one without a timeout, one whose timeout is far off
//   (its idle task runs first and cancels it), one whose timeout is due now (it runs first, timed
//   out), and one cancelled; the page keeps their handles. And scheduler.postTask tasks queued,
//   their promises dropped: user-visible, background and user-blocking ones, one delayed 20 s, one
//   following an AbortSignal and one following a signal the last check aborts (it never runs); and
//   three whose promise the page holds or reacted to (task 750b8).
//   And a CompressionStream (gzip, with an expando) and a DecompressionStream (deflate-raw) the page
//   holds and has not used yet.
document.body.insertAdjacentHTML("beforeend",
  "<div id=one style='width:100px;height:20px;padding:5px'></div><div id=two style='width:50px;height:10px;border:2px solid'></div>" +
  "<div id=three style='width:30px;height:30px'></div><div id=four style='width:40px;height:4px'></div>");
var observersFixture = (() => {
  const log = [], seen = [], tasks = [];
  const fx = { log, seen, tasks };
  const ids = entries => entries.map(e => e.target.id).join(",");
  fx.ro1 = new ResizeObserver(entries => {
    seen.push("ro1:" + entries.map(e => e.target.id + "=" + e.contentRect.width).join(","));
    if (!fx.roEntry) fx.roEntry = entries[0];
  });
  fx.ro1.observe(document.getElementById("one"));
  fx.ro1.observe(document.getElementById("two"), { box: "border-box" });
  new ResizeObserver(entries => seen.push("ro2:" + ids(entries))).observe(document.getElementById("three"));
  fx.io1 = new IntersectionObserver(entries => {
    seen.push("io1:" + entries.map(e => e.target.id + "=" + e.isIntersecting).join(","));
    if (!fx.ioEntry) fx.ioEntry = entries[0];
  }, { threshold: [1, 0], rootMargin: "5px" });
  fx.thresholds = fx.io1.thresholds;
  fx.io1.observe(document.getElementById("one"));
  fx.phaseA = () => seen.length === 3;
  fx.phaseB = () => {
    new IntersectionObserver(entries => seen.push("io2:" + entries.map(e => e.target.id + "=" + e.isIntersecting).join(",")))
      .observe(document.getElementById("two"));
  };
  fx.phaseC = () => {
    fx.media = [];
    matchMedia("(max-width: 700px)").addEventListener("change", e => fx.media.push(e.media + "=" + e.matches));
    new ResizeObserver(entries => seen.push("ro3:" + ids(entries))).observe(document.getElementById("four"));
    const idle = name => deadline => {
      const remaining = deadline.timeRemaining();
      log.push(name + ":" + deadline.didTimeout + ":" + (typeof remaining === "number" && remaining >= 0));
    };
    fx.handles = {
      a: requestIdleCallback(idle("a")),
      b: requestIdleCallback(idle("b"), { timeout: 30000 }),
      c: requestIdleCallback(idle("c")),
      d: requestIdleCallback(idle("d"), { timeout: 0 }),
    };
    cancelIdleCallback(fx.handles.c);
    const post = (name, options) => { scheduler.postTask(() => tasks.push(name), options); };
    post("v1");
    post("b", { priority: "background" });
    post("ub", { priority: "user-blocking" });
    post("delayed", { delay: 20000 });
    fx.controller = new AbortController();
    post("signal", { signal: fx.controller.signal });
    fx.aborted = new AbortController();
    post("aborted", { signal: fx.aborted.signal });
    // (task 750b8) tasks whose promise the page sees: one held with a reaction, one with only a
    // reaction (rejected by its callback), one held following the signal the last check aborts
    fx.held = scheduler.postTask(() => { tasks.push("held"); return 7; });
    fx.held.then(v => tasks.push("held then " + v));
    scheduler.postTask(() => { throw new Error("boom"); }, { priority: "background" }).catch(e => tasks.push("caught " + e.message));
    fx.heldAborted = scheduler.postTask(() => tasks.push("never"), { signal: fx.aborted.signal });
    fx.heldAborted.catch(e => tasks.push("abort " + e.name));
    fx.gzip = new CompressionStream("gzip");
    fx.gzip.expando = "kept";
    fx.inflate = new DecompressionStream("deflate-raw");
  };
  return fx;
})();
