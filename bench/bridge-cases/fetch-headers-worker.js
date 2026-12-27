// fetch-headers.html's cases, in the page and in a worker: what Headers takes, keeps and gives.
self.fetchHeadersCases = async log => {
  const ascii = s => s.replace(/[^ -~]/g, c => "\\u" + c.charCodeAt(0).toString(16).padStart(4, "0"));
  const value = (title, get) => {
    let r;
    try { r = JSON.stringify(get()); } catch (e) { r = "throws " + e; }
    log.push(ascii(title) + ": " + ascii(String(r)));
  };
  // (for errors whose text names a variable of the caller, or a class's constructor: the kind of error alone)
  const kind = (title, get) => value(title, () => { try { return [...get()]; } catch (e) { return "throws a " + e.name; } });
  const show = v => typeof v === "string" ? JSON.stringify(v) : String(v);
  // `calls`, each [member, ...arguments], on `headers`: each one's result or error, then the entries
  const change = (title, make, ...calls) => value(title + " " + calls.map(([m, ...args]) => m + "(" + args.map(show) + ")").join(" "), () => {
    const h = make(), r = [];
    for (const [m, ...args] of calls) try { const got = h[m](...args); if (got !== undefined) r.push(got); } catch (e) { r.push(String(e)); }
    return [r, [...h]];
  });
  const none = () => new Headers();
  const members = ["append", "delete", "get", "getSetCookie", "has", "set"];

  // the arguments: how many, and their conversion
  for (const m of [...members, "forEach"]) for (const args of [[], ["a"], [Symbol("s")], ["a", Symbol("s")], ["\u0100", "b"], ["a", "b\u0100"], ["a", "\ud800"], [{ toString() { throw new RangeError("page"); } }, "a"]])
    value(m + " with " + args.length + " " + args.map(a => typeof a === "string" ? a : typeof a), () => { const h = new Headers({ a: "1" }), r = h[m](...args); return [r === undefined ? "undefined" : r, [...h]]; });
  for (const m of ["append", "delete", "get", "has", "set"]) kind(m + " with an object that has no string", () => { const h = none(); h[m]({ __proto__: null }, "a"); return h; });
  change("converted", none, ["append", 1, 2], ["append", null, undefined], ["append", true, [1, 2]], ["get", 1], ["has", null], ["get", { toString: () => "TRUE" }], ["set", undefined, null], ["delete", 1]);
  value("order of conversions", () => { const seen = [], arg = n => ({ toString() { seen.push(n); return n; } }), h = none(); for (const m of ["append", "set", "has", "delete", "get"]) h[m](arg("n"), arg("v")); return [seen, [...h]]; });

  // names and values
  for (const name of ["", " ", "a b", " a", "a\n", "a:", "a\u0000b", "A B\u00c9", "\u00e9", "a(b)", "a/b", "\"a\"", "a\u007f", "!#$%&'*+-.^_`|~09azAZ", "__proto__", "constructor"])
    change("name", () => new Headers({ x: "1" }), ["append", name, "v"], ["set", name, "w"], ["get", name], ["has", name], ["delete", name], ["set", name, "x"]);
  for (const v of ["", " ", "  x ", "\t\r\n x y\t\r\n ", "a\nb", "a\rb", "a\r\n b", "a\u0000b", "\u0000", "\u0001\u001f\u007f", "\u00a0x\u00a0", "\u000bx\u000c", "caf\u00e9 \u00ff", "\u00e9\n\u00ff", "a,b", "\"q"])
    change("value", none, ["append", "a", v], ["set", "b", v], ["append", "a", v]);
  change("bad name and bad value", none, ["append", "a b", "\n\u0000x\ny"], ["set", "a b", "x\ny"]);

  // entries of one name
  change("case", none, ["append", "X-A", "1"], ["append", "x-a", "2"], ["get", "X-a"], ["has", "x-A"], ["set", "x-A", "3"], ["append", "X-A", ""], ["delete", "X-a"], ["get", "x-a"]);
  change("order", none, ["append", "c", "1"], ["append", "b", "2"], ["append", "a", "3"], ["append", "c", "4"], ["set", "b", "5"], ["append", "B", "6"]);
  change("cookies", none, ["getSetCookie"], ["append", "Set-Cookie", "a=1"], ["append", "z", "1"], ["append", "set-cookie", " b=2, c "], ["append", "SET-COOKIE", ""], ["append", "a", "1"], ["get", "set-cookie"], ["has", "Set-Cookie"], ["getSetCookie"]);
  change("cookies set", none, ["append", "set-cookie", "a"], ["append", "b", "1"], ["append", "set-cookie", "b"], ["set", "Set-Cookie", "c"], ["getSetCookie"], ["append", "set-cookie", "d"], ["append", "set-cookie2", "e"], ["append", "set-cookie2", "f"], ["getSetCookie"], ["delete", "set-cookie"], ["getSetCookie"]);
  value("getSetCookie gives a new array", () => { const h = none(); h.append("set-cookie", "a"); h.getSetCookie().push("b"); return [h.getSetCookie(), Array.isArray(h.getSetCookie())]; });

  // the constructor
  const made = (title, init) => value("new " + title, () => { const h = new Headers(...init); return [[...h], h.getSetCookie()]; });
  made("without an argument", []);
  for (const v of [undefined, null, 0, 1.5, true, "", "ab", Symbol("s")]) made(String(v), [v]);
  made("a second argument", [{ a: "1" }, 5]);
  made("empty", [{}]);
  made("record", [{ B: " 1 ", a: 2, c: null, d: undefined, "x-e": ["f", "g"] }]);
  made("record, names equal but for case", [{ a: "1", b: "2", A: "3" }]);
  made("record of a bad name", [{ a: "1", "b c": "2" }]);
  made("record of a bad value", [{ a: "1\n2" }]);
  made("record of a wide name", [{ "\u0100": "1" }]);
  made("record of a wide value", [{ a: "\u0100" }]);
  made("record of a symbol", [{ a: "1", [Symbol("s")]: "2" }]);
  made("record with a symbol as its value", [{ a: Symbol("s") }]);
  made("record with hidden and inherited keys", [Object.defineProperty(Object.create({ i: "1" }, { e: { value: "2", enumerable: true } }), Symbol("s"), { value: "3" })]);
  made("record of a cookie", [{ "set-cookie": "a", "Set-Cookie": "b" }]);
  made("function", [Object.assign(function () {}, { a: 1 })]);
  made("Map", [new Map([["a", "b"], ["C", "d"], ["A", "e"]])]);
  made("Set", [new Set([["a", "b"]])]);
  made("Headers", [new Headers([["b", "1"], ["set-cookie", "x"], ["a", "2"], ["set-cookie", "y"], ["b", "3"]])]);
  made("URLSearchParams", [new URLSearchParams("b=1&a=2&b=3")]);
  made("sequences of strings", [["ab", "cd"]]);
  made("String object", [new String("ab")]);
  made("generator", [(function* () { yield ["a", "1"]; yield new Set(["b", "2"]); })()]);
  made("pairs converted", [[[1, 2], [null, undefined]]]);
  for (const [title, init] of Object.entries({ "empty array": [], "pair of 0": [[]], "pair of 1": [["a"]], "pair of 3": [["a", "b", "c"]], "second pair of 1": [["a", "b"], ["c"]], "bad name before a pair of 1": [["a b", "b"], ["c"]],
    "not a pair": [1], "null pair": [null], "record as a pair": [{ a: "b" }], "pair of a symbol": [["a", Symbol("s")]], "pair with a wide name": [["\u0100", "b"]], "pair with a wide value": [["a", "\u0100"]], "pair of a bad name": [["a b", "c"]], "pair of a bad value": [["a", "b\nc"]] }))
    made(title, [init]);
  for (const [title, init] of Object.entries({ "iterator not callable": { [Symbol.iterator]: 1 }, "iterator null": { [Symbol.iterator]: null, a: 1 }, "iterator undefined": { [Symbol.iterator]: undefined }, "iterator gives 1": { [Symbol.iterator]: () => 1 } }))
    kind("new " + title, () => new Headers(init));
  value("new Headers whose iterator is replaced", () => { const h = new Headers({ a: "1" }); h[Symbol.iterator] = function* () { yield ["b", "2"]; }; return [...new Headers(h)]; });
  value("record, the reads of a proxy", () => { const seen = [], h = new Headers(new Proxy({ b: "1", a: "2" }, { ownKeys(t) { seen.push("ownKeys"); return Reflect.ownKeys(t); }, getOwnPropertyDescriptor(t, k) { seen.push("desc " + String(k)); return Reflect.getOwnPropertyDescriptor(t, k); }, get(t, k) { seen.push("get " + String(k)); return t[k]; } })); return [seen, [...h]]; });
  kind("called without new", () => Headers());

  // while iterating
  value("changed while iterating", () => { const h = new Headers({ a: "1", c: "2", d: "3" }), seen = []; for (const [k, v] of h) { seen.push(k + v); if (k === "a") { h.append("b", "4"); h.set("c", "5"); } if (k === "c") h.delete("a"); } return [seen, [...h]]; });
  value("forEach", () => { const h = new Headers([["b", "1"], ["a", "2"], ["set-cookie", "x"], ["set-cookie", "y"]]), seen = [], self = {}; h.forEach(function (v, k, o) { seen.push([v, k, o === h, this === self]); }, self); return seen; });
  for (const f of [{}, null, 1]) value("forEach of " + show(f), () => new Headers().forEach(f));
  value("keys, values, entries", () => { const h = new Headers([["b", "1"], ["a", "2"], ["set-cookie", "x"], ["b", "3"], ["set-cookie", "y"]]); return [[...h.keys()], [...h.values()], [...h.entries()], String(h.keys())]; });

  // what a Request's headers refuse
  const forbidden = ["Accept-Charset", "accept-encoding", "access-control-request-headers", "connection", "content-length", "Cookie", "cookie2", "date", "dnt", "expect", "host", "keep-alive", "origin", "referer", "set-cookie", "te", "trailer", "transfer-encoding", "upgrade", "via", "proxy-x", "Sec-x", "sec", "proxy", "user-agent", "set-cookie2", "x-a"];
  const all = () => forbidden.map(n => [n, "v"]);
  value("Request, forbidden", () => { const r = new Request("/", { headers: all() }); return [...r.headers]; });
  value("Request, forbidden, appended", () => { const h = new Request("/").headers; for (const [n, v] of all()) { h.append(n, v); h.set(n, v); } return [...h]; });
  for (const n of ["x-http-method", "X-HTTP-Method-Override", "x-method-override", "x-method"]) for (const v of ["GET", "trace", " get , TRACK", "connect,", "traces", "a trace"]) change("Request", () => new Request("/").headers, ["append", n, v]);
  change("Request, errors first", () => new Request("/").headers, ["append", "cookie", "a\nb"], ["append", "co okie", "a"], ["delete", "cookie"], ["delete", "co okie"], ["getSetCookie"]);
  for (const [title, init] of Object.entries({ "null": null, "string": "ab", "bad name": { "a b": "1" }, "bad value": [["a", "b\nc"]], "pair of 1": [["a"]], "wide value": { a: "\u0100" }, "Map": new Map([["a", "b"]]) })) {
    value("Request headers " + title, () => [...new Request("/", { headers: init }).headers]);
    value("Response headers " + title, () => [...new Response("", { headers: init }).headers]);
    try { await fetch("fetch-headers.html", { headers: init }); log.push("fetch headers " + title + ": sent"); } catch (e) { log.push("fetch headers " + title + ": " + ascii(String(e))); }
  }
  value("Request, bad method before a bad header", () => new Request("/", { method: "a b", headers: { "a b": "1" } }));
  value("Request, bad header before GET with a body", () => new Request("/", { body: "x", headers: { "a b": "1" } }));
  value("Request of a Request", () => { const a = new Request("/", { headers: { a: "1" } }), b = new Request(a), c = new Request(a, { headers: { b: "2" } }), d = new Request(a, { method: "POST" }); b.headers.append("a", "3"); return [a, b, c, d, a.clone()].map(r => [...r.headers]); });
  value("Request.headers is one object", () => { const r = new Request("/"); return r.headers === r.headers; });
  value("Request.clone keeps the guard", () => { const r = new Request("/").clone(); r.headers.append("cookie", "a"); r.headers.append("b", "c"); return [...r.headers]; });

  // mode no-cors
  const noCors = headers => new Request("/", { mode: "no-cors", method: "POST", headers }).headers;
  value("no-cors, forbidden", () => [...noCors(all())]);
  for (const [n, values] of Object.entries({ Accept: ["text/html", "a\"b", "a(b", "a:b", "a{b", "\u00e9", "a\tb", "a\u0001b", "a\u007fb", "x".repeat(128), "x".repeat(129)], "accept-language": ["en, de;q=0.5", "en_US", "\u00e9", "*"], "content-language": ["en", "en/x", "a=b.c"],
    "content-type": ["text/plain", "TEXT/plain ; charset=utf-8", "text/html", "text/plain, text/plain", "text/plain;a,b", "multipart/form-data; boundary=x", "application/x-www-form-urlencoded", "text/plain; a=\"b\"", "text/plainx", ""], range: ["bytes=0-1", "bytes=0-"], dpr: ["1"], "x-a": ["1"] }))
    for (const v of values) change("no-cors " + v.length, () => noCors(), ["append", n, v], ["get", n], ["set", n, v]);
  change("no-cors", () => noCors({ accept: "a" }), ["append", "accept", "b"], ["append", "accept", "c(d"], ["set", "accept", "x".repeat(125)], ["set", "accept", "x".repeat(124)], ["delete", "x-a"], ["delete", "a b"], ["delete", "accept"], ["append", "x a", "b"], ["append", "x-a", "b\nc"]);
  value("no-cors, too long together", () => [...noCors([["accept", "x".repeat(100)], ["accept", "y".repeat(26)], ["accept", "z"]])].map(([n, v]) => [n, v.length]));
  value("no-cors, a Blob's type", () => [["image/png"], ["text/plain"]].map(([type]) => [...new Request("/", { mode: "no-cors", method: "POST", body: new Blob(["x"], { type }) }).headers]));
  value("no-cors from a Request", () => [...new Request(new Request("/", { method: "POST", headers: { a: "1", accept: "b", range: "bytes=0-1" } }), { mode: "no-cors" }).headers]);
  value("a Request made cors again", () => { const h = new Request(new Request("/", { mode: "no-cors", method: "POST" }), { mode: "cors" }).headers; h.append("a", "1"); return [...h]; });

  // a Response's, and those of an answer
  change("Response", () => new Response("", { headers: all() }).headers, ["append", "Set-Cookie", "a"], ["append", "cookie", "b"], ["set", "set-cookie2", "a"], ["delete", "set-cookie"], ["delete", "cookie"], ["append", "set-cookie", "a\nb"], ["getSetCookie"]);
  value("Response, the body's type", () => ["x", new Blob(["x"], { type: "a/b" }), new URLSearchParams("a=b"), new Uint8Array(1), null].map(b => [[...new Response(b).headers], [...new Response(b, { headers: { "content-type": "" } }).headers]]));
  change("Response.clone", () => new Response("x", { headers: { a: "1" } }).clone().headers, ["append", "set-cookie", "a"], ["append", "b", "c"]);
  value("Response.clone, the type deleted", () => { const r = new Response(new Blob(["x"], { type: "a/b" })); r.headers.delete("content-type"); return [...r.clone().headers]; });
  const refused = [["append", "a", "b"], ["set", "a", "b"], ["delete", "a"], ["delete", "a b"], ["append", "a b", "c"], ["append", "a", "b\nc"], ["append", "set-cookie", "a"], ["get", "x-none"], ["has", "x-none"], ["has", "content-type"]];
  change("Response.error", () => Response.error().headers, ...refused);
  const immutable = (title, headers) => value(title, () => refused.map(([m, ...args]) => { try { const r = headers[m](...args); return r === undefined ? "undefined" : r; } catch (e) { return String(e); } }));
  const answer = await fetch("fetch-headers.html");
  immutable("fetch's answer", answer.headers);
  immutable("its clone", answer.clone().headers);
  value("its content type", () => [answer.headers.get("Content-Type"), new Headers(answer.headers).get("content-type"), new Response("", answer).headers.get("content-type")]);
  value("a Response from it", () => { const h = new Response("", { headers: answer.headers }).headers; h.set("a", "1"); return h.get("a"); });
  immutable("a data: URL's answer", (await fetch("data:text/plain,x")).headers);
  const blob = await fetch(URL.createObjectURL(new Blob(["x"], { type: "a/b" })));
  immutable("a blob: URL's answer", blob.headers);
  value("its headers", () => [...blob.headers]);

  // XMLHttpRequest's request headers have rules of their own
  for (const args of [[], ["a"], ["a", "b"], ["a b", "c"], ["", "c"], ["a", "b\nc"], ["a", " b\n"], ["a", "\u0100"], ["\u00e9", "a"], ["cookie", "a"], ["cookie", "a\nb"], [1, null]])
    value("XMLHttpRequest " + args.map(show), () => { const x = new XMLHttpRequest(); x.open("GET", "fetch-headers.html"); const r = x.setRequestHeader(...args); return r === undefined ? "undefined" : r; });
  value("XMLHttpRequest's answer", () => { const x = new XMLHttpRequest(); x.open("GET", "fetch-headers.html", false); x.send(); return [x.getResponseHeader("Content-TYPE"), x.getResponseHeader("a b"), x.getResponseHeader("x-none")]; });
  for (const args of [[], ["\u0100"]]) value("getResponseHeader " + args.length, () => { const x = new XMLHttpRequest(); x.open("GET", "/"); return x.getResponseHeader(...args); });

  // the shape
  const proto = Headers.prototype;
  value("in the page's order", () => { const names = []; for (const k in proto) names.push(k); return names; });
  value("own names", () => Object.getOwnPropertyNames(proto).sort());
  for (const m of [...members, "entries", "keys", "values", "forEach"]) value("shape " + m, () => { const d = Object.getOwnPropertyDescriptor(proto, m); return [d.value.name, d.value.length, d.writable, d.enumerable, d.configurable, "prototype" in d.value, String(d.value).replace(/\s+/g, " ")]; });
  value("constructor", () => [Headers.length, Headers.name, String(new Headers()), proto[Symbol.iterator] === proto.entries]);
  for (const m of members) value("receiver " + m, () => proto[m].call({}, "a", "b"));
  value("replaced members", () => {
    const saved = Object.getOwnPropertyDescriptors(proto), it = proto[Symbol.iterator];
    try { for (const m of [...members, "forEach", "entries"]) proto[m] = () => { throw new Error("the page's " + m); };
      return [new Response("x").clone().status, new Request("/", { method: "POST", body: new URLSearchParams("a") }).clone().method]; }
    finally { for (const m of [...members, "forEach", "entries"]) Object.defineProperty(proto, m, saved[m]); }
  });
};
if (typeof document === "undefined") onmessage = async () => { const log = []; try { await self.fetchHeadersCases(log); } catch (e) { log.push("failed: " + e); } postMessage(log); };
