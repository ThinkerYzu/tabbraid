// url-search-params.html's cases, in the page and in a worker: the entries URLSearchParams makes of a string.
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
};
if (typeof document === "undefined") onmessage = () => { const log = []; self.urlSearchParamsCases(log); postMessage(log); };
