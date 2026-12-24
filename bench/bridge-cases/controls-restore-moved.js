// The frames of controls-restore-moved.html.in: each answers its embedder's "show" and "set" with
// lines for itself and for the frame in it, and moves the frame in it at "move".
addEventListener("unload", () => {});
const shortened = url => url.replace(/^http:\/\/([^:/]*):\d+\/(controls-restore-)?/, (all, host) => `${host} `);
const ask = (win, data) => new Promise(done => {
  const { port1, port2 } = new MessageChannel();
  port1.onmessage = e => done(e.data);
  win.postMessage(data, "*", [port2]);
});
onmessage = async e => {
  const { what, value } = e.data, t = document.getElementById("t"), inner = document.getElementById("in");
  if (what === "set") t.value = value;
  if (what === "move") await new Promise(done => { inner.onload = done; inner.contentWindow.location.href = "controls-restore-moved-frame.html?in1"; });
  const lines = [`${shortened(location.href)}, from ${shortened(document.referrer)}, ${t.value}`];
  if (inner) for (const line of await ask(inner.contentWindow, { what: what === "move" ? "show" : what, value: `${value} in` })) lines.push(`in: ${line}`);
  e.ports[0].postMessage(lines);
};
