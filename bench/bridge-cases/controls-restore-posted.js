// The frames of controls-restore-posted.html.in: each answers its embedder's "show" and "set" with
// lines for itself and for the frame in it, and posts into that frame at "move".
addEventListener("unload", () => {});
const shortened = url => url.replace(/^http:\/\/([^:/]*):\d+\/(controls-restore-)?/, (all, host) => `${host} `);
const ask = (win, data) => new Promise(done => {
  const { port1, port2 } = new MessageChannel();
  port1.onmessage = e => done(e.data);
  win.postMessage(data, "*", [port2]);
  setTimeout(() => done(["no answer"]), 2000);
});
onmessage = async e => {
  const { what, value } = e.data, t = document.getElementById("t"), inner = document.getElementById("in");
  if (what === "set") t.value = value;
  if (what === "move") await new Promise(done => { inner.onload = done; document.getElementById("f").submit(); });
  const lines = [`${shortened(location.href)}, from ${shortened(document.referrer)}, ${document.title}, ${t.value}`];
  if (inner) for (const line of await ask(inner.contentWindow, { what: what === "move" ? "show" : what, value: `${value} in` })) lines.push(`in: ${line}`);
  e.ports[0].postMessage(lines);
};
