// A removed frame of another site, the only one of its site, holds an IndexedDB connection: the connection
// closes with it, and a new frame of that site can upgrade and delete the database (task a3732feb). In the
// first round the frame's connection is idle, in the second it has a transaction that never ends by itself.
// idb-removed-frame.html runs this with the native store, idb-removed-frame-bridge.html with the Firefox bridge.
window.__log = [];
const child = `http://127.0.0.1:${location.port}/idb-removed-frame-child.html`;
const add = does => {
  const frame = document.createElement("iframe");
  frame.src = child + "?" + does;
  document.body.append(frame);
  return new Promise(resolve => addEventListener("message", function told(ev) {
    if (ev.source !== frame.contentWindow) return;
    removeEventListener("message", told);
    resolve([frame, ev.data]);
  }));
};
addEventListener("load", async () => {
  for (const holds of ["idle", "busy"]) {
    const [holder, held] = await add(holds);
    __log.push(holds + ": " + held);
    holder.remove();
    const [asker, seen] = await add("ask");
    __log.push(holds + " removed: " + seen);
    asker.remove();
  }
  __log.push("done");
});
