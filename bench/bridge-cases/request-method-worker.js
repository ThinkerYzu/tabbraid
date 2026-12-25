// The cases of request-method.html, which runs them in the page and, as this worker, in a worker: the methods a
// Request takes, the body a GET or HEAD cannot have, and the members of init. `log` gets one line per case.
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
  const place = v => v.split(server).join("SERVER").replace(/http:\/\/(localhost|127\.0\.0\.1):\d+/g, "ORIGIN").split(location.host).join("HOST").replace(/[\ud800-\udfff]/gu, c => `\\u${c.charCodeAt(0).toString(16)}`);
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

  // init's other members (GAPS B587). A Request's attributes in one line; one that the browser lacks is "undefined"
  const ATTRIBUTES = ["mode", "credentials", "cache", "redirect", "referrer", "referrerPolicy", "integrity", "keepalive", "duplex", "destination"];
  const all = r => (r instanceof Request ? place(ATTRIBUTES.map(k => show(r[k])).join(" ")) : r);
  const of = (init, input = URL_) => all(sync(() => new Request(input, init)));
  // (without signal, B108, and body, a stream)
  log.push(`attributes: ${Object.keys(Request.prototype).filter(k => k !== "signal" && k !== "body").sort().join(" ")}`);
  log.push(`no init: ${of()}`);

  // the enumerations: every value, and values that are none
  const enums = {
    mode: ["same-origin", "no-cors", "cors", "navigate", "websocket"], credentials: ["omit", "same-origin", "include"],
    cache: ["default", "no-store", "reload", "no-cache", "force-cache", "only-if-cached"], redirect: ["follow", "error", "manual"],
    referrerPolicy: ["", "no-referrer", "no-referrer-when-downgrade", "origin", "origin-when-cross-origin", "unsafe-url", "same-origin", "strict-origin", "strict-origin-when-cross-origin"],
    priority: ["high", "low", "auto"], duplex: ["half", "full"],
  };
  const none = ["foo", "", "CORS", "Follow", " cors", "a\0b", "\0", "é", "€", "\ud800", null, undefined, 0, 1, true, [], {}];
  for (const [member, values] of Object.entries(enums)) {
    for (const v of [...values, ...none]) log.push(`${member} ${JSON.stringify(v)} ${typeof v}: ${of({ [member]: v })}`);
    log.push(`${member} ["${values[0]}"]: ${of({ [member]: [values[0]] })}`);
    log.push(`${member} an object for "${values[1]}": ${of({ [member]: { toString: () => values[1] } })}`);
    log.push(`${member} a symbol: ${of({ [member]: Symbol("x") }).slice(0, 16)}`);
    log.push(`${member} whose toString throws: ${of({ [member]: { toString() { throw new RangeError("mine"); } } })}`);
    log.push(`fetch ${member} foo: ${await attempt(async () => (await fetch(`${server}/h?acao=echo`, { [member]: "foo" })).status)}`);
  }
  log.push(`only-if-cached same-origin: ${of({ cache: "only-if-cached", mode: "same-origin" })}`);

  // the referrer: another origin's becomes about:client
  const referrers = ["", "about:client", "ABOUT:CLIENT", "about:client#a", "about:client?a", "about:blank", "about:srcdoc", "/", "a b", "x?q=é#é", "#f", "?q", location.href, location.origin, "http://[", "//", "http://example.com/", "https://" + location.host + "/", "http://u:p@h/",
    `http://u:p@${location.host}/x`, "data:,a", "blob:" + location.origin + "/x", "blob:http://example.com/x", "javascript:1", "file:///etc", "a\0b", "http://[\0b", "\ud800", " /y ", null, 0, false, [], {}];
  for (const v of referrers) log.push(`referrer ${place(JSON.stringify(v))} ${typeof v}: ${of({ referrer: v })}`);
  log.push(`referrer a symbol: ${of({ referrer: Symbol("x") }).slice(0, 16)}`);
  log.push(`fetch referrer http://[: ${await attempt(() => fetch(`${server}/h?acao=echo`, { referrer: "http://[" }))}`);

  // a NUL within a URL that parses
  for (const v of ["a\0b", "/\0", "/a?b\0c", "/a#b\0c", "\0", "http://h/a\0b", "http://a\0b/", location.origin + "/a\0b?c#d"])
    log.push(`NUL in ${place(JSON.stringify(v))}: URL ${place(sync(() => show(new Request(v).url)))}, referrer ${place(sync(() => show(new Request(URL_, { referrer: v }).referrer)))}`);

  // integrity is any string, keepalive any value
  for (const v of ["", "sha256-abc", "foo", "é\ud800", null, undefined, 0, {}]) log.push(`integrity ${JSON.stringify(v)} ${typeof v}: ${of({ integrity: v })}`);
  log.push(`integrity a symbol: ${of({ integrity: Symbol("x") }).slice(0, 16)}`);
  for (const v of [true, false, 0, 1, "", "false", null, undefined, {}]) log.push(`keepalive ${JSON.stringify(v)} ${typeof v}: ${of({ keepalive: v })}`);

  // headers that are none
  for (const v of [null, undefined, 0, 1, "", "a", "ab", true, false, {}, [], { a: "b" }, [["a", "b"]], new Headers({ a: "b" })])
    log.push(`headers ${v instanceof Headers ? "a Headers" : JSON.stringify(v)} ${typeof v}: ${sync(() => JSON.stringify([...new Request(URL_, { headers: v }).headers]))}`);

  // a signal that is none
  for (const [name, v] of Object.entries({ null: null, undefined: undefined, "a signal": new AbortController().signal, "a controller": new AbortController(), "an object": {}, "a function": () => {}, 0: 0, string: "a", true: true }))
    log.push(`signal ${name}: ${of({ signal: v })}`);

  // init's members are read once each, in this order, before the URL is checked
  const reads = (init, input) => {
    const seen = [];
    const proxy = new Proxy(init, { get(o, k) { seen.push(String(k)); return o[k]; } });
    const made = sync(() => new Request(input, proxy));
    return `${seen.join(" ")} | ${made instanceof Request ? made.method : made}`;
  };
  log.push(`reads: ${reads({}, URL_)}`);
  log.push(`reads with values: ${reads({ body: "a", method: "post", mode: "cors", referrer: "/", cache: "reload", headers: {}, keepalive: 1 }, URL_)}`);
  log.push(`reads with a bad URL: ${reads({}, "http://[")}`);
  log.push(`reads with a bad mode: ${reads({ mode: "foo" }, URL_)}`);
  log.push(`reads with a bad cache and URL: ${reads({ cache: "foo" }, "http://[")}`);
  log.push(`reads with a given Request: ${reads({}, post())}`);
  { const seen = [], str = (n, v) => ({ toString() { seen.push(n); return v; } });
    new Request(str("url", URL_), { referrer: str("referrer", ""), method: str("method", "post"), body: str("body", "b"), cache: str("cache", "default"), mode: str("mode", "cors"), headers: { get a() { seen.push("headers"); return "b"; } } });
    log.push(`converts: ${seen.join(" ")}`); }

  // the first error of several
  const wrong = { body: { toString() { throw new RangeError("body"); } }, cache: "foo", credentials: "foo", headers: 1, method: "\u20ac", mode: "foo", priority: "foo", redirect: "foo", referrerPolicy: "foo" };
  const names = Object.keys(wrong);
  names.forEach((name, i) => log.push(`first of ${names.slice(i).join(" ")}: ${of(Object.fromEntries(names.slice(i).map(k => [k, wrong[k]])), "http://[")}`));
  const later = { mode: "navigate", referrer: "http://[", cache: "only-if-cached", method: "CONNECT", body: "a" };
  const laterNames = Object.keys(later);
  laterNames.forEach((name, i) => log.push(`first of later ${laterNames.slice(i).join(" ")}: ${of(Object.fromEntries(laterNames.slice(i).map(k => [k, later[k]])))}`));
  log.push(`a bad URL and navigate: ${of({ mode: "navigate" }, "http://[")}`);
  { const a = post(); await a.text(); log.push(`a used POST and navigate: ${of({ mode: "navigate" }, a)}`); log.push(`a used POST and mode foo: ${of({ mode: "foo" }, a)}`); }
  { const a = post(); log.push(`a POST and a bad referrer: ${of({ referrer: "http://[" }, a)} | ${a.bodyUsed}`); }

  // what a given Request passes on: any member resets the referrer and its policy
  const full = () => new Request("/r", { mode: "same-origin", credentials: "include", cache: "only-if-cached", redirect: "manual", referrer: "/ref", referrerPolicy: "origin", integrity: "sha256-abc", keepalive: true, priority: "low" });
  log.push(`full: ${of(undefined, full())}`, `full cloned: ${all(sync(() => full().clone()))}`);
  for (const init of [{}, null, { foo: 1 }, { mode: undefined }, { method: "post" }, { body: null }, { headers: {} }, { keepalive: false }, { priority: "high" }, { integrity: "" }, { credentials: "omit" }, { cache: "reload" }, { redirect: "error" },
    { referrer: "" }, { referrer: "/other" }, { referrerPolicy: "" }, { referrerPolicy: "unsafe-url" }, { signal: null }, { signal: undefined }, { mode: "cors" }, { mode: "cors", cache: "default" }, { duplex: "half" }, { window: null }])
    log.push(`full with ${JSON.stringify(init)}: ${of(init, full())}`);

  // the Referer that fetch sends
  const sent = (init, input = "/h?acao=echo") => attempt(async () => place(show((await (await fetch(server + input, init)).json()).referer)));
  for (const init of [{}, { referrer: "" }, { referrer: "about:client" }, { referrer: "/ref?a#b" }, { referrer: "http://example.com/" }, { referrer: "/ref", referrerPolicy: "unsafe-url" }, { referrer: "/ref?a#b", referrerPolicy: "unsafe-url" },
    { referrer: "", referrerPolicy: "unsafe-url" }, { referrerPolicy: "unsafe-url" }, { referrerPolicy: "no-referrer" }, { referrer: "/ref", referrerPolicy: "same-origin" }])
    log.push(`Referer of ${JSON.stringify(init)}: ${await sent(init)}`);
  log.push(`Referer of a Request: ${await attempt(async () => place(show((await (await fetch(new Request(`${server}/h?acao=echo`, { referrer: "/ref", referrerPolicy: "unsafe-url" }))).json()).referer)))}`);

  { let o = self; while (o && !Object.hasOwn(o, "fetch")) o = Object.getPrototypeOf(o);
    const d = Object.getOwnPropertyDescriptor(o, "fetch"); log.push(`fetch's property: ${d.enumerable} ${d.writable} ${d.configurable} ${fetch.length}`); }
};
if (typeof document === "undefined") onmessage = async event => {
  const log = [];
  try { await self.requestMethodCases(log, event.data); } catch (e) { log.push("failed: " + e); }
  postMessage(log);
};
