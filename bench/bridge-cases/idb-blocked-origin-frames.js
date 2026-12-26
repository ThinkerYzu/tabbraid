// An IndexedDB open or delete whose database is held by a connection of another frame of the same origin,
// where that origin is not the page's: on the Firefox bridge, each such frame has an <iframe> of its own in
// the bridge tab (task bf66fcf2). Three frames for each of two origins, one of the page's site and one of
// another site: the first asks, the others hold connections (idb-blocked-origin-frames-child.html). The
// first calls its siblings' functions in the one group, and reaches them with storage events in the other.
// idb-blocked-origin-frames.html runs this with the native store, idb-blocked-origin-frames-bridge.html with
// the Firefox bridge.
//
// In the native store, the connection of a removed frame of another site stays open (found in task
// bf66fcf2), so that one check runs on the bridge only.
window.__log = [];
const bridge = location.pathname.endsWith("-bridge.html");
const groups = {
  origin: `http://localhost:${new URLSearchParams(location.search).get("other")}`,
  site: `http://127.0.0.1:${location.port}`,
};
const names = ["asks", "one", "two"], frames = {}, lines = [];
let finished = 0;
addEventListener("message", ev => {
  const group = Object.keys(groups).find(g => groups[g] === ev.origin);
  if (ev.data.remove) frames[group][2].remove();
  else lines.push(...ev.data.lines.map(line => group + " " + line));
  if (ev.data.lines && ++finished === 2) __log.push(...lines.sort(), "done");
});
addEventListener("load", async () => {
  const loads = [];
  for (const group in groups) {
    frames[group] = [0, 1, 2].map(() => {
      const frame = document.createElement("iframe");
      loads.push(new Promise(resolve => { frame.onload = resolve; }));
      frame.src = groups[group] + "/idb-blocked-origin-frames-child.html";
      document.body.append(frame);
      return frame;
    });
  }
  await Promise.all(loads);
  for (const group in groups) {
    const at = [...document.querySelectorAll("iframe")].indexOf(frames[group][0]);
    frames[group].forEach((frame, i) => frame.contentWindow.postMessage({ me: names[i], removes: bridge || group === "origin",
      siblings: group === "origin" ? { one: at + 1, two: at + 2 } : null }, "*"));
  }
});
