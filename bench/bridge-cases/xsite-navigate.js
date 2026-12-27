// What xsite-navigate.html and its frames share.
//
// A frame is described by { name, host, sandboxed, frames }. Its document gets that in its URL, with its
// path from the page and the step that loaded it (0: its element).
const frameURL = (frame, path, step) => `http://${frame.host}/xsite-navigate-child.html?frame=${encodeURIComponent(JSON.stringify({ ...frame, path, step }))}`;
async function addFrames(frames, path) {
  for (const frame of frames) {
    const element = document.createElement("iframe"), here = [...path, frame.name];
    element.name = frame.name;
    if (frame.sandboxed) element.sandbox = "allow-scripts";
    element.src = frameURL(frame, here, 0);
    const loaded = new Promise(resolve => {
      addEventListener("message", function listen(ev) {
        if (ev.data.up !== "loaded" || ev.data.path.join() !== here.join()) return;
        removeEventListener("message", listen);
        resolve();
      });
    });
    document.body.append(element);
    await loaded;
  }
}
// Sets the location of the window that `target` leads to from this one, in the way `how`
function navigate({ target, how, url }) {
  try {
    const win = target.split(".").reduce((at, name) => at[name], window);
    if (how === "href") win.location.href = url;
    else if (how === "location") win.location = url;
    else if (how === "javascript") win.location.href = "javascript:void 0";
    else win.location.replace(url);
    return "gives nothing";
  } catch (e) { return `${e.name} ${e.code} ${e instanceof DOMException ? "mine" : "not mine"}`; }
}
