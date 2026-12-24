// The cases of body-used.html, which runs them in the page and, as this worker, in a worker: what reading
// a body leaves of a Response and a Request. `log` gets one line per case.
self.bodyUsedCases = async log => {
  const METHODS = ["text", "json", "arrayBuffer", "bytes", "blob", "formData"];
  const error = e => e.name + ": " + e.message;
  const show = async v => (v instanceof Blob ? "Blob " + await v.text() : v instanceof FormData ? "FormData " + JSON.stringify([...v]) :
    v instanceof ArrayBuffer ? "ArrayBuffer " + new Uint8Array(v) : v instanceof Uint8Array ? "Uint8Array " + v : JSON.stringify(v));
  const attempt = async f => { try { return await show(await f()); } catch (e) { return error(e); } };
  const sync = f => { try { return f(); } catch (e) { return "throws " + error(e); } };
  const FORM = { "content-type": "application/x-www-form-urlencoded" };
  const URL_ = "about:blank";
  const request = (body, more) => new Request(URL_, { method: "POST", body, headers: FORM, ...more });
  const stream = (...chunks) => new ReadableStream({ start(c) { for (const x of chunks) c.enqueue(new TextEncoder().encode(x)); c.close(); } });
  const bodies = {
    string: () => "1", "empty string": () => "", bytes: () => new Uint8Array([49]), "empty buffer": () => new ArrayBuffer(0), blob: () => new Blob(["1"]), "empty blob": () => new Blob([]),
    params: () => new URLSearchParams("a=1"), form: () => { const f = new FormData(); f.append("a", "1"); return f; }, null: () => null, undefined: () => undefined,
  };
  const makers = { Response: body => new Response(body, { headers: FORM }), Request: body => request(body) };

  // every method, twice, with bodyUsed before, during and after; then clone() and a copy
  for (const [kind, make] of Object.entries(makers)) for (const method of METHODS) {
    const b = make("1"), line = [b.bodyUsed];
    const first = attempt(() => b[method]());
    line.push(b.bodyUsed, await first, b.bodyUsed, await attempt(() => b[method]()), await attempt(() => b.text()), b.bodyUsed);
    line.push(sync(() => b.clone().bodyUsed));
    log.push(`${kind}.${method}: ${line.join(" | ")}`);
  }
  // each kind of body, and none: read twice, cloned after
  for (const [kind, make] of Object.entries({ ...makers, "Response from a stream": () => new Response(stream("1", "2")) })) for (const [name, body] of Object.entries(bodies)) {
    const b = make(body()), text = async () => (await b.text()).replace(/-{4,}[^\r]*/g, "BOUNDARY");
    log.push(`${kind} of ${name}: ${[await attempt(text), b.bodyUsed, await attempt(text), b.bodyUsed, sync(() => b.clone().bodyUsed)].join(" | ")}`);
    if (kind === "Response from a stream") break;
  }
  // a read that fails uses the body
  for (const [kind, make] of Object.entries(makers)) {
    const j = make("x"), f = make("x"); f.headers.set("content-type", "text/plain");
    log.push(`${kind} failed reads: ${[(await attempt(() => j.json())).slice(0, 11), j.bodyUsed, await attempt(() => j.text()), await attempt(() => f.formData()), f.bodyUsed, await attempt(() => f.text())].join(" | ")}`);
    const e = make(null);
    log.push(`${kind} without a body, failed reads: ${[(await attempt(() => e.json())).slice(0, 11), e.bodyUsed, (await attempt(() => e.json())).slice(0, 11), await attempt(() => e.formData()), await attempt(() => e.formData()), e.bodyUsed].join(" | ")}`);
  }
  // clones and their originals are apart
  for (const [kind, make] of Object.entries({ ...makers, "Response from a stream": () => new Response(stream("1", "2")) })) {
    const a = make("12"), b = a.clone(), c = b.clone();
    const line = [a.bodyUsed, b.bodyUsed, await attempt(() => b.text()), a.bodyUsed, b.bodyUsed, c.bodyUsed, await attempt(() => a.text()), await attempt(() => c.text()), sync(() => b.clone()), sync(() => c.clone())];
    log.push(`${kind} clones: ${line.join(" | ")}`);
    if (kind === "Response from a stream") continue;
    const n = make(null).clone();
    log.push(`${kind} clone without a body: ${[await attempt(() => n.text()), n.bodyUsed, await attempt(() => n.text()), sync(() => n.clone().bodyUsed)].join(" | ")}`);
    const t = make("a"); t.headers.delete("content-type");
    log.push(`${kind} clone after the type is deleted: ${t.clone().headers.get("content-type")}`);
  }

  // the body is the one at the time the object was made: the page changes its own value afterwards (B514)
  const changing = {
    params: () => { const p = new URLSearchParams("a=1"); return [p, () => p.append("b", "2")]; },
    "Uint8Array": () => { const b = new Uint8Array([49, 50]); return [b, () => { b[0] = 57; }]; },
    "part of a buffer": () => { const b = new Uint8Array([48, 49, 50, 51]); return [b.subarray(1, 3), () => b.fill(57)]; },
    "ArrayBuffer": () => { const b = new Uint8Array([49, 50]); return [b.buffer, () => b.fill(57)]; },
    "DataView": () => { const b = new Uint8Array([49, 50]); return [new DataView(b.buffer), () => b.fill(57)]; },
    "transferred buffer": () => { const b = new Uint8Array([49, 50]); return [b, () => structuredClone(b.buffer, { transfer: [b.buffer] })]; },
    form: () => { const f = new FormData(); f.append("a", "1"); return [f, () => f.append("b", "2")]; },
    object: () => { let n = 0; return [{ toString() { return "call " + ++n; } }, () => { n = 10; }]; },
  };
  const ways = {
    Response: body => new Response(body),
    Request: body => new Request(URL_, { method: "POST", body }),
    "Request with a type": body => new Request(URL_, { method: "POST", body, headers: { "content-type": "x/y" } }),
    "Request from a Request, body:": body => new Request(request("1"), { body }),
  };
  for (const [kind, make] of Object.entries(ways)) for (const [name, value] of Object.entries(changing)) {
    const [body, change] = value(), b = make(body), early = b.clone();
    change();
    const late = b.clone(), copy = kind === "Response" ? b : new Request(b), text = async x => (await x.text()).replace(/-{4,}[^\r]*/g, "BOUNDARY");
    log.push(`${kind} of a changed ${name}: ${[await attempt(() => text(early)), await attempt(() => text(late)), await attempt(() => text(copy)), String(copy.headers.get("content-type")).replace(/-{4,}.*/, "BOUNDARY")].join(" | ")}`);
  }

  // bodyUsed itself
  for (const C of [Response, Request]) {
    const d = Object.getOwnPropertyDescriptor(C.prototype, "bodyUsed"), o = C === Response ? new Response("a") : request("a");
    log.push(`${C.name}.bodyUsed: ${d && [typeof d.get, d.get.name, typeof d.set, d.enumerable, d.configurable]} own ${Object.hasOwn(o, "bodyUsed")}`);
    log.push(`${C.name}.bodyUsed set: ${[sync(() => { "use strict"; o.bodyUsed = true; return "no error"; }).slice(0, 16), o.bodyUsed, await attempt(() => o.text()), o.bodyUsed]}`);
    log.push(`${C.name}.bodyUsed of another object: ${sync(() => d.get.call({})).slice(0, 16)}`);
  }

  // a Request made from a Request takes its body
  const copyCase = async (name, a, init) => {
    const line = [];
    let b = null;
    try { b = new Request(a, init); } catch (e) { line.push("throws " + error(e)); }
    line.push(a.bodyUsed);
    if (b) line.push(b.bodyUsed, await attempt(() => b.text()), b.bodyUsed, b.headers.get("content-type"));
    line.push(await attempt(() => a.text()), sync(() => a.clone().bodyUsed), sync(() => new Request(a, { method: "POST" }).bodyUsed), sync(() => new Request(a, { method: "POST", body: "new" }).bodyUsed), a.bodyUsed);
    log.push(`new Request, ${name}: ${line.join(" | ")}`);
  };
  const used = async (body = "used") => { const r = request(body); await r.text(); return r; };
  await copyCase("body", request("1"));
  await copyCase("empty body", request(""));
  await copyCase("blob", request(new Blob(["1"], { type: "a/b" })));
  await copyCase("no body", new Request(URL_));
  await copyCase("with init", request("1"), { cache: "no-store", headers: { "content-type": "x/y" } });
  await copyCase("body: a string", request("1"), { body: "2" });
  await copyCase("body: null", request("1"), { body: null });
  await copyCase("body: undefined", request("1"), { body: undefined });
  await copyCase("no body, body: null", new Request(URL_, { method: "POST" }), { body: null });
  await copyCase("a failing init", request("1"), { cache: "only-if-cached" });
  await copyCase("used", await used());
  await copyCase("used, body: a string", await used(), { body: "2" });
  await copyCase("used, body: null", await used(), { body: null });
  await copyCase("used and a failing init", await used(), { cache: "only-if-cached" });
  const typeless = request("1"); typeless.headers.delete("content-type");
  await copyCase("the type deleted", typeless);
  { // twice from one Request
    const a = request("1"), b = new Request(a), c = sync(() => new Request(a).bodyUsed), d = new Request(b);
    log.push(`new Request twice: ${[a.bodyUsed, b.bodyUsed, c, d.bodyUsed, await attempt(() => d.text())].join(" | ")}`);
  }

  // fetch takes the body as new Request does
  const post = body => new Request("/", { method: "POST", body });
  const fetched = p => p.then(() => "answered", e => (/consumed/.test(e.message) ? error(e) : e.name));
  { const a = post("1"), p = fetched(fetch(a)), during = a.bodyUsed; log.push(`fetch(Request): ${[during, await p, a.bodyUsed, await attempt(() => a.text()), await fetched(fetch(a))].join(" | ")}`); }
  { const a = post("1"); await a.text(); log.push(`fetch(used Request): ${[await fetched(fetch(a)), await fetched(fetch(a, { body: null })), await fetched(fetch(a, { body: "2" })), a.bodyUsed].join(" | ")}`); }
  { const a = post("1"), p = fetched(fetch(a, { body: "2" })); log.push(`fetch(Request, body): ${[a.bodyUsed, await p, a.bodyUsed, await attempt(() => a.text())].join(" | ")}`); }
  { const a = new Request("/"); log.push(`fetch(Request without a body): ${[await fetched(fetch(a)), a.bodyUsed, await fetched(fetch(a)), await attempt(() => a.text()), a.bodyUsed].join(" | ")}`); }
  { const r = await fetch("/"); log.push(`fetched Response: ${[r.bodyUsed, (await attempt(() => r.text())).length > 2, r.bodyUsed, await attempt(() => r.text()), sync(() => r.clone())].join(" | ")}`); }
  { const r = await fetch("/"), c = r.clone(), t = await r.text(); log.push(`fetched Response's clone: ${[c.bodyUsed, t === await c.text(), c.bodyUsed].join(" | ")}`); }
  { const r = await fetch("data:text/plain,abc"); log.push(`data: Response: ${[await attempt(() => r.text()), r.bodyUsed, await attempt(() => r.text())].join(" | ")}`); }

  // Response.body
  const state = r => { const b = r.body; return b ? `${b.locked ? "locked" : "open"} ${r.bodyUsed}` : String(b); };
  const chunk = async p => { const { done, value } = await p; return done ? "done" : value instanceof Uint8Array ? new TextDecoder().decode(value) : String(value); };
  { const r = new Response("ab"), b = r.body; log.push(`body then text(): ${[state(r), await attempt(() => r.text()), state(r), r.body === b, sync(() => { b.getReader(); return "a reader"; }).slice(0, 16), await attempt(() => r.text())].join(" | ")}`); }
  { const r = new Response("ab"); log.push(`text() then body: ${[await attempt(() => r.text()), state(r), r.body === r.body, sync(() => { r.body.getReader(); return "a reader"; }).slice(0, 16)].join(" | ")}`); }
  { const r = new Response("ab"), g = r.body.getReader(); log.push(`body read: ${[state(r), await chunk(g.read()), state(r), await attempt(() => r.text()), sync(() => r.clone())].join(" | ")}`);
    g.releaseLock(); log.push(`body read and released: ${[state(r), await attempt(() => r.text()), sync(() => r.clone())].join(" | ")}`); }
  { const r = new Response("ab"), g = r.body.getReader(); g.releaseLock(); log.push(`body released unread: ${[state(r), sync(() => r.clone().bodyUsed), await attempt(() => r.text()), r.bodyUsed].join(" | ")}`); }
  { const r = new Response("ab"), g = r.body.getReader(); log.push(`body locked, clone(): ${[state(r), sync(() => r.clone()), r.bodyUsed].join(" | ")}`); }
  { const r = new Response("ab"); r.body.getReader(); log.push(`body locked, text(): ${[await attempt(() => r.text()), r.bodyUsed, await attempt(() => r.text())].join(" | ")}`); }
  { const r = new Response("ab"); await r.body.cancel(); log.push(`body canceled: ${[state(r), await attempt(() => r.text()), sync(() => r.clone())].join(" | ")}`); }
  { const r = new Response("ab"), b = r.body, c = r.clone(); log.push(`clone with body: ${[r.body === b, state(r), state(c), await chunk(c.body.getReader().read()), state(r), state(c), await attempt(() => r.text())].join(" | ")}`); }
  { const s = stream("a", "b"), r = new Response(s); log.push(`stream: ${[r.body === s, state(r), await attempt(() => r.text()), state(r), await attempt(() => r.text()), sync(() => new Response(s)), sync(() => r.clone())].join(" | ")}`); }
  { const s = stream("a"), r = new Response(s); s.getReader(); log.push(`stream locked: ${[state(r), await attempt(() => r.text()), r.bodyUsed, await attempt(() => r.text()), sync(() => r.clone())].join(" | ")}`); }
  { const s = stream("a"), r = new Response(s); await s.getReader().read(); log.push(`stream read: ${[state(r), await attempt(() => r.text()), sync(() => r.clone())].join(" | ")}`); }
  { const s = stream("a"), r1 = new Response(s), r2 = new Response(s); log.push(`stream of two: ${[await attempt(() => r1.text()), r1.bodyUsed, r2.bodyUsed, await attempt(() => r2.text())].join(" | ")}`); }
  { const s = stream("a", "b"), r = new Response(s), c = r.clone(); log.push(`stream cloned: ${[r.body === s, state(r), state(c), s.locked, await attempt(() => c.text()), state(r), state(c), await attempt(() => r.text()), r.bodyUsed].join(" | ")}`); }
  for (const [name, r] of Object.entries({ "no body": new Response(), "null": new Response(null), "undefined": new Response(undefined), "empty": new Response(""), "204": new Response(null, { status: 204 }), "error()": Response.error() }))
    log.push(`body of ${name}: ${[state(r), await attempt(() => r.text()), state(r), await attempt(() => r.text()), sync(() => state(r.clone()))].join(" | ")}`);
};
if (typeof document === "undefined") onmessage = async () => {
  const log = [];
  try { await self.bodyUsedCases(log); } catch (e) { log.push("failed: " + e); }
  postMessage(log);
};
