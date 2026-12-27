// A frame of the page's origin that gets another document: the IndexedDB connections of the old document close,
// its transactions abort, and its opens and deletes that still wait are dropped (task fe80fa6f). One log line
// for each check. idb-navigated-frame.html runs this with the native store, idb-navigated-frame-bridge.html with
// the Firefox bridge.
window.__log = [];
const L = (...a) => __log.push(a.map(x => (typeof x === "string" ? x : JSON.stringify(x))).join(" | "));
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
const P = r => new Promise((resolve, reject) => { r.onsuccess = () => resolve(r.result); r.onerror = () => reject(r.error); });
// (an answer without content, from ws_echo.py)
const NO_CONTENT = `http://localhost:${new URLSearchParams(location.search).get("ws")}/h?acao=*&id=none&status=204`;
const NEXT = "<!doctype html><title>next</title>";
// what a request does, in `seen`
function watch(request, seen, what = "") {
  for (const type of ["blocked", "upgradeneeded", "success", "error"]) request.addEventListener(type, () => seen.push(what + type));
  return request;
}
// a connection of window `win` that stays open on versionchange, its database new
async function hold(win, name, seen) {
  await P(indexedDB.deleteDatabase(name));
  const request = win.indexedDB.open(name, 1);
  request.onupgradeneeded = () => request.result.createObjectStore("s");
  const db = await P(request);
  for (const type of ["versionchange", "close", "abort"]) db.addEventListener(type, () => seen.push("connection " + type));
  return db;
}
async function addFrame(html = "<!doctype html><title>first</title>") {
  const frame = document.createElement("iframe");
  const loaded = html === null ? null : new Promise(resolve => { frame.onload = resolve; });
  if (html !== null) frame.srcdoc = html;
  document.body.append(frame);
  await loaded;
  return frame;
}
const navigate = (frame, go = () => { frame.srcdoc = NEXT; }) => new Promise(resolve => { frame.onload = resolve; go(); });
// what the page's own open of version `version` does within 2.5 s; its connection closes
async function reopen(name, version) {
  const seen = [], request = watch(indexedDB.open(name, version), seen);
  request.addEventListener("upgradeneeded", ev => seen.push("from " + ev.oldVersion));
  await Promise.race([P(request).then(db => db.close(), () => {}), wait(2500)]);
  return seen.join(", ") || "nothing";
}
const attempt = f => { try { f(); return "no exception"; } catch (e) { return e.name; } };

