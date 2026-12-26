// text-decoder.html's cases, in the page and in a worker: TextDecoder's UTF-8.
self.textDecoderCases = log => {
  const units = s => (s.length > 40 ? s.length + " " : "") + s.slice(-40).replace(/[^ -~]/g, c => "\\u" + c.charCodeAt(0).toString(16).padStart(4, "0"));
  const add = (title, make) => {
    let r;
    try { r = make(); r = typeof r === "string" ? units(r) : JSON.stringify(r); } catch (e) { r = `throws ${e.name}: ${e.message}`; }
    log.push(`${title}: ${r}`);
  };
  const kinds = { plain: {}, fatal: { fatal: true }, ignoreBOM: { ignoreBOM: true }, both: { fatal: true, ignoreBOM: true } };
  const hex = s => Uint8Array.from(s ? s.split(" ") : [], b => parseInt(b, 16));

  // each length, its limits, and every way to be malformed; whole, and one byte a call
  const inputs = ["", "61", "00", "7f", "c2 80", "c3 bf", "c4 80", "df bf", "e0 a0 80", "ed 9f bf", "ee 80 80", "ef bf bf", "f0 90 80 80", "f4 8f bf bf",
    "80", "bf 61", "c0 80", "c1 bf", "c3", "c3 61", "c3 c3 a9", "e0 80 80", "e0 9f bf", "e2", "e2 82", "e2 82 61", "e2 28 a1", "ed a0 80", "ed a0 bd ed b8 80",
    "f0 80 80 80", "f0 8f bf bf", "f0 9f", "f0 9f 98", "f0 9f 98 61", "f0 9f 98 f0 9f 98 80", "f4 90 80 80", "f5 80 80 80", "ff", "fe ff", "ff fe 61 00",
    "ef bb bf", "ef bb bf 61", "ef bb bf ef bb bf 61", "61 ef bb bf", "ef bb", "ef bb 61", "ef", "ef bb bf ff", "ff ef bb bf", "e9 61 c3 a9", "61 c3 a9 e2 82 ac f0 9f 98 80 62"];
  for (const [kind, options] of Object.entries(kinds)) {
    for (const input of inputs) {
      const bytes = hex(input);
      add(`${kind} ${input}`, () => new TextDecoder("utf-8", options).decode(bytes));
      add(`${kind} ${input}, by byte`, () => {
        const d = new TextDecoder("utf-8", options), out = [];
        for (const b of bytes) try { out.push(units(d.decode(Uint8Array.of(b), { stream: true }))); } catch (e) { out.push(e.name); }
        for (const last of [undefined, bytes]) try { out.push(units(d.decode(last))); } catch (e) { out.push(e.name); }
        return out;
      });
    }
  }

  // a decoder used again: after a stream, after an error, with a BOM in each place
  const calls = {
    "BOM twice": [["ef bb bf 61"], ["ef bb bf 62"]],
    "BOM in a stream": [["ef bb bf 61", 1], ["ef bb bf 62", 1], [""], ["ef bb bf 63"]],
    "BOM in parts": [["ef", 1], ["bb", 1], ["bf", 1], ["61", 1], ["ef bb bf"], ["ef bb bf 62"]],
    "empty calls, then a BOM": [["", 1], ["", 1], ["ef bb bf 61"]],
    "error, then a BOM": [["ff"], ["ef bb bf 61"], ["ef bb bf 62"]],
    "error in a stream, then a BOM": [["61 ff", 1], ["ef bb bf 61", 1], ["62"], ["ef bb bf 63"]],
    "error at the end, then the rest": [["61 e2 82"], ["ac 62"], ["63"]],
    "unfinished, then the end": [["61 e2 82", 1], [""], ["63"]],
    "unfinished, then another character": [["f0 9f", 1], ["61 e2", 1], ["82 ac c3", 1], ["a9"]],
    "error before an unfinished character": [["ff e2 82", 1], ["ac 61"], ["62"]],
  };
  for (const [kind, options] of Object.entries(kinds)) {
    for (const [title, list] of Object.entries(calls)) {
      const d = new TextDecoder("utf-8", options);
      add(`${kind}, ${title}`, () => list.map(([input, stream]) => { try { return units(d.decode(hex(input), { stream: !!stream })); } catch (e) { return e.name; } }));
    }
  }

  // long texts, with the first character that is not ASCII or Latin-1 in different places
  const encoder = new TextEncoder();
  for (const [title, text] of Object.entries({ ascii: "0123456789abcdef".repeat(5000), latin1: "a".repeat(999) + "\xe9\xff".repeat(3000), late: "a\xe9".repeat(3000) + "\u0100", wide: "\u3042b\xe9\u20ac\u{1f600}".repeat(5000) })) {
    const bytes = encoder.encode(text);
    add(`long ${title}`, () => [new TextDecoder().decode(bytes) === text, new TextDecoder("utf-8", { fatal: true }).decode(bytes) === text, new TextDecoder().decode(bytes.subarray(1)).length]);
    for (const size of [1, 7, 1000]) add(`long ${title} by ${size}`, () => {
      const d = new TextDecoder("utf-8", { fatal: true });
      let s = "";
      for (let i = 0; i < Math.min(bytes.length, 9000); i += size) s += d.decode(bytes.subarray(i, i + size), { stream: true });
      return [s.length, text.startsWith(s)];
    });
    const broken = bytes.slice();
    broken[broken.length - 1] = 0xff;
    add(`long ${title} broken`, () => new TextDecoder().decode(broken));
    add(`long ${title} broken, fatal`, () => new TextDecoder("utf-8", { fatal: true }).decode(broken));
  }

  // what decode accepts
  const buffer = hex("61 c3 a9 e2 82 ac 62 00").buffer;
  const values = { nothing: [], undefined: [undefined], buffer: [buffer], Uint8Array: [new Uint8Array(buffer, 1, 2)], Int8Array: [new Int8Array(buffer, 3, 3)], Uint16Array: [new Uint16Array(buffer, 2, 2)],
    DataView: [new DataView(buffer, 1, 5)], Float64Array: [new Float64Array(buffer)], "empty view": [new Uint8Array(buffer, 8)], null: [null], string: ["a"], number: [1], array: [[97]], object: [{}] };
  for (const [title, args] of Object.entries(values)) {
    let r;
    try { r = units(new TextDecoder().decode(...args)); } catch (e) { r = e.name; }
    log.push(`decode ${title}: ${r}`);
  }
  const shared = new Uint8Array(new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true }).buffer, 0, 6);
  shared.set(hex("61 c3 a9 e2 82 ac"));
  add("decode shared", () => new TextDecoder().decode(shared));
  const resizable = new ArrayBuffer(3, { maxByteLength: 6 });
  add("decode resizable", () => new TextDecoder().decode(resizable));
  add("decode resizable view", () => new TextDecoder().decode(new Uint8Array(resizable)));
  const gone = new ArrayBuffer(4), view = new Uint8Array(gone);
  structuredClone(gone, { transfer: [gone] });
  add("decode detached", () => new TextDecoder().decode(gone));
  add("decode detached view", () => new TextDecoder().decode(view));
};
if (typeof document === "undefined") onmessage = () => { const log = []; try { self.textDecoderCases(log); } catch (e) { log.push("failed: " + e); } postMessage(log); };
