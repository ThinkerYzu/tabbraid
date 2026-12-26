// url-search-params.html's cases, in the page and in a worker: the entries URLSearchParams makes of a string, and its members.
self.urlSearchParamsCases = log => {
  const ascii = s => s.replace(/[^ -~]/g, c => "\\u" + c.charCodeAt(0).toString(16).padStart(4, "0"));
  const show = params => ascii(JSON.stringify([...params])) + " " + params;
  const add = (title, make) => {
    let r;
    try { r = show(make()); } catch (e) { r = "throws " + e; }
    log.push(ascii(title) + ": " + r);
  };
  const strings = [
    // escapes that are malformed, whole or in part
    "a=%E9", "a=%zz%41", "a=%", "a=%4", "a=%%41", "a=%4%41", "a=%41%", "a=%G1%31", "a=%1G%31", "a=100%&b=%41", "%zz%41=%zz%42", "%E9=1", "%E9",
    "a=% 41", "a=%+41", "a=+%zz+", "a=%2B%zz", "a=%u00e9%41", "a=%\u0661\u0661%41", "a=%\uff14\uff11",
    // bytes that are not UTF-8: cut short, too long, a surrogate, beyond U+10FFFF
    "a=%C3", "a=%C3%A9", "a=%c3%a9", "a=%C3x%A9", "a=%A9", "a=%E3%81", "a=%E3%81%E3%81%82", "a=%F0%9F%98", "a=%F0%9F%98%80", "a=%C0%80", "a=%E0%80%80",
    "a=%ED%A0%80", "a=%ED%A0%BD%ED%B8%80", "a=%F4%90%80%80", "a=%F8%88%80%80%80", "a=%FE%FF", "a=%FF%41", "a=%00", "a=%00%FF", "a=%80%81%82",
    // a BOM stays
    "a=%EF%BB%BFx", "%EF%BB%BFa=1", "\ufeffa=\ufeff", "a=%EF%BB%BF%FF", "a=\ufeff%FF",
    // characters beside escapes, and lone surrogates
    "a=\u00e9%41", "a=\u00e9%zz", "a=\u00e9%E9", "\u3042=\u{1f600}%E9", "a=\ud800", "a=\udc00x", "a=\udc00\ud800", "a=\ud800%41", "a=\ud800%E9", "\ud83d=\ude00", "a=\ud83d&\ude00=b", "a=\ud83d%F0%9F%98%80\ude00",
    // what is split first
    "a%3Db=c%26d", "a=b=c", "a=%3D=%zz", "=", "=%E9", "a", "a=", "&&a=1&&", "&=&", "", "?", "??a=1", "?a=%E9", "%3Fa=1", "a=?", "a;b=%3B", "a=1#%E9", " a = b ", "a=\n\t\u0000", "a\n=%0A%0D",
  ];
  for (const s of strings) {
    add("new " + s, () => new URLSearchParams(s));
    // (the runtime's URL keeps control characters and drops a BOM at the end, another gap)
    if (/[\u0000-\u001f]|\ufeff$/.test(s)) continue;
    add("URL " + s, () => new URL("http://a.test/?" + s.replace(/#/g, "%23")).searchParams);
  }
  // other primitives are strings; a pair and a record are not decoded
  for (const v of [null, undefined, 1.5, true]) add("value " + v, () => new URLSearchParams(v));
  add("String object", () => new URLSearchParams({ toString: () => "a=%E9" }));
  add("sequence", () => new URLSearchParams([["a", "%E9"], ["%zz%41", "+"]]));
  add("record", () => new URLSearchParams({ a: "%E9", "%zz%41": "+" }));
  add("copy", () => new URLSearchParams(new URLSearchParams("a=%E9&%zz%41=+")));
  // read back, and changed through the URL
  const p = new URLSearchParams("a=%E9&%zz%41=1&a=%zz");
  log.push("get " + [p.get("a"), p.get("%zzA"), p.get("%zz%41"), p.getAll("a").join()].map(v => ascii(String(v))).join(" | ") + " " + p.has("%zzA") + " " + p.size);
  const url = new URL("http://a.test/?a=%E9&b=%zz%41");
  log.push("URL before " + url.href);
  url.searchParams.append("c", "%");
  log.push("URL after " + url.href);
  url.search = "?x=%E9%41";
  add("search set", () => url.searchParams);
  // a long value
  const long = new URLSearchParams("a=" + "%E9%C3%A9x".repeat(20000)).get("a");
  log.push("long " + long.length + " " + ascii(long.slice(-6)));
  urlSearchParamsMembers(log, ascii, show, add);
};
// The members (GAPS B518): what each does to the entries, how it converts its arguments, and the URL's side
self.urlSearchParamsMembers = (log, ascii, show, add) => {
  const value = (title, get) => {
    let r;
    try { r = JSON.stringify(get()); } catch (e) { r = "throws " + e; }
    log.push(ascii(title) + ": " + ascii(String(r)));
  };
  // (for errors whose text names a variable of the caller, or a class's constructor: the kind of error alone)
  const kind = (title, get) => value(title, () => { try { return get().toString(); } catch (e) { return "throws a " + e.name; } });
  // `calls`, each [member, ...arguments], on the entries of `init`, and on those of a URL with that query
  const change = (init, ...calls) => {
    const title = JSON.stringify(init) + " " + calls.map(([m, ...args]) => m + "(" + args.map(a => a === undefined ? "undefined" : typeof a === "string" ? JSON.stringify(a) : String(a)) + ")").join(" ");
    add(title, () => { const p = new URLSearchParams(init); for (const [m, ...args] of calls) if (p[m](...args) !== undefined) log.push("a result from " + m); return p; });
    value("URL " + title, () => { const u = new URL("http://a.test/p?" + init + "#h"); for (const [m, ...args] of calls) u.searchParams[m](...args); return [u.href, u.search]; });
  };
  // delete and has, with and without a value
  change("a=1&a=2&b=1", ["delete", "a"]);
  change("a=1&a=2&a=1&b=1", ["delete", "a", "1"]);
  change("a=1&a=2", ["delete", "a", undefined]);
  change("a=1&a=null&a=", ["delete", "a", null]);
  change("a=1&a=2", ["delete", "a", 1]);
  change("a=1", ["delete", "a", "2"], ["delete", "b"]);
  change("a=1", ["delete", "a"]);
  change("a=%zz&b=~", ["delete", "none"]);
  change("1=2&true=3&null=4&undefined=5", ["delete", 1], ["delete", null]);
  const h = new URLSearchParams("a=1&a=2&b=&1=2&null=x&undefined=y&\ufffd=z&c=\ufffd&d=null");
  for (const args of [["a"], ["a", "1"], ["a", "2"], ["a", "3"], ["a", 2], ["a", undefined], ["a", null], ["d", null], ["b", ""], ["b", "x"], ["x"], ["x", undefined], [1], [1, 2], [null], [undefined], ["\ud800"], ["c", "\udfff"], [{ toString: () => "a" }, { toString: () => "2" }]])
    value("has " + args.map(a => typeof a === "string" ? JSON.stringify(a) : String(a)), () => h.has(...args));
  for (const k of ["a", "x", 1, null, undefined, "\ud800", ["a"]]) value("get " + String(k), () => [h.get(k), h.getAll(k)]);
  // set keeps the place of the first entry
  change("a=1&b=2&a=3", ["set", "a", "9"]);
  change("b=2&a=1&a=3&c=4&a=5", ["set", "a", "9"]);
  change("a=1", ["set", "b", "2"], ["set", "c", ""], ["set", "b", "3"]);
  change("1=a&2=b", ["set", 1, 2], ["set", null, undefined]);
  change("\ufffd=1&a=2", ["set", "\udc00", "\ud800x"]);
  // append
  change("", ["append", "a", "b"], ["append", "a", "b"], ["append", "", ""], ["append", null, undefined], ["append", 1.5, true]);
  change("", ["append", "\ud800", "x\udfff"], ["append", "\ud83d\ude00", "\ude00\ud83d"], ["append", "a&b=c", "+ %~!'()*-._"]);
  // sort: by UTF-16 code units, equal names in their order
  for (const s of ["z=b&a=b&z=a&a=a", "", "b", "\ufffd=x&\ufffc=y&\ufffd=a", "\ufb03&\u{1f308}", "\u{1f308}&\uffee&z&\ue000", "\u00e9&e\ufffd&e&\u0301", "bbb&bb&aaa&aa=x&aa=y", "z=z&=f&=t&=x", "a\u{1f308}&a\u{1f4a9}", "B=1&a=2&A=3&b=4&10=5&9=6", "a=%zz&a=~"]) change(s, ["sort"]);
  value("sort ignores arguments", () => { const p = new URLSearchParams("b&a"); p.sort(() => 0); return p.toString(); });
  add("sort many", () => { const p = new URLSearchParams(); for (let i = 0; i < 300; i++) p.append("k" + i * 7 % 10, i); p.sort(); return p; });
  // missing arguments and ones that cannot be converted
  for (const m of ["append", "delete", "get", "getAll", "has", "set", "sort", "toString"]) for (const args of [[], ["a"], [Symbol("s")], ["a", Symbol("s")], [{ toString() { throw new RangeError("page"); } }, "a"]])
    value(m + " with " + args.length + " " + args.map(a => typeof a), () => { const p = new URLSearchParams("a=1"), r = p[m](...args); return [r === undefined ? "undefined" : r, p.toString()]; });
  for (const m of ["append", "delete", "get", "getAll", "has", "set"]) kind(m + " with an object that has no string", () => new URLSearchParams("a=1")[m]({ __proto__: null }, "a"));
  value("order of conversions", () => { const seen = [], arg = n => ({ toString() { seen.push(n); return n; } }), p = new URLSearchParams("n=v"); for (const m of ["append", "set", "has", "delete"]) p[m](arg("n"), arg("v")); return [seen, p.toString()]; });
  value("a conversion that changes the entries", () => { const p = new URLSearchParams("a=1&b=2"); p.set("a", { toString() { p.delete("a"); return "3"; } }); return p.toString(); });
  // the constructor
  add("pairs converted", () => new URLSearchParams([["\ud800", "\udc00"], [1, null], new Set(["x", undefined])]));
  add("record converted", () => new URLSearchParams({ "a\ud800": "\udc00", b: 1, c: null, d: undefined }));
  add("record with names equal after conversion", () => new URLSearchParams({ "\ud835x": "1", xx: "2", "\ud83dx": "3" }));
  add("record with a symbol", () => new URLSearchParams({ a: "1", [Symbol("s")]: "2" }));
  add("record with hidden keys", () => new URLSearchParams(Object.defineProperty(Object.defineProperty({ a: "1" }, "b", { value: "2" }), Symbol("s"), { value: "3" })));
  add("record of a symbol", () => new URLSearchParams({ a: Symbol("s") }));
  add("record, a key removed by a getter", () => new URLSearchParams({ get a() { delete this.b; return "1"; }, b: "2", c: "3" }));
  value("record, the reads of a proxy", () => { const seen = [], p = new URLSearchParams(new Proxy({ b: "1", a: "2" }, { ownKeys(t) { seen.push("ownKeys"); return Reflect.ownKeys(t); }, getOwnPropertyDescriptor(t, k) { seen.push("desc " + String(k)); return Reflect.getOwnPropertyDescriptor(t, k); }, get(t, k) { seen.push("get " + String(k)); return t[k]; } })); return [seen, p.toString()]; });
  add("function", () => new URLSearchParams(Object.assign(function () {}, { a: 1 })));
  add("String object with an iterator", () => new URLSearchParams(new String("ab")));
  add("array", () => new URLSearchParams(["ab", "cd"]));
  for (const [title, init] of Object.entries({ "symbol": Symbol("s"), "pair of 1": [["a"]], "pair of 3": [["a", "b", "c"]], "second pair of 0": [["a", "b"], []], "not a pair": [1], "null pair": [null], "pair of a symbol": [["a", Symbol("s")]] }))
    add("constructor " + title, () => new URLSearchParams(init));
  for (const [title, init] of Object.entries({ "iterator not callable": { [Symbol.iterator]: 1 }, "iterator null": { [Symbol.iterator]: null, a: 1 }, "iterator gives 1": { [Symbol.iterator]: () => 1 } }))
    kind("constructor " + title, () => new URLSearchParams(init));
  kind("called without new", () => URLSearchParams("a"));
  // while iterating
  value("sorted while iterating", () => { const p = new URLSearchParams("c=1&b=2&a=3"), seen = []; for (const [k] of p) { seen.push(k); if (seen.length === 1) p.sort(); } return seen; });
  value("set while iterating", () => { const p = new URLSearchParams("a=1&b=2&a=3&c=4"), seen = []; for (const [k, v] of p) { seen.push(k + v); if (seen.length === 1) p.set("a", "9"); } return seen; });
  value("deleted while iterating", () => { const p = new URLSearchParams("a=1&b=2&a=3&c=4"), seen = []; p.forEach((v, k) => { seen.push(k + v); p.delete(k, v); }); return [seen, p.toString()]; });
  // the URL's side
  value("the URL changed", () => { const u = new URL("http://a.test/?b=1&a=2"), p = u.searchParams, r = []; u.search = "?d=1&c=2"; p.sort(); r.push(u.href, u.searchParams === p); u.href = "http://b.test/?z=1&z=2"; p.delete("z", "1"); r.push(u.href, p.has("z", "2")); p.delete("z"); r.push(u.href, p.size); p.set("n", "\ud800"); r.push(u.href); return r; });
  value("a copy of a URL's", () => { const u = new URL("http://a.test/?b=1&a=2"), p = new URLSearchParams(u.searchParams); p.sort(); return [u.href, p.toString()]; });
  value("a URL without a path", () => { const u = new URL("data:x  ?b&a#h"), r = []; u.searchParams.sort(); r.push(u.href); u.searchParams.delete("a"); u.searchParams.delete("b"); r.push(u.href); return r; });
  for (const spec of ["data:space    ?test", "data:space    ?test#h", "data:space    ?test&x"]) value("the last entry deleted: " + spec, () => { const u = new URL(spec); u.searchParams.delete("test"); return [u.href, u.pathname, u.search]; });
  // the shape
  const proto = URLSearchParams.prototype;
  value("own names", () => Object.getOwnPropertyNames(proto).sort());
  value("in the page's order", () => { const names = []; for (const k in proto) names.push(k); return names; });
  for (const m of ["append", "delete", "get", "getAll", "has", "set", "sort", "toString", "forEach"]) value("shape " + m, () => { const d = Object.getOwnPropertyDescriptor(proto, m); return [d.value.name, d.value.length, d.writable, d.enumerable, d.configurable, "prototype" in d.value, String(d.value).replace(/\s+/g, " ")]; });
  value("constructor length", () => URLSearchParams.length);
  for (const m of ["append", "delete", "get", "has", "set", "sort"]) value("receiver " + m, () => proto[m].call({}, "a", "b"));
  value("replaced built-ins", () => {
    const saved = [Array.prototype.push, Array.prototype.filter, Array.prototype.sort, Array.prototype.find];
    const p = new URLSearchParams("b=1&a=2&b=3");
    try { for (const m of ["push", "filter", "sort", "find"]) Array.prototype[m] = () => { throw new Error("the page's " + m); }; p.append("a", "0"); p.set("b", "9"); p.sort(); p.delete("a", "0"); return [p.get("b"), p.has("a")]; }
    finally { ["push", "filter", "sort", "find"].forEach((m, i) => { Array.prototype[m] = saved[i]; }); }
  });
};
if (typeof document === "undefined") onmessage = () => { const log = []; self.urlSearchParamsCases(log); postMessage(log); };
