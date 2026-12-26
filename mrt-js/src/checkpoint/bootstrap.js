// The checkpoint's table of bootstrap objects (src/checkpoint/mod.rs), shared by the baseline, the
// writer and the loader's check. Runs in the debugger realm and reads the page only through
// Debugger descriptors and the runtime's own location and history accessors, so it calls no page
// code.
//
// Built-in objects are not saved: a saved value that is one is written as its path from a seed
// (a native function ID such as ["Array", "prototype", "push"]), and the destination's bootstrap
// resolves it again. A seed is a global the bootstrap defines, a hidden intrinsic, or the window's
// Location or History. The table holds each seed, its own property values, and the own property
// values of its `prototype`.
//
// Each seed also gets a hash of its table entries' own properties: key, attributes, and a tag of
// the value (primitives as text, objects by class, functions also as native or script and by
// name). A page that changes a built-in changes its seed's hash. (Since task 15e1b a save finds what
// the page changed through the baseline's store, baseline.js, and saves it; since task b9d00 a name
// made after the baseline is compared with its state as made, readMade below, and the hashes check only
// the names made without such a record, which the loader makes again.)
//
// A seed global that does not exist yet (a standard class the global makes on first use) is left
// out, so building the table makes nothing; the names in `force` are made and added. A seed that is
// an accessor (a name made on first read) gets a hash marked "lazy:".
//
// dbg, global: a Debugger and its Debugger.Object for the page global
// seeds: the global names to use as seeds, in order; force: names among them to make if missing
// Returns {table: Map(Debugger.Object -> path), hashes: {seed: hash}, seedOf: Map(Debugger.Object ->
// seed name)}; the table's order is the walk's.
//
// (task 15e1b) bootstrapTable.lines(object, identity, typesOnly, symbolKey) is the fingerprint of one
// object by property, which the baseline keeps and a save compares to say what the page changed:
// {"": its prototype and extensibility, key: its flags and value or accessors}, with object values
// named by `identity` (their place in the baseline's table) rather than by tag, and symbol keys by
// `symbolKey`. With `keys`, only those properties (a window's: reading a standard class the global
// has not made yet would make it), and no "" line.
(() => {
function hash(text) {
  let a = 0x811c9dc5, b = 0x01000193 ^ 0x5bd1e995;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    a = Math.imul(a ^ c, 0x01000193);
    b = Math.imul(b ^ c, 0x5bd1e995) ^ (b >>> 15);
  }
  return (a >>> 0).toString(16).padStart(8, "0") + (b >>> 0).toString(16).padStart(8, "0");
}

function lines(object, identity, typesOnly, symbolKey, keys) {
  const name = value => value instanceof Debugger.Object ? identity(value) :
    typesOnly && typeof value !== "symbol" ? typeof value :
    typeof value === "symbol" ? "symbol:" + String(value.description) : typeof value + ":" + String(value);
  const out = keys ? {} : { "": object.isProxy ? "proxy" : name(object.proto) + " " + object.isExtensible() };
  if (object.isProxy) return out;
  for (const key of keys || object.getOwnPropertyNames().concat(object.getOwnPropertySymbols())) {
    const desc = object.getOwnPropertyDescriptor(key);
    if (!desc) continue;
    const flags = (desc.writable ? "w" : "") + (desc.enumerable ? "e" : "") + (desc.configurable ? "c" : "");
    out[typeof key === "symbol" ? symbolKey(key) : JSON.stringify(key)] = flags + " " +
      ("value" in desc ? name(desc.value) : "get " + name(desc.get) + " set " + name(desc.set));
  }
  return out;
}

function bootstrapTable(dbg, global, seeds, force) {
  // Globals whose value is page state, the window itself, or runtime-internal and mutable.
  const skipped = new Set(["window", "self", "globalThis", "parent", "top", "frames", "document",
    "event", "opener", "frameElement", "length", "closed", "name", "status", "customElements"]);
  const table = new Map();
  const hashes = {};
  const seedOf = new Map();

  // (task b7da4) while hashing a window attribute's object, a primitive by its type: its values are
  // the process's (performance.timeOrigin, the screen's size)
  let typesOnly = false;
  function tag(value) {
    if (!(value instanceof Debugger.Object)) {
      if (typesOnly && typeof value !== "symbol") return typeof value;
      return typeof value === "symbol" ? "symbol:" + String(value.description) : typeof value + ":" + String(value);
    }
    if (!value.callable) return "object:" + value.class;
    return "function:" + (value.script ? "script:" : "native:") + value.name;
  }

  function keyText(key) {
    return typeof key === "symbol" ? "@@" + String(key.description) : JSON.stringify(key);
  }

  // (task 602f2) Namespaces whose constructors are seeds of their own: Intl.NumberFormat and its
  // prototype's methods, Temporal.PlainDate's, which the objects they make reach.
  const namespaces = new Set(["Intl", "Temporal"]);

  // Fingerprint lines for `object`'s own properties. Returns its object values with their paths,
  // each marked for expansion when it is a seed's `prototype` (or a namespace's constructor or its
  // `prototype`, task 602f2).
  function walk(object, path, lines) {
    if (object.isProxy) {
      lines.push(JSON.stringify(path) + " proxy");
      return [];
    }
    const found = [];
    lines.push(JSON.stringify(path) + " " + object.class + " " + object.isExtensible() + " " + tag(object.proto));
    // (task b7da4) the property lines in sorted order: a function's `length` and `name` are made on
    // first use, in the order something first read them (a tag reads `name`), which differs between
    // the source and the restored page
    const own = [];
    const keys = object.getOwnPropertyNames().concat(object.getOwnPropertySymbols());
    for (const key of keys) {
      const desc = object.getOwnPropertyDescriptor(key);
      const flags = (desc.writable ? "w" : "") + (desc.enumerable ? "e" : "") + (desc.configurable ? "c" : "");
      if ("value" in desc) {
        own.push(" " + keyText(key) + " " + flags + " " + tag(desc.value));
        if (typeof key === "string" && desc.value instanceof Debugger.Object) {
          const namespaced = namespaces.has(path[0]) &&
            ((path.length === 1 && desc.value.callable) || (path.length === 2 && key === "prototype"));
          found.push([path.concat([key]), desc.value, (path.length === 1 && key === "prototype") || namespaced]);
        }
      } else {
        own.push(" " + keyText(key) + " " + flags + " get " + tag(desc.get) + " set " + tag(desc.set));
        if (typeof key === "string") {
          if (desc.get) found.push([path.concat([["get", key]]), desc.get, false]);
          if (desc.set) found.push([path.concat([["set", key]]), desc.set, false]);
        }
      }
    }
    lines.push(...own.sort());
    return found;
  }

  // Add the seed `object` as `name`: it, its own property values, and its prototype's.
  function addSeed(name, object) {
    const lines = [];
    const queue = [[[name], object, true]];
    while (queue.length) {
      const [path, value, expand] = queue.shift();
      if (table.has(value)) continue;
      table.set(value, path);
      seedOf.set(value, name);
      const children = walk(value, path, lines);
      if (expand) queue.push(...children);
    }
    hashes[name] = hash(lines.join("\n"));
  }

  const raw = global.unsafeDereference();
  for (const name of seeds) {
    if (skipped.has(name) || name.startsWith("__mrt") || name.startsWith("%")) continue;
    if (!force.includes(name) && !isDefined(raw, name)) continue;
    const desc = global.getOwnPropertyDescriptor(name);
    if (!desc) {
      hashes[name] = "missing";
    } else if (desc.value instanceof Debugger.Object) {
      addSeed(name, desc.value);
    } else if (desc.get) {
      // an accessor: a name made on first read (an interface's lazy name, task 67c73), marked so a
      // save can tell it from a changed built-in once it is resolved
      hashes[name] = "lazy:" + hash(tag(desc.get) + " " + tag(desc.set));
    } else {
      hashes[name] = hash(tag(desc.value) + " " + !!desc.writable + " " + !!desc.get);
    }
  }
  // Intrinsics no global names: the prototypes of generator and async functions, and the
  // constructors' own prototypes (%TypedArray% for Uint8Array, for example).
  const hidden = {
    "%GeneratorFunction.prototype%": "(function* () {})",
    "%AsyncFunction.prototype%": "(async function () {})",
    "%AsyncGeneratorFunction.prototype%": "(async function* () {})",
  };
  for (const [name, source] of Object.entries(hidden)) {
    const made = global.executeInGlobal(source);
    if (made && made.return instanceof Debugger.Object && made.return.proto) addSeed(name, made.return.proto);
  }
  // (task 3180d) %ThrowTypeError%, the getter and setter of a strict call's arguments object's
  // `callee`, which no global reaches
  const strictArguments = global.executeInGlobal("(function () { \"use strict\"; return arguments; })()");
  const callee = strictArguments && strictArguments.return instanceof Debugger.Object &&
    strictArguments.return.getOwnPropertyDescriptor("callee");
  if (callee && callee.get instanceof Debugger.Object && !callee.get.script) addSeed("%ThrowTypeError%", callee.get);
  const typed = isDefined(raw, "Uint8Array") && global.getOwnPropertyDescriptor("Uint8Array");
  if (typed && typed.value instanceof Debugger.Object && typed.value.proto) addSeed("%TypedArray%", typed.value.proto);
  // (task ad7a0) the prototypes of array and string iterators, the prototypes of new ones the
  // window's own iterator methods make; only while those are the engine's natives of their name
  for (const [seed, ctor, key, name, receiver] of [["%ArrayIteratorPrototype%", "Array", "values", "values", "[]"],
    ["%StringIteratorPrototype%", "String", Symbol.iterator, "[Symbol.iterator]", "''"]]) {
    const c = global.getOwnPropertyDescriptor(ctor);
    const proto = c && c.value instanceof Debugger.Object && c.value.getOwnPropertyDescriptor("prototype");
    const desc = proto && proto.value instanceof Debugger.Object &&
      proto.value.getOwnPropertyDescriptor(typeof key === "symbol" ? global.makeDebuggeeValue(key) : key);
    const fn = desc && desc.value;
    if (!(fn instanceof Debugger.Object) || fn.script || fn.isProxy || fn.isBoundFunction || fn.name !== name) continue;
    const made = fn.call(global.executeInGlobal(receiver).return);
    if (made && made.return instanceof Debugger.Object && made.return.proto) addSeed(seed, made.return.proto);
  }
  // The window's Location and History (task 0f663), which bridge.js's [LegacyUnforgeable] and
  // read-only accessors return. They are read by calling the accessor, and only when that accessor
  // is the runtime's (a page could replace `history`); the hash covers their own properties, so an
  // expando on one changes its seed's hash.
  for (const [seed, name] of [["%Location%", "location"], ["%History%", "history"]]) {
    const desc = global.getOwnPropertyDescriptor(name);
    const get = desc && desc.get;
    if (!get || !get.script || !["prelude.js", "bridge.js"].includes(get.script.url)) continue;
    const got = get.call(global);
    if (got && got.return instanceof Debugger.Object && !got.return.callable) addSeed(seed, got.return);
  }
  // (task b7da4) The objects behind the window's attributes that bridge.js's guardGlobal made
  // accessors of, keeping the values in its windowValues: the window's Performance, Navigator,
  // Screen, Crypto and storage areas, made when the bridge loads. Each is read from windowValues,
  // found through the attribute's accessor while that is the runtime's; an attribute whose accessor
  // only wraps another (made on first use) is not there. A page that replaced the attribute leaves
  // its seed out. restore.js's WINDOW_VALUES lists the same names.
  for (const name of ["performance", "navigator", "clientInformation", "screen", "crypto", "localStorage", "sessionStorage"]) {
    const desc = global.getOwnPropertyDescriptor(name);
    const get = desc && desc.get;
    const env = get && get.script && ["prelude.js", "bridge.js"].includes(get.script.url) && get.environment &&
      get.environment.find("windowValues");
    const values = env && env.getVariable("windowValues");
    const held = values instanceof Debugger.Object && values.getOwnPropertyDescriptor(name);
    if (!held || !(held.value instanceof Debugger.Object)) continue;
    typesOnly = true;
    addSeed("%window." + name + "%", held.value);
    typesOnly = false;
  }
  // (task cdad1) The objects the window makes once and keeps (prelude.js's __mrt.madeOnce): its
  // trustedTypes, crypto.subtle, scheduler and navigator's locks, made on first use, and navigator's
  // permissions and storage, made when the bridge loads. Each is read through the runtime's reader,
  // which makes nothing; one not made yet is left out. As the window's attribute objects, primitives
  // are hashed by type. restore.js resolves "%made.<name>%" through the same entry's maker.
  // (prelude.js's MADE_ONCE_NAMES lists the same names)
  const MADE_ONCE = ["trustedTypes", "crypto.subtle", "scheduler", "navigator.locks", "navigator.clipboard", "navigator.permissions", "navigator.storage", "navigator.userActivation",
    "cssRuleListHandler", "adoptedHandler"];
  for (const name of MADE_ONCE) {
    const object = madeOnceObject(global, name);
    if (!object) continue;
    typesOnly = true;
    addSeed("%made." + name + "%", object);
    typesOnly = false;
  }
  return { table, hashes, seedOf };
}
// The object the window `global` (a Debugger.Object) made once under `name` (prelude.js's
// __mrt.madeOnce), read through the runtime's reader, which makes nothing; null when it is not made
// yet or the reader is not the runtime's.
function madeOnceObject(global, name) {
  const mrt = global.getOwnPropertyDescriptor("__mrt");
  const madeOnce = mrt && mrt.value instanceof Debugger.Object && mrt.value.getOwnPropertyDescriptor("madeOnce");
  const entry = madeOnce && madeOnce.value instanceof Debugger.Object && madeOnce.value.getOwnPropertyDescriptor(name);
  const pair = entry && entry.value instanceof Debugger.Object ? entry.value : null;
  const read = pair && pair.getOwnPropertyDescriptor("0");
  const fn = read && read.value;
  if (!(fn instanceof Debugger.Object) || !fn.callable || !fn.script || !["prelude.js", "bridge.js"].includes(fn.script.url)) return null;
  const got = fn.call(undefined);
  return got && got.return instanceof Debugger.Object && !got.return.callable ? got.return : null;
}
// A symbol key's text in lines (task 15e1b): a well-known symbol's name, a registered one's key, or
// "@@u" and its index in `symbols` (the baseline's unique symbols, added to with `add`); "@@?" for one
// not there.
const wellKnown = new Map(Object.getOwnPropertyNames(Symbol).filter(name => typeof Symbol[name] === "symbol")
  .map(name => [Symbol[name], name]));
function symbolKey(key, symbols, add) {
  if (wellKnown.has(key)) return "@@W:" + wellKnown.get(key);
  const registered = Symbol.keyFor(key);
  if (registered !== undefined) return "@@Y:" + JSON.stringify(registered);
  let i = symbols.indexOf(key);
  if (i < 0 && add) i = symbols.push(key) - 1;
  return i < 0 ? "@@?" : "@@u" + i;
}
bootstrapTable.lines = lines;
// (task 15e1b) one object's lines as one hash, in the key order of `lines`
bootstrapTable.linesHash = object => hash(Object.keys(object).sort().map(key => key + " " + object[key]).join("\n"));
bootstrapTable.symbolKey = symbolKey;
// (task d1db6) for capture.js: a %made.<name>% seed's current object
bootstrapTable.madeOnceObject = madeOnceObject;
// (task b9d00) The built-in globals a window made after its baseline, from the records CheckpointMade
// keeps (checkpointMade(global): layout in native_checkpoint.h), `global` the window's Debugger.Object:
// per name, its objects in walk order (an object's first record only), their paths (a getter's
// segment ["get", key], a value under a well-known symbol's ["@@", name]), their properties as made
// ({proxy, proto, extensible, props: [[key, flags, value or getter, setter]]}), and a hash of that
// state, by the same lines as the table's hashes. [] for undefined.
bootstrapTable.readMade = (records, global) => {
  const out = [];
  if (records === undefined) return out;
  const wrap = v => v !== null && (typeof v === "object" || typeof v === "function") ? global.makeDebuggeeValue(v) : v;
  const tag = value => !(value instanceof Debugger.Object) ?
    (typeof value === "symbol" ? "symbol:" + String(value.description) : typeof value + ":" + String(value)) :
    !value.callable ? "object:" + value.class : "function:" + (value.script ? "script:" : "native:") + value.name;
  const keyText = key => typeof key === "symbol" ? "@@" + String(key.description) : JSON.stringify(String(key));
  const flagText = flags => (flags & 1 ? "w" : "") + (flags & 2 ? "e" : "") + (flags & 4 ? "c" : "");
  const parts = ["get", "set", "@@", "get@@", "set@@"];
  for (let r = 0; r < records.length; r++) {
    const list = records[r];
    const length = list.length;
    const name = list[0];
    const objects = [], paths = [], copies = [], kept = [], seen = new Set();
    let at = 1;
    while (at < length) {
      const object = wrap(list[at]), parent = list[at + 1], kind = list[at + 2], segment = list[at + 3];
      const proto = wrap(list[at + 4]), extensible = list[at + 5], count = list[at + 6];
      at += 7;
      const props = [];
      for (let k = 0; k < count; k++, at += 4) props.push([typeof list[at] === "number" ? String(list[at]) : list[at], list[at + 1], wrap(list[at + 2]), wrap(list[at + 3])]);
      if (seen.has(object) || (parent >= 0 && kept[parent] < 0)) {
        kept.push(-1);
        continue;
      }
      seen.add(object);
      kept.push(objects.length);
      paths.push(parent < 0 ? [name] : paths[kept[parent]].concat([kind === 0 ? String(segment) : [parts[kind - 1], segment]]));
      objects.push(object);
      copies.push({ proxy: count < 0, proto, extensible, props });
    }
    const lines = [];
    copies.forEach((copy, i) => {
      if (copy.proxy) {
        lines.push(JSON.stringify(paths[i]) + " proxy");
        return;
      }
      lines.push(JSON.stringify(paths[i]) + " " + objects[i].class + " " + copy.extensible + " " + tag(copy.proto));
      lines.push(...copy.props.map(([key, flags, a, b]) => " " + keyText(key) + " " + flagText(flags) + " " +
        (flags & 8 ? "get " + tag(a) + " set " + tag(b) : tag(a))).sort());
    });
    out.push({ name, objects, paths, copies, hash: hash(lines.join("\n")) });
  }
  return out;
};
// (task b9d00) Whether `object` (a Debugger.Object) differs from `copy`, its state as made
// (readMade): its prototype, extensibility, or any own property's key, attributes or value (by
// identity). A proxy is not compared.
bootstrapTable.madeChanged = (object, copy) => {
  if (copy.proxy) return false;
  if (object.proto !== copy.proto || object.isExtensible() !== copy.extensible) return true;
  const keys = object.getOwnPropertyNames().concat(object.getOwnPropertySymbols());
  if (keys.length !== copy.props.length) return true;
  const made = new Map(copy.props.map(prop => [prop[0], prop]));
  for (const key of keys) {
    const prop = made.get(key);
    const desc = object.getOwnPropertyDescriptor(key);
    if (!prop || !desc) return true;
    const accessor = !("value" in desc);
    const flags = (desc.writable && !accessor ? 1 : 0) | (desc.enumerable ? 2 : 0) | (desc.configurable ? 4 : 0) | (accessor ? 8 : 0);
    if (flags !== prop[1] || (accessor ? desc.get !== prop[2] || desc.set !== prop[3] : !Object.is(desc.value, prop[2]))) return true;
  }
  return false;
};
return bootstrapTable;
})()
