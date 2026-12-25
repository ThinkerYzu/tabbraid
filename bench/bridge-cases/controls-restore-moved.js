// The frames of controls-restore-moved.html.in: each answers its embedder's "show" and "set" with
// lines for itself and for the frame in it, moves the frame in it at "move", and gives its history
// entry a state at "state" (B527): the lines tell the one it had as its scripts started, and now.
addEventListener("unload", () => {});
const stateText = s => (s === null ? "null" : `${s.name} ${s.map instanceof Map && s.map.get("self") === s}`);
const newState = name => { const s = { name, map: new Map() }; s.map.set("self", s); return s; };
const firstState = stateText(history.state);
const shortened = url => url.replace(/^http:\/\/([^:/]*):\d+\/(controls-restore-)?/, (all, host) => `${host} `);
const ask = (win, data) => new Promise(done => {
  const { port1, port2 } = new MessageChannel();
  port1.onmessage = e => done(e.data);
  win.postMessage(data, "*", [port2]);
});
onmessage = async e => {
  const { what, value } = e.data, t = document.getElementById("t"), inner = document.getElementById("in");
  if (what === "set") t.value = value;
  if (what === "state") history.replaceState(newState(value), "");
  if (what === "move") await new Promise(done => { inner.onload = done; inner.contentWindow.location.href = "controls-restore-moved-frame.html?in1"; });
  const lines = [`${shortened(location.href)}, from ${shortened(document.referrer)}, ${t.value}, state ${firstState}, ${stateText(history.state)}`];
  if (inner) for (const line of await ask(inner.contentWindow, { what: what === "move" ? "show" : what, value: `${value} in` })) lines.push(`in: ${line}`);
  e.ports[0].postMessage(lines);
};
