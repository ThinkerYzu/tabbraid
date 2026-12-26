// The observers fixture's check (task 80601), on the source page and on each restored one, before any
// of the work pending at the save ran: what the observers delivered before (once each), the entries
// and observers the page holds, the idle requests pending. The test then runs the page's tasks (on
// the last page) and calls observersFixture.finish(), and after a size change, resized().
{
  const fx = observersFixture;
  const fail = what => { throw Error("observers fixture: " + what); };
  const delivered = "ro1:one=100,two=50 ro2:three io1:one=true";
  if (fx.seen.join(" ") !== delivered) fail("delivered " + fx.seen.join(" "));
  if (fx.log.length !== 0) fail("ran before its time: " + fx.log.join(" "));
  if (fx.tasks.length !== 0) fail("postTask ran before its time: " + fx.tasks.join(" "));
  if (fx.controller.signal.aborted || fx.aborted.signal.aborted) fail("signals");
  if (!(fx.held instanceof Promise) || !(fx.heldAborted instanceof Promise)) fail("held postTask promises");
  // (called by the test before it runs the page's tasks: one signal aborted, its task with it, and a
  // new user-visible task, which runs after the restored ones of its priority)
  if (!(fx.gzip instanceof CompressionStream) || fx.gzip.expando !== "kept" || !(fx.inflate instanceof DecompressionStream)) {
    fail("compression streams");
  }
  // (the held streams used: fx.gzip's output against a new gzip stream's for the same input, and
  // decompressed; fx.inflate given a new deflate-raw stream's output)
  const pipe = async (stream, bytes) => {
    const writer = stream.writable.getWriter();
    writer.write(bytes);
    writer.close();
    const reader = stream.readable.getReader();
    const out = [];
    for (;;) {
      const { value, done } = await reader.read();
      if (done) return new Uint8Array(out);
      out.push(...value);
    }
  };
  fx.beforeRun = () => {
    const input = new TextEncoder().encode("hello hello hello");
    Promise.all([pipe(fx.gzip, input), pipe(new CompressionStream("gzip"), input)]).then(async ([a, b]) => {
      const back = await pipe(new DecompressionStream("gzip"), a);
      const inflated = await pipe(fx.inflate, await pipe(new CompressionStream("deflate-raw"), input));
      fx.compressed = [a.length > 0 && a.join() === b.join(), new TextDecoder().decode(back), new TextDecoder().decode(inflated)].join("|");
    }, e => { fx.compressed = "error " + e; });
    fx.aborted.abort();
    scheduler.postTask(() => fx.tasks.push("new")).catch(() => fail("new task"));
    return true;
  };
  const { a, b, c, d } = fx.handles;
  if (!(a >= 1 && b === a + 1 && c === a + 2 && d === a + 3)) fail("handles " + [a, b, c, d]);
  // the entries the page kept, with their interfaces' state
  const re = fx.roEntry;
  if (!(re instanceof ResizeObserverEntry) || re.target !== document.getElementById("one") || !(re.contentRect instanceof DOMRectReadOnly) ||
      re.contentRect.width !== 100 || re.contentRect.x !== 5 || re.borderBoxSize[0].inlineSize !== 110 || !Object.isFrozen(re.contentBoxSize) ||
      re.contentBoxSize[0].blockSize !== 20 || re.borderBoxSize !== re.borderBoxSize) {
    fail("ResizeObserverEntry");
  }
  const ie = fx.ioEntry;
  if (!(ie instanceof IntersectionObserverEntry) || ie.target !== document.getElementById("one") || !ie.isIntersecting ||
      ie.intersectionRatio !== 1 || ie.boundingClientRect.width !== 110 || !(ie.rootBounds instanceof DOMRect) || typeof ie.time !== "number") {
    fail("IntersectionObserverEntry");
  }
  // the observers the page holds: their attributes, the cached thresholds, their methods' brand checks
  if (!(fx.ro1 instanceof ResizeObserver) || !(fx.io1 instanceof IntersectionObserver)) fail("observers");
  if (fx.io1.thresholds !== fx.thresholds || fx.thresholds.join() !== "0,1" || fx.io1.rootMargin !== "5px 5px 5px 5px" || fx.io1.root !== null) {
    fail("IntersectionObserver attributes " + fx.io1.rootMargin);
  }
  if (fx.io1.takeRecords().length !== 0) fail("io1 records");
  // (after the tasks ran, called by the test: each idle request ran once, the timed-out one first,
  // the cancelled one never; the far timeout was cancelled with its request; handles go on. The
  // entries queued at the save were delivered once; the observation not looked at yet was.)
  fx.finish = () => {
    if (fx.log.join(" ") !== "d:true:true a:false:true b:false:true") fail("idle callbacks " + fx.log.join(" "));
    const next = requestIdleCallback(() => {});
    cancelIdleCallback(next);
    if (next !== d + 1) fail("next idle handle " + next);
    if (fx.seen.join(" ") !== delivered + " io2:two=true ro3:four") fail("pending deliveries " + fx.seen.join(" "));
    if (fx.tasks.join(" ") !== "abort AbortError ub v1 signal held held then 7 new b caught boom delayed") fail("postTask tasks " + fx.tasks.join(" "));
    if (fx.compressed !== "true|hello hello hello|hello hello hello") fail("compression " + fx.compressed);
    document.getElementById("one").style.width = "120px";
    return true;
  };
  // (after #one's width changed and the page's tasks ran: ro1 reported #one alone, once)
  fx.resized = () => {
    if (fx.seen.join(" ") !== delivered + " io2:two=true ro3:four ro1:one=120") fail("resized " + fx.seen.join(" "));
    if (fx.media.length !== 0) fail("media query list " + fx.media);
    return true;
  };
  // (after the test made the viewport 600px wide)
  fx.narrowed = () => {
    if (fx.media.join() !== "(max-width: 700px)=true") fail("media query list " + fx.media);
    return true;
  };
}
