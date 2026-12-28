// The cases of xhr-content-type.html, which runs them in the page and, as this worker, in a worker: the content-type
// that the server gets for each kind of body. `log` gets one line per case.
self.xhrContentTypeCases = async (log, server) => {
  const url = `${server}/h?acao=*&acam=*&acah=content-type`;
  // Not here, as the runtime differs: a Blob that has a type (B728), and URLSearchParams or a form with GET (B729).
  const form = new FormData(); form.append("a", "1");
  const bodies = { "no body": null, string: "ab", "empty string": "", number: 5, params: new URLSearchParams("a=1"), "empty params": new URLSearchParams(),
    form, "blob without a type": new Blob(["ab"]), buffer: new ArrayBuffer(2), view: new Uint8Array([49, 50]) };
  // (a form's boundary ends in random digits)
  const show = text => { const o = JSON.parse(text); return `${o["content-type"] ?? "none"}`.replace(/(boundary=----geckoformboundary)[0-9a-f]+$/, "$1..."); };
  const send = (method, body, type, async) => new Promise(resolve => {
    const x = new XMLHttpRequest();
    x.open(method, url, async);
    if (type !== undefined) x.setRequestHeader("content-type", type);
    const done = () => { try { resolve(show(x.responseText)); } catch (e) { resolve(`status ${x.status}, ${e.name}`); } };
    if (async) { x.onloadend = done; setTimeout(resolve, 2000, "no loadend"); }
    try { x.send(body); } catch (e) { resolve("throws " + e.name); }
    if (!async) done();
  });
  for (const [name, body] of Object.entries(bodies)) {
    log.push(`POST ${name}: ${await send("POST", body, undefined, true)}`);
    if (!/params|form/.test(name)) log.push(`GET ${name}: ${await send("GET", body, undefined, true)}`);
    log.push(`sync POST ${name}: ${await send("POST", body, undefined, false)}`);
    for (const type of ["A/B;Charset=UTF-8", "text/plain"]) log.push(`POST ${name} as ${type}: ${await send("POST", body, type, true)}`);
    // (fetch, which hands on no Blob in a worker)
    log.push(`fetch ${name}: ${await fetch(url, { method: "POST", body }).then(r => r.text()).then(show, e => "rejects " + e.name)}`);
  }
};
if (typeof document === "undefined") self.onmessage = async e => {
  const log = { push: line => postMessage(line) };
  try { await xhrContentTypeCases(log, e.data); } catch (err) { log.push("failed: " + err); }
  postMessage(null);
};
