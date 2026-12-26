// base64-text.html's cases, in the page and in a worker: btoa, atob and TextEncoder.
self.base64TextCases = log => {
  const ascii = s => s.replace(/[^ -~]/g, c => "\\u" + c.charCodeAt(0).toString(16).padStart(4, "0"));
  const add = (title, make) => {
    let r;
    try { r = JSON.stringify(make()); } catch (e) { r = `throws ${e.name} ${e.code} ${e instanceof DOMException}: ${e.message}`; }
    log.push(ascii(`${title}: ${r}`));
  };
  const all = String.fromCharCode(...Array(256).keys());
  const values = [undefined, null, 7, 1.5, true, NaN, -Infinity, { toString: () => "foo" }, { toString: () => "abcd" }, { toString() { throw new RangeError("mine"); } }, Symbol("s"), 10n];

  for (const s of ["", "a", "ab", "abc", "abcd", "\0", "\xff\xff\xc0", all, all + "\u0100", "\u0100", "a\u0100", "ab\u0100", "\ud83d\ude00", "\uff41"]) add("btoa " + s, () => btoa(s));
  // (one-byte text in a string that was made with two bytes a character)
  add("btoa slice", () => btoa(("\u3042" + "h\xe9llo".repeat(10)).slice(1)));
  values.forEach((v, i) => add("btoa value " + i, () => btoa(v)));

  const texts = ["", " ", "=", "==", "===", "====", "a", "ab", "abc", "abcd", "abcde", "abcdef", "ab=", "ab==", "ab===", "ab====", "abc=", "abc==", "abcd=", "abcd==", "abcd===", "abcd====", "abcde=", "abcde==", "abcde===",
    "=a", "=abc", "a=", "a==", "a===", "a=b=", "ab=c", "ab=c=", "ab==cd", "abc=def", "abcd=efg", "ab= =", "ab =\t=", " a b\tc\nd\f\r", "ab\r\n==\n", "ab\vcd", "ab\0cd", "abcd\0", "ab\xa0cd", "ab\u2003cd", "ab\ufeffcd",
    "ab-_", "ab+/", "-", "_abc", "/+/+", "ab.d", "ab\u0141d", "\uff41bcd", "abc\ud800", "zz", "zzz", "//", "///", "AA==", "AB==", "/9==", "AAE=", "AAF=", "YQ==YQ==", "YWJj\n".repeat(3), "\u00e1bcd"];
  for (const s of texts) add("atob " + s, () => atob(s));
  add("atob slice", () => atob(("\u3042" + "YWJj".repeat(10)).slice(1)));
  values.forEach((v, i) => add("atob value " + i, () => atob(v)));
  add("atob of btoa", () => atob(btoa(all)) === all);
  const long = all.repeat(4000);
  add("long", () => { const b = btoa(long), t = atob(b); return [b.length, b.slice(-8), t.length, t === long]; });

  // the functions
  for (const name of ["btoa", "atob"]) {
    const f = self[name];
    add(name + " function", () => [f.name, f.length, String(f)]);
    add(name + " no argument", () => f());
    add(name + " more arguments", () => f("YWJj", "x"));
    add(name + " on null", () => f.call(null, "YWJj"));
    add(name + " on {}", () => f.call({}, "YWJj"));
    add(name + " on {}, no argument", () => f.call({}));
  }

  const encoder = new TextEncoder();
  const strings = ["", "abc", "\0", "\x7f\x80\xff", "\u07ff\u0800\uffff", "\ud7ff\ue000", "\u{10000}\u{10ffff}", "\ud800", "\udc00", "a\ud800", "\ud800a", "\udc00\ud800", "\ud800\ud800\udc00", "\ufeffa", "h\xe9llo \u3042\u{1f600}"];
  for (const s of strings) add("encode " + s, () => encoder.encode(s).join());
  add("encode nothing", () => [encoder.encode().length, encoder.encode(undefined).length]);
  values.forEach((v, i) => add("encode value " + i, () => encoder.encode(v).join()));
  add("encode long", () => { const b = encoder.encode("a\xe9\u3042\u{1f600}".repeat(50000)); return [b.length, b.slice(-10).join(), b.byteOffset, b.buffer.byteLength]; });

  for (const s of [...strings, "\u{1f600}a", "a\u{1f600}", "\u3042a"]) {
    for (const room of [0, 1, 2, 3, 4, 5, 20]) {
      add(`encodeInto ${s} ${room}`, () => { const bytes = new Uint8Array(room + 3).fill(1); return [encoder.encodeInto(s, bytes.subarray(1, 1 + room)), bytes.join()]; });
    }
  }
  values.forEach((v, i) => add("encodeInto value " + i, () => encoder.encodeInto(v, new Uint8Array(9))));
  for (const [title, make] of Object.entries({ Int8Array: () => new Int8Array(2), Uint8ClampedArray: () => new Uint8ClampedArray(2), DataView: () => new DataView(new ArrayBuffer(2)), ArrayBuffer: () => new ArrayBuffer(2), undefined: () => undefined, object: () => ({}) })) {
    let e;
    try { encoder.encodeInto("a", make()); } catch (x) { e = x; }
    log.push(`encodeInto ${title}: ${e && e.name}`);
  }
  const buffer = new ArrayBuffer(4), detached = new Uint8Array(buffer);
  structuredClone(buffer, { transfer: [buffer] });
  add("encodeInto detached", () => encoder.encodeInto("abc", detached));
  const shared = new Uint8Array(new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true }).buffer, 0, 4);
  add("encodeInto shared", () => [encoder.encodeInto("ab\u3042", shared), shared.join()]);
};
if (typeof document === "undefined") onmessage = () => { const log = []; try { self.base64TextCases(log); } catch (e) { log.push("failed: " + e); } postMessage(log); };
