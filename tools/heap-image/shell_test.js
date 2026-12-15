// (task ecc1f) The heap image experiment's engine checks, run in the patched SpiderMonkey shell
// (tools/heap-image/run-shell-tests.sh). Two processes: `write` builds the fixture and writes its
// image and digest; `read` restores the image in a fresh process and checks it.
//
//   js shell_test.js write <dir> [records]
//   js shell_test.js read <dir> [zeal mode[:frequency]] [contiguous|indexed]
//   js shell_test.js refuse <dir> [format 3 image]
//
// The fixture is synthetic-js's data model (records of five numbers or booleans in one array) plus
// the forms the plan names: an object reachable twice, a cycle, a property and an element naming
// the same object, an array with fixed elements, an object with dynamic slots, -0, NaN and the
// infinities. Objects the image must refuse are candidates too and must come back as not admitted.
// (task 520ac) Strings: todo records with rope titles, Latin-1, two-byte, lone surrogate, empty,
// inline and long strings, a dependent string, atoms (one the reading process never makes itself),
// one string named by many cells, strings in array elements.
// (task 72925) A read places the cells in one mapped range (contiguous, the default) or takes each
// from the zone's free lists (indexed, the earlier loader); the contiguous read checks that every
// cell lies in the range, each kind's cells in ascending addresses, the zone's heap grew by the
// range's arenas, and the cells left it at the relocating GC.
// (task c268c, format 4) Object references are offsets in that range: the contiguous read checks
// that every cell lies at the offset the writer computed, from a range start that differs from the
// previous read's; `refuse` re-encodes object words to name headers, padding, the inside of a cell,
// unused slots and arenas and offsets past the range, and reads an image of format 3.

const [mode, dir, extra] = scriptArgs;

function fail(message) {
  print("FAIL " + message);
  quit(1);
}
function check(cond, message) {
  if (!cond) fail(message);
}
// the shell has no TextEncoder; every text written here is ASCII
function ascii(text) {
  const bytes = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) {
    if (text.charCodeAt(i) > 0x7f) fail("not ASCII");
    bytes[i] = text.charCodeAt(i);
  }
  return bytes;
}

// A canonical text of the graph from `root`: every object by first-visit number, its class, its
// prototype, its own property names and descriptor bits in order, and its values; -0 and NaN by name.
function digest(root) {
  const seen = new Map();
  const out = [];
  const id = v => {
    if (!seen.has(v)) {
      seen.set(v, seen.size);
      list.push(v);
    }
    return "#" + seen.get(v);
  };
  seen.set(root, 0);
  const show = v => {
    if (v !== null && typeof v === "object") return id(v);
    if (Object.is(v, -0)) return "-0";
    if (typeof v === "number" && v !== v) return "NaN";
    // (task 520ac) strings by their code units, so the digest stays ASCII
    if (typeof v === "string") {
      return "string:" + JSON.stringify(v.replace(/[^\x20-\x7e]/g, c => "\\u" + c.charCodeAt(0).toString(16).padStart(4, "0")));
    }
    return typeof v + ":" + String(v);
  };
  const list = [root];
  for (let i = 0; i < list.length; i++) {
    const o = list[i];
    const proto = Object.getPrototypeOf(o);
    const kind = Array.isArray(o) ? "A" : "O";
    const p = proto === Object.prototype ? "Op" : proto === Array.prototype ? "Ap" : "?";
    const props = Reflect.ownKeys(o).map(k => {
      const d = Object.getOwnPropertyDescriptor(o, k);
      const bits = (d.writable ? "w" : "-") + (d.enumerable ? "e" : "-") + (d.configurable ? "c" : "-");
      return String(k) + "/" + bits + "=" + show(d.value);
    });
    out.push(i + ":" + kind + p + (Object.isExtensible(o) ? "" : "!") + "{" + props.join(",") + "}");
  }
  return out.join("\n");
}

