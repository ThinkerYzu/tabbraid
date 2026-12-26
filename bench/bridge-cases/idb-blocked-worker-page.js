// An IndexedDB open blocked by the connection of a worker that does nothing else, and a worker's open blocked
// by the page's (task 8df0a99d). idb-blocked-worker.html runs this with the native store,
// idb-blocked-worker-bridge.html with the Firefox bridge.
window.__log = [];
const L = (...a) => __log.push(a.map(x => JSON.stringify(x)).join(" "));
const P = r => new Promise((resolve, reject) => { r.onsuccess = () => resolve(r.result); r.onerror = () => reject(r.error); });
const worker = new Worker("idb-blocked-worker.js"), seen = {}, waits = {};
worker.onmessage = ({ data: { name, event } }) => {
  (seen[name] ||= []).push(event);
  waits[name + " " + event]?.();
};
const until = (name, event) => new Promise(resolve => { waits[name + " " + event] = resolve; });
// the events of the worker and the page come over different ways, so each side's are logged apart
async function pageAsks(name, closes) {
  await P(indexedDB.deleteDatabase(name));
  const held = until(name, "held"), changed = until(name, "worker versionchange"), mine = [];
  worker.postMessage({ op: "hold", name, closes });
  await held;
  const r = indexedDB.open(name, 2);
  r.onblocked = () => mine.push("blocked");
  (await P(r)).close();
  await changed;
  L(name, mine.join(", "), seen[name].join(", "));
}
async function workerAsks(name, closes) {
  await P(indexedDB.deleteDatabase(name));
  const r = indexedDB.open(name, 1), mine = [], ended = until(name, "success");
  r.onupgradeneeded = () => r.result.createObjectStore("s");
  const db = await P(r);
  db.onversionchange = () => { mine.push("versionchange"); if (closes) db.close(); else setTimeout(() => db.close(), 1500); };
  worker.postMessage({ op: "open", name });
  await ended;
  L(name, mine.join(", "), seen[name].join(", "));
}
(async () => {
  await pageAsks("mrt-worker-keeps", false);
  await pageAsks("mrt-worker-closes", true);
  await workerAsks("mrt-page-keeps", false);
  await workerAsks("mrt-page-closes", true);
  L("done");
})().catch(e => L("uncaught", e.name, e.message));
