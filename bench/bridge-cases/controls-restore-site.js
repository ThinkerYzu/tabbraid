// The frames of controls-restore-sites.html.in: each answers its embedder's "show" and "set" with
// lines for itself and for the frames in it, whatever their sites.
const atStart = document.getElementById("t").value;
addEventListener("unload", () => {});
customElements.define("c-e", class extends HTMLElement {
  static formAssociated = true;
  constructor() { super(); this.i = this.attachInternals(); this.given = "nothing"; }
  formStateRestoreCallback(state) { this.given = state; }
});
const $ = id => document.getElementById(id);
const ask = (win, data) => new Promise(done => {
  const { port1, port2 } = new MessageChannel();
  port1.onmessage = e => done(e.data);
  win.postMessage(data, "*", [port2]);
});
onmessage = async e => {
  const { what, value } = e.data, lines = [], port = e.ports[0];
  if (what === "set") {
    $("t").value = value; $("k").checked = true; $("s").selectedIndex = 1;
    document.querySelector("c-e").i.setFormValue(value);
  }
  lines.push(`${[$("t").value, $("k").checked, $("s").selectedIndex].join()},restored ${document.querySelector("c-e").given}, at its first script ${atStart}`);
  for (const f of document.querySelectorAll("iframe")) {
    for (const line of await ask(f.contentWindow, { what, value: `${value} ${f.id}` })) lines.push(`${f.id}: ${line}`);
  }
  port.postMessage(lines);
};