function fixture(records) {
  const store = [];
  for (let i = 0; i < records; i++) store.push({ id: i, row: (i / 5) | 0, cell: i % 5, value: i * 0.5, done: false });
  const shared = { name: 1, label: 2 };
  const a = { kind: 1, peer: null, shared };
  const b = { kind: 2, peer: a, shared };
  a.peer = b; // a cycle
  const fixed = [1, 2]; // fixed elements
  const wide = {};
  for (let i = 0; i < 24; i++) wide["k" + i] = i % 3 === 0 ? shared : i; // dynamic slots
  const numbers = { negZero: -0, nan: NaN, inf: Infinity, ninf: -Infinity, big: 2 ** 40, frac: 0.1, t: true, u: undefined, n: null };
  const both = { prop: shared, list: [shared, a] }; // a property and an element naming one object
  // (task 520ac) strings
  const todos = [];
  const sharedTitle = "shared " + "title " + records; // a rope named by many cells
  for (let i = 0; i < records; i++) {
    todos.push({ id: i, title: "Task number " + i + ": write the report for project " + (i % 37), note: i % 10 ? sharedTitle : "", done: false });
  }
  const base = "abcdefghijklmnopqrstuvwxyz0123456789".repeat(5);
  const texts = {
    latin1: "text", twoByte: "h\u00e9llo \u2603", lone: "\ud800x", empty: "", inline: "short",
    long: "x".repeat(3000) + "y", dependent: base.substring(3, 70), twoByteRope: "\u00e9" + records + "\u2603",
    deepRope: (() => { let r = ""; for (let i = 0; i < 2000; i++) r = r + String.fromCharCode(97 + i % 26); return r; })(),
    atom: "id", index: "42",
    // an atom made from a computed name: the reading process never atomizes it itself
    imageOnlyAtom: Object.keys({ ["imageOnlyAtom" + records]: 1 })[0],
    list: ["a", sharedTitle, "\u00e9" + records, sharedTitle],
  };
  const root = { store, shared, a, b, fixed, wide, numbers, both, empty: {}, emptyArray: [], todos, texts };
  // refused, each for one reason; `holder` only because it points at a refused object
  const refusedObjects = {
    symbol: { s: Symbol("x") },
    frozen: Object.freeze({ x: 1 }),
    holey: [1, , 3],
    sealedArray: Object.seal([1, 2]),
    accessor: { get g() { return 1; } },
    fn: function () {},
    proto: Object.create({ z: 1 }),
    nonEnumerable: Object.defineProperty({}, "h", { value: 1, writable: true, configurable: true }),
    indexKey: { 0: 1 },
    symbolKey: { [Symbol.iterator]: 1 },
    dictionary: (() => { const o = { p: 1, q: 2, r: 3 }; delete o.q; return o; })(),
    usedAsProto: (() => { const o = { p: 1 }; Object.create(o); return o; })(),
    bigint: { n: 1n },
  };
  refusedObjects.holder = { inner: refusedObjects.symbol };
  return { root, refusedObjects };
}

// Every object reachable from `root` through own data property values, in first-visit order.
function reachable(root) {
  const seen = new Set([root]);
  const list = [root];
  for (let i = 0; i < list.length; i++) {
    for (const k of Reflect.ownKeys(list[i])) {
      const d = Object.getOwnPropertyDescriptor(list[i], k);
      const v = d.value;
      if (v !== null && typeof v === "object" && !seen.has(v)) {
        seen.add(v);
        list.push(v);
      }
    }
  }
  return list;
}

