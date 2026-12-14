// The checkpoint's view of the runtime's own JS state (src/checkpoint/mod.rs, task c280b): what
// prelude.js and bridge.js keep in their closures and private tables. Shared by the baseline, the
// writer and the loader's check. Runs in the debugger realm and reads the page only through
// Debugger descriptors and environments, and collections with this realm's built-ins, so it calls
// no page code.
//
// A restore runs the runtime's bootstrap again, so its state is not saved as a graph. Instead the
// baseline fingerprints it and a save compares: each slot whose fingerprint changed, and each slot
// that holds a page object, must have a rule (mod.rs RUNTIME_RULES), or the page is refused by name.
//
// The walk starts at the runtime's roots: the window's properties named in `roots` (with their
// getters and setters) and the `__mrt` objects. It follows a script function into the scopes it
// closes over, a plain object or array into its own properties, and a collection into its values
// (a weak collection's keys are only checked). It does not enter a page object (`isPage`), a proxy,
// a native object, or another window's object (task 5da5c: each window's runtime is checked apart).
// Each slot has a key that names it the same way in every process made by the
// same build: a scope binding is "<file>:<line>/<depth> <name>" (the nearest enclosing function's
// script, and how many scopes up it is), an object's property is its holder's key with ".<name>"
// (".#" for an index), a collection's values its key with "[]". A key's fingerprint lists a tag per
// slot of that key: a primitive's value, an object's class, a collection's or an array's size. The
// caller checks the slots' values for page objects.
//
// A bootstrap object (`isBuiltin`: an interface, its prototype; the hashes cover them) is walked
// through but its properties are not slots: what changes there is a changed built-in, saved apart
// (task 15e1b, capture.js builtinChanges); so is a changed global the roots name.
//
// dbg, global: a Debugger and its Debugger.Object for the page global
// roots: global names to start from; isPage(object): whether to stop at a page object;
// isBuiltin(object): whether it is in the bootstrap table
// Returns {tags: {key: "tag,tag"}, slots: Map(key -> [slot]), holders: Map(key -> [object])}: a slot
// is {env, name} or {object, name}, and holders lists the collections and objects found under a key.
(function runtimeState(dbg, global, roots, isPage, isBuiltin) {
  const tags = new Map();
  const slots = new Map();
  const seen = new Set();
  const seenEnv = new Set();
  const queue = [];
  const raw = global.unsafeDereference();
  const mapSize = Object.getOwnPropertyDescriptor(Map.prototype, "size").get;
  const setSize = Object.getOwnPropertyDescriptor(Set.prototype, "size").get;
  const debuggee = v => v !== null && (typeof v === "object" || typeof v === "function") ? global.makeDebuggeeValue(v) : v;

  function tag(v) {
    if (!(v instanceof Debugger.Object)) {
      if (v !== null && typeof v === "object") return "special";  // optimized out, uninitialized
      const text = typeof v === "symbol" ? "symbol" : String(v);
      return typeof v + ":" + (text.length > 200 ? text.slice(0, 200) + "#" + text.length : text);
    }
    switch (v.class) {
    case "WeakMap": case "WeakSet": return v.class + "#" + weakKeys(v.unsafeDereference()).length;
    case "Map": return "Map#" + mapSize.call(v.unsafeDereference());
    case "Set": return "Set#" + setSize.call(v.unsafeDereference());
    case "Array": {
      const length = v.getOwnPropertyDescriptor("length");
      return "Array#" + (length ? length.value : "?");
    }
    }
    return v.class;
  }

  // (task 5da5c) This window's own objects: another window's (a frame's runtime, reached through the
  // state the windows share, or the page's shared tables seen from a frame) are that window's to check.
  // (only a page with frame windows has another window's objects: no native call per object otherwise)
  const selfRealm = checkpointRealmOf(raw);
  const ownRealm = checkpointWindows().length ? v => checkpointRealmOf(v.unsafeDereference()) === selfRealm : () => true;

  function visit(key, v) {
    if (v instanceof Debugger.Object && !seen.has(v) && !isPage(v) && ownRealm(v)) {
      seen.add(v);
      queue.push([v, key]);
    }
  }

  function note(key, v, slot) {
    if (!tags.has(key)) {
      tags.set(key, []);
      slots.set(key, []);
    }
    tags.get(key).push(tag(v));
    slots.get(key).push(Object.assign(slot, { value: v }));
    visit(key, v);
  }

  function scopeKey(env) {
    let depth = 0;
    for (let e = env; e; e = e.parent, depth++) {
      const script = e.calleeScript;
      if (script) return script.url + ":" + script.startLine + "/" + depth;
    }
    return "top/" + depth;
  }

  for (const name of roots) {
    if (!isDefined(raw, name)) continue;
    const desc = global.getOwnPropertyDescriptor(name);
    if (!desc) continue;
    if ("value" in desc) {
      if (desc.value instanceof Debugger.Object) note("g." + name, desc.value, { object: global, name });
    } else {
      if (desc.get) note("g.get " + name, desc.get, { object: global, name });
      if (desc.set) note("g.set " + name, desc.set, { object: global, name });
    }
  }
  while (queue.length) {
    const [object, key] = queue.shift();
    if (object.isProxy) continue;
    if (object.callable) {
      if (!object.script) continue;
      for (let env = object.environment; env && env.type === "declarative" && env.scopeKind !== "global"; env = env.parent) {
        if (seenEnv.has(env)) break;
        seenEnv.add(env);
        const where = scopeKey(env);
        for (const name of env.names()) note(where + " " + name, env.getVariable(name), { env, name });
      }
      continue;
    }
    if (isBuiltin(object)) {
      for (const name of object.getOwnPropertyNames()) {
        const desc = object.getOwnPropertyDescriptor(name);
        if (!desc) continue;
        visit(key + "." + name, desc.value);
        visit(key + "." + name + " get", desc.get);
        visit(key + "." + name + " set", desc.set);
      }
      continue;
    }
    switch (object.class) {
    case "Object": case "Array":
      for (const name of object.getOwnPropertyNames()) {
        const desc = object.getOwnPropertyDescriptor(name);
        if (!desc) continue;
        const at = key + "." + (/^\d+$/.test(name) ? "#" : name);
        if ("value" in desc) {
          if (name !== "length" || object.class !== "Array") note(at, desc.value, { object, name });
        } else {
          if (desc.get) note(at + " get", desc.get, { object, name });
          if (desc.set) note(at + " set", desc.set, { object, name });
        }
      }
      break;
    case "Map": case "WeakMap": case "Set": case "WeakSet": {
      const collection = object.unsafeDereference();
      const keys = object.class === "Map" ? Array.from(Map.prototype.keys.call(collection)) :
        object.class === "Set" ? Array.from(Set.prototype.values.call(collection)) : weakKeys(collection);
      for (const k of keys) {
        const dk = debuggee(k);
        // A key is only checked, as a slot of its own: a page object as a key is a page object the
        // runtime holds. (A Set's values are its keys.)
        if (dk instanceof Debugger.Object && isPage(dk)) note(key + "{}", dk, { collection: object });
        if (object.class === "Map") note(key + "[]", debuggee(Map.prototype.get.call(collection, k)), { collection: object });
        else if (object.class === "WeakMap") note(key + "[]", debuggee(WeakMap.prototype.get.call(collection, k)), { collection: object });
        else if (object.class === "Set" && !(dk instanceof Debugger.Object && isPage(dk))) note(key + "[]", dk, { collection: object });
      }
      break;
    }
    }
  }
  const out = {};
  for (const [key, list] of tags) out[key] = list.sort().join(",");
  return { tags: out, slots };
})
