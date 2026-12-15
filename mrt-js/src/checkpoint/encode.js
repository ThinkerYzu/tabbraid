// (task c9ec5) The checkpoint writer's binary graph section, made from the graph capture.js built,
// with no JSON text in between. Runs in the debugger realm.
//
// graph(g): the bytes binary.rs `encode_graph` writes for the graph that JSON.stringify(g) would read
// back as, byte for byte, in a Uint8Array and the length used ({bytes, length}). So the image is the
// one the save wrote before c9ec5, when capture.js's JSON text was read into slots and encoded:
// - JSON's view of the values: an object's undefined, function and symbol properties are left out,
//   in an array they are null, as is a number that is not finite; an object with toJSON is what it
//   returns. A BigInt throws, as in JSON.stringify.
// - serde_json's: an object's keys in UTF-8 byte order (its maps are sorted); a number JSON.stringify
//   writes as digits without a fraction or exponent is the integer of those digits (past 2^53 not
//   the number's own value), an i64 if it fits, else a u64, else an f64 like any other number.
// - slots.rs's reading of a record (a shaped object, a dense array, or a value tree) and of a tagged
//   value (`[tag, payload]` with a one-byte tag), and binary.rs's choice of form for each.
// - the string table in first-use order: the shapes' names, then the graph's other keys, then
//   the records'.
// A lone surrogate in any string (a key, a name, a source) throws, as capture.js refused it in the
// JSON text: the image cannot hold one (a string value with one is the `S` form, hex).
(() => {
  // tags (binary.rs): constants rather than properties of an object, which the encoder would read
  // each time (task 6faff)
  const TAG_TREE = 0, TAG_UNDEFINED = 1, TAG_NULL = 2, TAG_FALSE = 3, TAG_TRUE = 4, TAG_INT = 5, TAG_UINT = 6,
    TAG_FLOAT = 7, TAG_SPECIAL = 8, TAG_STRING = 9, TAG_REF = 10, TAG_SYMBOL = 11, TAG_BIGINT = 12, TAG_UTF16 = 13;
  const TREE_NULL = 0, TREE_FALSE = 1, TREE_TRUE = 2, TREE_INT = 3, TREE_UINT = 4, TREE_FLOAT = 5, TREE_STRING = 6,
    TREE_ARRAY = 7, TREE_OBJECT = 8;
  const KIND_TREE = 0, KIND_SHAPED = 1, KIND_ARRAY = 2, KIND_HEAP = 3;
  const SPECIALS = ["-0", "NaN", "Infinity", "-Infinity"];
  const SURROGATE = "lone surrogate in a key, name or source";
  const U32 = 0xffffffff;
  const TWO63 = 1n << 63n;
  const TWO64 = 1n << 64n;

  let buf = new Uint8Array(0);
  let at = 0;
  const scratch = new DataView(new ArrayBuffer(8));
  let strings = new Map();
  let stringList = [];

  function room(n) {
    if (at + n <= buf.length) return;
    const next = new Uint8Array(Math.max(buf.length * 2, at + n, 1 << 16));
    next.set(buf.subarray(0, at));
    buf = next;
  }
  function u8(v) {
    if (at >= buf.length) room(1);
    buf[at++] = v;
  }
  // unsigned LEB128 of a non-negative integer below 2^53
  function varint(v) {
    room(8);
    if (v < 0x80000000) {
      v |= 0;
      while (v >= 0x80) {
        buf[at++] = (v & 0x7f) | 0x80;
        v >>>= 7;
      }
      buf[at++] = v;
      return;
    }
    while (v >= 128) {
      buf[at++] = (v % 128) | 0x80;
      v = Math.floor(v / 128);
    }
    buf[at++] = v;
  }
  function varBig(v) {
    room(10);
    while (v >= 128n) {
      buf[at++] = Number(v & 0x7fn) | 0x80;
      v >>= 7n;
    }
    buf[at++] = Number(v);
  }
  function count(n) {
    if (n > U32) throw new Error("graph part past u32");
    varint(n);
  }
  function f64(v) {
    scratch.setFloat64(0, v, true);
    room(8);
    for (let i = 0; i < 8; i++) buf[at++] = scratch.getUint8(i);
  }
  // The UTF-8 byte count of `s`, whose first `from` code units are ASCII.
  function utf8Length(s, from) {
    let len = from;
    for (let i = from; i < s.length; i++) {
      const c = s.charCodeAt(i);
      if (c < 0x80) len += 1;
      else if (c < 0x800) len += 2;
      else if (c >= 0xd800 && c <= 0xdfff) {
        const d = s.charCodeAt(i + 1);
        if (c > 0xdbff || !(d >= 0xdc00 && d <= 0xdfff)) throw new Error(SURROGATE);
        len += 4;
        i++;
      } else len += 3;
    }
    return len;
  }
  // var byte count, UTF-8
  function text(s) {
    const n = s.length;
    // (task 6faff) most strings are short and ASCII: their length is one byte, written once the
    // characters are copied, in one pass
    if (n < 0x80) {
      room(n + 1);
      const start = at++;
      for (let j = 0; j < n; j++) {
        const c = s.charCodeAt(j);
        if (c >= 0x80) {
          at = start;
          return textOf(s, j);
        }
        buf[at++] = c;
      }
      buf[start] = n;
      return;
    }
    let i = 0;
    while (i < n && s.charCodeAt(i) < 0x80) i++;
    if (i === n) {
      count(n);
      room(n);
      for (let j = 0; j < n; j++) buf[at++] = s.charCodeAt(j);
      return;
    }
    textOf(s, i);
  }
  // text() of `s`, whose first `i` code units are ASCII and not all are
  function textOf(s, i) {
    const n = s.length;
    const len = utf8Length(s, i);
    count(len);
    room(len);
    for (let j = 0; j < n; j++) {
      let c = s.charCodeAt(j);
      if (c < 0x80) buf[at++] = c;
      else if (c < 0x800) {
        buf[at++] = 0xc0 | (c >> 6);
        buf[at++] = 0x80 | (c & 0x3f);
      } else if (c >= 0xd800 && c <= 0xdbff) {
        c = 0x10000 + ((c - 0xd800) << 10) + (s.charCodeAt(++j) - 0xdc00);
        buf[at++] = 0xf0 | (c >> 18);
        buf[at++] = 0x80 | ((c >> 12) & 0x3f);
        buf[at++] = 0x80 | ((c >> 6) & 0x3f);
        buf[at++] = 0x80 | (c & 0x3f);
      } else {
        buf[at++] = 0xe0 | (c >> 12);
        buf[at++] = 0x80 | ((c >> 6) & 0x3f);
        buf[at++] = 0x80 | (c & 0x3f);
      }
    }
  }
  // the string table's index of `s`, added on first use
  function id(s) {
    let i = strings.get(s);
    if (i === undefined) {
      i = stringList.length;
      if (i > U32) throw new Error("strings past u32");
      utf8Length(s, 0);
      strings.set(s, i);
      stringList.push(s);
    }
    varint(i);
  }
  // A finite number as serde_json reads JSON.stringify's text of it: an integer (under `int`,
  // zigzag; under `uint` past i64) or an f64 (under `float`). Past 2^53 that text is the shortest
  // digits that read back as v, not v's own value (2^60 is 1152921504606847000, 2^63 is past i64),
  // or has an exponent (an f64): the integer is the digits'.
  function number(v, int, uint, float) {
    if (Number.isInteger(v)) {
      if (Math.abs(v) <= 0x10000000000000) {
        u8(int);
        varint(v >= 0 ? 2 * v : -2 * v - 1);
        return;
      }
      const digits = String(v);
      if (!digits.includes("e")) {
        const b = BigInt(digits);
        if (b >= -TWO63 && b < TWO63) {
          u8(int);
          varBig(b >= 0n ? b << 1n : (-b << 1n) - 1n);
          return;
        }
        if (b >= 0n && b < TWO64) {
          u8(uint);
          let u = b;
          room(8);
          for (let i = 0; i < 8; i++, u >>= 8n) buf[at++] = Number(u & 0xffn);
          return;
        }
      }
    }
    u8(float);
    f64(v);
  }
  // whether JSON.stringify writes a property of value `v` (in an array: as itself, not null)
  function visible(v) {
    return v !== undefined && typeof v !== "function" && typeof v !== "symbol";
  }
  // `v` as JSON.stringify reads it. `key` is its property name, or its index in an array: made a
  // string only for toJSON (task 6faff: a string per array element was most of the save's garbage).
  function json(v, key) {
    if (v !== null && typeof v === "object" && typeof v.toJSON === "function") return v.toJSON(typeof key === "number" ? String(key) : key);
    if (typeof v === "bigint") throw new TypeError("BigInt value can't be serialized in JSON");
    return v;
  }
  // UTF-8 byte order (serde_json's sorted maps): UTF-16 order but for a surrogate against U+E000 and up
  function byUtf8(a, b) {
    const n = Math.min(a.length, b.length);
    for (let i = 0; i < n; i++) {
      let x = a.charCodeAt(i), y = b.charCodeAt(i);
      if (x === y) continue;
      if (x >= 0xd800 && y >= 0xd800) {
        x = x >= 0xe000 ? x - 0x800 : x + 0x2000;
        y = y >= 0xe000 ? y - 0x800 : y + 0x2000;
      }
      return x - y;
    }
    return a.length - b.length;
  }
  // `keys` in UTF-8 byte order, in place. (task 6faff) The engine's own sort, in UTF-16 order, is the
  // same order unless a key has a surrogate (U+D800 to U+DFFF), and much faster than a comparator
  // written in JS.
  function sortKeys(keys) {
    if (keys.length < 2) return;
    for (let i = 0; i < keys.length; i++) {
      const k = keys[i];
      for (let j = 0; j < k.length; j++) {
        const c = k.charCodeAt(j);
        if (c >= 0xd800 && c <= 0xdfff) {
          keys.sort(byUtf8);
          return;
        }
      }
    }
    keys.sort();
  }
  // The keys JSON.stringify writes of object `v`, in its order (treeObject sorts them).
  function keysOf(v) {
    const keys = Object.keys(v);
    for (let i = 0; i < keys.length; i++) {
      if (visible(json(v[keys[i]], keys[i]))) continue;
      const out = keys.slice(0, i);
      for (let j = i + 1; j < keys.length; j++) {
        if (visible(json(v[keys[j]], keys[j]))) out.push(keys[j]);
      }
      return out;
    }
    return keys;
  }
  // a value tree (binary.rs `tree`), keys from the string table; `v` as json() gives it
  function tree(v) {
    switch (typeof v) {
    case "string": u8(TREE_STRING); text(v); return;
    case "boolean": u8(v ? TREE_TRUE : TREE_FALSE); return;
    case "number":
      if (Number.isFinite(v)) number(v, TREE_INT, TREE_UINT, TREE_FLOAT);
      else u8(TREE_NULL);
      return;
    case "object":
      if (v === null) break;
      if (Array.isArray(v)) {
        u8(TREE_ARRAY);
        count(v.length);
        for (let i = 0; i < v.length; i++) {
          // (task 6faff) strings and small non-negative integers directly, the rest as JSON writes them
          const x = v[i];
          if (typeof x === "string") {
            u8(TREE_STRING);
            text(x);
          } else if (typeof x === "number" && Number.isInteger(x) && x >= 0 && x <= 0x7fffffff) {
            u8(TREE_INT);
            varint(2 * x);
          } else tree(visibleOrNull(json(x, i)));
        }
        return;
      }
      treeObject(v, keysOf(v));
      return;
    }
    u8(TREE_NULL);
  }
  // object `v` as a value tree, with `keys` (JSON's) in serde_json's order. Sorts `keys` in place:
  // every caller passes a list of its own (keysOf's, or graph's rest)
  function treeObject(v, keys) {
    sortKeys(keys);
    u8(TREE_OBJECT);
    count(keys.length);
    for (const k of keys) {
      id(k);
      tree(json(v[k], k));
    }
  }
  function visibleOrNull(v) {
    return visible(v) ? v : null;
  }
  // a tagged value (binary.rs `write_prim`): its tag's form, or a value tree; `p` as json() gives it
  function prim(p) {
    if (Array.isArray(p)) {
      if (p.length === 2) {
        const t = p[0], x = json(p[1], "1");
        if (typeof t === "string" && t.length === 1 && t.charCodeAt(0) < 0x80) {
          switch (typeof x) {
          case "number":
            if (!Number.isFinite(x)) break;
            if (t === "n") {
              number(x, TAG_INT, TAG_UINT, TAG_FLOAT);
              return;
            }
            if ((t === "r" || t === "y") && Number.isInteger(x) && x >= 0 && x <= U32) {
              u8(t === "r" ? TAG_REF : TAG_SYMBOL);
              varint(x);
              return;
            }
            break;
          case "string":
            if (t === "n") {
              const i = SPECIALS.indexOf(x);
              if (i < 0) break;
              u8(TAG_SPECIAL);
              u8(i);
              return;
            }
            if (t === "s" || t === "N" || t === "S") {
              u8(t === "s" ? TAG_STRING : t === "N" ? TAG_BIGINT : TAG_UTF16);
              text(x);
              return;
            }
            break;
          case "boolean":
            if (t !== "b") break;
            u8(x ? TAG_TRUE : TAG_FALSE);
            return;
          }
        }
      } else if (p.length === 1 && (p[0] === "u" || p[0] === "z")) {
        u8(p[0] === "u" ? TAG_UNDEFINED : TAG_NULL);
        return;
      }
    }
    u8(TAG_TREE);
    tree(visibleOrNull(p));
  }
  function isU32(v) {
    return typeof v === "number" && Number.isInteger(v) && v >= 0 && v <= U32;
  }
  // a record's realm field as binary.rs writes it: 0 for none, or undefined for a form it cannot take
  function realmOf(r, has) {
    if (!has) return 0;
    const realm = json(r.realm, "realm");
    return isU32(realm) && realm >= 1 ? realm : undefined;
  }
  // one record (binary.rs `encode_record`, slots.rs's reading of it); `shapes` the binary shapes
  // table's length, or -1 when the table is a value tree
  function record(r, shapes) {
    r = json(r, "");
    if (r === null || typeof r !== "object" || Array.isArray(r)) {
      u8(KIND_TREE);
      tree(visibleOrNull(r));
      return;
    }
    const keys = keysOf(r);
    // (task 6faff) which keys `r` has, in one pass and with no arrays or closures: the save makes
    // one of these per record, and the walk's Debugger makes every minor GC cost its whole
    // wrapper table, so garbage here grew the time faster than the record count
    let hasData = false, hasElements = false, hasType = false, hasShape = false, hasRealm = false,
      hasProto = false, hasExtensible = false, hasProps = false, hasHeap = false, hasOther = false;
    for (let i = 0; i < keys.length; i++) {
      switch (keys[i]) {
      case "heap": hasHeap = true; break;
      case "data": hasData = true; break;
      case "elements": hasElements = true; break;
      case "type": hasType = true; break;
      case "shape": hasShape = true; break;
      case "realm": hasRealm = true; break;
      case "proto": hasProto = true; break;
      case "extensible": hasExtensible = true; break;
      case "props": hasProps = true; break;
      default: hasOther = true;
      }
    }
    // (task ecc1f) a heap image cell's placeholder: {type, heap}
    if (hasHeap && hasType && keys.length === 2) {
      const type = json(r.type, "type"), cell = json(r.heap, "heap");
      if (isU32(type) && isU32(cell)) {
        u8(KIND_HEAP);
        varint(type);
        varint(cell);
        return;
      }
    }
    const data = hasData ? json(r.data, "data") : undefined;
    const elements = hasElements ? json(r.elements, "elements") : undefined;
    const dataList = Array.isArray(data), elementList = Array.isArray(elements);
    if (dataList && !elementList) {
      // the keys besides data: type, shape and perhaps realm
      const shaped = hasType && hasShape && !hasElements && !hasProto && !hasExtensible && !hasProps && !hasOther;
      if (shaped) {
        const type = json(r.type, "type"), shape = json(r.shape, "shape");
        const realm = realmOf(r, hasRealm);
        if (isU32(type) && isU32(shape) && shape < shapes && realm !== undefined) {
          u8(KIND_SHAPED);
          varint(type);
          varint(shape);
          varint(realm);
          count(data.length);
          for (let i = 0; i < data.length; i++) prim(visibleOrNull(json(data[i], i)));
          return;
        }
      }
    } else if (elementList && !dataList) {
      // the keys besides elements: type, proto, extensible, props and perhaps realm
      const array = hasType && hasProto && hasExtensible && hasProps && !hasData && !hasShape && !hasOther;
      if (array) {
        const type = json(r.type, "type"), extensible = json(r.extensible, "extensible"), props = json(r.props, "props");
        const realm = realmOf(r, hasRealm);
        let fields = isU32(type) && realm !== undefined && typeof extensible === "boolean" && Array.isArray(props);
        // each prop is [name, "d", value, flags]: checked here, written below
        for (let i = 0; fields && i < props.length; i++) {
          const p = json(props[i], i);
          if (!Array.isArray(p) || p.length !== 4) {
            fields = false;
            break;
          }
          const name = json(p[0], "0"), d = json(p[1], "1"), flags = json(p[3], "3");
          visibleOrNull(json(p[2], "2"));
          if (typeof name !== "string" || d !== "d" || !(Number.isInteger(flags) && flags >= 0 && flags <= 255)) fields = false;
        }
        if (fields) {
          u8(KIND_ARRAY);
          varint(type);
          varint(realm);
          prim(visibleOrNull(json(r.proto, "proto")));
          u8(extensible ? 1 : 0);
          count(props.length);
          for (let i = 0; i < props.length; i++) {
            const p = json(props[i], i);
            id(json(p[0], "0"));
            u8(json(p[3], "3"));
            prim(visibleOrNull(json(p[2], "2")));
          }
          count(elements.length);
          for (let i = 0; i < elements.length; i++) prim(visibleOrNull(json(elements[i], i)));
          return;
        }
      }
    }
    u8(KIND_TREE);
    treeObject(r, keys);
  }
  // the shapes table as [proto, extensible, names], or null to leave it in the value tree
  function shapesOf(shapes) {
    shapes = json(shapes, "shapes");
    if (!Array.isArray(shapes)) return null;
    const out = [];
    for (let i = 0; i < shapes.length; i++) {
      const s = json(shapes[i], i);
      if (!Array.isArray(s) || s.length !== 3) return null;
      const proto = visibleOrNull(json(s[0], "0")), ext = json(s[1], "1"), names = json(s[2], "2");
      if (typeof ext !== "boolean" || !Array.isArray(names)) return null;
      const list = [];
      for (let j = 0; j < names.length; j++) {
        const name = json(names[j], j);
        if (typeof name !== "string") return null;
        list.push(name);
      }
      out.push([proto, ext, list]);
    }
    return out;
  }

  function graph(g) {
    buf = new Uint8Array(1 << 20);
    at = 0;
    strings = new Map();
    stringList = [];
    try {
      g = json(g, "graph");
      const object = g !== null && typeof g === "object" && !Array.isArray(g);
      const keys = object ? keysOf(g) : [];
      const records = keys.includes("records") ? json(g.records, "records") : undefined;
      let rest = Array.isArray(records) ? keys.filter(k => k !== "records") : keys;
      const shapes = rest.includes("shapes") ? shapesOf(g.shapes) : null;
      let shapeCount = -1;
      if (shapes) {
        shapeCount = shapes.length;
        u8(1);
        count(shapes.length);
        for (const [proto, ext, names] of shapes) {
          prim(proto);
          u8(ext ? 1 : 0);
          count(names.length);
          for (const name of names) id(name);
        }
        rest = rest.filter(k => k !== "shapes");
      } else u8(0);
      treeObject(object ? g : {}, rest);
      if (Array.isArray(records)) {
        u8(1);
        count(records.length);
        for (let i = 0; i < records.length; i++) record(records[i], shapeCount);
      } else u8(0);
      // the string table goes first
      const body = buf.subarray(0, at);
      const bodyLength = at;
      buf = new Uint8Array(1 << 16);
      at = 0;
      count(stringList.length);
      for (const s of stringList) text(s);
      const head = at;
      const out = new Uint8Array(head + bodyLength);
      out.set(buf.subarray(0, head));
      out.set(body, head);
      return { bytes: out, length: out.length };
    } finally {
      buf = new Uint8Array(0);
      strings = new Map();
      stringList = [];
    }
  }

  return { graph };
})()
