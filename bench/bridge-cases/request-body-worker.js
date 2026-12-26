// The cases of request-body.html, which runs them in the page and, as this worker, in a worker. `log` gets one
// line per case.
self.requestBodyCases = async log => {
  const error = e => (e instanceof Error || e instanceof DOMException ? `${e.name}: ${e.message}` : String(e));
  const sync = f => { try { return f(); } catch (e) { return "throws " + error(e); } };
  // (a promise that never settles is "waits")
  const attempt = async f => {
    try { return await Promise.race([f(), new Promise(r => setTimeout(r, 1500, "waits"))]); } catch (e) { return "rejects " + error(e); }
  };
  const settle = () => new Promise(r => setTimeout(r, 100));
  const URL_ = "about:blank", bytes = s => new TextEncoder().encode(s);
  const stream = (...chunks) => new ReadableStream({ start(c) { for (const x of chunks) c.enqueue(typeof x === "string" ? bytes(x) : x); c.close(); } });
  const post = (body, more) => new Request(URL_, { method: "POST", body, duplex: "half", ...more });
  const state = r => { const b = r.body; return b ? `${b.locked ? "locked" : "open"} ${r.bodyUsed}` : `${b} ${r.bodyUsed}`; };
  const made = v => (v instanceof Request ? "a Request" : v);
  const chunk = async p => { const { done, value } = await p; return done ? "done" : value instanceof Uint8Array ? new TextDecoder().decode(value) : String(value); };

  // the attribute
  const d = Object.getOwnPropertyDescriptor(Request.prototype, "body");
  log.push(`attribute: ${d && [typeof d.get, d.get.name, typeof d.set, d.enumerable, d.configurable]} own ${Object.hasOwn(post("a"), "body")}`);
  log.push(`of another object: ${sync(() => d.get.call({})).slice(0, 16)}`);

  // each kind of body
  const form = new FormData(); form.append("a", "1");
  const bodies = { string: "ab", "empty string": "", bytes: new Uint8Array([49, 50]), "empty buffer": new ArrayBuffer(0), blob: new Blob(["ab"], { type: "x/y" }), params: new URLSearchParams("a=1"), number: 5 };
  for (const [name, body] of Object.entries(bodies)) {
    const r = post(body), b = r.body, g = b.getReader();
    log.push(`body of ${name}: ${[b instanceof ReadableStream, r.body === b, state(r), await chunk(g.read()), state(r), r.headers.get("content-type")].join(" | ")}`);
  }
  log.push(`body of a form: ${(await chunk(post(form).body.getReader().read())).replace(/-{4,}[^\r]*/g, "BOUNDARY").length}`);
  for (const r of [new Request(URL_), post(null), post(undefined)]) log.push(`no body: ${[state(r), await attempt(() => r.text()), state(r), state(r.clone()), state(new Request(r))].join(" | ")}`);

  // bytes: reading, locking, canceling, copying
  { const r = post("ab"), b = r.body; log.push(`body then text(): ${[state(r), await attempt(() => r.text()), state(r), r.body === b, await attempt(() => r.text()), sync(() => r.clone()), sync(() => new Request(r))].join(" | ")}`); }
  { const r = post("ab"); log.push(`text() then body: ${[await attempt(() => r.text()), state(r), r.body === r.body].join(" | ")}`); }
  { const r = post("ab"), g = r.body.getReader(); log.push(`locked: ${[state(r), await attempt(() => r.text()), sync(() => r.clone()), sync(() => new Request(r)), made(sync(() => new Request(r, { body: "c" }))), await attempt(() => fetch(r)), r.bodyUsed].join(" | ")}`);
    g.releaseLock(); log.push(`released: ${[state(r), state(r.clone()), await attempt(() => r.text()), state(r)].join(" | ")}`); }
  { const r = post("ab"), g = r.body.getReader(); await g.read(); g.releaseLock(); log.push(`read and released: ${[state(r), await attempt(() => r.text()), sync(() => r.clone()), sync(() => new Request(r)), made(sync(() => new Request(r, { body: "c" })))].join(" | ")}`); }
  { const r = post("ab"); await r.body.cancel(); log.push(`canceled: ${[state(r), await attempt(() => r.text()), sync(() => new Request(r))].join(" | ")}`); }
  { const r = post("ab"), b = r.body, c = r.clone(); log.push(`cloned: ${[r.body === b, c.body === b, state(r), state(c), await chunk(c.body.getReader().read()), state(r), state(c), await attempt(() => r.text())].join(" | ")}`); }
  { const r = post("ab"), c = new Request(r); log.push(`copied: ${[state(r), state(c), await attempt(() => c.text())].join(" | ")}`); }
  { const r = post("ab"), b = r.body, c = new Request(r); log.push(`copied after body: ${[r.body === b, c.body === b, state(r), state(c), await attempt(() => c.text()), state(r)].join(" | ")}`); }
  { const r = post("ab"), c = r.clone(); const { value } = await r.body.getReader().read(); value[0] = 90; log.push(`a chunk changed: ${await attempt(() => c.text())}`); }

  // a page's stream
  { const s = stream("a", "b"), r = post(s); log.push(`stream: ${[r.body === s, state(r), r.headers.get("content-type"), await attempt(() => r.text()), state(r), s.locked, await attempt(() => r.text()), sync(() => post(s)), sync(() => r.clone())].join(" | ")}`); }
  for (const m of ["json", "arrayBuffer", "bytes", "blob", "formData"]) {
    const r = post(stream("1", "2"), { headers: { "content-type": "application/x-www-form-urlencoded" } });
    log.push(`stream ${m}(): ${await attempt(async () => { const v = await r[m](); return v instanceof Blob ? `${v.type} ${await v.text()}` : v instanceof FormData ? JSON.stringify([...v]) : v instanceof ArrayBuffer ? new Uint8Array(v) : v; })}`);
  }
  for (const [name, v] of Object.entries({ string: "Test", null: null, number: 9, buffer: new ArrayBuffer(1), blob: new Blob([]) })) {
    const r = post(new ReadableStream({ start(c) { c.enqueue(v); c.close(); }, cancel(e) { log.push(`cancel: ${error(e)}`); } }));
    log.push(`stream of ${name}: ${await attempt(() => r.text())} | ${state(r)}`);
  }
  { const r = post(new ReadableStream({ start(c) { c.error(new RangeError("mine")); } })); log.push(`stream with an error: ${[state(r), await attempt(() => r.text()), state(r)].join(" | ")}`); }
  { const s = stream("a", "b"), r = post(s), c = r.clone(); log.push(`stream cloned: ${[r.body === s, c.body === s, r.body === c.body, state(r), state(c), s.locked, await attempt(() => c.text()), state(r), await attempt(() => r.text())].join(" | ")}`); }
  { const s = stream("a", "b"), r = post(s), c = new Request(r); log.push(`stream copied: ${[r.body === s, c.body === s, state(r), state(c), c.headers.get("content-type"), await attempt(() => c.text()), state(r), state(c), await attempt(() => r.text()), sync(() => r.clone())].join(" | ")}`); }
  { const r = post(stream("a", "b")), c = new Request(new Request(r).clone()); log.push(`stream copied, cloned, copied: ${await attempt(() => c.text())}`); }
  { const r = post(stream("a")), c = new Request(r, { body: "new" }); log.push(`stream replaced: ${[state(r), await attempt(() => c.text()), await attempt(() => r.text())].join(" | ")}`); }
  { const r = post("a"), s = stream("b"), c = new Request(r, { body: s, duplex: "half" }); log.push(`replaced by a stream: ${[c.body === s, state(r), await attempt(() => c.text()), c.headers.get("content-type")].join(" | ")}`); }
  { // a copy reads the source one chunk ahead
    let n = 0; const pulls = []; const r = post(new ReadableStream({ pull(c) { n++; c.enqueue(bytes(String(n % 10))); }, cancel(e) { pulls.push(`cancel ${e}`); } }));
    await settle(); pulls.push(n); const c = new Request(r); await settle(); pulls.push(n);
    const g = c.body.getReader(); pulls.push(await chunk(g.read())); await settle(); pulls.push(n, await chunk(g.read())); await settle(); pulls.push(n);
    await g.cancel("why"); pulls.push(n); log.push(`pulls of a copy: ${pulls.join(" | ")}`); }
  { const e = new RangeError("mine"); const c = new Request(post(new ReadableStream({ start(k) { k.error(e); } }))); log.push(`a copy's error: ${await attempt(() => c.body.getReader().read())}`); }

  // a stream of the browser's own
  { const from = new Response("ab"), s = from.body, r = post(s); log.push(`Response.body: ${[r.body === s, state(r), r.headers.get("content-type"), sync(() => new Request(URL_, { method: "POST", body: new Response("a").body })), await attempt(() => r.text()), state(r), s.locked, from.bodyUsed].join(" | ")}`); }
  { const s = new Response("ab").body, r = post(s), c = r.clone(); log.push(`Response.body cloned: ${[r.body === s, await attempt(() => c.text()), state(r), await attempt(() => r.text())].join(" | ")}`); }
  { const s = new Blob(["ab"]).stream(), r = post(s), c = new Request(r); log.push(`Blob.stream() copied: ${[r.body === s, state(r), await attempt(() => c.text())].join(" | ")}`); }
  { const s = new Response("").body, r = post(s); log.push(`an empty Response.body: ${[state(r), JSON.stringify(await attempt(() => r.text())), state(r)].join(" | ")}`); }

  // what is refused, and which error comes first
  const locked = () => { const s = stream("a"); s.getReader(); return s; };
  const read = async () => { const s = stream("a", "b"), g = s.getReader(); await g.read(); g.releaseLock(); return s; };
  const refused = { "no duplex": () => ({ body: stream("a") }), "duplex undefined": () => ({ body: stream("a"), duplex: undefined }), "duplex full": () => ({ body: stream("a"), duplex: "full" }),
    "GET": () => ({ method: "GET", body: stream("a"), duplex: "half" }), "GET, no duplex": () => ({ method: "GET", body: stream("a") }), "locked": () => ({ body: locked(), duplex: "half" }), "locked, no duplex": () => ({ body: locked() }),
    "no-cors": () => ({ mode: "no-cors", body: stream("a"), duplex: "half" }), "no-cors, no duplex": () => ({ mode: "no-cors", body: stream("a") }), "same-origin": () => ({ mode: "same-origin", body: stream("a"), duplex: "half" }),
    "keepalive": () => ({ keepalive: true, body: stream("a"), duplex: "half" }), "keepalive, locked": () => ({ keepalive: true, body: locked(), duplex: "half" }), "keepalive, no-cors": () => ({ keepalive: true, mode: "no-cors", body: stream("a"), duplex: "half" }),
    "keepalive false": () => ({ keepalive: false, body: stream("a"), duplex: "half" }), "only-if-cached": () => ({ cache: "only-if-cached", body: stream("a") }), "headers": () => ({ headers: { "content-type": "x/y" }, body: stream("a"), duplex: "half" }) };
  for (const [name, init] of Object.entries(refused)) {
    log.push(`refused, ${name}: ${made(sync(() => new Request(URL_, { method: "POST", ...init() })))}`);
    if (/duplex|locked|keepalive/.test(name)) log.push(`fetch, ${name}: ${await attempt(() => fetch("/", { method: "POST", ...init() }).then(r => r.status))}`);
  }
  { const s = await read(); log.push(`refused, read: ${sync(() => post(s))}`); }
  { const r = post(stream("a")); log.push(`a given stream, no-cors: ${[sync(() => new Request(r, { mode: "no-cors" })), sync(() => new Request(r, { method: "GET" })), state(r), made(sync(() => new Request(r, { keepalive: true }))), state(r)].join(" | ")}`); }
  { const r = post("a"); log.push(`given bytes, no-cors: ${[made(sync(() => new Request(r, { mode: "no-cors" }))), state(r)].join(" | ")}`); }
  { const r = post(stream("a")); log.push(`no-cors, stream replaced: ${made(sync(() => new Request(r, { mode: "no-cors", body: "b" })))}`); }

  // fetch: an upload from a stream needs HTTP/2, so it fails over http
  for (const [name, make] of Object.entries({ "a stream": () => stream("a"), "an open stream": () => new ReadableStream(), "Response.body": () => new Response("a").body })) {
    const s = make(), p = attempt(() => fetch("/", { method: "POST", body: s, duplex: "half" }).then(r => r.status)), during = s.locked;
    log.push(`fetch of ${name}: ${[during, await p, s.locked].join(" | ")}`);
    const r = post(make()), q = attempt(() => fetch("/", r).then(a => a.status)); log.push(`fetch with ${name} in a Request as init: ${[state(r), await q, state(r)].join(" | ")}`);
    const t = new Request("/", { method: "POST", body: make(), duplex: "half" }), u = attempt(() => fetch(t).then(a => a.status)); log.push(`fetch of a Request of ${name}: ${[state(t), await u, state(t)].join(" | ")}`);
    log.push(`fetch of data: with ${name}: ${await attempt(async () => (await fetch("data:,x", { method: "POST", body: make(), duplex: "half" })).text())}`);
  }
  // (a data: URL answers any method)
  for (const method of ["GET", "HEAD", "POST", "PUT", "patch"]) {
    log.push(`fetch ${method} data: ${await attempt(async () => { const r = await fetch("data:,x", { method, body: /GET|HEAD/.test(method) ? null : "b" }); return `${r.status} ${r.type} ${await r.text()}`; })}`);
    log.push(`XHR ${method} data: ${await attempt(() => new Promise(done => { const x = new XMLHttpRequest(); x.open(method, "data:,x"); x.onloadend = () => done(`${x.status} ${x.responseText}`); x.send(); }))}`);
  }
  { const r = new Request("/", { method: "POST", body: "ab" }); r.body; const p = attempt(() => fetch(r).then(() => "answered", () => "failed")); log.push(`fetch after body: ${[state(r), await p, state(r)].join(" | ")}`); }
  { const seen = [], p = fetch("/", { method: "POST", duplex: "half", body: new ReadableStream({ cancel(e) { seen.push(error(e)); } }) }).catch(() => {}); seen.push("called"); await p; await settle(); log.push(`fetch cancels: ${seen.join(" | ")}`); }

  // an XMLHttpRequest and a Response as before
  log.push(`Response of a stream: ${await attempt(() => new Response(stream("a")).text())}`);
};
if (typeof document === "undefined") onmessage = async () => {
  const log = [];
  try { await self.requestBodyCases(log); } catch (e) { log.push("failed: " + e); }
  postMessage(log);
};
