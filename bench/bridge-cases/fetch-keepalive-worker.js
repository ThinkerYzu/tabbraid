// The cases of fetch-keepalive.html, which runs them in the page and, as this worker, in a worker. `log` gets one
// line per case; `server` is ws_echo.py's origin.
self.fetchKeepaliveCases = async (log, server) => {
  const LIMIT = 65536;
  const outcome = p => p.then(r => `${r.status}`, e => `rejects ${e.name}: ${e.message}`);
  // (Firefox gives a request's bytes back when its response has ended, a moment after the page has read it)
  const settle = () => new Promise(r => setTimeout(r, 150));
  const url = (query = "") => `${server}/h?acao=echo&body=ok${query}`;
  const send = (body, more = {}, to = url()) => fetch(to, { method: "POST", keepalive: true, body, ...more });
  // sends one request alone, reads its answer and waits until its bytes are given back
  const alone = async (title, f, shown = line => line) => {
    let line;
    try { line = await outcome(f().then(async r => { await r.arrayBuffer(); return r; })); } catch (e) { line = `throws ${e.name}: ${e.message}`; }
    log.push(`${title}: ${shown(line)}`);
    await settle();
  };
  const bytes = n => new Uint8Array(n);

  // each kind of body, at the limit and one byte over it
  const params = n => new URLSearchParams([["a", "x".repeat(n - 2)]]);
  const form = n => { const f = new FormData(); f.append("a", new Blob([bytes(n)])); return f; };
  const kinds = { bytes, buffer: n => bytes(n).buffer, view: n => new Uint8Array(new ArrayBuffer(n + 9), 9), blob: n => new Blob([bytes(n)]), text: n => "x".repeat(n), params,
    "text of two bytes": n => "\u00e9".repeat(n >> 1) + "x".repeat(n & 1), "text of four bytes": n => "\u{1f600}".repeat(n >> 2) + "x".repeat(n & 3),
    "lone surrogates": n => "\ud800".repeat(Math.floor(n / 3)) + "x".repeat(n % 3) };
  for (const [name, make] of Object.entries(kinds)) for (const n of [LIMIT, LIMIT + 1]) await alone(`${name} ${n}`, () => send(make(n)));
  // (a form's boundary has a length that varies)
  for (const n of [LIMIT - 1000, LIMIT]) await alone(`form ${n}`, () => send(form(n)));
  await alone("no body", () => fetch(url(), { keepalive: true }));
  await alone("empty body", () => send(""));
  await alone("no keepalive", () => send(bytes(LIMIT + 1), { keepalive: false }));
  await alone("no-cors", () => send(bytes(LIMIT + 1), { mode: "no-cors" }));

  // a Request as input: its keepalive is not taken, and its body is used up also when the fetch is refused
  const request = (n, keepalive) => new Request(url(), { method: "POST", body: bytes(n), keepalive });
  await alone("Request with keepalive", () => fetch(request(LIMIT + 1, true)));
  await alone("Request, keepalive in init", () => fetch(request(LIMIT + 1, false), { keepalive: true }));
  await alone("Request at the limit, keepalive in init", () => fetch(request(LIMIT, false), { keepalive: true }));
  await alone("copy of a Request", () => fetch(new Request(request(LIMIT + 1, false)), { keepalive: true }));
  await alone("clone of a Request", () => fetch(request(LIMIT + 1, false).clone(), { keepalive: true }));
  await alone("copy of a clone", () => fetch(new Request(request(LIMIT + 1, false).clone()), { keepalive: true }));
  await alone("new body for a clone", () => fetch(request(1, false).clone(), { keepalive: true, body: bytes(LIMIT + 1) }));
  { const r = request(LIMIT + 1, false); r.clone(); await alone("a Request that was cloned", () => fetch(r, { keepalive: true })); }
  { const r = request(LIMIT + 1, false); await alone("used", () => fetch(r, { keepalive: true })); log.push(`used after it: ${r.bodyUsed}`); }

  // other schemes, and a body from a stream, whose length is not known
  await alone("data:", () => send(bytes(LIMIT + 1), {}, "data:,x"));
  await alone("data: at the limit", () => send(bytes(LIMIT), {}, "data:,x"));
  const streamed = () => new Request("data:,x", { method: "POST", duplex: "half", body: new Response(bytes(LIMIT + 1)).body });
  await alone("data:, body from a stream", () => fetch(streamed(), { keepalive: true }));
  const blob = URL.createObjectURL(new Blob(["b"]));
  await alone("blob:", () => send(bytes(LIMIT + 1), {}, blob));
  await alone("blob: at the limit", () => send(bytes(LIMIT), {}, blob));

  // when the refusal is told
  { const order = []; const p = send(bytes(LIMIT + 1)).catch(() => order.push("refused")); setTimeout(() => order.push("timeout"), 0); queueMicrotask(() => order.push("microtask"));
    order.push("called"); await p; await settle(); log.push(`order: ${order.join(" ")}`); }

  // several at once
  const together = async (title, ...makes) => { log.push(`${title}: ${(await Promise.all(makes.map(f => outcome(f())))).join(" | ")}`); await settle(); };
  const slow = n => () => send(bytes(n), {}, url("&delay=300"));
  await together("two halves", slow(LIMIT / 2), slow(LIMIT / 2));
  await together("two, one byte over", slow(LIMIT / 2), slow(LIMIT / 2 + 1));
  await together("two at the limit", slow(LIMIT), slow(LIMIT));
  await together("full, then an empty and a short one", slow(LIMIT), slow(0), slow(1));
  await together("a refused one takes no room", slow(LIMIT / 2), slow(LIMIT), slow(LIMIT / 2));
  await together("full, then one without keepalive", slow(LIMIT), () => send(bytes(LIMIT), { keepalive: false }));
  await together("full, then no body", slow(LIMIT), () => fetch(url(), { keepalive: true }));

  // the room comes back, whatever the end (the messages of network errors differ: task e44c1)
  const kind = line => line.split(":")[0];
  await alone("an error status", () => send(bytes(LIMIT), {}, url("&status=500")));
  await alone("after it", () => send(bytes(LIMIT)));
  await alone("a CORS failure", () => send(bytes(LIMIT), {}, `${server}/h?body=no`), kind);
  await alone("after it", () => send(bytes(LIMIT)));
  await alone("no server", () => send(bytes(LIMIT), {}, "http://localhost:1/"), kind);
  await alone("after it", () => send(bytes(LIMIT)));
  await alone("a wrong integrity", () => send(bytes(LIMIT), { integrity: "sha256-AAAA" }), kind);
  await alone("after it", () => send(bytes(LIMIT)));
};
if (typeof document === "undefined") onmessage = async ({ data }) => {
  const log = [];
  try { await self.fetchKeepaliveCases(log, data); } catch (e) { log.push("failed: " + e); }
  postMessage(log);
};