if (mode === "write") {
  const records = extra ? Number(extra) : 1000;
  const { root, refusedObjects } = fixture(records);
  const candidates = reachable(root);
  const refusedList = Object.values(refusedObjects);
  const all = candidates.concat(refusedList);
  const image = heapImageWrite(all);
  for (let i = 0; i < candidates.length; i++) check(image.cellOf[i] >= 0, "candidate " + i + " not admitted");
  const names = Object.keys(refusedObjects);
  for (let i = 0; i < refusedList.length; i++) {
    check(image.cellOf[candidates.length + i] === -1, "refused object admitted: " + names[i]);
  }
  check(image.cells === candidates.length, "cell count");
  check(image.offsets.length === image.cells && image.rangeBytes % 2 ** 20 === 0, "offsets");
  os.file.writeTypedArrayToFile(dir + "/image.bin", image.bytes);
  os.file.writeTypedArrayToFile(dir + "/offsets.txt", ascii(image.offsets.join("\n")));
  os.file.writeTypedArrayToFile(dir + "/digest.txt", ascii(digest(root)));
  os.file.writeTypedArrayToFile(dir + "/addresses.txt",
    ascii(candidates.slice(0, 50).map(o => objectAddress(o)).join("\n")));
  print("WRITE cells=" + image.cells + " shapes=" + image.shapes + " refused=" + image.refused + " strings=" + image.strings +
    " bytes=" + image.bytes.length);
  quit(0);
}

