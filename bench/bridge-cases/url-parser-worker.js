// url-parser.html's cases, in the page and in a worker: what the URL class makes of a string.
function urlParserCases(log) {
  const show = s => String(s).replace(/[^ -~]/g, c => "\\x" + c.charCodeAt(0).toString(16));
  const parts = u => ["href", "origin", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash"].map(p => show(u[p])).join(" | ");
  const add = (name, f) => { let r; try { r = f(); } catch (e) { r = "throws " + e.name + ": " + show(e.message); } log.push(show(name) + ": " + r); };
  const BASE = "http://User:pw@Base.example:8080/dir/sub/file?bq#bf";
  for (const s of ["HTTPS://h.example", "HtTp://H.Example:80/A", "https://h.example?x", "https://h.example#x", "https:h.example/a", "https:/h.example/a", "https:///h.example/a", "https:\\\\h.example\\a\\b?\\#\\",
    "  https://h.example/a b  ", "ht\ntps://h.ex\tample/a\r\nb?c\td#e\nf", "\u0000https://h.example/\u001f", "https://h.example/\u00e9\u3042\u{1f600}/a b\"<>`{}^|'%zz%41",
    "https://h.example/?a b\"<>`{}^|'%zz\u00e9", "https://h.example/#a b\"<>`{}^|'%zz\u00e9", "https://h.example/\ud800?\ud800#\ud800",
    "https://h.example/a/./b/../c/%2e%2E/d/%2e", "https://h.example/a/..", "https://h.example/../../x", "https://h.example/a//b/", "https://h.example/?", "https://h.example/#", "https://h.example/?#",
    "https://u:p@h.example/", "https://u@h.example/", "https://:p@h.example/", "https://:@h.example/", "https://u s:p@w@h.example/", "https://\u00e9:/@h.example/", "https://@/x",
    "https://h.example:443/", "https://h.example:0/", "https://h.example:00080/", "https://h.example:65535/", "https://h.example:65536/", "https://h.example:/", "https://h.example:8a/", "ws://h.example:80/", "wss://h.example:443/", "ftp://h.example:21/x",
    "https://127.1/", "https://0x7f.0.0.1/", "https://2130706433/", "https://1.2.3.4.5/", "https://256.1.1.1/", "https://1.2.3.08/", "https://h.1/", "https://[::1]/", "https://[0:0:0:0:0:0:0:1]:8/", "https://[::1", "https://[::127.0.0.1]/", "https://[1:2]/",
    "https://b\u00fccher.example/", "https://\uff48.example/", "https://xn--bcher-kva.example/", "https://xn--a/", "https://a%62c.example/", "https://a%00b/", "https://a b/", "https://a<b/", "https://a_b.example/", "https://a..b/", "https://h.example./", "https://\u00ad/", "https://-a-/",
    "https://", "https:", "https://?x", "http://#", "", " ", "/a", "?a", "#a", "a", "//h.example/a", "a:b", "a:", ":a", "1a:b", "a+b-c.d:e",
    "file://h.example/a", "file://localhost/a", "file:a", "FILE:/A/./b", "file:\\\\h\\a", "about:blank", "ABOUT:Blank?x y#z z", "about:srcdoc", "data:text/plain,a b\"<>\u00e9 ?q w#f f", "data: x ",
    "mailto:A@B?x=\u00e9 y", "javascript:alert( '\u00e9' )", "JavaScript:a\nb", "blob:https://h.example/id", "blob:https://H.example:443/id#x", "blob:null/x", "blob:foo://h/x", "foo://H.Example/A/../b?q 'r#s t", "foo://h:80/", "foo://h", "foo:///a", "foo:/a/../b", "foo:/..//a", "foo://\u00e9/", "foo://a b/", "foo://u:p@h:1/x", "foo:\\a", "resource://a/b/../c",
    "https://a^b@h.example/^?^#^", "foo://h/a^b", "foo:/a^b", "foo:a^b", "data:a", "data:,", "DATA:Image/PNG;Base64, A A\nA= =?q q#f f", "data:text/plain; base64 ,a b", "data:text/plain;base64;x,a b", "data:,<svg a='#b' c=\"?d e\">", "javascript:a ? 'b c' : /[?]/ \u00e9 // #x y", "about:blank?\u00e9 \"<>",
    "blob:https://h.example/a b?c d", "javascript://x y%0Aalert(1)/../b", "javascript://A/../b ? /c d/ : 1", "javascript:/a/../b/.test(1)", "data://H.example/a/../b", "data:///x", "about:/../a", "data:,\u0001 \u007f", "https://h.example/%", "https://h.example/a\\b?c\\d", "https://h.example/a\u007fb\u0001c?\u007f\u0001#\u007f\u0001", "https://h.example/[]@:!$&()*+,;=?[]@:!$&()*+,;=/#[]@:!$&()*+,;=/?", "foo://h/?a'b\"<>`{}|^", "https:///\\h.example/a", "HTTPS://H.example:/", "https://h%2Eexample/", "https://h.example%2Fa/"]) {
    add("new " + s, () => parts(new URL(s)));
  }
  for (const [s, b] of [["", BASE], ["#", BASE], ["#n f", BASE], ["?", BASE], ["?n q", BASE], ["x y", BASE], ["./x", BASE], ["../x", BASE], ["../../../x", BASE], [".", BASE], ["..", BASE], ["/x\u00e9", BASE], ["\\x\\y", BASE], ["//N.example", BASE], ["///n/x", BASE], ["\\/\\n/x", BASE], ["/\t/n/x", BASE], ["https:///n/x", BASE], ["#x y", "about:blank?a b#c"], ["", "data:,a?b c#d"], ["#", "javascript:a?b c"],
    ["http:x", BASE], ["http:/x", BASE], ["https:x", BASE], ["HTTP:?z", BASE], ["a:b", BASE], ["a b:c", BASE], ["%2e%2e/x", BASE], ["\n?a\tb", BASE], ["x;p?q", BASE], ["//", BASE], ["//h:99999", BASE],
    ["x", "about:blank"], ["#x", "about:blank"], ["", "about:blank"], ["?x", "about:blank"], ["https://h/", "about:blank"], ["x", "data:text/plain,a"], ["#x", "data:text/plain,a#b"], ["x", "mailto:a"], ["x", "foo://h/a/b"], ["../../x", "foo:/a/b"], ["x", "blob:https://h/id"],
    ["x", "file:///a/b/c"], ["//h/x", "file:///a/b"], ["..", "file:///C:/a"], ["D|/x", "file:///C:/a"], ["x", "nothing"], ["x", ""], ["https://h/", "nothing"], ["https://h/", undefined], ["https://h/", null], ["x", null]]) {
    add("new " + s + " on " + b, () => parts(new URL(s, b)));
    add("canParse " + s + " on " + b, () => URL.canParse(s, b));
  }
  add("base URL object", () => parts(new URL("x", new URL("https://h.example/a/b"))));
  add("base link object", () => new URL("x", { toString: () => "https://h.example/a/b" }).href);
  add("parse", () => typeof URL.parse === "function" ? [URL.parse("x"), URL.parse("X", "https://H.example").href] : "none");
  add("no argument", () => new URL());
  add("called", () => { try { URL("https://h.example/"); } catch (e) { return e.name; } });
  for (const url of ["https://u:p@h.example:81/a/b?q#f", "http://h.example/", "foo://h.example/a?q#f", "foo:a b?q#f", "data:,a b?c d#e", "file:///a/b", "about:blank", "foo:/a"]) {
    const set = (part, v) => add(`${url} ${part} = ${v}`, () => { const u = new URL(url); u[part] = v; return parts(u); });
    for (const v of ["HTTP", "https:", "http:x", "wss://y", "foo", "", "1x", "a b", null]) set("protocol", v);
    for (const v of ["", "a:b@/\u00e9 '", "%41"]) { set("username", v); set("password", v); }
    for (const v of ["X.example", "x.example:82", "x.example:443", "x.example:", "x:y", ":83", "", "x/y", "x?y", "x#y", "x\\y", "a b", "u@x", "[::1]:9", "[::1", "\u00e9.example", "127.1", "x:99999", "x\ty"]) { set("host", v); set("hostname", v); }
    for (const v of ["", "82", "443", "80", "0", "82x", "x82", "99999", " 82", "8\t2", 90, "-1", "00083"]) set("port", v);
    for (const v of ["", "x", "/x y\u00e9?#", "\\x\\y", "../../z", "/a/%2e%2e/z", ...(url.startsWith("file:") ? [] : ["//z"]), "a\tb", ".."]) set("pathname", v);
    for (const v of ["", "?", "x", "?x", "??x", "a b\"<>'#\u00e9", "a\tb", "%zz"]) set("search", v);
    for (const v of ["", "#", "x", "#x", "##x", "a b\"<>`'\u00e9", "a\nb", "\ud800"]) set("hash", v);
    for (const v of ["HTTP://N.example/a b", "", "x", "//n"]) set("href", v);
  }
  add("href after an error", () => { const u = new URL("https://h.example/"); try { u.href = "x"; } catch (e) {} return u.href; });
  // the URL's searchParams is one object, kept with the URL
  const u = new URL("https://h.example/p?a=1&b=a b'~#f"), q = u.searchParams;
  add("searchParams", () => [u.href, [...q].join(";"), q === u.searchParams]);
  add("append", () => { q.append("c", "\u00e9 '~"); return u.href; });
  add("search =", () => { u.search = "?x=1 2"; return [q === u.searchParams, [...q].join(";"), u.href]; });
  add("href =", () => { u.href = "https://h.example/n?y=3"; return [q === u.searchParams, [...q].join(";"), u.href]; });
  add("delete", () => { q.delete("y"); return [u.href, u.search]; });
  add("append to none", () => { q.append("z", ""); return u.href; });
  add("opaque, trailing spaces", () => { const o = new URL("foo:a  ?x=1#f"); o.hash = ""; const one = o.href; o.searchParams.delete("x"); return [one, o.href, o.pathname]; });
  add("JSON", () => JSON.stringify({ u: new URL("HTTPS://h.example/\u00e9") }) + " " + new URL("HTTPS://h.example/\u00e9"));
  add("keys", () => Object.keys(new URL("https://h.example/")).join());
}
if (typeof document === "undefined") onmessage = () => { const log = []; try { urlParserCases(log); } catch (e) { log.push("failed: " + e); } postMessage(log); };
