// What xsite-far-windows.html, xsite-view-frames.html and their frames share: each looks at windows two and more steps away, and posts to them.
const result = f => { try { return String(f()); } catch (e) { return e.name; } };
function add(name, src, sandboxed) {
  const frame = document.createElement("iframe");
  frame.name = name;
  if (sandboxed) frame.sandbox = "allow-scripts";
  frame.src = src;
  const loaded = new Promise(resolve => { frame.onload = resolve; });
  document.body.append(frame);
  return loaded.then(() => frame);
}
// The frames below window `win`, called `path`: for each its place, its own frames, and what another origin may read.
function walk(lines, path, win) {
  const length = win.length, own = result(() => typeof win.document) === "object";
  lines.push(`${path} length ${length} ${result(() => win.frames.length)}`);
  for (let i = 0; i < length; i++) {
    const here = `${path}[${i}]`, frame = win[i];
    // (a frame of this window's own origin gives its document; its own parent and top, and the top
    // of its frames, are the gap a051de8d, B389)
    const mine = result(() => typeof frame.document) === "object";
    lines.push(`${here} ${mine ? "mine" : "document " + result(() => frame.document)}`);
    lines.push(`${here} same object ${win[i] === frame} ${win.frames[String(i)] === frame}, in ${i in win}, closed ${frame.closed}`);
    if (!mine) lines.push(`${here} parent ${frame.parent === win}${own ? "" : ", top " + (frame.top === top)}, self ${frame.self === frame && frame.window === frame}`);
    walk(lines, here, frame);
  }
  lines.push(`${path} past the end ${result(() => win[length])} ${result(() => length in win)}`);
  for (const name of ["leaf", "near", "tip", "late", "renamed", "nosuch"]) {
    lines.push(`${path}.${name} ` + result(() => { const w = win[name]; for (let i = 0; i < length; i++) if (w === win[i]) return i; return typeof w; }) + " " + result(() => name in win));
  }
}
// Posts to window `win`, called `path`, first with a wrong targetOrigin, and gives its answer
let waiting = null, asked = 0;
async function ask(lines, path, win, origin) {
  const id = ++asked;
  waiting = { id, win, ...Promise.withResolvers() };
  const timer = setTimeout(() => waiting.resolve("no answer"), 3000);
  win.postMessage({ ask: id, wrong: true }, "http://elsewhere.test");
  win.postMessage({ ask: id, wrong: true });
  win.postMessage({ ask: id }, origin);
  lines.push(`${path} ${await waiting.promise}`);
  clearTimeout(timer);
}
const place = location.origin.replace(/:\d+$/, "");
addEventListener("message", ev => {
  if (ev.data.ask) {
    const { ask, wrong } = ev.data;
    ev.source.postMessage({ answer: ask, wrong, who: name, from: ev.origin.replace(/:\d+$/, ""), up: ev.source === parent, frames: result(() => ev.source.length) }, "*");
  } else if (ev.data.answer && waiting && waiting.id === ev.data.answer) {
    const { wrong, who, from, up, frames } = ev.data;
    waiting.resolve(`${wrong ? "wrong origin " : ""}answers as ${who} at ${ev.origin.replace(/:\d+$/, "")}, same object ${ev.source === waiting.win}; it saw ${from}, its parent ${up}, with ${frames} frames`);
  }
});
