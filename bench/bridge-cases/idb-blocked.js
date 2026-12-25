// Two IndexedDB requests, each on its own database, made in one task while a connection to each database is
// open. A request gets `blocked` when a connection to its own database is still open after versionchange,
// whatever happens to the other request (task e43f88d4). One log line for each request, so that the order of
// the two databases' events does not matter. idb-blocked.html runs this with the native store,
// idb-blocked-bridge.html with the Firefox bridge.
window.__log = [];
const L = (...a) => __log.push(a.map(x => JSON.stringify(x)).join(" "));
const HOLD = 1500;
const P = r => new Promise((resolve, reject) => { r.onsuccess = () => resolve(r.result); r.onerror = () => reject(r.error); });
const upgrade = name => indexedDB.open(name, 2), remove = name => indexedDB.deleteDatabase(name);
async function held(name, closes, order) {
  await P(remove(name));
  const first = indexedDB.open(name, 1);
  first.onupgradeneeded = () => first.result.createObjectStore("s");
  const db = await P(first);
  db.onversionchange = ev => {
    order.push("versionchange " + ev.oldVersion + " " + ev.newVersion);
    if (closes) db.close();
  };
  return db;
}
async function finished(db, request, closes, order) {
  request.onblocked = ev => order.push("blocked " + ev.oldVersion + " " + ev.newVersion);
  request.onupgradeneeded = () => order.push("upgradeneeded");
  if (!closes) setTimeout(() => { order.push("close"); db.close(); }, HOLD);
  const result = await P(request);
  order.push("success");
  if (result) result.close();
}
// each request: [make, whether the open connection closes on versionchange]
async function pair(label, ...requests) {
  const names = requests.map((_, i) => "mrt-blocked-" + label + "-" + i), orders = requests.map(() => []), dbs = [];
  for (let i = 0; i < requests.length; i++) dbs.push(await held(names[i], requests[i][1], orders[i]));
  const made = requests.map(([make], i) => make(names[i]));
  await Promise.all(made.map((r, i) => finished(dbs[i], r, requests[i][1], orders[i])));
  return orders.map((order, i) => [label, i, order.join(", ")]);
}
(async () => {
  const pairs = await Promise.all([
    pair("open-delete", [upgrade, false], [remove, false]),
    pair("delete-open", [remove, false], [upgrade, false]),
    pair("open-open", [upgrade, false], [upgrade, false]),
    pair("delete-delete", [remove, false], [remove, false]),
    pair("first-closes", [upgrade, true], [remove, false]),
    pair("second-closes", [upgrade, false], [remove, true]),
  ]);
  for (const line of pairs.flat()) L(...line);
  L("done");
})().catch(e => L("uncaught", e.name, e.message));
