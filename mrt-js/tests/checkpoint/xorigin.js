// The other-origin frames fixture (task 64af4): a bridge page at http://localhost:8000 with two frames
// whose windows run in this runtime in compartments of their own, made by script once the page's
// document loaded.
//
// - #alpha (name "alpha"): http://localhost:8001/alpha.html, of the page's site and another origin (a
//   frameContext window, SPEC decision 19). Its script keeps a counter and a list of what it was sent,
//   holds its parent's cross-origin view, and answers each message with the next count
// - #opaque: a data: URL document, an opaque origin, whose script keeps a list too and answers
// The page holds each frame's cross-origin view (twice for alpha: contentWindow and by name), an object
// that the views must not reach, and the replies it got. `xorigin.ask(n)` posts n to both frames.
globalThis.xorigin = (() => {
  const log = [];
  const alpha = document.createElement("iframe");
  alpha.id = "alpha";
  alpha.name = "alpha";
  alpha.src = "http://localhost:8001/alpha.html";
  document.body.append(alpha);
  const opaque = document.createElement("iframe");
  opaque.id = "opaque";
  opaque.src = "data:text/html,<p>opaque</p><script>var seen = [];" +
    " addEventListener('message', e => { seen.push(e.data); e.source.postMessage('opaque:' + seen.join(','), '*'); });<\/script>";
  document.body.append(opaque);
  addEventListener("message", e => {
    if (e.source === fixture.alpha) log.push("from alpha " + e.data + " " + e.origin);
    else if (e.source === fixture.opaque) log.push("from opaque " + e.data + " " + e.origin);
    else log.push("from ? " + e.data);
  });
  const fixture = { log, secret: { kept: true } };
  // once both frames loaded: hold their views
  fixture.arm = () => {
    fixture.alpha = alpha.contentWindow;
    fixture.byName = window.alpha;
    fixture.opaque = opaque.contentWindow;
    fixture.views = [fixture.alpha, fixture.opaque];
  };
  fixture.ask = n => {
    fixture.alpha.postMessage(n, "http://localhost:8001");
    fixture.opaque.postMessage(n, "*");
  };
  // what a check expects of the views: identity, origin checks, named access
  fixture.check = () => {
    const fail = what => { throw new Error("xorigin: " + what); };
    if (alpha.contentWindow !== fixture.alpha || window.alpha !== fixture.alpha || fixture.byName !== fixture.alpha) fail("alpha identity");
    if (opaque.contentWindow !== fixture.opaque || fixture.views[1] !== fixture.opaque) fail("opaque identity");
    if (fixture.alpha === window || fixture.alpha.window !== fixture.alpha || fixture.alpha.parent !== window) fail("alpha's own view");
    if (fixture.alpha.closed || fixture.opaque.closed || frames.length !== 2 || frames[0] !== fixture.alpha) fail("frames");
    for (const [name, win] of [["alpha", fixture.alpha], ["opaque", fixture.opaque]]) {
      let threw = null;
      try { win.document; } catch (e) { threw = e.name; }
      if (threw !== "SecurityError") fail(name + ".document: " + threw);
    }
    if (alpha.contentDocument !== null || opaque.contentDocument !== null) fail("contentDocument");
  };
  return fixture;
})();
