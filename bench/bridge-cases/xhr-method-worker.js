// The cases of xhr-method.html, which runs them in the page and, as this worker, in a worker: the methods
// XMLHttpRequest.open takes. `log` gets one line per case.
self.xhrMethodCases = async (log, server) => {
  const error = e => `${e.name}: ${e.message} (${e instanceof DOMException ? "DOMException " + e.code : e.constructor.name})`;
  const sync = f => { try { return f(); } catch (e) { return "throws " + error(e); } };
  const show = v => (typeof v === "string" ? JSON.stringify(v) : String(v));
  // open() with these arguments on a new request, and the readyState after it
  const opened = (...args) => { const x = new XMLHttpRequest(); const r = sync(() => String(x.open(...args))); return `${r}, state ${x.readyState}`; };
  // how a sent request ends: the method the server got, and the header it reports
  const ended = x => new Promise(resolve => {
    x.onloadend = () => { let got; try { const o = JSON.parse(x.responseText); got = `${o.method} x-custom=${o["x-custom"]}`; } catch (e) { got = show(x.responseText); } resolve(`${x.status} ${got}`); };
  });
  const within = end => Promise.race([end, new Promise(r => setTimeout(r, 1500, "no loadend"))]);
  const URL_ = `${server}/h?acao=*&acam=*,PATCH,patch,Patch,foo&acah=x-custom`;

  // the method: normalized, kept or refused
  const methods = ["GET", "get", "gEt", "head", "post", "put", "delete", "options", "patch", "PATCH", "foo",
    "CONNECT", "connect", "TRACE", "trace", "TRACK", "Track", "a b", " get", "get ", "a\tb", "a\nb", "a/b", "a:b", "a,b", "(a)", "a\"b", "a{b}", "a=b", "a@b", "a[b]", "a\\b", "a;b", "a?b", "a<b>",
    "!#$%&'*+-.^_`|~09az", "\0", "a\0b", "a\x7f", "é", "\xff", "€", "ab€", "\ud800", "ı", "", null, undefined, 0, false, [], ["put"], { toString: () => "delete" }, { toString: () => "trace" }];
  for (const m of methods) log.push(`open ${show(m)} ${typeof m}: ${opened(m, URL_)}`);
  log.push(`open a symbol: ${opened(Symbol("x"), URL_).slice(0, 16)}`);
  log.push(`open a method whose toString throws: ${opened({ toString() { throw new RangeError("mine"); } }, URL_)}`);
  log.push(`open without arguments: ${opened()}`);
  log.push(`open with a method only: ${opened("GET")}`);
  log.push(`open with a refused method only: ${opened("CONNECT")}`);

  // which error comes first; both arguments are converted before the method is checked
  log.push(`refused method, bad URL: ${opened("CONNECT", "http://[")}`);
  log.push(`no token, bad URL: ${opened("a b", "http://[")}`);
  log.push(`good method, bad URL: ${opened("GET", "http://[")}`);
  log.push(`refused method, URL whose toString throws: ${opened("CONNECT", { toString() { throw new RangeError("mine"); } })}`);
  { const order = []; opened({ toString() { order.push("method"); return "GET"; } }, { toString() { order.push("url"); return URL_; } }); log.push(`converted: ${order}`); }
  log.push(`refused method, sync: ${opened("CONNECT", URL_, false)}`);

  // what the server gets
  for (const m of ["get", "post", "Put", "delete", "patch", "PATCH", "Patch", "foo"]) {
    const x = new XMLHttpRequest(), end = ended(x);
    x.open(m, URL_); x.send();
    log.push(`server gets for ${m}: ${await end}`);
  }
  for (const m of ["get", "patch"]) {
    const x = new XMLHttpRequest();
    x.open(m, URL_, false);
    log.push(`server gets for sync ${m}: ${sync(() => { x.send(); return JSON.parse(x.responseText).method; })}`);
  }

  // an open() made while send() converts its body is the one that is sent (in a worker Firefox sends it too, but then
  // fires no events for it; the runtime does)
  if (typeof document !== "undefined") {
    const x = new XMLHttpRequest(), end = ended(x);
    x.open("POST", URL_);
    log.push(`open in the body's toString: ${sync(() => x.send({ toString() { x.open("patch", URL_); return "b"; } }))}, state ${x.readyState}, ${await within(end)}`);
  }

  // what a refused open() leaves of the request before it. In the page all of it: the request can still be sent, keeps
  // its answer, or goes on. In a worker Firefox has let go of it by then, unless the arguments' conversion threw.
  const held = x => `state ${x.readyState}, status ${x.status} ${show(x.statusText)}, URL ${x.responseURL.length > 0}, text ${x.responseText.length > 0}, response ${x.response === null ? null : x.response.length > 0}, headers ${sync(() => x.getAllResponseHeaders().length > 0)}, type ${sync(() => x.getResponseHeader("content-type"))}`;
  await Promise.all(["CONNECT", "a b", "€"].map(async m => {
    const lines = [], line = text => lines.push(`${m} ${text}`);
    {
      const x = new XMLHttpRequest(), end = ended(x);
      x.open("PUT", URL_); x.setRequestHeader("x-custom", "1");
      line(`on an open request: ${sync(() => x.open(m, URL_))}, ${held(x)}`);
      line(`then setRequestHeader: ${sync(() => x.setRequestHeader("accept", "a/b"))}`);
      const sent = sync(() => x.send());
      line(`then send: ${sent}${sent ? "" : ", " + await end}`);
      x.onloadend = null;
      const again = ended(x);
      x.open("GET", URL_); x.send();
      line(`then opened again and sent: ${(await again).replace(/ x-custom.*/, "")}`);
    }
    {
      const x = new XMLHttpRequest(), end = ended(x);
      x.open("GET", URL_); x.send(); await end;
      line(`on a done request: ${sync(() => x.open(m, URL_))}, ${held(x)}`);
    }
    {
      const x = new XMLHttpRequest(), end = ended(x);
      x.open("GET", URL_ + "&delay=300"); x.send();
      line(`on a request under way: ${sync(() => x.open(m, URL_))}, ${held(x)}, then ${await within(end)}`);
      line(`and after that: ${held(x)}`);
    }
    return lines;
  })).then(all => all.forEach(lines => log.push(...lines)));
};
if (typeof document === "undefined") self.onmessage = async e => {
  const log = [];
  try { await xhrMethodCases(log, e.data); } catch (err) { log.push("failed: " + err); }
  postMessage(log);
};
