// (task 1868e) Plain objects and arrays in the forms the writer reads through plainObjectData, and
// the ones it leaves to the Debugger: values of every kind, null and class prototypes, frozen, sealed
// and non-extensible objects, non-default flags, accessors, symbol keys, private elements, index-like
// names, holes, sparse arrays, arrays with other properties or a read-only length, shared and cyclic
// references, document.all as a value, many objects of one shape and of several. Saved with and
// without plainObjectData the graphs must be the same (checkpoint_restore,
// same_graph_through_debugger); a restored page's `plain` must be what makePlain() makes
// (plainCheck). Nothing here depends on the clock.
// (document.all: a page without the bridge takes it from the test aid, which goes before the save,
// as in collections.js; a restored page has it here)
var plainAll = typeof checkpointFixtureMember === "function" ?
  checkpointFixtureMember("Document", "all")[0].call(document) : document.all;
delete globalThis.checkpointFixtureMember;
function makePlain() {
  const all = plainAll;
  class Point { constructor(x) { this.x = x; } norm() { return Math.abs(this.x); } }
  class Secret { #v; constructor(v) { this.#v = v; } read() { return this.#v; } }
  class Method { #m() { return 7; } call() { return this.#m(); } }
  const shared = { s: 1 };
  const cyclic = { name: "cycle" };
  cyclic.self = cyclic;
  const nullProto = Object.create(null);
  nullProto.k = 1;
  const readOnly = {};
  Object.defineProperty(readOnly, "r", { value: 2, enumerable: true });
  const hidden = { visible: 1 };
  Object.defineProperty(hidden, "hidden", { value: 3, writable: true, configurable: true });
  const accessor = { get g() { return 1; }, set g(v) {}, d: 4 };
  const holes = [1, , 3];
  const sparse = [];
  sparse[40] = "far";
  const extra = [1, 2];
  extra.label = "extra";
  const lengthReadOnly = [1, 2];
  Object.defineProperty(lengthReadOnly, "length", { writable: false });
  const elementFlags = [1, 2];
  Object.defineProperty(elementFlags, 1, { value: 2, enumerable: false });
  const elementAccessor = [1];
  Object.defineProperty(elementAccessor, 0, { get() { return 1; }, enumerable: true, configurable: true });
  const symbolArray = [1];
  symbolArray[Symbol.iterator] = null;
  return {
    kinds: { n: 1.5, i: 7, s: "text", e: "", z: null, u: undefined, t: true, f: false, big: 10n, neg0: -0, nan: NaN,
      inf: Infinity, ninf: -Infinity, huge: 1e21, tiny: 5e-324, lone: "\ud800x", pair: "😀",
      unique: Symbol("u"), registered: Symbol.for("plain"), known: Symbol.iterator },
    nullProto, nullProto2: Object.assign(Object.create(null), { k: 2 }),
    frozen: Object.freeze({ f: 1 }), sealed: Object.seal({ s: 1 }), closed: Object.preventExtensions({ n: 1 }),
    readOnly, hidden, accessor,
    symbolKeys: { [Symbol.iterator]: 1, plain: 2 }, registeredKey: { [Symbol.for("k")]: 3 }, uniqueKey: { [Symbol("q")]: 5 },
    names: { 1: "a", 0: "b", x: "c", "01": "d", "4294967295": "e", "": "f", "ключ": "g", "__proto__x": "h" },
    protoName: JSON.parse('{"__proto__": 1}'),
    point: new Point(3), points: [new Point(1), new Point(2)], derived: Object.assign(Object.create(new Point(5)), { y: 6 }),
    secret: new Secret(9), method: new Method(),
    arrays: { dense: [1, "two", { three: 3 }, [4]], holes, sparse, extra, lengthReadOnly, frozen: Object.freeze([1, 2]),
      closed: Object.preventExtensions([1, 2]), elementFlags, elementAccessor, symbolArray, empty: [],
      nullProto: Object.setPrototypeOf([1], null), objectProto: Object.setPrototypeOf([1, 2], Object.prototype),
      arrayProto: Object.setPrototypeOf({ z: 1 }, Array.prototype) },
    nested: { a: { b: { c: [{ d: 1 }, { d: 2 }] } } },
    shared: [shared, shared, { s: 2 }, { s: 3, t: 4 }, { t: 4, s: 3 }], cyclic,
    functions: { named: function named() { return 1; }, arrow: () => 2 },
    // (an object whose typeof is "undefined")
    all: { all, list: [all] },
    rows: Array.from({ length: 300 }, (_, i) => ({ i, square: i * i, name: "n" + i, odd: i % 2 === 1 })),
    mixed: Array.from({ length: 40 }, (_, i) => i % 2 ? { a: i } : { b: i, a: i }),
  };
}
var plain = makePlain();

// Throws unless `actual` is a copy of `expected` (another makePlain()'s): the same prototypes (the
// same built-in, or prototypes alike), extensibility, own keys in order, descriptors and values, the
// same sharing of objects, and private elements read back by their methods.
function plainCheck(actual, expected) {
  const seen = new Map();
  const where = [];
  const fail = why => { throw new Error("plain " + where.join(".") + ": " + why); };
  const sameSymbol = (a, b) => String(a) === String(b) && Symbol.keyFor(a) === Symbol.keyFor(b);
  const compare = (a, b) => {
    if (typeof a !== typeof b) fail("type " + typeof a + " / " + typeof b);
    if (typeof a === "symbol") return sameSymbol(a, b) || fail("symbol " + String(a));
    if ((typeof a !== "object" && typeof a !== "function") || a === null || b === null) {
      return Object.is(a, b) || fail(String(a) + " / " + String(b));
    }
    if (seen.has(a)) return seen.get(a) === b || fail("shared differently");
    seen.set(a, b);
    // (a function by its name and length: the loader writes a class with private elements again)
    if (typeof a === "function") return (a.name === b.name && a.length === b.length) || fail("function " + a.name);
    const [pa, pb] = [Object.getPrototypeOf(a), Object.getPrototypeOf(b)];
    if (pa !== pb) {
      where.push("[[Prototype]]");
      compare(pa, pb);
      where.pop();
    }
    if (Object.isExtensible(a) !== Object.isExtensible(b)) fail("extensibility");
    const [ka, kb] = [Reflect.ownKeys(a), Reflect.ownKeys(b)];
    if (ka.length !== kb.length) fail("keys " + ka.map(String) + " / " + kb.map(String));
    ka.forEach((key, i) => {
      const same = typeof key === "symbol" ? typeof kb[i] === "symbol" && sameSymbol(key, kb[i]) : key === kb[i];
      if (!same) fail("key " + String(key));
      const [da, db] = [Object.getOwnPropertyDescriptor(a, key), Object.getOwnPropertyDescriptor(b, kb[i])];
      where.push(String(key));
      for (const flag of ["writable", "enumerable", "configurable"]) if (da[flag] !== db[flag]) fail(flag);
      if ("value" in da) compare(da.value, db.value);
      else {
        compare(da.get, db.get);
        compare(da.set, db.set);
      }
      where.pop();
    });
    // (an instance, not a class's prototype: its private elements through its class's methods)
    if (!Object.hasOwn(a, "constructor")) {
      for (const read of ["read", "call", "norm"]) {
        if (typeof a[read] === "function" && !Object.is(a[read](), b[read]())) fail(read + "() " + a[read]() + " / " + b[read]());
      }
    }
    return true;
  };
  compare(actual, expected);
  return seen.size;
}