if (mode === "read") {
  // a zeal mode, and optionally its frequency: "14" or "14:5000"
  const zealMode = extra ? Number(extra.split(":")[0]) : 0;
  const zealFrequency = extra && extra.includes(":") ? Number(extra.split(":")[1]) : zealMode === 7 ? 1 : 50;
  const contiguous = scriptArgs[3] !== "indexed";
  const bytes = os.file.readFile(dir + "/image.bin", "binary");
  const expected = os.file.readFile(dir + "/digest.txt");
  const sourceAddresses = os.file.readFile(dir + "/addresses.txt").split("\n");
  const heapBefore = gcparam("gcBytes");
  if (zealMode) gczeal(zealMode, zealFrequency);
  const cells = heapImageRead(bytes, { contiguous });
  const stats = heapImageStats();
  const heapAfter = gcparam("gcBytes");
  check(stats.contiguous === contiguous, "contiguous " + stats.contiguous);
  if (contiguous) {
    // (task 72925) every cell in the range, the range whole aligned chunks, the arenas counted
    check(stats.inRange === cells.length, stats.inRange + " of " + cells.length + " cells in the range");
    check(stats.ascending, "a kind's cells not in ascending addresses");
    check(stats.rangeStart % 2 ** 20 === 0 && stats.rangeBytes === stats.chunks * 2 ** 20, "range not whole aligned chunks");
    check(stats.chunks === Math.ceil(stats.arenas / 252), stats.arenas + " arenas in " + stats.chunks + " chunks");
    // (no GC between the two reads without zeal: the zone's heap holds at least the range's arenas)
    if (!zealMode) check(heapAfter - heapBefore >= stats.arenas * 4096, "heap grew " + (heapAfter - heapBefore) + " for " + stats.arenas + " arenas");
    // (task c268c) every cell at the offset the writer gave its references, read right after the read
    const offsets = heapImageCellOffsets();
    const written = os.file.readFile(dir + "/offsets.txt").split("\n").map(Number);
    check(offsets.length === written.length, "offsets " + offsets.length + " of " + written.length);
    let misplaced = 0;
    for (let i = 0; i < offsets.length; i++) if (offsets[i] !== written[i]) misplaced++;
    check(misplaced === 0, misplaced + " cells not at their written offset");
    // and from another base than the previous contiguous read's (another process: ASLR)
    let earlierStart = null;
    try {
      earlierStart = os.file.readFile(dir + "/range-start.txt");
    } catch (e) {}
    check(earlierStart !== String(stats.rangeStart), "range at the previous read's start " + earlierStart);
    os.file.writeTypedArrayToFile(dir + "/range-start.txt", ascii(String(stats.rangeStart)));
  } else {
    check(stats.inRange === 0 && stats.chunks === 0, "indexed read made a range");
    check(heapImageCellOffsets().every(o => o === -1), "indexed read reported offsets");
  }
  const root = cells[0];
  check(stats.templates === stats.shapes, "objects made through the creation path: " + stats.templates + " for " + stats.shapes + " shapes");
  check(cells.length === stats.cells, "cell count");
  // the cell order is the writer's candidate order: reachable(root) of the restored root
  const order = reachable(root);
  for (let i = 0; i < order.length; i++) check(order[i] === cells[i], "cell " + i + " is not the object at its place");
  check(digest(root) === expected, "restored graph differs from the source");
  // identity, aliases, cycles, values
  check(root.a.peer.peer === root.a, "cycle");
  check(root.a.shared === root.b.shared && root.shared === root.a.shared, "alias");
  check(root.both.prop === root.both.list[0] && root.both.list[1] === root.a, "property and element alias");
  check(Object.is(root.numbers.negZero, -0) && Number.isNaN(root.numbers.nan) && root.numbers.inf === Infinity && root.numbers.ninf === -Infinity, "special numbers");
  check(root.wide.k23 === 23 && root.wide.k21 === root.shared, "dynamic slots");
  check(root.fixed.length === 2 && root.fixed[1] === 2, "fixed elements");
  const store = root.store;
  const n = store.length;
  check(store[n - 1].id === n - 1 && store[7].cell === 2 && store[7].value === 3.5, "records");
  // (task 520ac) strings: contents, and one string per distinct source string
  const texts = root.texts, todos = root.todos;
  check(todos[7].title === "Task number 7: write the report for project 7" && todos[11].note === "shared title " + todos.length, "todo strings");
  check(texts.twoByte === "h\u00e9llo \u2603" && texts.lone === "\ud800x" && texts.empty === "" && texts.long.length === 3001, "texts");
  check(texts.imageOnlyAtom === "imageOnlyAtom" + todos.length && texts.list[2] === "\u00e9" + todos.length, "atoms and elements");
  // every distinct value string made once: todos' titles, the shared title, the note "" and the texts
  check(stats.strings > todos.length && stats.strings < todos.length + 30, "strings made: " + stats.strings);
  // a full GC that collects atoms: an atom only the restored cells name must survive it
  gc();
  check(texts.imageOnlyAtom === "imageOnlyAtom" + todos.length && texts.atom === "id", "atoms after a full GC");
  // addresses of this process, not the writer's
  const here = order.slice(0, 50).map(o => objectAddress(o));
  for (let i = 0; i < here.length; i++) check(here[i] !== sourceAddresses[i], "cell " + i + " at its source address");
  // and not an earlier restoring process's (each read leaves its addresses for the next)
  let earlier = null;
  try {
    earlier = os.file.readFile(dir + "/restored-addresses.txt").split("\n");
  } catch (e) {}
  let sameAsEarlier = 0;
  if (earlier) for (let i = 0; i < here.length; i++) if (here[i] === earlier[i]) sameAsEarlier++;
  check(sameAsEarlier === 0, sameAsEarlier + " cells at an earlier restore's address");
  os.file.writeTypedArrayToFile(dir + "/restored-addresses.txt", ascii(here.join("\n")));

  // mutation: the usual paths work on restored cells
  store[0].id = "changed";
  store[1].extra = { added: true }; // a new property: a shape change
  delete store[2].done;
  root.fixed.push(3, 4, 5); // fixed elements grow into a buffer
  root.wide.k0 = null;
  todos[0].title += " (edited)"; // a rope over a restored string
  check(store[0].id === "changed" && store[1].extra.added && !("done" in store[2]) && root.fixed[4] === 5, "mutation");
  // minor GC: nursery objects stored into restored objects and elements
  for (let i = 0; i < 100; i++) store[i * 3].young = { i };
  const before = n;
  for (let i = 0; i < 5000; i++) store.push({ id: before + i, young: [i] }); // grows the elements buffer
  minorgc();
  for (let i = 0; i < 100; i++) check(store[i * 3].young.i === i, "nursery object in a restored slot");
  check(store[before + 4999].young[0] === 4999 && store.length === before + 5000, "elements buffer growth");
  store.length = before;
  delete store[1].extra;
  for (let i = 0; i < 100; i++) delete store[i * 3].young;
  store[0].id = 0;
  store[2].done = false; // re-added last: the shape differs, the digest of values not
  todos[0].title = todos[0].title.slice(0, -" (edited)".length);

  // compacting GC: every arena relocates
  // (zeal off for this one GC: under mode 4 the pre-barrier verifier keeps it from compacting; and,
  // task 520ac, for reading the addresses on both sides of it: a zeal 14 compacting GC during a read
  // can move a cell after its address was read, and the relocating GC then put it back there)
  if (zealMode) gczeal(0);
  const addressesBefore = order.slice(0, 2000).map(o => objectAddress(o));
  const inRange = a => { const x = parseInt(a, 16); return x >= stats.rangeStart && x < stats.rangeStart + stats.rangeBytes; };
  // (task 72925) before the relocating GC, the sampled cells are still in the range, unless a
  // zeal mode whose GCs compact (the incremental ones run shrinking GCs in a debug build, and 14) has
  // moved them already, as it moves any tenured cell
  const inRangeBefore = addressesBefore.filter(inRange).length;
  if (contiguous && [0, 4, 5, 7].includes(zealMode)) check(inRangeBefore === addressesBefore.length, inRangeBefore + " sampled cells in the range before the relocating GC");
  relocatingGC();
  const addressesAfter = order.slice(0, 2000).map(o => objectAddress(o));
  if (zealMode) gczeal(zealMode, zealFrequency);
  let moved = 0;
  for (let i = 0; i < addressesBefore.length; i++) if (addressesBefore[i] !== addressesAfter[i]) moved++;
  check(moved === addressesBefore.length, "cells moved by a relocating GC: " + moved + " of " + addressesBefore.length);
  root.fixed.length = 2;
  // store[2]'s property order changed (done re-added last); put it back to compare the rest
  const s2 = store[2];
  delete s2.id; delete s2.row; delete s2.cell; delete s2.value; delete s2.done;
  Object.assign(s2, { id: 2, row: 0, cell: 2, value: 1, done: false });
  root.wide.k0 = root.shared;
  check(digest(root) === expected, "graph after mutation round trip and relocating GC");
  gc();
  if (zealMode) gczeal(0);
  print("READ ok zeal=" + zealMode + " cells=" + stats.cells + " shapes=" + stats.shapes + " buffers=" + stats.buffers +
    " strings=" + stats.strings + " checkMs=" + stats.checkMs.toFixed(2) + " shapesMs=" + stats.shapesMs.toFixed(2) +
    " stringsMs=" + stats.stringsMs.toFixed(2) + " installMs=" + stats.installMs.toFixed(2) +
    " (allocMs=" + stats.allocMs.toFixed(2) + " writeMs=" + stats.writeMs.toFixed(2) + " relocations=" + stats.relocations + ")" +
    " moved=" + moved + (earlier ? " differs-from-earlier-restore" : "") +
    (contiguous ? " range: chunks=" + stats.chunks + " arenas=" + stats.arenas + " registerMs=" + stats.registerMs.toFixed(2) +
      " inRange=" + stats.inRange + " atOffsets=all rangeStart=0x" + stats.rangeStart.toString(16) +
      " sampledInRangeBefore=" + inRangeBefore : " indexed"));
  quit(0);
}

