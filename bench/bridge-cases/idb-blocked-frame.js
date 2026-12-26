// An IndexedDB open or delete whose database another window's connection holds: a same-origin srcdoc frame's,
// made with the frame's own indexedDB. Every connection gets `versionchange`, and the request gets `blocked`
// only when one is still open after those events (task 8df0a99d). One log line for each check, so that the
// order between the checks does not matter. idb-blocked-frame.html runs this with the native store,
// idb-blocked-frame-bridge.html with the Firefox bridge.
window.__log = [];
const L = (...a) => __log.push(a.map(x => JSON.stringify(x)).join(" "));
const HOLD = 1500;
const P = r => new Promise((resolve, reject) => { r.onsuccess = () => resolve(r.result); r.onerror = () => reject(r.error); });
const upgrade = name => indexedDB.open(name, 2), remove = name => indexedDB.deleteDatabase(name);
async function frameWindow() {
  const frame = document.createElement("iframe");
  const loaded = new Promise(resolve => { frame.onload = resolve; });
  frame.srcdoc = "<!doctype html><title>holder</title>";
  document.body.append(frame);
  await loaded;
  return frame.contentWindow;
}
// a connection of window `win`; `closes`: whether it closes on versionchange
async function hold(win, who, name, closes, order) {
  const r = win.indexedDB.open(name, 1);
  r.onupgradeneeded = () => r.result.createObjectStore("s");
  const db = await P(r);
  db.onversionchange = ev => {
    order.push(who + " versionchange " + ev.oldVersion + " " + ev.newVersion);
    if (closes) db.close();
  };
  return db;
}
// `holders`: [who, window, closes on versionchange]
async function check(label, make, ...holders) {
  const name = "mrt-blocked-frame-" + label, order = [], kept = [];
  await P(remove(name));
  for (const [who, win, closes] of holders) {
    const db = await hold(win, who, name, closes, order);
    if (!closes) kept.push(db);
  }
  const request = make(name);
  request.onblocked = ev => order.push("blocked " + ev.oldVersion + " " + ev.newVersion);
  request.onupgradeneeded = () => order.push("upgradeneeded");
  if (kept.length) setTimeout(() => { order.push("close"); for (const db of kept) db.close(); }, HOLD);
  const result = await P(request);
  order.push("success");
  if (result) result.close();
  // (which window's versionchange comes first is not what this checks)
  const first = order.filter(s => s.includes("versionchange")).sort();
  return [label, [...first, ...order.filter(s => !s.includes("versionchange"))].join(", "),
    order.slice(0, first.length).every(s => s.includes("versionchange"))];
}
addEventListener("load", async () => {
  try {
    const one = await frameWindow(), two = await frameWindow();
    const checks = await Promise.all([
      check("open-keeps", upgrade, ["frame", one, false]),
      check("open-closes", upgrade, ["frame", one, true]),
      check("delete-keeps", remove, ["frame", one, false]),
      check("delete-closes", remove, ["frame", one, true]),
      check("page-closes-frame-keeps", upgrade, ["page", window, true], ["frame", one, false]),
      check("page-keeps-frame-closes", upgrade, ["page", window, false], ["frame", one, true]),
      check("both-close", remove, ["page", window, true], ["frame", one, true]),
      check("two-frames", upgrade, ["one", one, true], ["two", two, false]),
      check("frame-asks", name => one.indexedDB.open(name, 2), ["page", window, false], ["two", two, true]),
    ]);
    for (const line of checks) L(...line);
    // a removed frame's connection closes with its window and blocks nothing
    const gone = await frameWindow(), order = [];
    await P(remove("mrt-blocked-frame-gone"));
    await hold(gone, "gone", "mrt-blocked-frame-gone", false, order);
    gone.frameElement.remove();
    await new Promise(resolve => setTimeout(resolve, 300));
    const request = upgrade("mrt-blocked-frame-gone");
    request.onblocked = () => order.push("blocked");
    (await P(request)).close();
    L("removed-frame", order.join(", "));
    L("done");
  } catch (e) { L("uncaught", e.name, e.message); }
});