const checks = {
  // the page keeps the connection that the frame's request waits for, and closes it after the navigation
  async "waiting open"(name) {
    const old = [], db = await hold(window, name, []), frame = await addFrame();
    watch(frame.contentWindow.indexedDB.open(name, 2), old);
    await wait(600);
    await navigate(frame);
    old.push("navigated");
    await wait(600);
    db.close();
    await wait(600);
    return [old.join(", "), await reopen(name, 3)];
  },
  async "waiting delete"(name) {
    const old = [], db = await hold(window, name, []), frame = await addFrame();
    watch(frame.contentWindow.indexedDB.deleteDatabase(name), old);
    await wait(600);
    await navigate(frame);
    old.push("navigated");
    await wait(600);
    db.close();
    await wait(600);
    return [old.join(", "), await reopen(name, 3)];
  },
  // (a removed frame's delete goes on likewise)
  async "waiting delete, removed"(name) {
    const db = await hold(window, name, []), frame = await addFrame();
    frame.contentWindow.indexedDB.deleteDatabase(name);
    await wait(600);
    frame.remove();
    await wait(300);
    db.close();
    await wait(600);
    return [await reopen(name, 3)];
  },
  async "waiting open, removed"(name) {
    const db = await hold(window, name, []), frame = await addFrame();
    frame.contentWindow.indexedDB.open(name, 2);
    await wait(600);
    frame.remove();
    await wait(300);
    db.close();
    await wait(600);
    return [await reopen(name, 3)];
  },
  // the page's request waits for the frame's connection already
  async "waited for"(name) {
    const old = [], seen = [], frame = await addFrame();
    await hold(frame.contentWindow, name, old);
    const opened = P(watch(indexedDB.open(name, 2), seen));
    await wait(600);
    seen.push("navigate");
    await navigate(frame);
    await Promise.race([opened.then(db => db.close()), wait(2500)]);
    return [old.join(", "), seen.join(", ")];
  },
  async "open connection"(name) {
    const old = [], frame = await addFrame();
    await hold(frame.contentWindow, name, old);
    await navigate(frame);
    return [old.join(", "), await reopen(name, 5)];
  },
  async "location"(name) {
    const old = [], frame = await addFrame();
    await hold(frame.contentWindow, name, old);
    await navigate(frame, () => { frame.contentWindow.location.href = "idb-navigated-frame-child.html?idle"; });
    return [old.join(", "), await reopen(name, 5)];
  },
  // made in the window of the frame's initial about:blank
  async "initial document"(name) {
    const old = [], frame = await addFrame(null);
    await hold(frame.contentWindow, name, old);
    await navigate(frame);
    return [old.join(", "), await reopen(name, 5)];
  },
  async "transaction"(name) {
    const old = [], frame = await addFrame();
    const db = await hold(frame.contentWindow, name, old);
    const tx = db.transaction("s", "readwrite"), store = tx.objectStore("s");
    for (const type of ["complete", "abort", "error"]) tx.addEventListener(type, () => old.push("transaction " + type));
    let puts = 0;
    await new Promise(resolve => {
      (function put() { store.put("old", 1).onsuccess = () => { if (++puts === 3) resolve(); put(); }; })();
    });
    await navigate(frame);
    const before = puts;
    const seen = await reopen(name, 5), left = await P(indexedDB.open(name)), count = await P(left.transaction("s").objectStore("s").count());
    left.close();
    return [old.join(", "), puts === before ? "its requests ended" : "its requests go on", seen, count + " records"];
  },
  // the frame's next document uses the same database, while the page still has the old one's objects
  async "next document"(name) {
    const old = [], frame = await addFrame();
    const db = await hold(frame.contentWindow, name, old), tx = db.transaction("s", "readwrite");
    tx.objectStore("s").put("old", 1);
    await new Promise(resolve => { tx.oncomplete = resolve; });
    const told = new Promise(resolve => { window.told = resolve; });
    await navigate(frame, () => { frame.srcdoc = `<script>
      const seen = [], request = indexedDB.open("${name}", 2);
      for (const type of ["blocked", "upgradeneeded"]) request.addEventListener(type, () => seen.push(type));
      request.onsuccess = () => {
        const db = request.result, get = db.transaction("s").objectStore("s").get(1);
        get.onsuccess = () => parent.told([seen.join(", "), get.result, db]);
      };
    </scr` + "ipt>"; });
    const [seen, value, next] = await Promise.race([told, wait(2500).then(() => ["not opened"])]);
    const objects = [attempt(() => db.transaction("s")), attempt(() => tx.objectStore("s")), attempt(() => tx.abort()), attempt(() => db.close())];
    return [old.join(", "), seen, value, objects.join(", "), "the next document's connection: " + (next ? attempt(() => next.transaction("s")) : "none")];
  },
  // the document stays: so do its connections
  async "no content"(name) {
    const old = [], frame = await addFrame();
    const db = await hold(frame.contentWindow, name, old);
    frame.contentWindow.location.href = NO_CONTENT;
    await wait(800);
    return [attempt(() => db.transaction("s")), await reopen(name, 5), old.join(", ")];
  },
  async "fragment"(name) {
    const old = [], frame = await addFrame();
    const db = await hold(frame.contentWindow, name, old);
    frame.contentWindow.location.hash = "part";
    await wait(300);
    return [attempt(() => db.transaction("s")), await reopen(name, 5), old.join(", ")];
  },
  async "document.open"(name) {
    const old = [], frame = await addFrame();
    const db = await hold(frame.contentWindow, name, old);
    frame.contentDocument.open();
    frame.contentDocument.write(NEXT);
    frame.contentDocument.close();
    await wait(300);
    return [attempt(() => db.transaction("s")), await reopen(name, 5), old.join(", ")];
  },
};
// The page gives a frame of another site another document. Run after the others and without their time
// limit: the runtime's clock can pass it while the frame's own runtime starts. Not on the Firefox bridge,
// whose tab runs the scripts of such a frame's document itself, with the same database.
async function anotherSite(name) {
  const child = `http://127.0.0.1:${location.port}/idb-navigated-frame-child.html?`, frame = document.createElement("iframe");
  const heard = what => new Promise(resolve => addEventListener("message", function told(ev) {
    if (ev.source !== frame.contentWindow || !ev.data.startsWith(what)) return;
    removeEventListener("message", told);
    resolve(ev.data);
  }));
  const held = heard("connected");
  frame.src = child + "hold-" + name;
  document.body.append(frame);
  await held;
  const asked = heard("asked");
  frame.src = child + "ask-" + name;
  return await asked;
}
addEventListener("load", async () => {
  const lines = await Promise.all(Object.entries(checks).map(async ([label, check]) => {
    const late = wait(9000).then(() => ["not finished"]);
    try { return [label, ...await Promise.race([check("mrt-navigated-" + label), late])]; } catch (e) { return [label, "uncaught", e.name, e.message]; }
  }));
  for (const line of lines) L(...line);
  if (!location.pathname.includes("-bridge")) L("another site", await anotherSite("mrt-navigated-another-site"));
  L("done");
});