if (mode === "refuse") {
  // Each check refused by one changed byte: the bytes are read with the image's own layout, so the
  // offsets come from walking it here.
  const good = os.file.readFile(dir + "/image.bin", "binary");
  const view = new DataView(good.buffer);
  // (format 4) the range layout's constants, then per kind its number, thing size, slots and first
  // thing offset
  let at = 8 + 4 + 5 + 4;
  const L = {
    chunkSize: view.getUint32(at, true), arenasPerChunk: view.getUint16(at + 4, true),
    firstArenaOffset: view.getUint32(at + 6, true), arenaHeaderSize: view.getUint16(at + 10, true),
    cellAlign: good[at + 12],
  };
  at += 13;
  const kinds = good[at];
  const kindInfo = [];
  for (let k = 0; k < kinds; k++) {
    const p = at + 1 + k * 6;
    const thingSize = view.getUint16(p + 1, true), first = view.getUint16(p + 4, true);
    kindInfo.push({ thingSize, first, per: (4096 - first) / thingSize });
  }
  at += 1 + kinds * 6;
  const layoutEnd = at;
  // (task 2f8a2, format 2) var counts; (task 520ac, format 3) string entries: flags, var length, chars
  const varAt = p => { let v = 0, n = 0; for (;;) { const b = good[p + n]; v += (b & 0x7f) * 2 ** (7 * n); n++; if (!(b & 0x80)) return { v, n }; } };
  const unzigzag = v => (v % 2 ? -(v + 1) / 2 : v / 2);
  const stringCount = view.getUint32(at, true); at += 4;
  const stringAt = [];
  for (let i = 0; i < stringCount; i++) {
    stringAt.push(at);
    const flags = good[at];
    const len = varAt(at + 1);
    at += 1 + len.n + len.v * (flags & 1 ? 2 : 1);
  }
  const shapesAt = at;
  const shapeCount = view.getUint32(at, true); at += 4;
  const shapeInfo = [];
  for (let i = 0; i < shapeCount; i++) {
    shapeInfo.push({ at, clasp: good[at] });
    const keys = view.getUint32(at + 6, true);
    at += 10 + keys * 4;
  }
  // the cells: a tag byte and a variable payload per word
  const cellsAt = at;
  const firstKey = view.getUint32(shapeInfo.find(s => view.getUint32(s.at + 6, true) > 0).at + 10, true);
  const cellCount = varAt(at);
  at += cellCount.n;
  // (format 4) the cells of each kind, and from them the range's layout, as the engine computes it
  const kindCountsAt = at;
  const perKind = [];
  for (let k = 0; k < kinds; k++) {
    const c = varAt(at);
    perKind.push(c.v);
    at += c.n;
  }
  const firstArena = [];
  let totalArenas = 0;
  for (let k = 0; k < kinds; k++) {
    firstArena.push(totalArenas);
    totalArenas += Math.ceil(perKind[k] / kindInfo[k].per);
  }
  const chunks = Math.ceil(totalArenas / L.arenasPerChunk);
  const arenaOffset = a => Math.floor(a / L.arenasPerChunk) * L.chunkSize + L.firstArenaOffset + (a % L.arenasPerChunk) * 4096;
  const slotOffset = (k, slot) => arenaOffset(firstArena[k] + Math.floor(slot / kindInfo[k].per)) + kindInfo[k].first +
    (slot % kindInfo[k].per) * kindInfo[k].thingSize;
  const firstCell = at;
  const firstShape = varAt(firstCell).v;
  // Walk every word, decoding object indices: the first array cell (the root's store), a one-byte
  // object payload that some byte value sends out of range, and the NaN double's second byte.
  // (format 4) every object word: where it is, its length and its target offset in units
  const objectWords = [];
  let arrayCell = -1, arrayLengthAt = -1, firstWordAt = -1, nanAt = -1;
  let stringPayloadAt = -1, stringOutOfRange = -1;
  let lastObject = 0, lastString = 0;
  for (let c = 0; c < cellCount.v; c++) {
    const cellAt = at;
    const shape = varAt(at);
    at += shape.n;
    let words;
    if (shapeInfo[shape.v].clasp === 1) {
      const capacity = varAt(at + 1);
      const length = varAt(at + 1 + capacity.n);
      if (arrayCell < 0) { arrayCell = cellAt; arrayLengthAt = at + 1 + capacity.n + length.n - 1; }
      at += 1 + capacity.n + length.n;
      words = length.v;
    } else {
      words = view.getUint32(shapeInfo[shape.v].at + 6, true);
    }
    for (let w = 0; w < words; w++) {
      const tag = good[at];
      if (firstWordAt < 0 && arrayCell === cellAt) firstWordAt = at;
      if (tag === 4 || tag === 5 || tag === 6) {
        const payload = varAt(at + 1);
        if (tag === 6) {
          // (a payload's last byte changed, so its length stays: the first value of it that sends the
          // index out of range)
          if (stringPayloadAt < 0 && payload.n <= 2) {
            const low = payload.n === 2 ? good[at + 1] & 0x7f : 0, scale = payload.n === 2 ? 128 : 1;
            for (let b = 0; b < 128; b++) {
              const target = lastString + unzigzag(low + b * scale);
              if (target < 0 || target >= stringCount) { stringPayloadAt = at + payload.n; stringOutOfRange = b; break; }
            }
          }
          lastString += unzigzag(payload.v);
        }
        if (tag === 5) {
          lastObject += unzigzag(payload.v);
          objectWords.push({ at, n: 1 + payload.n, units: lastObject });
        }
        at += 1 + payload.n;
      } else if (tag >= 8) {
        if (tag === 10 && good[at + 1] === 0x7f && good[at + 2] === 0xf8) nanAt = at + 2;
        at += 1 + (tag - 8);
      } else {
        at += 1;
      }
    }
  }
  check(at === good.length, "walk ended at " + at + " of " + good.length);
  check(arrayCell >= 0 && objectWords.length > 0 && nanAt >= 0 && stringPayloadAt >= 0,
    "walk found no array, object word, string word or NaN");
  // every object word's target is a cell start of the layout
  const starts = new Set();
  for (let k = 0; k < kinds; k++) for (let s = 0; s < perKind[k]; s++) starts.add(slotOffset(k, s));
  check(objectWords.every(w => starts.has(w.units * L.cellAlign)), "an object word names no cell start");
  // The image with object word `m` naming byte offset `offset`: every object word re-encoded, since
  // each is a difference from the one before.
  const varBytes = v => { const out = []; do { out.push((v % 128) | (v >= 128 ? 0x80 : 0)); v = Math.floor(v / 128); } while (v); return out; };
  const zigzag = v => (v < 0 ? -2 * v - 1 : 2 * v);
  const withObjectOffset = (m, offset) => {
    check(offset % L.cellAlign === 0, "offset " + offset + " not in units");
    const out = [];
    let from = 0, last = 0;
    objectWords.forEach((w, i) => {
      for (let p = from; p < w.at; p++) out.push(good[p]);
      const units = i === m ? offset / L.cellAlign : w.units;
      out.push(5, ...varBytes(zigzag(units - last)));
      last = units;
      from = w.at + w.n;
    });
    for (let p = from; p < good.length; p++) out.push(good[p]);
    return new Uint8Array(out);
  };
  // the offsets that name no cell, each of the kind the refusal names
  const target = objectWords[0].units * L.cellAlign;
  const kindWithPadding = kindInfo.findIndex((info, k) => perKind[k] > 0 && info.first - L.cellAlign >= L.arenaHeaderSize);
  const kindWithFreeSlot = perKind.findIndex((count, k) => count % kindInfo[k].per !== 0);
  check(kindWithPadding >= 0 && kindWithFreeSlot >= 0 && totalArenas < chunks * L.arenasPerChunk,
    "the fixture has no padding, free slot or unused arena to name");
  const badOffsets = [
    ["object offset: out of range", chunks * L.chunkSize],
    ["object offset: chunk header", 0],
    ["object offset: chunk header", L.firstArenaOffset - L.cellAlign],
    ["object offset: unused arena", arenaOffset(totalArenas) + kindInfo[0].first],
    ["object offset: arena header", arenaOffset(firstArena[kindWithPadding])],
    ["object offset: arena padding", arenaOffset(firstArena[kindWithPadding]) + kindInfo[kindWithPadding].first - L.cellAlign],
    ["object offset: not a cell start", target + L.cellAlign],
    ["object offset: unused cell slot", slotOffset(kindWithFreeSlot, perKind[kindWithFreeSlot])],
  ];
  const cases = [
    ["magic", 0, b => b ^ 1],
    ["version", 8, b => b + 1],
    ["layout", layoutEnd - 2, b => b + 1],
    ["string count", layoutEnd + 3, b => 0xff],
    ["shape class", shapeInfo[0].at, b => 7],
    ["shape flags", shapeInfo[0].at + 5, b => 0x80],
    ["shape count", shapesAt + 3, b => 0x7f],
    ["cell count", cellsAt + cellCount.n - 1, b => b - 1],
    ["cell shape index", firstCell, b => 0x7f],
    ["array length past capacity", arrayLengthAt, b => 0x7f],
    ["array elements form", arrayCell + 1, b => 0],
    ["value word: unknown tag", firstWordAt, b => 7],
    ["value word: string index", stringPayloadAt, b => stringOutOfRange],
    ["string flags", stringAt[0], b => b | 0x80],
    ["key names a string that is not an atom", stringAt[firstKey], b => b & ~2],
    ["value word: double past 8 bytes", firstWordAt, b => 17],
    ["kind counts do not sum to the cell count", kindCountsAt, b => b ^ 1],
    ["value word: non-canonical NaN", nanAt, b => 0xf9],
    ["trailing byte", good.length, null],
  ];
  let refused = 0;
  for (const [name, offset, change] of cases) {
    let bytes;
    if (change === null) {
      bytes = new Uint8Array(good.length + 1);
      bytes.set(good);
    } else {
      bytes = new Uint8Array(good);
      bytes[offset] = change(bytes[offset]) & 0xff;
    }
    let message = null;
    try {
      heapImageRead(bytes);
    } catch (e) {
      message = String(e.message || e);
    }
    check(message !== null && /^(invalid|incompatible) heap image/.test(message), name + ": not refused (" + message + ")");
    print("REFUSED " + name + ": " + message);
    refused++;
  }
  // (task c268c) object words naming no cell, each refused by its own reason
  for (const [name, offset] of badOffsets) {
    let message = null;
    try {
      heapImageRead(withObjectOffset(objectWords.length >> 1, offset));
    } catch (e) {
      message = String(e.message || e);
    }
    check(message === "invalid heap image: " + name, name + " at " + offset + ": " + message);
    print("REFUSED " + name + " (offset " + offset + "): " + message);
    refused++;
  }
  // kind counts that sum to the cell count but do not match the cells' kinds: one cell moved from
  // the first kind that has cells to the one after it
  {
    const counts = perKind.slice();
    const from = counts.findIndex(c => c > 0);
    counts[from]--;
    counts[(from + 1) % kinds]++;
    const out = Array.from(good.subarray(0, kindCountsAt));
    for (const c of counts) out.push(...varBytes(c));
    out.push(...good.subarray(firstCell));
    let message = null;
    try {
      heapImageRead(new Uint8Array(out));
    } catch (e) {
      message = String(e.message || e);
    }
    // (the layout moves with the counts, so an object word naming a moved cell may be refused first)
    check(/^invalid heap image: (more cells of a kind than its count|object offset: )/.test(message), "kind counts moved: " + message);
    print("REFUSED kind counts moved: " + message);
    refused++;
  }
  // the re-encoding itself keeps a good image good: each word naming the cell it named
  check(heapImageRead(withObjectOffset(0, target)).length === cellCount.v, "re-encoded good image");
  // (task c268c) an image of format 3, written by the engine before it: refused by its version
  if (scriptArgs[2]) {
    let message = null;
    try {
      heapImageRead(os.file.readFile(scriptArgs[2], "binary"));
    } catch (e) {
      message = String(e.message || e);
    }
    check(message === "incompatible heap image: format version", "format 3 image: " + message);
    print("REFUSED format 3 image: " + message);
    refused++;
  }
  // the good image still loads after all the refusals
  check(heapImageRead(good).length > 0, "good image after refusals");
  print("REFUSE ok " + refused + " cases, first shape " + firstShape);
  quit(0);
}

fail("usage: shell_test.js write|read|refuse <dir> [arg]");
