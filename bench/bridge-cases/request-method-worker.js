// The cases of request-method.html, which runs them in the page and, as this worker, in a worker: the methods a
// Request takes, and the body a GET or HEAD cannot have. `log` gets one line per case.
self.requestMethodCases = async (log, server) => {
  const error = e => `${e.name}: ${e.message}`;
  const sync = f => { try { return f(); } catch (e) { return "throws " + error(e); } };
  const attempt = async f => { try { return await f(); } catch (e) { return "rejects " + error(e); } };
  const show = v => (typeof v === "string" ? JSON.stringify(v) : String(v));
  const URL_ = "about:blank";
  const post = (body = "1") => new Request(URL_, { method: "POST", body });

  // the method: normalized, kept or refused
  const methods = ["GET", "get", "gEt", "head", "post", "put", "delete", "options", "patch", "PATCH", "Patch", "foo", "propfind",
    "CONNECT", "connect", "TRACE", "trace", "TRACK", "Track", "a b", " get", "get ", "a\tb", "a\nb", "a/b", "a:b", "a,b", "(a)", "a\"b", "a{b}", "a=b", "a@b", "a[b]", "a\\b", "a;b", "a?b", "a<b>",
    "!#$%&'*+-.^_`|~09az", "\0", "a\x7f", "é", "\xff", "€", "\ud800", "ı", "", null, undefined, 0, 1, false, true, [], ["put"], { toString: () => "delete" }];
  for (const m of methods) log.push(`method ${show(m)} ${typeof m}: ${sync(() => JSON.stringify(new Request(URL_, { method: m }).method))}`);
  log.push(`method a symbol: ${sync(() => new Request(URL_, { method: Symbol("x") })).slice(0, 16)}`);
  log.push(`method whose toString throws: ${sync(() => new Request(URL_, { method: { toString() { throw new RangeError("mine"); } } }))}`);
  { let n = 0; const r = new Request(URL_, { get method() { n++; return "put"; } }); log.push(`method read ${n} times: ${r.method}`); }

  // the URL: one that does not parse, or holds a user name or password, is refused (GAPS B536)
  const urls = ["http://[", "http://a b/", "//", "http://", "https://h:99999/", "http://h:x/", "http://%zz/", "http://€ €/", "http://\ud800[", "http://a\0b/", "http://[?é", "http:// [\n", "nonsense:", "::", "",
    "http://u:p@h/", "http://u@h/", "http://:p@h/", "http://@h/", "http://:@h/", "https://u:p@h/x?y#z", "ftp://u:p@h/", "ws://u:p@h/", "HTTP://U:P@H/", "//u:p@h/", "http://é:p@h/", "http://h/u:p@h", "mailto:u@h", "foo://u:p@h/", "blob:http://u:p@h/x", "data:,u:p@h",
    "http://h/#", "http://h/#a", null, undefined, 1, {}, new URL("http://u:p@h/")];
  const place = v => v.split(server).join("SERVER").replace(/http:\/\/(localhost|127\.0\.0\.1):\d+/g, "ORIGIN").replace(/[\ud800-\udfff]/gu, c => `\\u${c.charCodeAt(0).toString(16)}`);
  for (const u of urls) log.push(`URL ${show(u)} ${typeof u}: ${place(sync(() => show(new Request(u).url)))}`);
  log.push(`URL a symbol: ${sync(() => new Request(Symbol("x"))).slice(0, 16)}`);
  log.push(`URL whose toString throws: ${sync(() => new Request({ toString() { throw new RangeError("mine"); } }))}`);
  for (const u of ["http://[", "//", "http://a b/", "http://u:p@h/", "http://u@h/"]) log.push(`fetch URL ${u}: ${await attempt(() => fetch(u))}`);
  { const p = sync(() => fetch("http://[")); log.push(`fetch returns a promise: ${p instanceof Promise}`); if (p instanceof Promise) p.catch(() => {}); }

  // init: null is an empty one, and a value that is no object is refused
  const notInits = [null, undefined, 0, 1, "", "a", true, false, 1n, Symbol("x"), [], () => {}, new Date(0), Object.create(null)];
  for (const i of notInits) {
    const name = typeof i === "function" ? "a function" : i instanceof Date ? "a Date" : i && Object.getPrototypeOf(i) === null ? "no prototype" : `${show(i)} ${typeof i}`;
    log.push(`init ${name}: ${sync(() => { const r = new Request(URL_, i); return `${r.method} ${r.mode} ${r.credentials}`; })}`);
  }
  for (const i of [null, undefined, 1]) {
    const a = post(), r = sync(() => new Request(a, i));
    log.push(`a POST with init ${i}: ${r instanceof Request ? `${r.method} ${await attempt(() => r.text())}` : r} | ${a.bodyUsed}`);
    log.push(`fetch init ${i}: ${await attempt(async () => (await (await fetch(`${server}/h?acao=echo`, i)).json()).method)}`);
  }
  log.push(`no arguments: ${sync(() => new Request())} | ${await attempt(() => fetch())}`);

  // what fetch is called on
  for (const [name, on] of Object.entries({ undefined: undefined, null: null, self, "an object": {}, "a number": 1, "a Request": new Request(URL_) }))
    log.push(`fetch on ${name}: ${await attempt(async () => (await fetch.call(on, `${server}/h?acao=echo`, null)).status)}`);
  log.push(`fetch of a bad URL on an object: ${await attempt(() => fetch.call({}, "http://["))}`);

  // the first error of several
  log.push(`a bad URL and init 1: ${sync(() => new Request("http://[", 1))}`);
  log.push(`a bad URL and init null: ${sync(() => new Request("http://[", null))}`);
  log.push(`a bad URL and CONNECT: ${sync(() => new Request("http://[", { method: "CONNECT" }))}`);
  log.push(`credentials and only-if-cached: ${sync(() => new Request("http://u:p@h/", { cache: "only-if-cached" }))}`);
  log.push(`a used POST and init 1: ${await (async () => { const a = post(); await a.text(); return sync(() => new Request(a, 1)); })()}`);
  log.push(`a bad URL and a body: ${sync(() => new Request("http://[", { body: "a" }))}`);

  // the method of a given Request
  for (const m of ["patch", "put", "head"]) {
    const a = new Request(URL_, { method: m });
    log.push(`Request of ${m}: ${[a.method, new Request(a).method, a.clone().method, new Request(a, {}).method, new Request(a, { method: undefined }).method, new Request(a, { method: "post" }).method, sync(() => new Request(a, { method: "" }).method)].join(" | ")}`);
  }

  // no-cors takes GET, HEAD and POST
  for (const m of [undefined, "get", "head", "post", "put", "patch", "delete", "options", "foo", "trace"]) {
    log.push(`no-cors ${m}: ${sync(() => new Request(URL_, { mode: "no-cors", method: m }).method)}`);
    if (m === undefined || m === "trace") continue;
    const a = new Request(URL_, { method: m });
    log.push(`Request of ${m} made no-cors: ${sync(() => new Request(a, { mode: "no-cors" }).method)}`);
    const b = new Request(URL_, { mode: "no-cors" });
    log.push(`no-cors Request made ${m}: ${sync(() => new Request(b, { method: m }).method)}`);
  }

  // a GET or HEAD with each kind of body
  const bodies = {
    string: () => "a", "empty string": () => "", bytes: () => new Uint8Array([49]), "empty buffer": () => new ArrayBuffer(0), "empty blob": () => new Blob([]),
    params: () => new URLSearchParams(), form: () => new FormData(), number: () => 0, false: () => false, object: () => ({}), null: () => null, undefined: () => undefined,
  };
  for (const m of [undefined, "GET", "get", "head", "HEAD", "POST", "delete", "options", "foo"]) for (const [name, body] of Object.entries(bodies)) {
    if (m !== undefined && m !== "get" && m !== "head" && name !== "string" && name !== "null") continue;
    log.push(`${m} with body ${name}: ${sync(() => new Request(URL_, { method: m, body: body() }).method)}`);
  }

  // what a constructor that throws, or not, leaves of the given Request
  const inits = {
    "GET": { method: "GET" }, "head": { method: "head" }, "GET, body: null": { method: "GET", body: null }, "GET, body": { method: "GET", body: "2" }, "GET, empty body": { method: "GET", body: "" },
    "body undefined": { method: "GET", body: undefined }, "CONNECT": { method: "CONNECT" }, "a b": { method: "a b" }, "no-cors": { mode: "no-cors" }, "no-cors put": { mode: "no-cors", method: "put" },
    "put": { method: "put" }, "patch, body": { method: "patch", body: "2" },
  };
  const makers = { "a POST": () => post(), "an empty POST": () => post(""), "a POST without a body": () => new Request(URL_, { method: "POST" }), "a GET": () => new Request(URL_) };
  for (const [kind, make] of Object.entries(makers)) for (const [name, init] of Object.entries(inits)) {
    const a = make(), made = sync(() => new Request(a, init));
    const line = [made instanceof Request ? `${made.method} ${made.bodyUsed} ${await attempt(() => made.text())}` : made, a.bodyUsed, a.method, await attempt(() => a.text())];
    log.push(`${kind} made ${name}: ${line.join(" | ")}`);
  }
  { const a = post(); await a.text(); for (const [name, init] of Object.entries(inits)) log.push(`a used POST made ${name}: ${sync(() => new Request(a, init).method)}`); }

  // the first error of several
  const bad = { cache: "only-if-cached" };
  log.push(`only-if-cached and CONNECT: ${sync(() => new Request(URL_, { ...bad, method: "CONNECT" }))}`);
  log.push(`only-if-cached and a GET with a body: ${sync(() => new Request(URL_, { ...bad, body: "a" }))}`);
  log.push(`CONNECT and a body: ${sync(() => new Request(URL_, { method: "CONNECT", body: "a" }))}`);
  log.push(`no-cors put and a body: ${sync(() => new Request(URL_, { mode: "no-cors", method: "put", body: "a" }))}`);
  log.push(`CONNECT and a bad header: ${sync(() => new Request(URL_, { method: "CONNECT", headers: { "a b": "c" } }))}`);
  log.push(`a GET with a body and a header: ${sync(() => new Request(URL_, { body: "a", headers: { "x-y": "c" } }))}`);

  // fetch: refused as new Request refuses it, else the method the server gets
  const h = m => `${server}/h?acao=echo&acam=${encodeURIComponent(m)}`;
  for (const m of ["CONNECT", "trace", "a b", ""]) log.push(`fetch ${show(m)}: ${await attempt(() => fetch(h("*"), { method: m }))}`);
  log.push(`fetch no-cors put: ${await attempt(() => fetch(h("*"), { mode: "no-cors", method: "put" }))}`);
  for (const m of ["GET", "head"]) log.push(`fetch ${m} with a body: ${await attempt(() => fetch(h("*"), { method: m, body: "a" }))}`);
  log.push(`fetch only-if-cached: ${await attempt(() => fetch(h("*"), bad))}`);
  { const a = post(); log.push(`fetch a POST as GET: ${[await attempt(() => fetch(a, { method: "GET" })), a.bodyUsed, await attempt(() => a.text())].join(" | ")}`); }
  { const a = post(); await a.text(); log.push(`fetch a used POST as CONNECT: ${await attempt(() => fetch(a, { method: "CONNECT" }))}`); }
  for (const [m, allowed] of [["get", ""], ["post", ""], ["put", "PUT"], ["delete", "DELETE"], ["patch", "patch"], ["PATCH", "PATCH"], ["patch", "PATCH"], ["foo", "foo"]])
    log.push(`fetch ${m}, allowed ${allowed}: ${await fetch(h(allowed), { method: m }).then(async r => (await r.json()).method, e => "rejects " + e.name)}`);
};
if (typeof document === "undefined") onmessage = async event => {
  const log = [];
  try { await self.requestMethodCases(log, event.data); } catch (e) { log.push("failed: " + e); }
  postMessage(log);
};
