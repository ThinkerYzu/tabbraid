// The entries of a frame's earlier documents (GAPS B673): frame-history.html and frame-history-more.html, each with
// some of the parts (its script's data-parts), so that both can run at the same time.
//
// Each part has a frame of its own, removed at its end, as its entries then leave the tab's history. After each
// step the log says what the frame's document knows of its history.
(async function () {
  const parts = document.currentScript.dataset.parts.split(", ");
  const log = window.__log = [];
  const query = new URLSearchParams(location.search);
  const origins = { own: location.origin, site: `http://localhost:${query.get("ws2")}` };
  const url = (name, to = "own") => `${origins[to]}/doc/frame-history-child.html?${name}`;
  const wait = ms => new Promise(r => setTimeout(r, ms));
  const show = v => v instanceof Object ? Object.prototype.toString.call(v) : String(v);
  // keys and ids by the names they got in the order they were met
  const names = new Map(), nameOf = (kind, v) => { if (!v) return String(v); if (!names.has(v)) names.set(v, `${kind}${names.size}`); return names.get(v); };
  const tail = u => (u === null ? null : u.replace(origins.site, "SITE").replace(/^.*\/(doc\/)?frame-history(-child|-more)?\.html|^https?:\/\/[^/]*/, m => m.startsWith("SITE") ? "SITE" : "").replace(/ws2=.*/, "top"));
  const entry = e => e && `[${e[0]} ${tail(e[1])} ${nameOf("k", e[2])} ${nameOf("i", e[3])} ${e[4]} ${e[5]}]`;
  // what a document says of itself; its text runs in the frame
  const REPORT = `(() => {
    const read = e => e && [e.index, e.url, e.key, e.id, e.sameDocument, JSON.stringify(e.getState())];
    const a = navigation.activation;
    return JSON.stringify({ entries: navigation.entries().map(read), at: navigation.currentEntry && navigation.currentEntry.index, can: [navigation.canGoBack, navigation.canGoForward],
      activation: a && [a.navigationType, read(a.from), a.entry === navigation.currentEntry], url: location.href, state: JSON.stringify(history.state), length: history.length,
      type: performance.navigation.type, referrer: document.referrer, field: document.getElementById("field") && document.getElementById("field").value });
  })()`;
  let start = 0, frame, loads = 0, foreign = false;
  const run = async text => {
    if (!foreign) return frame.contentWindow.eval(text);
    const said = new Promise(r => addEventListener("message", e => r(e.data.said), { once: true }));
    frame.contentWindow.postMessage(text, "*");
    return Promise.race([said, wait(1000).then(() => "null")]);
  };
  const report = async () => {
    const r = JSON.parse(await run(REPORT));
    return r && `${tail(r.url)} ${r.entries.map(entry).join(" ")} at ${r.at} ${r.can} length ${r.length - start} state ${r.state} type ${r.type}${foreign ? "" : " referrer " + tail(r.referrer)}` +
      `${r.field ? " field " + r.field : ""}\n    activation ${r.activation && [r.activation[0], entry(r.activation[1]), r.activation[2]].join(" ")}`;
  };
  // `loadsWanted`: how many load events of the frame the step waits for; `to`: whether the frame's next document
  // is of another origin
  const step = async (name, act, loadsWanted = 1, to = foreign, counted = true) => {
    const before = loads;
    let failed = "";
    try { await act(); } catch (e) { failed = ` threw ${e.name}`; }
    for (let i = 0; i < 60 && loads - before < loadsWanted; i++) await wait(25);
    await wait(loadsWanted ? 60 : 150);
    foreign = to;
    log.push(`${name}${failed}: loads ${counted ? loads - before : "not counted"} ${await report().catch(e => `no report: ${e.name}`)}`);
  };
  const make = (name, attributes) => step(name, () => {
    frame = Object.assign(document.createElement("iframe"), attributes);
    frame.addEventListener("load", () => loads++);
    document.body.append(frame);
  });
  const part = async (name, f) => {
    if (!parts.includes(name)) return;
    log.push(`---- ${name}`);
    foreign = false;
    try { await f(); } catch (e) { log.push(`failed: ${e.name}: ${e.message}`); }
    frame.remove();
    await wait(50);
    log.push(`length after ${history.length - start}`);
  };
  const win = () => frame.contentWindow;
  const go = to => () => { win().location.href = url(to); };
  // the promises of a traversal: they are of the document that is left
  const told = (what, r) => { for (const p of ["committed", "finished"]) r[p].then(() => log.push(`${what} ${p}`), e => log.push(`${what} ${p} rejected ${e.name}: ${e.message}`)); };
  const watch = (leaving = false) => {
    // (the runtime's next document of the frame can get the same window, with its listeners: they are told apart)
    const w = win(), { document } = w, on = (target, type, f) => target.addEventListener(type, e => { if (w.document === document) f(e); });
    on(w.navigation, "navigate", e => log.push(`navigate ${e.navigationType} ${[e.cancelable, e.canIntercept, e.userInitiated, e.hashChange]} to ${tail(e.destination.url)} ${[e.destination.index, nameOf("k", e.destination.key), nameOf("i", e.destination.id), e.destination.sameDocument]} info ${e.info}`));
    on(w, "pageswap", e => log.push(`pageswap ${e.activation && [e.activation.navigationType, tail(e.activation.entry.url), nameOf("k", e.activation.entry.key), e.activation.entry.index]}`));
    // (Firefox sends another one when a second navigation follows at once)
    if (leaving) on(w, "beforeunload", () => log.push("beforeunload"));
    on(w, "popstate", e => log.push(`popstate ${JSON.stringify(e.state)}`));
    on(w, "hashchange", () => log.push("hashchange"));
  };

  // frames that navigate while the page still loads, which waits for them
  const early = {};
  if (parts.includes("its load and the page's")) for (const [name, act] of [["src", f => { f.src = url("early2"); }], ["link", f => { const l = f.contentDocument.getElementById("link"); l.href = url("early2"); l.click(); }]]) {
    const f = early[name] = Object.assign(document.createElement("iframe"), { src: url("early1") });
    f.addEventListener("load", () => act(f), { once: true });
    document.body.append(f);
  }
  const loaded = new Promise(r => addEventListener("load", r));
  // (its load event comes after the frames' first documents, and the image's)
  document.body.append(Object.assign(new Image(), { src: `${origins.own}/h?delay=700&status=404` }));
  await loaded;
  await wait(300);
  start = history.length;   // (also with the early frames' entries: see "its load and the page's")

  await part("each kind of navigation", async () => {
    await make("src", { src: url("a") });
    win().navigation.updateCurrentEntry({ state: "of a" });
    await step("location", go("b"));
    await step("link", () => { const l = win().document.getElementById("link"); l.href = url("c"); l.click(); });
    await step("form", () => { const f = win().document.getElementById("form"); f.action = url("d"); f.submit(); });
    await step("navigate()", () => { win().navigation.navigate(url("e"), { state: { n: 1 } }); });
    await step("location.replace", () => { win().location.replace(url("f")); });
    await step("reload", () => { win().location.reload(); });
    await step("navigate() replace", () => { win().navigation.navigate(url("g"), { history: "replace", state: 2 }); });
    await step("reload after navigate()", () => { win().location.reload(); });
    await step("the same URL", () => { win().location.href = win().location.href; });
    await step("a new src", () => { frame.src = url("h"); });
    await step("srcdoc", () => { frame.srcdoc = "<p>srcdoc"; });
    await step("no srcdoc", () => { frame.removeAttribute("srcdoc"); });
    await step("src javascript:", () => { frame.src = "javascript:'<p>text'"; });
    await step("location javascript:", () => { win().location.href = "javascript:'<p>more'"; });
    await step("back from the text", () => { win().history.back(); });
  });

  await part("traversals", async () => {
    await make("src", { src: url("a") });
    win().history.replaceState({ of: "a" }, "");
    win().document.getElementById("field").value = "typed";
    await step("b", go("b"));
    await step("c", go("c"));
    watch();
    await step("history.back", () => { win().history.back(); });
    watch();
    await step("navigation.back", () => { told("back", win().navigation.back({ info: 5 })); });
    watch();
    await step("navigation.back at the start", () => { told("back", win().navigation.back()); }, 0);
    await step("history.back at the start", () => { win().history.go(-9); }, 0);
    await step("go(2)", () => { win().history.go(2); });
    watch();
    await step("traverseTo", () => { told("traverseTo", win().navigation.traverseTo(win().navigation.entries()[0].key)); });
    await step("forward", () => { told("forward", win().navigation.forward()); });
    await step("reload in the middle", () => { win().location.reload(); });
    await step("back after the reload", () => { win().history.back(); });
    await step("forward again", () => { win().history.forward(); });
    await step("a new document drops what follows", go("d"));
    await step("back from it", () => { win().history.back(); });
    await step("replace in the middle", () => { win().location.replace(url("r")); });
    await step("back from the replaced", () => { win().history.back(); });
    await step("back twice at once", async () => { await go("e")(); await wait(300); await go("f")(); await wait(300); win().history.back(); win().history.back(); }, 4);
  });

  await part("entries within a document", async () => {
    await make("src", { src: url("a") });
    win().history.pushState({ pushed: 1 }, "", "?pushed");
    win().location.hash = "part";
    await step("pushed", () => {}, 0);
    await step("b", go("frag"));
    await step("a fragment", () => { win().location.hash = "part"; }, 0);
    await step("back within", () => { win().history.back(); }, 0);
    await step("back to the fragment of another", () => { win().history.back(); });
    watch();
    await step("back within the document again", () => { win().history.back(); }, 0);
    await step("forward over the end", () => { win().history.go(2); });
    await step("back over an entry", () => { win().history.go(-2); });
    watch();
    await step("pushState drops the later documents", () => { win().history.pushState("p", "", "?again"); }, 0);
  });

  await part("stopped", async () => {
    await make("src", { src: url("a") });
    await step("b", go("b"));
    watch(true);
    await step("beforeunload", () => { told("back", win().navigation.back()); });
    await step("b again", () => { win().history.forward(); });
    await step("204", () => { win().location.href = "/frame?status=204"; }, 0);
    await step("back after the 204", () => { win().history.back(); });
    watch();
    await step("a prevented navigate event", () => { win().navigation.addEventListener("navigate", e => e.preventDefault()); told("forward", win().navigation.forward()); });
    await step("two calls", () => { told("one", win().navigation.back()); });
    watch();
    await step("another navigation follows", () => { win().history.forward(); win().location.href = url("x"); });
    watch();
    await step("a traversal follows", () => { win().location.href = url("y"); told("back", win().navigation.back()); });
    await step("detached", async () => { told("forward", win().navigation.forward()); frame.remove(); await wait(100); document.body.append(frame); });
  });

  await part("other documents", async () => {
    await make("srcdoc", { srcdoc: "<p>srcdoc" });
    await step("a", go("a"));
    await step("back to srcdoc", () => { win().history.back(); });
    log.push(`text ${win().document.body.textContent.trim()}`);
    const text = () => log.push(`text ${win().document.body.textContent.trim()}`);
    await step("another srcdoc", () => { frame.srcdoc = "<p>second"; });
    await step("a2", go("a2"));
    await step("a third srcdoc", () => { frame.srcdoc = "<p>third"; });
    await step("back to the second", () => { win().history.go(-2); });
    text();
    await step("to the third", () => { win().history.go(2); });
    text();
    frame.src = url("a3");
    await step("no srcdoc", () => { frame.removeAttribute("srcdoc"); });
    await step("back to the third", () => { win().history.back(); });
    text();
    // (not to a data: document and back: Firefox 162's content process crashes)
    await step("about:blank", () => { win().location.href = "about:blank"; });
    await step("b", go("b"));
    await step("back to about:blank", () => { win().history.back(); });
    await step("forward from about:blank", () => { win().history.forward(); });
    await step("POST", () => { const f = win().document.getElementById("form"); f.method = "post"; f.action = "/frame?answer"; f.submit(); });
    await step("c", go("c"));
    // (not back to the answer itself: headless Firefox asks whether to send the form again, and waits)
    await step("back over the answer", () => { win().history.go(-2); });
  });

  await part("another origin", async () => {
    await make("src", { src: url("a") });
    await step("b", go("b"));
    await step("site", () => { win().location.href = url("s", "site"); }, 1, true);
    await step("c", () => { frame.src = url("c"); }, 1, false);
    await step("d", go("d"));
    await step("back over the site", () => { win().history.go(-3); });
    await step("back within its side", () => { win().history.back(); });
    await step("to the site", () => { win().history.go(2); }, 1, true);
    await step("a new src", () => { frame.src = url("e"); }, 1, false);
    await step("back to the site", () => { win().history.back(); }, 1, true);
  });

  await part("replaced by another origin", async () => {
    await make("src", { src: url("a") });
    // (when an entry of the site comes before, Firefox leaves it out of the new document's entries)
    await step("the site", () => { win().location.replace(url("s", "site")); }, 1, true);
  });

  await part("fields", async () => {
    // (the server's documents have no-store, which keeps no fields)
    await make("srcdoc", { srcdoc: "<input id=field><input id=other>" });
    win().document.getElementById("field").value = "typed";
    await step("a", go("a"));
    win().document.getElementById("field").value = "typed in a";
    await step("back", () => { win().history.back(); });
    await step("forward", () => { win().history.forward(); });
  });

  await part("its load and the page's", async () => {
    // (these two were loaded and navigated while the page still loaded; Firefox's history.length counts both)
    start = NaN;
    for (const [name, f] of Object.entries(early)) { frame = f; await step(`while the page loads: ${name}`, () => {}, 0); }
    for (const f of Object.values(early)) f.remove();
    await wait(50);
    start = history.length;
    await make("two navigations", { src: url("a"), onload: null });
    await step("in the load event", () => { frame.addEventListener("load", () => { win().location.href = url("c"); }, { once: true }); win().location.href = url("b"); }, 2);
    await step("a script's", () => { frame.addEventListener("load", () => {}, { once: true }); frame.srcdoc = `<script>location.href = ${JSON.stringify(url("d"))}</script>`; }, 1, false, false);   // (Firefox fires none for the first document)
    await step("src in the load event", () => { frame.addEventListener("load", () => { frame.src = url("h"); }, { once: true }); frame.removeAttribute("srcdoc"); frame.src = url("g"); }, 2);
    await step("a link in the load event", () => { frame.addEventListener("load", () => { const l = win().document.getElementById("link"); l.href = url("j"); l.click(); }, { once: true }); frame.src = url("i"); }, 2);
    await step("src before the load", async () => { frame.srcdoc = `<img src="${origins.own}/h?delay=700&status=404">`; await wait(250); frame.removeAttribute("srcdoc"); frame.src = url("l"); });
    await step("src twice", () => { frame.src = url("e"); frame.src = url("f"); });
    await step("the same src", () => { frame.src = url("f"); });
    await step("a link to the same URL", () => { const l = win().document.getElementById("link"); l.href = url("f"); l.click(); });
  });
  log.push("done");
})();
