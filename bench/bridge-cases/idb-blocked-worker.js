// The worker of idb-blocked-worker.html: holds a connection, or makes the request, as its page asks
const P = r => new Promise((resolve, reject) => { r.onsuccess = () => resolve(r.result); r.onerror = () => reject(r.error); });
onmessage = async ({ data: { op, name, closes } }) => {
  if (op === "hold") {
    const r = indexedDB.open(name, 1);
    r.onupgradeneeded = () => r.result.createObjectStore("s");
    const db = await P(r);
    db.onversionchange = () => { postMessage({ name, event: "worker versionchange" }); if (closes) db.close(); };
    if (!closes) setTimeout(() => db.close(), 2500);
    postMessage({ name, event: "held" });
  } else {
    const r = indexedDB.open(name, 2);
    r.onblocked = () => postMessage({ name, event: "blocked" });
    const db = await P(r);
    db.close();
    postMessage({ name, event: "success" });
  }
};
