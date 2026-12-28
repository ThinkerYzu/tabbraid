// The checkpoint writer's JS realm walk (src/checkpoint/mod.rs). Runs in the debugger realm
// through __mrtDebuggerEval, after the native admission checks, with the page paused at a task
// boundary. Never calls page code: it reads the page through Debugger descriptors and
// environments, and reads collections with this realm's built-ins.
//
// Frame windows (task 5da5c): the page's same-origin frames are realms of the image, 1 to n in the
// order of checkpointWindows(), each checked against the baseline it recorded when it was made
// (spec.windows). Each window's own roots, bootstrap, runtime state, Selection and name are taken as
// the page's are; a record carries `realm` when another window's realm made it, and a path into a
// frame's bootstrap is ["i", path, realm]. The graph's `frames` holds each frame window's state.
//
// Roots: the global properties and global lexical bindings the page added after the baseline,
// the preserved node reflectors, Attrs and lists, the DOMImplementations of live documents, the
// window's listeners, and the node and window targets of the runtime's event handler table (task
// 994bc: saved as the graph's `handlers`, their places as entries of the listener lists, a compiled
// content attribute's handler as what the loader compiles again). Everything reachable from them is
// saved as typed records, except built-in objects, which are saved as paths into the bootstrap
// table, and the window, saved as the path ["%Window%"]. Since task 15e1b a built-in's path is the one
// it had at the baseline (the baseline's store, baseline.js), and the built-ins the page changed are
// the graph's `builtins` (and a frame's), which the loader puts back after everything else
// (builtinChanges). Since task a6bb2 the records include typed
// arrays, DataViews, dates, regular expressions, JS errors, primitive wrappers, unique symbols,
// settled promises, bound functions, scripted proxies, methods written with method syntax (with
// the home object of one using `super`), and classes and their members (classes.js); a symbol or
// BigInt is a value, and a const binding is marked as one. Since task ad7a0 also closures made by
// calls of methods and classes, the `this` of a call its arrow functions use (lexicalThis, as a
// binding their saved source names), a binding not initialized yet, and a member of a class the page
// no longer holds (its class made again from its text). Since task 1db3e the page's module scripts:
// a module's scope is a record with `module`, every module of the loader is an entry of the graph's
// `modules` (its imports and exports, its scope or its exports' values), a namespace is the value
// ["m", index] and import.meta an object record with `meta`. Since task 06b7b pending promises with
// their reactions, and promises' resolving functions. Native objects (reflectors, Attrs, events, listener lists, collections...) are read through
// nativeState (glue/native_checkpoint.h). Returns a line of JSON {bootstrap, counts, records} and the graph's JSON after it (task 1868e), or {error} naming
// the first state it cannot save; `counts` is how many objects of each native class it saved.
//
// The runtime's own JS state (prelude.js, bridge.js) is checked last, against the fingerprint the
// baseline took (runtime.js): each slot that changed or holds a page object needs a rule
// (spec.runtime.rules). The graph carries what the rules save: `runtime`, [key, value] of scope
// bindings and object properties, `clock`, the page's clock, and `tables`, the entries of the
// runtime's tables keyed by nodes (task 0f662). It also carries `session`, the tab's sessionStorage, and
// `selection`, the window's Selection's slots (task 67c73; the object itself is the path ["%Selection%"]),
// and since task e39c6 `timers` (the page's timers), `observers` (the mutation observer records in
// creation order; observers the runtime holds are roots), `customElements` (the page registry's
// definitions and the elements that have one) and `blobURLs` (the window's live blob: URLs), and since task 0f663 `history` (the
// window's session history; a frame window's is in its `frames` entry). An object a JS-written interface made (brands, in
// prelude.js) is saved only if spec.runtime.interfaces says so, with its brand.
//
// spec: {types, limits, task, tasks, staging, loading, locks, driverTask (refusals for good, task 30f05), preserved: [node IDs], runtime: {files, rules, interfaces}, plainNative (task 1868e: plain objects and arrays read by plainObjectData), heapImage (task ecc1f: offer compact plain objects and arrays to the engine's heap image)}
// baseline: what checkpoint::prepare recorded ({names, lexicals, hashes})
// runtimeBaseline: the baseline's runtime fingerprint (runtime.js tags)
// bootstrapTable, runtimeState: the functions in bootstrap.js and runtime.js
// classes: the functions in classes.js (task a6bb2)
// encode: encode.js (task c9ec5). With spec.binary the graph is not returned as JSON: encode.js
// makes the image's binary graph section of it, handed over through checkpointGraphOut, and only
// the first line is returned. spec.checkEncoder (tests) returns the graph's JSON after it as well.
((spec, baseline, runtimeBaseline, bootstrapTable, runtimeState, classes, encode) => {
  const dbg = new Debugger();
  // (task 1db3e) a module's code parses only with the module goal (import.meta): code a script does
  // not parse is tried as a module, whose goal is the stricter one
  const Reflect = (parse => ({ parse(text, options) {
    if (options) return parse(text, options);
    try {
      return parse(text);
    } catch (error) {
      try {
        return parse(text, { target: "module" });
      } catch {
        throw error;
      }
    }
  } }))(globalThis.Reflect.parse);
  try {
    // (task 1868e) a line of the rest ({bootstrap, counts, records: the graph's record count}), then
    // the graph, which the JSON writer puts into the image as this text: it reads only the first
    // line. (task c9ec5) A binary save gets the line alone, with encode.js's time (encodeMs).
    const { graph, ...rest } = capture();
    rest.records = graph.records.length;
    // (task ecc1f) the heap image's cell count, which tells the save to take the image
    if (graph.heapCells) rest.heapCells = graph.heapCells;
    if (spec.binary) {
      const start = Date.now();
      const { bytes, length } = encode.graph(graph);
      checkpointGraphOut(bytes, length);
      rest.encodeMs = Date.now() - start;
    }
    const text = spec.binary && !spec.checkEncoder ? JSON.stringify(rest) : JSON.stringify(rest) + "\n" + JSON.stringify(graph);
    // (task 602f2) A lone surrogate anywhere else (a property key, a name, a source) is escaped by
    // JSON.stringify, and the image's JSON parser refuses the escape: refused here by name, for good.
    if (/(?:^|[^\\])(?:\\\\)*\\ud[89a-f]/.test(text)) throw new Error("lone surrogate in a key, name or source");
    return text;
  } catch (error) {
    return JSON.stringify({ error: String(error && error.message || error) });
  } finally {
    dbg.removeAllDebuggees();
  }

  // The runtime's state against the baseline's fingerprint. `isPage` tells the page's objects: those
  // saved, the reflectors, and functions of page scripts. Returns what the rules save.
  // (task 5da5c) once per window: `realm` its global, baseline and runtime fingerprint.
  // (task 06b7b) `savedPending(promise)`: whether the walk saved a pending promise, which a resolving
  // function in the runtime's slots would settle (a restore would not give the runtime that function,
  // unless an "objects" table entry saves it: task 7858b).
  function checkRuntime(realm, isPage, isBuiltin, lazy, rules, tasks, savedPending) {
    const { baseline, runtimeBaseline } = realm;
    const { tags, slots } = runtimeState(dbg, realm.global, baseline.names, isPage, isBuiltin);
    for (const [key, list] of slots) {
      // (task 7858b) an "objects" table's values are saved with its entries, resolving functions as
      // RESOLVER records, and put in the restored runtime's table
      if (ruleOf(rules, key) === "objects") continue;
      for (const slot of list) {
        const v = slot.value;
        if (!(v instanceof Debugger.Object) || !v.callable || v.script) continue;
        const state = resolvingFunction(v.unsafeDereference());
        if (state && state[1] !== null && savedPending(v.makeDebuggeeValue(state[1]))) {
          throw new Error("pending Promise the runtime settles (task " + tasks.runtime + ")");
        }
      }
    }
    const scopeOf = key => key.slice(0, key.indexOf(" "));
    const baseScopes = new Set(Object.keys(runtimeBaseline).filter(key => !key.startsWith("g.")).map(scopeOf));
    const saved = [];
    let clock = null;
    // (task 15e1b) the window's seed properties the page changed, saved with its built-ins
    const windowChanged = new Set(realm.windowChanged);
    for (const key of Object.keys(tags)) {
      const before = runtimeBaseline[key];
      const list = slots.get(key);
      if (key.startsWith("g.") && windowChanged.has(key.slice(2).replace(/^[gs]et /, ""))) continue;
      const holdsPage = list.some(slot => slot.value instanceof Debugger.Object && isPage(slot.value));
      // (task 65c24) a frame window's slots that the loader's frameNavigated changes are saved anyway
      // (task a4a55e0e) and so is what the runtime set from the document's response before the baseline
      const reset = (realm.index > 0 && spec.runtime.frameResets.includes(ruleKey(key))) || ruleKey(key).startsWith(spec.runtime.alwaysSaved);
      if (before === tags[key] && !holdsPage && !reset) continue;
      // Slots that hold no value (optimized out, as a wrapper's unused `arguments`): more scopes of a
      // runtime function made since, such as the [CEReactions] wrappers of a piece made on first use.
      if (!holdsPage && tags[key].split(",").every(tag => tag === "special")) continue;
      // Slots that hold only the runtime's own functions, such as the `fn` of those wrappers: made
      // again by loading the runtime or by the first use (a fingerprint does not tell one runtime
      // function from another anyway).
      if (!holdsPage && list.every(slot => slot.value instanceof Debugger.Object && slot.value.callable && slot.value.script &&
          spec.runtime.files.includes(slot.value.script.url))) {
        continue;
      }
      // Slots gone and none changed: scopes no longer reachable (a pending hook that ran).
      if (before !== undefined && !holdsPage && fewer(before, tags[key])) continue;
      // New slots that hold bootstrap objects: an interface made since the baseline, which the
      // loader or the page's first use makes again.
      if (before === undefined && !holdsPage && list.every(slot => slot.value instanceof Debugger.Object && isBuiltin(slot.value))) {
        continue;
      }
      // New empty tables (task b7da4): made by a piece first run since, which makes them again.
      if (before === undefined && !holdsPage && tags[key].split(",").every(tag => /#0$/.test(tag))) continue;
      const rule = (realm.index && ruleOf(spec.runtime.frameRules, key)) || ruleOf(rules, key);
      const name = ruleKey(key);
      if (!rule && !holdsPage && before === undefined) {
        // Made after the baseline: an interface the page named (made again by the loader) or a
        // scope of a runtime piece first run since (made again on first use).
        // (a standard class the engine made during the save itself, as the writer's strictness
        // check does for TypeError, is a native constructor of the global's name)
        const global = key.startsWith("g.") && key.slice(2);
        const made = value => value instanceof Debugger.Object && value.callable && !value.script && value.name === global;
        if (global ? lazy.includes(global.split(/[ .[{]/)[0]) || list.every(slot => made(slot.value)) :
            !baseScopes.has(scopeOf(key)) && runtimeFile(key)) {
          continue;
        }
      }
      if (rule === "rebuild" || rule === "brands" || rule === "nodes" || rule === "objects" || rule === "list" || rule === "named" || rule === "data" || rule === "handlers" ||
          rule === "timers") {
        continue;
      }
      // (task 355af) a worker's config and what workerStart set from it: set again by workerResume
      if (rule === "workerStart") continue;
      // (the Workers' state, saved with their records)
      if (rule === "workers") continue;
      // (the session history, read through bridge.js's historyState below: task 0f663)
      if (rule === "history") continue;
      // (a frame window's document URL, read below; the windows' names, read by their getters)
      if ((rule === "frameURL" || rule === "windowNames") && !holdsPage) continue;
      // (the ports' state, saved with their records: task 5da5c)
      if (rule === "ports") continue;
      // (task 64af4) the frames of other runtimes and the proxies of their windows, saved as the
      // graph's remoteFrames and with their records
      if (rule === "remote") continue;
      // (task 7858b) the animations in effect, saved as the graph's animations
      if (rule === "animations") continue;
      // (task 9f3f1) the focused element and its number, saved as the window's `focus` below
      if (rule === "focus") continue;
      // (task 9f3f1) the Web Locks hub's state by origin (a Map, whose entries the fingerprint lists
      // under it): an origin's entry with no lock held or requested is made again on its next use; a
      // lock held or requested is refused
      if (rule === "lockHub") {
        const hubKey = [...slots.keys()].find(k => ruleKey(k) === "bridge.js lockOrigins");
        const hub = hubKey === undefined ? undefined : slots.get(hubKey)[0].value;
        if (!(hub instanceof Debugger.Object) || hub.class !== "Map") throw new Error("Web Locks hub");
        const mapSize = Object.getOwnPropertyDescriptor(Map.prototype, "size").get;
        let idle = true;
        Map.prototype.forEach.call(hub.unsafeDereference(), m => {
          const entry = hub.makeDebuggeeValue(m);
          const field = name => entry instanceof Debugger.Object ? entry.getOwnPropertyDescriptor(name)?.value : undefined;
          const held = field("held"), queues = field("queues");
          const length = held instanceof Debugger.Object ? held.getOwnPropertyDescriptor("length")?.value : undefined;
          if (length !== 0 || !(queues instanceof Debugger.Object) || queues.class !== "Map" ||
              mapSize.call(queues.unsafeDereference()) !== 0) {
            idle = false;
          }
        });
        if (!idle) throw new Error(spec.locks);
        continue;
      }
      if (rule === "save" && list.length === 1 && (list[0].env || list[0].object) && !(list[0].value instanceof Debugger.Object) &&
          !holdsPage) {
        saved.push([key, list[0].value]);
        continue;
      }
      if (rule === "clock") {
        if (key.endsWith(".now")) clock = list[0].value;
        continue;
      }
      // (a busy slot only when live, as external.js tells: a collection with entries, a flag that is true)
      if (typeof rule === "string" && rule.startsWith("busy:")) {
        if (!holdsPage && tags[key].split(",").every(tag => /#0$/.test(tag) || tag === "boolean:false" || tag === "undefined:undefined")) continue;
        throw new Error(rule.slice(5));
      }
      // (an object made on first use, made again by the restored page's; one the page holds would
      // lose its identity)
      if (rule === "firstUse" && !holdsPage) continue;
      if (typeof rule === "string" && rule.startsWith("reject:")) throw new Error(rule.slice(7));
      throw new Error((holdsPage ? "runtime state holding a page object: " : "runtime state ") +
        name.replace(/(\{\}|\[\])+$/, "") + " (task " + tasks.runtime + ")");
    }
    // (task 5da5c) a frame window's document URL: bridge.js's pageURL, a URL of its own class, read
    // through that class's href getter (a built-in of the window's bootstrap, unchanged)
    let frameURL = null;
    if (realm.index) {
      const keys = [...slots.keys()].filter(key => ruleKey(key) === "bridge.js pageURL");
      const url = keys.length === 1 && slots.get(keys[0]).length === 1 ? slots.get(keys[0])[0].value : undefined;
      const href = url instanceof Debugger.Object ? url.getProperty("href") : null;
      if (!href || typeof href.return !== "string" || href.return.length > spec.limits.string) throw new Error("frame document URL");
      frameURL = href.return;
    }
    return { runtime: saved, clock, frameURL };
  }
  // A runtime slot's key without the line and depth of its scope ("bridge.js readyState"), as the
  // rules name it.
  function ruleKey(key) {
    return key.replace(/^([^ :]+):\d+\/\d+ /, "$1 ");
  }
  // The rule for a slot: the longest rule that is its name or a holder of it.
  function ruleOf(rules, key) {
    const found = ruleNamed(rules, ruleKey(key));
    if (found !== undefined) return found;
    // (task 355af) the windows' and workers' shared table holder is one object, reached first from
    // prelude.js or from bridge.js depending on the global: a rule for one file's `shared.<x>` is the
    // other's too
    const name = ruleKey(key);
    const other = name.startsWith("prelude.js shared.") ? "bridge.js" + name.slice(10) :
      name.startsWith("bridge.js shared.") ? "prelude.js" + name.slice(9) : null;
    return other === null ? undefined : ruleNamed(rules, other);
  }
  function ruleNamed(rules, name) {
    let found;
    for (const rule of Object.keys(rules)) {
      if (name === rule || (name.startsWith(rule) && ". [{".includes(name[rule.length]))) {
        if (found === undefined || rule.length > found.length) found = rule;
      }
    }
    return found === undefined ? undefined : rules[found];
  }
  // Whether the tag list `now` is `before` with some tags taken out.
  function fewer(before, now) {
    const left = new Map();
    for (const t of before.split(",")) left.set(t, (left.get(t) || 0) + 1);
    let count = 0;
    for (const t of now === "" ? [] : now.split(",")) {
      if (!left.get(t)) return false;
      left.set(t, left.get(t) - 1);
      count++;
    }
    return count < before.split(",").length;
  }
  function runtimeFile(key) {
    return spec.runtime.files.some(file => key.startsWith(file + ":"));
  }

  function capture() {
    const global = dbg.addDebuggee(target);
    const types = spec.types;
    const limits = spec.limits;
    const later = name => new Error(name + " (task " + spec.task + ")");
    const own = (object, name) => {
      const desc = object.getOwnPropertyDescriptor(name);
      return desc ? desc.value : undefined;
    };
    const staging = new Set(spec.staging);

    // The windows (task 5da5c): realm 0 the page's, realm i + 1 frame window i, each with the baseline
    // recorded when it was made. Same-origin frames share the page's compartment, so one walk reaches
    // all; each object is saved with the realm it was made in, and each window's own state (globals,
    // runtime state, bootstrap) is checked against its own baseline.
    const frameGlobals = Array.from(checkpointWindows());
    if (frameGlobals.length !== spec.windows.length) throw new Error("frame windows changed");
    const realms = [{ index: 0, global, baseline, runtimeBaseline }].concat(frameGlobals.map((raw, i) => ({
      index: i + 1, global: dbg.addDebuggee(raw), baseline: spec.windows[i].base, runtimeBaseline: spec.windows[i].runtime })));
    const realmByGlobal = new Map(realms.map(realm => [realm.global, realm]));
    // The realm an object was made in (the debugger realm's checkpointRealmOf); refused for any other
    // global (a window that was closed).
    const realmOf = object => {
      const realm = realms[checkpointRealmOf(object.unsafeDereference())];
      if (!realm) throw new Error("object of another window (task " + spec.tasks.frames + ")");
      return realm;
    };
    for (const realm of realms) Object.assign(realm, bootstrapOf(realm));
    // The bootstrap objects of every window, by path and realm.
    const table = new Map();
    for (const realm of realms) for (const [object, path] of realm.table) table.set(object, realm.index ? [path, realm.index] : [path]);
    const intrinsicValue = entry => ["i"].concat(entry);
    const { lazy, hashes } = realms[0];

    // A window's built-ins, named by their baseline paths, and what the page changed of them (task 15e1b).
    function bootstrapOf(realm) {
    const { global, baseline } = realm;
    const baselineNames = new Set(baseline.names);
    const isLazy = name => {
      // A name the global resolves on first use, an interface the page touched since the baseline.
      const desc = global.getOwnPropertyDescriptor(name);
      return desc && desc.value instanceof Debugger.Object && desc.value.callable && !desc.value.script &&
        desc.value.name === name && desc.writable && !desc.enumerable && desc.configurable;
    };
    const added = global.getOwnPropertyNames().filter(name => !baselineNames.has(name) && !staging.has(name));
    // A name that was an accessor at the baseline (an interface's lazy name) and now holds the
    // interface object of that name: resolved since, as its group's first use does. The object is
    // native (task 67c73) or, for a group prelude.js's lazyGlobals makes, a class of the runtime's
    // own scripts (task b7da4), which the loader makes again through the fresh window's lazy getter.
    // Any other change to it is a changed built-in (saved since task 15e1b).
    const runtimeScript = script => spec.runtime.files.includes(script.url);
    const resolved = baseline.names.filter(name => {
      if (!String(baseline.hashes[name]).startsWith("lazy:")) return false;
      const desc = global.getOwnPropertyDescriptor(name);
      return desc && desc.value instanceof Debugger.Object && desc.value.callable && desc.value.name === name &&
        (!desc.value.script || runtimeScript(desc.value.script));
    });
    // Seeds: those the baseline hashed, in its order, then those made since (standard classes the
    // page first used, interfaces it resolved). The image lists the latter; restore makes them on
    // the fresh page and compares their hashes, or their state as made (`made` below, task b9d00).
    const seeds = baseline.names.filter(name => name in baseline.hashes && !resolved.includes(name));
    const raw = global.unsafeDereference();
    const late = baseline.names.filter(name => !(name in baseline.hashes) && isDefined(raw, name))
      .concat(resolved, added.filter(isLazy));
    const current = bootstrapTable(dbg, global, seeds.concat(late), late);
    const { hashes } = current;
    // (task cdad1) the objects the window makes once (bootstrap.js MADE_ONCE): one made since the
    // baseline is listed with the names resolved since, so the loader makes it and compares its hash
    // (one the baseline had, navigator's permissions, is in the baseline's store below)
    const madeSince = Object.keys(hashes).filter(name => name.startsWith("%made.") && !(name in baseline.hashes));
    const lazy = late.filter(name => name in hashes).concat(madeSince);
    // (task 15e1b) The built-ins the page changed, against the baseline's store (baseline.js): each
    // object of the baseline's table whose lines changed (seeds, the hidden intrinsics, the window's
    // Location, History, attribute objects and objects made once), and the window's own seed
    // properties. The table names each of those objects by its baseline path, which the loader
    // resolves on the fresh page before it puts the changes back, so a built-in the page took off its
    // place (the original of a method it wrapped) is still found; the current walk adds only what the
    // window made since (`lazy`). An object the current walk finds only under a changed property is
    // the page's, saved as a record.
    const store = checkpointStore(raw);
    if (store === undefined) throw new Error("no bootstrap baseline store");
    const meta = JSON.parse(store[0]);
    const objects = meta.entries.map((entry, i) => global.makeDebuggeeValue(store[i + 1]));
    const symbols = Array.from({ length: meta.symbols }, (_, i) => store[meta.entries.length + 1 + i]);
    const paths = [];
    meta.entries.forEach(([parent, segment], i) => {
      paths.push(parent === -1 ? [segment] : parent === -2 ? ["%Window%", segment] : paths[parent].concat([segment]));
    });
    const index = new Map(objects.map((object, i) => [object, i]));
    const identity = value => index.has(value) ? "#" + index.get(value) : "?";
    const symbolKey = key => bootstrapTable.symbolKey(key, symbols, false);
    const changed = [];
    meta.entries.forEach(([, , hash, typesOnly], i) => {
      if (bootstrapTable.linesHash(bootstrapTable.lines(objects[i], identity, !!typesOnly, symbolKey)) !== hash) {
        changed.push({ object: objects[i], path: paths[i], typesOnly: !!typesOnly });
      }
    });
    const windowKeys = Object.keys(meta.window).map(key => JSON.parse(key)).filter(name => !resolved.includes(name));
    const lines = bootstrapTable.lines(global, identity, false, symbolKey, windowKeys);
    const windowChanged = windowKeys.filter(name => lines[JSON.stringify(name)] !== meta.window[JSON.stringify(name)]);
    const table = new Map(objects.map((object, i) => [object, paths[i]]));
    // (task b9d00) The built-in globals the window recorded as made (CheckpointMade): one whose name
    // still holds the object it recorded is compared as the baseline's objects are, against its state
    // as made, so the page's changes to it are saved, and its objects are named by their paths then
    // (the original of a method the page wrapped too); the image lists its hash as made (`made`),
    // which the loader's check compares with the fresh window's own record. Since task d1db6 the
    // window records each interface and standard class it makes, however made, and the objects it
    // makes once (`%made.<name>%`, whose current object is the runtime reader's); a name made
    // without a record is still compared whole by its hash at restore.
    const made = {};
    for (const record of bootstrapTable.readMade(checkpointMade(raw), global)) {
      if (!lazy.includes(record.name)) continue;
      const desc = !record.name.startsWith("%") && global.getOwnPropertyDescriptor(record.name);
      const object = record.name.startsWith("%made.") ? bootstrapTable.madeOnceObject(global, record.name.slice(6, -1)) :
        desc && desc.value;
      if (object !== record.objects[0]) continue;
      made[record.name] = record.hash;
      record.objects.forEach((object, i) => {
        if (bootstrapTable.madeChanged(object, record.copies[i])) changed.push({ object, path: record.paths[i], typesOnly: false });
        if (!table.has(object)) table.set(object, record.paths[i]);
        // (a unique symbol of the runtime's, a key the fresh window makes again)
        for (const [key] of record.copies[i].props) {
          if (typeof key === "symbol" && Symbol.keyFor(key) === undefined && !symbols.includes(key) &&
              !Object.getOwnPropertyNames(Symbol).some(name => Symbol[name] === key)) {
            symbols.push(key);
          }
        }
      });
    }
    const madeLater = new Set(lazy.filter(name => !(name in made)));
    for (const [object, path] of current.table) {
      if (!table.has(object) && madeLater.has(current.seedOf.get(object))) table.set(object, path);
    }
    return { table, hashes, lazy, made, added, late, changed, windowChanged, symbols };
    }

    // Node IDs of the live reflectors and the preserved Attrs, staged by the native writer hook.
    const nodeIds = new Map();
    const reflectors = new Map();
    const pairs = own(global, "checkpointReflectors");
    const preservedAttrs = own(global, "checkpointAttrs");
    if (!(pairs instanceof Debugger.Object) || !(preservedAttrs instanceof Debugger.Object)) {
      throw new Error("reflectors not staged");
    }
    const pairCount = own(pairs, "length");
    for (let i = 0; i < pairCount; i++) {
      const pair = own(pairs, String(i));
      nodeIds.set(own(pair, "1"), own(pair, "0"));
      reflectors.set(own(pair, "0"), own(pair, "1"));
    }

    // Native state, read through the debugger realm's native (no page code runs).
    const natives = new Map();
    const nativeOf = object => {
      if (!natives.has(object)) natives.set(object, nativeState(object.unsafeDereference()));
      return natives.get(object);
    };
    const tasks = spec.tasks;
    // The runtime's scripts: a function of theirs is the runtime's, not the page's.
    const runtimeFiles = new Set(spec.runtime.files);
    const isRuntimeScript = script => runtimeFiles.has(script.url);
    const serviceHook = (realm, name) => {
      const mrt = own(realm.global, "__mrt");
      const fn = mrt instanceof Debugger.Object ? own(mrt, name) : undefined;
      return fn instanceof Debugger.Object && fn.callable && fn.script && isRuntimeScript(fn.script) ?
        fn.unsafeDereference() : null;
    };
    // prelude.js's brand registry: object -> the prototype it had when a JS-written interface's
    // constructor or factory made it (brand), and each guarded interface's prototype -> its name.
    const brandEnv = (() => {
      const mrt = own(global, "__mrt");
      const holder = mrt instanceof Debugger.Object ? own(mrt, "brands") : undefined;
      const brandFunction = holder instanceof Debugger.Object ? own(holder, "brand") : undefined;
      const env = brandFunction instanceof Debugger.Object && brandFunction.environment;
      return env && env.find("brands") && env.find("interfaceOfPrototype");
    })();
    if (!brandEnv) throw new Error("runtime brands not found");
    const brandsRaw = brandEnv.getVariable("brands").unsafeDereference();
    // bridge.js's reader of a Blob's state (task e39c6); none on a page without the bridge
    // (task b7da4) a Request's internal request: bridge.js's requestState
    const requestStateRaw = (() => {
      const mrt = own(global, "__mrt");
      const fn = mrt instanceof Debugger.Object ? own(mrt, "requestState") : undefined;
      return fn instanceof Debugger.Object && fn.callable && fn.script && spec.runtime.files.includes(fn.script.url) ? fn.unsafeDereference() : null;
    })();
    // (task 355af) in a worker, the state of a Worker it started: bridge.js's nestedWorkerState
    const nestedStateRaw = (() => {
      const mrt = own(global, "__mrt");
      const fn = mrt instanceof Debugger.Object ? own(mrt, "nestedWorkerState") : undefined;
      return fn instanceof Debugger.Object && fn.callable && fn.script && isRuntimeScript(fn.script) ? fn.unsafeDereference() : null;
    })();
    // (task 355af) the hub's nested workers: bridge.js's nestedWorkers
    const nestedListRaw = (() => {
      const mrt = own(global, "__mrt");
      const fn = mrt instanceof Debugger.Object ? own(mrt, "nestedWorkers") : undefined;
      return fn instanceof Debugger.Object && fn.callable && fn.script && isRuntimeScript(fn.script) ? fn.unsafeDereference() : null;
    })();
    // (task 355af) a SharedWorker's state: bridge.js's sharedWorkerState
    const sharedWorkerStateRaw = (() => {
      const mrt = own(global, "__mrt");
      const fn = mrt instanceof Debugger.Object ? own(mrt, "sharedWorkerState") : undefined;
      return fn instanceof Debugger.Object && fn.callable && fn.script && isRuntimeScript(fn.script) ? fn.unsafeDereference() : null;
    })();
    // (task 355af) a Worker's state: bridge.js's workerState
    // (task 64af4) the window a cross-origin view shows: bridge.js's crossOriginViewTarget (its
    // table is the runtime's, shared by every window)
    const viewTargetRaw = (() => {
      const mrt = own(global, "__mrt");
      const fn = mrt instanceof Debugger.Object ? own(mrt, "crossOriginViewTarget") : undefined;
      return fn instanceof Debugger.Object && fn.callable && fn.script && isRuntimeScript(fn.script) ? fn.unsafeDereference() : null;
    })();
    const liveViewsRaw = (() => {
      const mrt = own(global, "__mrt");
      const fn = mrt instanceof Debugger.Object ? own(mrt, "liveCrossOriginViews") : undefined;
      return fn instanceof Debugger.Object && fn.callable && fn.script && isRuntimeScript(fn.script) ? fn.unsafeDereference() : null;
    })();
    const workerStateRaw = (() => {
      const mrt = own(global, "__mrt");
      const fn = mrt instanceof Debugger.Object ? own(mrt, "workerState") : undefined;
      return fn instanceof Debugger.Object && fn.callable && fn.script && isRuntimeScript(fn.script) ? fn.unsafeDereference() : null;
    })();
    const blobStateRaw = (() => {
      const mrt = own(global, "__mrt");
      const fn = mrt instanceof Debugger.Object ? own(mrt, "blobState") : undefined;
      return fn instanceof Debugger.Object && fn.callable && fn.script && isRuntimeScript(fn.script) ? fn.unsafeDereference() : null;
    })();
    const ifaceRaw = brandEnv.getVariable("interfaceOfPrototype").unsafeDereference();
    // bridge.js's port and channel hooks (task 5da5c), each window's own (a channel is its window's);
    // none on a page without the bridge
    for (const realm of realms) {
      const mrt = own(realm.global, "__mrt");
      const hook = name => {
        const fn = mrt instanceof Debugger.Object ? own(mrt, name) : undefined;
        return fn instanceof Debugger.Object && fn.callable && fn.script && isRuntimeScript(fn.script) ? fn.unsafeDereference() : null;
      };
      realm.ports = { state: hook("portState"), live: hook("livePorts"), channel: hook("channelState"), busy: hook("portsBusy"),
        routes: hook("portRoutes"), shippedOut: hook("portsShippedOut"), remote: hook("remotePortIds") };
      // (task 64af4) its frames whose documents run in other runtimes, and its proxies of their windows
      realm.remote = { frames: hook("remoteFrameState"), targets: hook("remoteWindowTargets"), window: hook("remoteWindow"),
        target: hook("remoteWindowTarget"), number: hook("numberOfGoneDocument"), locationWindow: hook("windowOfLocation"), roots: hook("rootWindowState") };
      // (task 80601) its compression streams' state; looked up once per walk (task 1868e: no page code
      // runs during it), not once per plain object
      realm.compressionState = hook("compressionState");
    }
    const portHooks = realms[0].ports;
    const portStateObjects = new Set();
    // The prototype `object` was branded with, or undefined.
    const brandOf = object => {
      const raw = object.unsafeDereference();
      return WeakMap.prototype.has.call(brandsRaw, raw) ? debuggee(WeakMap.prototype.get.call(brandsRaw, raw)) : undefined;
    };
    // The interface a brand's prototype chain names first.
    const interfaceOf = proto => {
      for (let p = proto; p instanceof Debugger.Object; p = p.proto) {
        const raw = p.unsafeDereference();
        if (WeakMap.prototype.has.call(ifaceRaw, raw)) return String(WeakMap.prototype.get.call(ifaceRaw, raw));
      }
      return undefined;
    };
    const counts = {};
    const counted = name => { counts[name] = (counts[name] || 0) + 1; };
    // The window's Selection (task 67c73): bridge.js's `selection`, which its getSelection returns;
    // none on a page without the bridge.
    // (task 5da5c: each window's)
    for (const realm of realms) {
      realm.selection = (() => {
        const get = own(realm.global, "getSelection");
        const env = get instanceof Debugger.Object && get.script && isRuntimeScript(get.script) && get.environment;
        const scope = env && env.find("selection");
        const v = scope && scope.getVariable("selection");
        return v instanceof Debugger.Object && v.class === "Selection" ? v : null;
      })();
    }
    const selectionRealm = new Map(realms.filter(realm => realm.selection).map(realm => [realm.selection, realm.index]));
    const selectionValue = r => r ? ["i", ["%Selection%"], r] : ["i", ["%Selection%"]];
    const windowValue = r => r ? ["i", ["%Window%"], r] : ["i", ["%Window%"]];
    const lists = [];
    // (task e39c6) list objects -> their records; "<list record>:<entry id>" -> the signal record of a
    // listener added with one; signal records whose followers are resolved once the walk is done
    const listIndex = new Map();
    const entrySignals = new Map();
    const signalRecords = [];
    // (task e39c6) observer records and their creation ids, which order them in the image
    const observerOrder = [];

    const callerGetter = Object.getOwnPropertyDescriptor(Function.prototype, "caller").get;
    const argumentArrows = [];
    const resizable = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "resizable").get;
    const maxByteLength = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "maxByteLength").get;
    // (task a6bb2) the internal state of views, regular expressions and buffers, read with this
    // realm's getters, which run no page code
    const getter = (object, name) => Object.getOwnPropertyDescriptor(object, name).get;
    const detached = getter(ArrayBuffer.prototype, "detached");
    const typedProto = Object.getPrototypeOf(Uint8Array.prototype);
    const [typedBuffer, typedOffset, typedLength] = ["buffer", "byteOffset", "length"].map(name => getter(typedProto, name));
    const [dataViewBuffer, dataViewOffset, dataViewLength] = ["buffer", "byteOffset", "byteLength"].map(name => getter(DataView.prototype, name));
    const regExpGetter = name => getter(RegExp.prototype, name);
    const regExpFlags = [["d", "hasIndices"], ["g", "global"], ["i", "ignoreCase"], ["m", "multiline"], ["s", "dotAll"],
      ["u", "unicode"], ["v", "unicodeSets"], ["y", "sticky"]].filter(([, name]) => Object.getOwnPropertyDescriptor(RegExp.prototype, name));
    // A view's buffer: its ArrayBuffer record (a SharedArrayBuffer is refused by its class).
    const viewBuffer = raw => {
      const ref = value(debuggee(raw));
      if (ref[0] !== "r" || records[ref[1]].type !== types.buffer) throw new Error("view buffer");
      return ref[1];
    };
    // A view over a resizable buffer (task ad7a0): { resizable: [whether it tracks the buffer's length,
    // its initial length, its initial byte offset] }, which the loader makes it with; {} for another.
    const resizableOf = raw => {
      const state = resizableView(raw);
      return state ? { resizable: [state[0], state[1], state[2]] } : {};
    };
    const ids = new Map();
    const records = [];
    const envIds = new Map();
    // (task 06b7b) the pending promises' records -> {byDefault, used} (promiseFlags), the reaction that
    // settles one made by a reaction (record -> [promise record, kind]), and the resolving functions of
    // a pending promise ([resolver record, promise record])
    const pendingPromises = new Map();
    const promiseOrigins = new Map();
    const liveResolvers = [];
    const weak = [];
    let strings = 0;

    // A value this realm read from the page through its built-ins, as the Debugger sees it.
    const debuggee = v => v !== null && (typeof v === "object" || typeof v === "function") ?
      global.makeDebuggeeValue(v) : v;
    // Module scripts (task 1db3e): the loader's modules as checkpointModules() numbers them, with
    // their namespaces and import.meta objects (once made), and their source texts (which the loader
    // keeps on a page opted in to checkpoints).
    const moduleList = Array.from(checkpointModules());
    const namespaceIndex = new Map();
    const metaIndex = new Map();
    moduleList.forEach((m, i) => {
      if (m.namespace) namespaceIndex.set(debuggee(m.namespace), i);
      if (m.meta) metaIndex.set(debuggee(m.meta), i);
    });
    const moduleSources = moduleList.map(m => m.source);
    // the record of each module's scope, once the walk reaches it
    const moduleScopes = new Map();

    function add(record) {
      if (records.length >= limits.records) throw new Error("too many records");
      records.push(record);
      return records.length - 1;
    }

    function value(v) {
      switch (typeof v) {
      case "undefined": return ["u"];
      case "boolean": return ["b", v];
      case "number": return Number.isFinite(v) && !Object.is(v, -0) ? ["n", v] : ["n", Object.is(v, -0) ? "-0" : String(v)];
      case "string":
        if (v.length > limits.string) throw new Error("string too long");
        strings += v.length;
        // (task 602f2) a string with a lone surrogate, which JSON cannot carry: its UTF-16 code
        // units, four hex digits each
        if (!v.isWellFormed()) return ["S", Array.from({ length: v.length }, (_, i) => v.charCodeAt(i).toString(16).padStart(4, "0")).join("")];
        return ["s", v];
      case "object":
        if (v === null) return ["z"];
        if (v instanceof Debugger.Object) return reference(v);
        break;
      // (task a6bb2) a symbol: well-known by name, registered by key, unique as a record; a BigInt as
      // its decimal digits
      case "symbol": return symbolValue(v);
      case "bigint": {
        const digits = v.toString();
        if (digits.length > limits.string) throw new Error("BigInt too long");
        return ["N", digits];
      }
      }
      throw later("unsupported value: " + typeof v);
    }

    // A symbol (task a6bb2): ["W", name] for a well-known symbol (shared by every realm), ["Y", key]
    // for one of the registry (Symbol.for), else ["y", its record], which keeps its identity.
    const wellKnown = new Map(Object.getOwnPropertyNames(Symbol).filter(name => typeof Symbol[name] === "symbol")
      .map(name => [Symbol[name], name]));
    const symbolIds = new Map();
    function symbolValue(symbol) {
      if (wellKnown.has(symbol)) return ["W", wellKnown.get(symbol)];
      const key = Symbol.keyFor(symbol);
      if (key !== undefined) {
        if (key.length > limits.string) throw new Error("symbol key too long");
        return ["Y", key];
      }
      if (!symbolIds.has(symbol)) {
        const description = symbol.description;
        if (description !== undefined && description.length > limits.string) throw new Error("symbol description too long");
        symbolIds.set(symbol, add({ type: types.symbol, description: description === undefined ? null : description }));
      }
      return ["y", symbolIds.get(symbol)];
    }

    function reference(object) {
      if (ids.has(object)) return ["r", ids.get(object)];
      if (table.has(object)) return intrinsicValue(table.get(object));
      // A reflector the graph reaches (ordinary or legacy): a node record, found again by node ID.
      if (nodeIds.has(object)) return ["r", nodeRecord(nodeIds.get(object), object)];
      // a window (task 5da5c: a frame's too, through its WindowProxy): its realm's path
      if (realmByGlobal.has(object)) return windowValue(realmByGlobal.get(object).index);
      // (task 1868e: each read once, for the many objects of a large page)
      const cls = object.class, isProxy = object.isProxy;
      if (cls === "Window" || cls === "Proxy") {
        const native = nativeOf(object);
        if (native && native.kind === "window") return windowValue(native.realm);
      }
      // (task 64af4) a window's proxy of a window of another runtime (a frame's, by the driver's id,
      // "parent", a frame runtime's embedder, "sibling:N", that one's frame of number N, or "window:R:N", the frame of number N that runtime R embeds): made again by that window's bridge.js
      if (isProxy) {
        const hooks = realmOf(object).remote;
        const target = hooks && hooks.target ? hooks.target(object.unsafeDereference()) : undefined;
        if (target !== undefined) {
          if (!(target === "parent" || /^(sibling|window:[0-9]{1,15}):[0-9]{1,15}$/.test(target) || (Number.isSafeInteger(target) && target >= 0))) throw new Error("window of another runtime");
          // (and its cross-origin Location, a proxy its closures hold)
          counted("Proxy");
          counted("Proxy");
          // (a document that its frame shows no more: a Location that the page kept navigates the frame)
          const number = typeof target === "number" ? hooks.number(target) : undefined;
          const id = add(number === undefined ? { type: types.remote, target } : { type: types.remote, target, number });
          ids.set(object, id);
          const realm = realmOf(object);
          if (realm.index) records[id].realm = realm.index;
          return ["r", id];
        }
      }
      // The Location of such a window, or of a view below: saved as its window's, whose record comes first
      // and counts both proxies
      if (isProxy) {
        const realm = realmOf(object), hooks = realm.remote;
        const win = hooks && hooks.locationWindow ? hooks.locationWindow(object.unsafeDereference()) : undefined;
        if (win !== undefined) {
          const ref = reference(debuggee(win));
          if (ref[0] !== "r") throw new Error("location of another origin's window");
          const id = add({ type: types.location, window: ref[1] });
          ids.set(object, id);
          if (realm.index) records[id].realm = realm.index;
          return ["r", id];
        }
      }
      // (task 64af4) a window's cross-origin view of another window of this runtime: made again by
      // the viewer's bridge.js
      if (isProxy && viewTargetRaw) {
        const target = viewTargetRaw(object.unsafeDereference());
        if (target !== undefined) {
          const index = checkpointRealmOf(target);
          if (!realms[index]) throw new Error("view of a window not saved (task " + spec.tasks.frames + ")");
          // (and its cross-origin Location, a proxy its closures hold, made again with it)
          counted("Proxy");
          counted("Proxy");
          const id = add({ type: types.view, target: index });
          ids.set(object, id);
          const realm = realmOf(object);
          if (realm.index) records[id].realm = realm.index;
          return ["r", id];
        }
      }
      // (task 64af4) a wrapper in one window's compartment of another window's object: that object,
      // which the engine wraps again when the restored reference crosses
      if (!isProxy) {
        const unwrapped = object.unwrap();
        if (unwrapped && unwrapped !== object) return value(unwrapped);
      }
      // the window's Selection (bridge.js's, made again by loading it; task 67c73): its state is the
      // graph's `selection`
      if (selectionRealm.has(object)) return selectionValue(selectionRealm.get(object));
      // a module's namespace (task 1db3e): that of the module made again
      if (namespaceIndex.has(object)) return ["m", namespaceIndex.get(object)];
      // (a list or declaration is a native proxy, which the Debugger reports by its target's class)
      const listClass = isProxy || cls === "Object" ? nativeClass(object.unsafeDereference()) : null;
      const id = add(null);
      ids.set(object, id);
      const realm = realmOf(object);
      // (a scripted Proxy, task a6bb2: its target and handler, never its traps)
      records[id] = listClass in types.lists ? collectionRecord(object, listClass) :
        isProxy ? proxyRecord(object) : record(object, realm, cls);
      // (task 5da5c) the window whose realm makes it again, when not the page's
      if (realm.index) records[id].realm = realm.index;
      return ["r", id];
    }

    // (task 55c8e) The compact form of the records a data model holds many of, once every check is
    // done; returns the shapes. A plain object whose own properties are all writable, enumerable,
    // configurable data properties with string names names a shape (prototype, extensibility, names)
    // shared with the objects that have the same, and keeps only its values ("data"). A dense array
    // (indices 0 to length - 1, no other index) keeps its elements as a list ("elements"). The
    // loader checks both and gives the records their full form again (restore.js). Since task 1868e
    // a record plainCommon made has its properties as `names`, `values` and `flags` (null when every
    // one is 7) until here, which gives it its shape, its elements or its `props`.
    // (task ecc1f) The heap image experiment, opt-in (spec.heapImage) on an engine built with it: the
    // page realm's compact plain objects and dense arrays are offered to the engine, which admits those
    // it can image as raw cells (closed under their values) and writes the image
    // (checkpointHeapImage, handed to the host). An admitted record becomes a placeholder
    // {type, heap: its cell index}; references to it are unchanged. Returns the cell count, or 0.
    function heapImage(records) {
      if (!spec.heapImage || typeof checkpointHeapImage !== "function") return 0;
      const objectOf = new Array(records.length);
      for (const [object, id] of ids) objectOf[id] = object;
      const arrayKeys = new Set(["type", "proto", "extensible", "props", "elements"]);
      const candidates = [], candidateIds = [];
      for (let id = 0; id < records.length; id++) {
        const r = records[id];
        if (!r || r.realm !== undefined || !objectOf[id]) continue;
        const shaped = r.type === types.object && r.shape !== undefined && r.data !== undefined;
        const array = r.type === types.array && r.elements !== undefined && r.props.length === 1 && r.props[0][0] === "length" &&
          Object.keys(r).every(k => arrayKeys.has(k));
        if (!shaped && !array) continue;
        candidates.push(objectOf[id].unsafeDereference());
        candidateIds.push(id);
      }
      if (!candidates.length) return 0;
      const cellOf = checkpointHeapImage(candidates);
      let cells = 0;
      for (let i = 0; i < candidateIds.length; i++) {
        if (cellOf[i] < 0) continue;
        records[candidateIds[i]] = { type: records[candidateIds[i]].type, heap: cellOf[i] };
        cells++;
      }
      return cells;
    }

    function compact(records) {
      const shapes = [], shapeIds = new Map();
      const dataProperty = p => typeof p[0] === "string" && p[1] === "d" && p[3] === 7;
      // (task 1868e) a shape is found by a string key made without JSON.stringify (names are
      // length-prefixed, so no two lists share one), or as the last shape of the same prototype
      const protoKeys = new Map(), lastShapes = new Map();
      const protoKey = proto => {
        if (proto[0] === "r") return "r" + proto[1];
        if (proto[0] !== "i" || proto.length > 3) return "x" + JSON.stringify(proto);
        // (a path's array is its bootstrap table entry's, the same for every record that names it)
        let key = protoKeys.get(proto[1]);
        if (key === undefined) protoKeys.set(proto[1], key = "i" + JSON.stringify(proto[1]));
        return proto.length > 2 ? key + "@" + proto[2] : key;
      };
      const shapeOf = (proto, extensible, n, nameAt) => {
        const base = protoKey(proto) + (extensible ? "|e" : "|s");
        let id = lastShapes.get(base);
        if (id !== undefined) {
          const names = shapes[id][2];
          let same = names.length === n;
          for (let j = 0; same && j < n; j++) same = names[j] === nameAt(j);
          if (same) return id;
        }
        let key = base + n;
        for (let j = 0; j < n; j++) key += "|" + nameAt(j).length + ":" + nameAt(j);
        id = shapeIds.get(key);
        if (id === undefined) {
          id = shapes.push([proto, extensible, Array.from({ length: n }, (_, j) => nameAt(j))]) - 1;
          shapeIds.set(key, id);
        }
        lastShapes.set(base, id);
        return id;
      };
      // only these fields: no stamp, channel, compression, brand or other native part
      const plainFields = (record, fields) => {
        for (const k in record) if (!fields.has(k)) return false;
        return true;
      };
      const propsFields = new Set(["type", "proto", "extensible", "props", "realm"]);
      const listFields = new Set(["type", "proto", "extensible", "names", "values", "flags", "realm"]);
      const shaped = (record, shape, data) => record.realm === undefined ? { type: record.type, shape, data } :
        { type: record.type, shape, data, realm: record.realm };
      // a plainCommon record's `props`, and the record without its lists
      const toProps = record => {
        const { names, values, flags } = record;
        record.props = names.map((name, j) => [name, "d", values[j], flags ? flags[j] : 7]);
        delete record.names;
        delete record.values;
        delete record.flags;
      };
      for (let i = 0; i < records.length; i++) {
        const record = records[i];
        if (record.type === types.object && record.names !== undefined) {
          const { names, values } = record;
          if (record.flags !== null || !plainFields(record, listFields)) {
            toProps(record);
            continue;
          }
          records[i] = shaped(record, shapeOf(record.proto, record.extensible, names.length, j => names[j]), values);
        } else if (record.type === types.object) {
          const { proto, props } = record;
          if (proto[0] === "d" || !plainFields(record, propsFields) || !props.every(dataProperty)) continue;
          const data = props.map(p => p[2]);
          records[i] = shaped(record, shapeOf(proto, record.extensible, props.length, j => props[j][0]), data);
        } else if (record.type === types.array && record.names !== undefined) {
          const { names, values, flags } = record;
          const at = names.indexOf("length");
          const length = at < 0 ? undefined : values[at];
          const n = length && length[0] === "n" && typeof length[1] === "number" ? length[1] : 0;
          const elements = new Array(n), rest = [];
          let count = 0, dense = n > 0;
          for (let j = 0; dense && j < names.length; j++) {
            if (arrayIndex(names[j])) {
              if ((flags ? flags[j] : 7) !== 7) dense = false;
              elements[Number(names[j])] = values[j];
              count++;
            } else {
              rest.push([names[j], "d", values[j], flags ? flags[j] : 7]);
            }
          }
          if (!dense || count !== n) {
            toProps(record);
            continue;
          }
          delete record.names;
          delete record.values;
          delete record.flags;
          record.elements = elements;
          record.props = rest;
        } else if (record.type === types.array) {
          const length = record.props.find(p => p[0] === "length");
          const n = length && length[1] === "d" && length[2][0] === "n" && typeof length[2][1] === "number" ? length[2][1] : 0;
          const indices = record.props.filter(p => typeof p[0] === "string" && arrayIndex(p[0]));
          if (n === 0 || indices.length !== n || !indices.every(dataProperty)) continue;
          const elements = new Array(n);
          for (const p of indices) elements[Number(p[0])] = p[2];
          record.elements = elements;
          record.props = record.props.filter(p => !(typeof p[0] === "string" && arrayIndex(p[0])));
        }
      }
      return shapes;
    }
    // A name of an array index's form: digits, no leading zero (mod.rs array_index).
    function arrayIndex(name) {
      return /^(0|[1-9][0-9]*)$/.test(name);
    }

    // Own properties as [key, "d", value, flags] or [key, "a", getter, setter, flags]. `native`
    // is the object's nativeState: its listener list's symbol is the list record's, not a property.
    // `skip` filters names a native record owns (an event's isTrusted).
    // A symbol key (task a6bb2) is its symbol's value; the key of a native object's listener list is
    // the list record's, not a property.
    function properties(object, native, skip, ownSymbols = object.getOwnPropertySymbols()) {
      const names = skip ? object.getOwnPropertyNames().filter(name => !skip(object, name)) : object.getOwnPropertyNames();
      const key = native && native.listeners ? native.listenersKey : undefined;
      const symbols = ownSymbols.filter(symbol => {
        if (symbol !== key) return true;
        const desc = object.getOwnPropertyDescriptor(symbol);
        if (!(desc.value instanceof Debugger.Object) || desc.value.class !== "ListenerList") throw new Error("listener list key");
        return false;
      });
      if (names.length + symbols.length > limits.objectProperties) throw new Error("too many properties");
      const property = (name, saved) => {
        const desc = object.getOwnPropertyDescriptor(name);
        const flags = (desc.writable ? 1 : 0) | (desc.enumerable ? 2 : 0) | (desc.configurable ? 4 : 0);
        if ("value" in desc) return [saved, "d", value(desc.value), flags];
        return [saved, "a", value(desc.get), value(desc.set), flags];
      };
      return names.map(name => {
        if (name.length > limits.name) throw new Error("property name too long");
        return property(name, name);
      }).concat(symbols.map(symbol => property(symbol, symbolValue(symbol))));
    }

    // A native object's prototype is ["d"] when it is the one the loader's maker gives it, which
    // may have no path (an interface without a global name).
    function common(object, type, native, skip, symbols) {
      // (task 1868e) a plain object or array of data properties only: read by one native call, not
      // the dozen Debugger calls below (most records of a large page's data are such)
      if (spec.plainNative && !native && !skip && (type === types.object || type === types.array) && !(symbols && symbols.length)) {
        const data = plainObjectData(object.unsafeDereference());
        if (data) return plainCommon(object, type, data);
      }
      // (a page's private fields and methods are saved for a plain object only, which its classes
      // stamp again: task ad7a0; the runtime's makers make their own again: a Blob's bytes, a branded
      // object's)
      if (type !== types.blob && type !== types.object && object.getOwnPrivateProperties().length && brandOf(object) === undefined) {
        throw later("private field or method of an object no class made");
      }
      const proto = native && native.defaultProto && object.proto === debuggee(native.defaultProto) ? ["d"] : value(object.proto);
      return { type, proto, extensible: object.isExtensible(), props: properties(object, native, skip, symbols) };
    }

    // The record common() makes, from plainObjectData's [prototype, extensible, (name, flags,
    // value)...]: what the Debugger's reads give, with the properties as lists until compact().
    function plainCommon(object, type, data) {
      // (an object by Object(v) === v, not typeof: document.all's is "undefined")
      const made = v => Object(v) === v ? object.makeDebuggeeValue(v) : v;
      const proto = value(made(data[0]));
      const n = (data.length - 2) / 3;
      if (n > limits.objectProperties) throw new Error("too many properties");
      const names = new Array(n), values = new Array(n);
      let flags = null;
      for (let i = 0, j = 2; i < n; i++, j += 3) {
        const name = data[j];
        if (name.length > limits.name) throw new Error("property name too long");
        names[i] = name;
        values[i] = value(made(data[j + 2]));
        if (data[j + 1] !== 7) {
          if (!flags) flags = new Array(n).fill(7);
          flags[i] = data[j + 1];
        }
      }
      // (compact() gives it its shape, elements or props)
      return { type, proto, extensible: data[1], names, values, flags };
    }

    // A native object's record: its JS side (prototype, extensibility, own properties) and the
    // fields `fill` reads from its nativeState. Counted under its census class. (reference() has
    // given the object its record ID.)
    function nativeRecord(object, type, census, fill, skip) {
      const native = nativeOf(object);
      if (!native) throw later(object.class);
      counted(census);
      const result = Object.assign(common(object, type, native, skip), fill(native));
      if (native.listeners) listRecord(["r", ids.get(object)], native);
      return result;
    }

    // A reference to a node a native object holds: its node record (null for none).
    function nodeField(v, what) {
      if (v === null || v === undefined) return null;
      const ref = value(debuggee(v));
      if (ref[0] !== "r" || records[ref[1]].type !== types.node) throw new Error(what + " is not a node");
      return ref[1];
    }

    // The listener list of a target (`target` its value) as a record. An event handler's place, a
    // listener with an AbortSignal and one another window added are refused by name. A list whose
    // listeners were all removed is left out (task 3180d): it orders nothing, no signal follows it,
    // and the loader takes only lists with entries (counted all the same: the target's new list is it).
    function listRecord(target, native) {
      const list = native.listeners;
      counted("ListenerList");
      if (!list.entries.length) return;
      const result = { type: types.listener, target, nextId: list.nextId, entries: null };
      const index = add(result);
      lists.push(result);
      listIndex.set(debuggee(list.object), index);
      result.entries = Array.from(list.entries, ([type, callback, flags, id, incumbent, signal]) => {
        // a listener added with a signal (task e39c6): the signal's record lists it among its
        // followers, which the loader follows again in order
        if (signal === true) throw new Error("listener abort follower without its signal");
        if (signal) entrySignals.set(index + ":" + id, signalRef(signal, "listener signal"));
        if (incumbent === "other") throw new Error("listener of another window (task " + tasks.frames + ")");
        if (incumbent === "none") incumbent = false;
        if (type.length > limits.name) throw new Error("event type too long");
        // An event handler's place (task 994bc): no callback; dispatch runs the table's value.
        if (flags & 4) {
          if (callback !== undefined || (flags & 3)) throw new Error("event handler entry");
          return [type, ["u"], flags, id, false];
        }
        const cb = value(debuggee(callback));
        if (cb[0] !== "r" && cb[0] !== "i") throw new Error("listener callback is not an object");
        // (the incumbent's realm, task 5da5c; true for the page's window, as before)
        return [type, cb, flags, id, incumbent === 0 ? true : incumbent];
      });
    }

    const finiteOrNull = v => {
      if (v !== null && !Number.isFinite(v)) throw new Error("native number field");
      return v;
    };

    // An event's own isTrusted: the [LegacyUnforgeable] accessor its native record makes again.
    const isTrustedAccessor = (object, name) => {
      if (name !== "isTrusted") return false;
      const desc = object.getOwnPropertyDescriptor(name);
      if (!desc.get || desc.get.script || desc.get.name !== "get isTrusted" || desc.set || desc.configurable) {
        throw later("changed isTrusted");
      }
      return true;
    };

    // A plain object: page data, or an object a JS-written interface made (branded), saved only if
    // its interface's rule says so, with its brand and its listener list (an EventTarget's).
    function objectRecord(object, nativeTarget = false, realm = realmOf(object)) {
      // a module's import.meta (task 1db3e): the made module's, with the page's own properties
      if (metaIndex.has(object)) return metaRecord(object, metaIndex.get(object));
      // a Blob or File (task e39c6), whose bytes are in a private field: bridge.js's blobState
      const blob = blobStateRaw ? blobStateRaw(object.unsafeDereference()) : null;
      if (blob !== null) return blobRecord(object, blob);
      const brand = brandOf(object);
      const symbols = object.getOwnPropertySymbols();
      const native = nativeTarget || symbols.length ? nativeOf(object) : null;
      if (brand === undefined) {
        if (native && native.listeners) throw later("listener list of an object no EventTarget made");
        const result = common(object, types.object, null, null, symbols);
        // (task ad7a0) an instance of classes with private elements: stamped again by them
        const stamp = stampOf(object);
        if (stamp) result.stamp = stamp;
        // a MessageChannel (task 5da5c): its two ports, which its window's bridge.js keeps for it
        const hooks = realm.ports;
        const ports = hooks.channel ? hooks.channel(object.unsafeDereference()) : null;
        if (ports) result.channel = [value(debuggee(ports[0])), value(debuggee(ports[1]))];
        // a CompressionStream or DecompressionStream (task 80601): one whose streams were never read is
        // made again by its constructor from its format and direction; (task 11b1a) one whose streams
        // the page read is made over its TransformStream, saved as any (its codec is checked there)
        const stateOf = realm.compressionState;
        if (stateOf) {
          const st = stateOf(object.unsafeDereference());
          if (st !== null && st[0] === "codec") {
            // (task 11b1a) a compression TransformStream: its codec, a native object, cannot be made
            // again once it took input it has not flushed (zlib's and Brotli's state is not exportable).
            // One no input can reach any more (its writable errored or closed) is counted as saved.
            const [, held, open] = Array.from(st);
            if (held && open) throw new Error("CompressionStream or DecompressionStream with input not flushed (its codec's state cannot be saved)");
            if (held) counted("CompressionAlgorithms");
          } else if (st !== null) {
            const [format, decompress, read, controller, stream] = Array.from(st);
            if (!Number.isInteger(format) || typeof decompress !== "boolean") throw new Error("compression stream state");
            if (read) {
              const ref = value(debuggee(stream));
              if (ref[0] !== "r") throw new Error("compression stream state");
              result.compression = [format, decompress, ref[1]];
            } else {
              result.compression = [format, decompress];
              // (its writable's AbortController and signal, native objects the constructor makes again)
              const made = debuggee(controller);
              if (made instanceof Debugger.Object && !ids.has(made) && made.class === "AbortController") {
                counted("AbortController");
                counted("AbortSignal");
              }
            }
          }
        }
        return result;
      }
      const iface = interfaceOf(brand) || "an unnamed interface";
      const rule = spec.runtime.interfaces[iface];
      // "save", or "save; omit <name>,<name>": caches the runtime makes again on first use (a sheet's
      // rule objects, read again from the arena)
      if (typeof rule !== "string" || !/^save(; omit [\w,]+)?$/.test(rule)) {
        throw new Error(rule || ("runtime object " + iface + " (task " + tasks.runtime + ")"));
      }
      const omitted = rule.startsWith("save; omit ") ? rule.slice(11).split(",") : [];
      const result = common(object, nativeTarget ? types.EventTarget : types.object, native, (o, name) => omitted.includes(name));
      if (nativeTarget) counted("EventTarget");
      result.brand = value(brand);
      // a MessagePort (task 5da5c): its id, its other end's, its queued messages (JSON), its flags
      if (iface === "MessagePort") {
        const state = portHooks.state ? portHooks.state(object.unsafeDereference()) : null;
        if (!state) throw new Error("MessagePort without its state");
        const [id, other, messages, enabled, , shipped, closed, st] = Array.from(state);
        // (its state object is saved with it: the runtime's slots may hold it, as a page object)
        portStateObjects.add(debuggee(st));
        if (typeof id !== "string" || typeof other !== "string" || id.length > limits.name || other.length > limits.name ||
            typeof messages !== "string" || messages.length > limits.string) {
          throw new Error("MessagePort state");
        }
        result.port = [id, other, messages, !!enabled, !!shipped, !!closed];
      }
      // a Worker (task 355af): its worker's id, whether terminate() was called, its port tag; the
      // worker itself is saved by its own thread, and the loader makes the Worker again for it
      // (in a worker, task 355af: a Worker it started, a nested worker the hub runs: its tag, whether
      // it was terminated)
      if (iface === "Worker" && spec.worker) {
        const state = nestedStateRaw ? nestedStateRaw(object.unsafeDereference()) : null;
        if (!state) throw new Error("Worker without its state");
        const [tag, terminated] = Array.from(state);
        if (typeof tag !== "string" || tag.length > limits.name) throw new Error("Worker state");
        result.nestedWorker = [tag, !!terminated];
      } else if (iface === "Worker") {
        const state = workerStateRaw ? workerStateRaw(object.unsafeDereference()) : null;
        if (!state) throw new Error("Worker without its state");
        const [id, terminated, tag] = Array.from(state);
        if (!Number.isSafeInteger(id) || id < 0 || typeof tag !== "string" || tag.length > limits.name) throw new Error("Worker state");
        result.worker = [id, !!terminated, tag];
      }
      // a SharedWorker (task 355af): its port, and the shared worker it is a client of (its key, id,
      // type, credentials, port tag; key null for none), which its thread saves
      if (iface === "SharedWorker") {
        const state = sharedWorkerStateRaw ? sharedWorkerStateRaw(object.unsafeDereference()) : null;
        if (!state) throw new Error("SharedWorker without its state");
        const [port, key, id, type, credentials, tag] = Array.from(state);
        const ref = value(debuggee(port));
        const text = t => typeof t === "string" && t.length <= limits.string;
        if (ref[0] !== "r" || (key !== null && !(text(key) && Number.isSafeInteger(id) && id >= 0 && text(type) && text(credentials) && text(tag)))) {
          throw new Error("SharedWorker state");
        }
        result.sharedWorker = key === null ? [ref[1], null] : [ref[1], key, id, type, credentials, tag];
      }
      // a Request (task b7da4): its internal request, a plain object of the runtime's, made again
      // through bridge.js's makeRequest and setRequestState
      if (iface === "Request") {
        const st = requestStateRaw ? requestStateRaw(object.unsafeDereference()) : null;
        const ref = st === null ? null : value(debuggee(st));
        if (!ref || ref[0] !== "r") throw new Error("Request without its internal request");
        result.request = ref;
      }
      if (iface === "WebSocket" || iface === "WebSocketImpl") {
        const state = serviceHook(realmOf(object), "checkpointSocketState")?.(object.unsafeDereference());
        if (!state) throw new Error("WebSocket connecting, closing, or missing its state");
        result.service = ["socket", ...Array.from(state)];
      }
      if (iface === "IDBDatabase") {
        const name = own(object, "_name"), version = own(object, "_version"), closed = own(object, "_closed");
        const transactions = own(object, "_transactions");
        if (typeof name !== "string" || !Number.isSafeInteger(version) || version < 1 ||
            typeof closed !== "boolean" || !(transactions instanceof Debugger.Object) ||
            transactions.class !== "Set" || own(object, "_versionChange") !== null ||
            Array.from(Set.prototype.values.call(transactions.unsafeDereference())).length) {
          throw new Error("active or invalid IndexedDB connection");
        }
        result.service = ["database", name, version, closed];
      }
      if (iface === "CryptoKey") {
        const state = serviceHook(realmOf(object), "checkpointKeyState")?.(object.unsafeDereference());
        if (!state) throw new Error("CryptoKey without recoverable material");
        const [handle, type, extractable, algorithm, usages] = Array.from(state);
        result.service = ["key", handle, type, extractable, value(debuggee(algorithm)), value(debuggee(usages))];
      }
      if (native && native.listeners) listRecord(["r", ids.get(object)], native);
      return result;
    }

    // A module's import.meta (task 1db3e): an object record with `meta`, the module's index, and
    // its other own properties; the made module's own gives `url` and `resolve` again, which must
    // be as the runtime defined them (HostPopulateImportMeta: the base URL, the native resolve).
    function metaRecord(object, index) {
      const url = object.getOwnPropertyDescriptor("url");
      const resolve = object.getOwnPropertyDescriptor("resolve");
      const plain = desc => desc && "value" in desc && desc.writable && desc.enumerable && desc.configurable;
      if (!plain(url) || url.value !== moduleList[index].base || !plain(resolve) || !(resolve.value instanceof Debugger.Object) ||
          resolve.value.script || resolve.value.name !== "resolve" || object.getOwnPrivateProperties().length) {
        // (refused for good, task 602f2: the made module's own url and resolve are the runtime's)
        throw new Error("import.meta's url or resolve changed");
      }
      const result = common(object, types.object, null, (o, name) => name === "url" || name === "resolve");
      result.meta = index;
      return result;
    }

    // The private elements of an instance (task ad7a0): [[class record, its private field values]...]
    // for the classes with private elements on its prototype chain, base-most first, which the loader
    // constructs it with; null for none. Its private names (the engine lists an instance's base class
    // first, each class's accessors before its fields) must be those classes' instance elements.
    const privateClasses = new Map();
    // (task 1868e) each prototype's chain of such classes, found once: the many objects of a large
    // page share a few prototypes, and no page code runs during the walk to change them
    const chains = new Map();
    function stampOf(object) {
      const proto = object.proto;
      let chain = chains.get(proto);
      if (chain === undefined) chains.set(proto, chain = classChain(proto));
      return chain.length ? stampWith(object, chain) : unstamped(object);
    }
    // An object no class with private elements made: it has no private names.
    function unstamped(object) {
      if (object.getOwnPrivateProperties().length) throw later("private field or method of a class not on its prototype chain");
      return null;
    }
    // The classes with private elements on the chain from `proto`, base-most first, each with its
    // private elements: [[constructor, privates]...].
    function classChain(proto) {
      const chain = [];
      for (let p = proto; p instanceof Debugger.Object; p = p.proto) {
        const desc = p.getOwnPropertyDescriptor("constructor");
        const ctor = desc && desc.value;
        if (!(ctor instanceof Debugger.Object) || !ctor.isClassConstructor || !ctor.script || isRuntimeScript(ctor.script) ||
            own(ctor, "prototype") !== p) {
          continue;
        }
        if (!privateClasses.has(ctor)) {
          const rewritten = classes.rewrite(Function.prototype.toString.call(ctor.unsafeDereference()));
          privateClasses.set(ctor, rewritten.privates || null);
        }
        if (privateClasses.get(ctor)) chain.unshift([ctor, privateClasses.get(ctor)]);
      }
      return chain;
    }
    function stampWith(object, chain) {
      const names = object.getOwnPrivateProperties();
      // (no instance: a subclass's prototype object, or one made by Object.create, has none of its
      // classes' private names; one whose classes have only private methods shows none, and is taken
      // as an instance unless it is a class's prototype object)
      const ownCtor = object.getOwnPropertyDescriptor("constructor");
      const isPrototype = ownCtor && ownCtor.value instanceof Debugger.Object && ownCtor.value.isClassConstructor &&
        own(ownCtor.value, "prototype") === object;
      if (!names.length && (isPrototype || chain.some(([, privates]) => privates.elements.length))) return null;
      let at = 0;
      const stamp = chain.map(([ctor, privates]) => {
        const mine = names.slice(at, at + privates.elements.length);
        at += privates.elements.length;
        const sorted = list => list.slice().sort().join(" ");
        if (sorted(mine.map(name => name.description)) !== sorted(privates.elements)) {
          throw later("private elements that are not those of its classes");
        }
        const values = privates.fields.map(field => {
          const desc = object.getOwnPropertyDescriptor(mine.find(name => name.description === field));
          if (!desc || !("value" in desc)) throw later("private field " + field);
          return value(desc.value);
        });
        const ref = value(ctor);
        if (ref[0] !== "r") throw later("private elements of a class");
        return [ref[1], values];
      });
      if (at !== names.length) throw later("private elements that are not those of its classes");
      return stamp;
    }

    // A Blob or File (task e39c6): its bytes, type, and a File's name and date, made again by
    // bridge.js's makeBlob; its own properties and prototype as an object's.
    function blobRecord(object, state) {
      const [bytes, contentType, name, lastModified, relativePath] = Array.from(state);
      const view = Array.from(bytes);
      if (view.length > limits.buffer) throw new Error("Blob too large");
      if (typeof contentType !== "string" || contentType.length > limits.name || (name !== undefined && typeof name !== "string") ||
          (name !== undefined && name.length > limits.string) || !Number.isFinite(lastModified)) {
        throw new Error("Blob state");
      }
      if (object.getOwnPropertySymbols().length) throw later("symbol-keyed property of a Blob");
      return Object.assign(common(object, types.blob), { bytes: view, contentType, name: name === undefined ? null : name,
        lastModified: name === undefined ? null : lastModified, ...(relativePath ? { relativePath } : {}) });
    }

    // An arguments object (task 3180d), held by a binding or property after its call: an object
    // record marked `arguments`, true for a mapped one (sloppy code), false for an unmapped one
    // (strict code, or parameters that are not simple names). The loader makes one of that kind
    // and gives it the saved own properties. A mapped object of a function with parameters is
    // refused for good: its elements share their slots with the call's parameters, which no restored
    // object can do. Mapped is told by `callee`, a data property only on a mapped one.
    function argumentsRecord(object) {
      const callee = object.getOwnPropertyDescriptor("callee");
      const mapped = !!callee && "value" in callee;
      if (mapped) {
        const fn = callee.value;
        if (!(fn instanceof Debugger.Object) || !fn.callable || !fn.parameterNames) throw later("arguments object whose callee is not its function");
        // (refused for good, task 3180d)
        if (fn.parameterNames.length) throw new Error("arguments object of a call with parameters");
      } else if (!callee) {
        // (its callee deleted: whether it was mapped is not known)
        throw later("arguments object without its callee");
      }
      return Object.assign(common(object, types.object), { arguments: mapped });
    }

    function record(object, realm, cls = object.class) {
      switch (cls) {
      case "Object": return objectRecord(object, false, realm);
      case "Array": return common(object, types.array);
      case "Arguments": return argumentsRecord(object);
      case "Function": return functionRecord(object, realm);
      case "ArrayBuffer": {
        // (its expandos, prototype and extensibility, task 602f2: as any object's)
        const fields = common(object, types.buffer);
        const buffer = object.unsafeDereference();
        // (a detached buffer, task a6bb2: made empty and detached again after its views)
        if (detached.call(buffer)) return Object.assign(fields, { bytes: [], detached: true });
        const view = new Uint8Array(buffer);
        if (view.byteLength > limits.buffer) throw new Error("buffer too large");
        const result = Object.assign(fields, { bytes: Array.from(view) });
        // (a resizable one, task ad7a0: its maximum length too)
        if (resizable.call(buffer)) {
          result.max = maxByteLength.call(buffer);
          if (result.max > limits.buffer) throw new Error("buffer too large");
        }
        return result;
      }
      // (refused for good, task ad7a0: no page here can make one, for want of cross-origin isolation,
      // but through a shared WebAssembly memory, which is refused by its class)
      case "SharedArrayBuffer": throw new Error("SharedArrayBuffer");
      // (task ad7a0) a WeakRef: its target, read by the window's own WeakRef.prototype.deref (a
      // built-in of its bootstrap, which reads it and runs no page code); saved strongly
      case "WeakRef": {
        const proto = own(own(realm.global, "WeakRef"), "prototype");
        const deref = proto instanceof Debugger.Object ? own(proto, "deref") : undefined;
        if (!(deref instanceof Debugger.Object) || deref.script || !table.has(deref)) throw new Error("modified built-in: WeakRef");
        const got = deref.call(object);
        if (!got || !("return" in got)) throw new Error("WeakRef target");
        return Object.assign(common(object, types.weakRef), { target: got.return === undefined ? null : value(got.return) });
      }
      // (refused for good, task ad7a0: the engine keeps its registrations, their held values and
      // tokens, where no engine API reads them)
      case "FinalizationRegistry": throw new Error("FinalizationRegistry");
      // (task ad7a0) an Array or String Iterator: its target and next index, read from the engine's
      // slots (iteratorState), and an Array Iterator's kind; a done Array Iterator has no target
      case "Array Iterator": case "String Iterator": {
        const state = iteratorState(object.unsafeDereference());
        if (!state) throw later(object.class);
        const array = object.class === "Array Iterator";
        // (a String Iterator's string as itself)
        if (!array && state[0].length > limits.string) throw new Error("string too long");
        const target = state[0] === null ? null : array ? value(debuggee(state[0])) : state[0];
        return Object.assign(common(object, types.listIterator), { kind: array ? "array" : "string", target, index: state[1],
          item: array ? state[2] : null });
      }
      // (refused for good, task ad7a0: a Map or Set iterator's position is the engine's pointer into its
      // table, which no engine API reads; a matchAll iterator is held across tasks too rarely to save
      // the engine slots of its regular expression and string)
      case "Map Iterator": case "Set Iterator": case "RegExp String Iterator": throw new Error(object.class);
      // (an iterator helper runs a suspended generator of the engine's)
      case "Iterator Helper": case "Async Iterator Helper": case "Wrap For Valid Iterator": case "Async-from-Sync Iterator":
        throw new Error("suspended " + object.class + " (task " + tasks.resume + ")");
      // Views, dates, regular expressions, errors, wrappers, promises and bound functions (task a6bb2)
      case "Int8Array": case "Uint8Array": case "Uint8ClampedArray": case "Int16Array": case "Uint16Array": case "Int32Array":
      case "Uint32Array": case "Float16Array": case "Float32Array": case "Float64Array": case "BigInt64Array": case "BigUint64Array": {
        const raw = object.unsafeDereference();
        const length = typedLength.call(raw);
        // (its elements are the buffer's bytes, not properties)
        const result = common(object, types.typed, null, (o, name) => /^(0|[1-9][0-9]*)$/.test(name) && Number(name) < length);
        return Object.assign(result, { kind: object.class, buffer: viewBuffer(typedBuffer.call(raw)), offset: typedOffset.call(raw), length },
          resizableOf(raw));
      }
      case "DataView": {
        const raw = object.unsafeDereference();
        const result = common(object, types.dataView);
        const buffer = viewBuffer(dataViewBuffer.call(raw));
        // (a detached buffer's view, or one out of its resizable buffer's bounds, task ad7a0, whose
        // getters throw: offset and length 0, as a typed array's read)
        let offset = 0, length = 0;
        try {
          offset = dataViewOffset.call(raw);
          length = dataViewLength.call(raw);
        } catch {
          offset = length = 0;
        }
        return Object.assign(result, { buffer, offset, length }, resizableOf(raw));
      }
      case "Date":
        return Object.assign(common(object, types.date), { time: value(Date.prototype.getTime.call(object.unsafeDereference())) });
      case "RegExp": {
        const raw = object.unsafeDereference();
        const source = regExpGetter("source").call(raw);
        if (source.length > limits.source) throw new Error("regular expression too long");
        // (from the internal flags, which the generic `flags` getter would read through the object)
        const flags = regExpFlags.filter(([, name]) => regExpGetter(name).call(raw)).map(([flag]) => flag).join("");
        return Object.assign(common(object, types.regexp), { source, flags });
      }
      case "Number": case "String": case "Boolean": case "Symbol": case "BigInt": {
        const raw = object.unsafeDereference();
        const primitive = globalThis[object.class].prototype.valueOf.call(raw);
        // (a String's characters and length are its value's)
        const skip = object.class === "String" ?
          (o, name) => name === "length" || (/^(0|[1-9][0-9]*)$/.test(name) && Number(name) < primitive.length) : undefined;
        return Object.assign(common(object, types.wrapper, null, skip), { kind: object.class, value: value(primitive) });
      }
      case "Promise": {
        if (object.promiseState === "pending") return pendingPromiseRecord(object);
        const result = common(object, types.promise);
        if (object.promiseState === "rejected") {
          return Object.assign(result, { rejected: true, value: value(object.promiseReason),
            handled: promiseHandled(object.unsafeDereference()) });
        }
        // (resolving with a thenable would call its `then`. The loader resolves before any page property
        // or prototype exists, so a value is a thenable then only if the loader makes it with methods:
        // checked once the walk is done, task ad7a0; a proxy's traps would run at once)
        const fulfilled = object.promiseValue;
        if (fulfilled instanceof Debugger.Object && fulfilled.isProxy) throw new Error("Promise fulfilled with a proxy");
        return Object.assign(result, { rejected: false, value: value(fulfilled), handled: false });
      }
      case "BoundFunctionObject": {
        const args = object.boundArguments;
        if (args.length > limits.entries) throw new Error("too many entries");
        const result = common(object, types.bound);
        return Object.assign(result, { target: value(object.boundTargetFunction), this: value(object.boundThis), args: args.map(value) });
      }
      case "Generator": case "AsyncGenerator": case "AsyncFunctionGenerator":
        throw new Error("suspended " + object.class + " (task " + tasks.resume + ")");
      case "Map": case "Set": {
        const result = common(object, object.class === "Map" ? types.map : types.set);
        const collected = [];
        const each = object.class === "Map" ? Map.prototype.forEach : Set.prototype.forEach;
        each.call(object.unsafeDereference(), (v, k) => collected.push([k, v]));
        if (collected.length > limits.entries) throw new Error("too many entries");
        result.entries = collected.map(([k, v]) =>
          object.class === "Map" ? [value(debuggee(k)), value(debuggee(v))] : value(debuggee(k)));
        return result;
      }
      case "WeakMap": case "WeakSet": {
        const isMap = object.class === "WeakMap";
        const result = common(object, isMap ? types.weakmap : types.weakset);
        const raw = object.unsafeDereference();
        const keys = weakKeys(raw);
        if (keys.length > limits.entries) throw new Error("too many entries");
        result.entries = [];
        // Saved in the fixpoint below, for keys the walk reaches.
        weak.push({
          result,
          // (a symbol key, task a6bb2, as itself)
          pending: Array.from(keys, key =>
            [typeof key === "symbol" ? key : global.makeDebuggeeValue(key), isMap ? WeakMap.prototype.get.call(raw, key) : undefined]),
          isMap,
        });
        return result;
      }
      case "Node": throw new Error("node reflector without a node ID");
      case "Attr":
        return nativeRecord(object, types.attr, "Attr", native => {
          const string = v => {
            if (v !== null && typeof v !== "string") throw new Error("Attr field");
            return v;
          };
          return { element: nodeField(native.element, "Attr element"), document: nodeField(native.document, "Attr document"),
            ns: string(native.ns), prefix: string(native.prefix), local: string(native.local),
            value: string(native.value) ?? "", order: typeof native.order === "number" ? native.order : null,
            preserved: native.preserved, childNodes: listField(native.childNodes) };
        });
      case "DOMImplementation":
        return nativeRecord(object, types.implementation, "DOMImplementation",
          native => ({ document: nodeField(native.document, "DOMImplementation document") }));
      case "EventTarget": {
        const brand = brandOf(object), iface = interfaceOf(brand);
        if (iface === "WebSocket" || iface === "WebSocketImpl") return objectRecord(object, true);
        return nativeRecord(object, types.EventTarget, "EventTarget", () => ({}));
      }
      case "DOMParser": case "XMLSerializer":
        return nativeRecord(object, types[object.class], object.class, () => ({}));
      case "ValidityState":
        return nativeRecord(object, types.validity, "ValidityState",
          native => ({ element: nodeField(native.element, "ValidityState element") }));
      case "Event":
        return nativeRecord(object, types.event, "Event", native => {
          const ref = value(debuggee(native.record));
          if (ref[0] !== "r" || records[ref[1]].type !== types.object) throw new Error("event record");
          return { iface: native.iface, record: ref[1] };
        }, isTrustedAccessor);
      case "DevicePart":
        return nativeRecord(object, types.part, "DevicePart", native => ({ part: native.part,
          values: Array.from(native.values, finiteOrNull) }));
      // (task a6bb2) a JS error: its class and own properties (message, fileName, cause...); the
      // stack is not saved
      case "InternalError": case "AggregateError": case "EvalError": case "RangeError": case "ReferenceError":
      case "SyntaxError": case "TypeError": case "URIError":
        return Object.assign(common(object, types.error), { kind: object.class });
      case "Error": {
        const native = nativeOf(object);
        if (!native) return Object.assign(common(object, types.error), { kind: "Error" });
        if (native.kind !== "exception") throw later("Error");
        return nativeRecord(object, types.exception, "DOMExceptionState", () => {
          const result = { name: native.name, message: native.message };
          if (native.quota !== undefined) Object.assign(result, { quota: finiteOrNull(native.quota), requested: finiteOrNull(native.requested) });
          return result;
        });
      }
      // Ranges, traversal and XML queries (task 67c73)
      case "Range":
        return nativeRecord(object, types.Range, "Range", native => ({
          start: boundary(native.startNode, native.startAttr), startOffset: native.startOffset,
          end: boundary(native.endNode, native.endAttr), endOffset: native.endOffset }));
      case "StaticRange":
        return nativeRecord(object, types.StaticRange, "StaticRange", native => ({
          start: nodeField(native.start, "StaticRange start"), startOffset: native.startOffset,
          end: nodeField(native.end, "StaticRange end"), endOffset: native.endOffset }));
      case "NodeIterator": case "TreeWalker":
        return nativeRecord(object, types[object.class], object.class, native => {
          if (native.active !== false) throw new Error(object.class + " while its filter runs");
          const result = { root: nodeOrAttr(native.root, object.class + " root"), whatToShow: native.whatToShow,
            filter: filterValue(native.filter) };
          if (object.class === "TreeWalker") result.current = nodeOrAttr(native.current, "TreeWalker current");
          else Object.assign(result, { reference: native.reference || null, before: native.before });
          return result;
        });
      case "XPathEvaluator":
        return nativeRecord(object, types.XPathEvaluator, "XPathEvaluator", () => ({}));
      case "XPathExpression":
        return nativeRecord(object, types.XPathExpression, "XPathExpression", native => {
          if (typeof native.source !== "string" || native.source.length > limits.source) throw new Error("XPath expression source");
          const namespaces = native.namespaces === undefined ? null : Array.from(native.namespaces, ([prefix, uri]) => {
            if (typeof prefix !== "string" || prefix.length > limits.name || (uri !== null && typeof uri !== "string")) {
              throw new Error("XPath namespace");
            }
            return [prefix, uri];
          });
          if (namespaces && namespaces.length > limits.entries) throw new Error("too many entries");
          return { source: native.source, document: native.document, namespaces };
        });
      case "XPathResult":
        return nativeRecord(object, types.XPathResult, "XPathResult", native => ({
          resultType: native.resultType, value: value(native.value),
          nodes: native.nodes === undefined ? null : nodeItems(native.nodes, "XPathResult node"),
          position: native.position, watch: native.watch ? Array.from(native.watch) : null }));
      case "XSLTProcessor":
        return nativeRecord(object, types.XSLTProcessor, "XSLTProcessor", native => {
          if (native.state !== 0) throw new Error("XSLTProcessor during a transform");
          // (refused for good, task 7cf87: the imported stylesheets are not saved, and compiling again
          // would load them again through a synchronous XHR)
          if (native.imports) throw new Error("XSLTProcessor whose stylesheet imports or includes another (its next compile would load them again)");
          const params = [];
          Map.prototype.forEach.call(native.params, entry => {
            const [ns, local, kind, v] = Array.from(entry);
            if (typeof ns !== "string" || typeof local !== "string" || ns.length > limits.name || local.length > limits.name) {
              throw new Error("XSLT parameter name");
            }
            params.push([ns, local, kind, kind === 4 ? nodeItems(v, "XSLT parameter node") : value(debuggee(v))]);
          });
          if (params.length > limits.entries) throw new Error("too many entries");
          return { document: nodeField(native.document, "XSLTProcessor document"), root: nodeField(native.root, "XSLTProcessor root"),
            params };
        });
      // Abort graphs (task e39c6): a signal's state, sources and dependents; its followers are
      // resolved to listener entries after the walk (resolveFollowers)
      case "AbortSignal": {
        // (the scheduler's TaskSignal is a native signal bridge.js branded: since task cdad1 saved
        // with its brand, its priority and dependents in bridge.js's taskSignalData, an "objects"
        // table; any other branded signal is refused)
        const taskSignal = brandName(object) === "TaskSignal" ? brandOf(object) : undefined;
        if (taskSignal === undefined) unbranded(object);
        return nativeRecord(object, types.AbortSignal, "AbortSignal", native => {
          if (native.running) throw new Error("AbortSignal during its abort steps");
          const signals = (array, what) => Array.from(array, s => signalRef(s, what));
          const result = { aborted: native.aborted, lazy: native.lazy, reason: native.lazy ? ["u"] : value(debuggee(native.reason)),
            dependent: native.dependent, sources: signals(native.sources, "AbortSignal source"),
            dependents: signals(native.dependents, "AbortSignal dependent"), followers: [] };
          if (taskSignal !== undefined) result.brand = value(taskSignal);
          signalRecords.push([ids.get(object), result.followers, native.followers]);
          return result;
        });
      }
      case "AbortController":
        unbranded(object);
        return nativeRecord(object, types.AbortController, "AbortController", native => ({
          signal: signalRef(native.signal, "AbortController signal") }));
      // Mutation observers (task e39c6): the callback and the registrations in order; records waiting
      // for delivery refuse the page in the census. A record: its slots.
      case "MutationObserver":
        return nativeRecord(object, types.MutationObserver, "MutationObserver", native => {
          if (native.pending) throw new Error("MutationObserver with records to deliver");
          const callback = value(debuggee(native.callback));
          if (callback[0] !== "r" && callback[0] !== "i") throw new Error("MutationObserver callback");
          const receivers = Array.from(native.receivers, r => {
            const [target, ...rest] = Array.from(r);
            const filter = Array.from(rest[7]);
            if (filter.length > limits.entries || filter.some(n => typeof n !== "string" || n.length > limits.name)) {
              throw new Error("MutationObserver attribute filter");
            }
            return [target].concat(rest.slice(0, 7), [filter]);
          });
          if (receivers.length > limits.entries) throw new Error("too many entries");
          observerOrder.push([ids.get(object), native.id]);
          return { callback, receivers };
        });
      case "MutationRecord":
        return nativeRecord(object, types.MutationRecord, "MutationRecord", native => {
          const field = v => value(debuggee(v));
          return { slots: ["type", "target", "added", "removed", "previous", "next", "name", "namespace", "oldValue"].map(k => field(native[k])) };
        });
      case "Selection": throw new Error("a Selection other than the window's");
      case "ListenerList": throw new Error("listener list without its target");
      default:
        // (task 602f2) Intl and Temporal objects, by their options or text
        if (object.class.startsWith("Intl.") || object.class.startsWith("Temporal.")) return intlRecord(object);
        // (refused for good, task 602f2: a module's compiled code keeps no bytes to compile again,
        // and an instance's memory, tables and globals are the engine's; a memory, table or global
        // alone is only of use to an instance)
        if (object.class.startsWith("WebAssembly.")) throw new Error(object.class);
        throw later(object.class);
      }
    }

    // An Intl or Temporal object (task 602f2): an Intl object as its locale and resolved options, an
    // Intl.Locale and a Temporal object as their string form (with the calendar), each made again by
    // its constructor or `from`. The writer makes it again here first and refuses for good one whose
    // options or text do not give it back.
    const INTL_KINDS = ["Collator", "DateTimeFormat", "DisplayNames", "DurationFormat", "ListFormat", "Locale",
      "NumberFormat", "PluralRules", "RelativeTimeFormat", "Segmenter"];
    const TEMPORAL_KINDS = ["Duration", "Instant", "PlainDate", "PlainDateTime", "PlainMonthDay", "PlainTime",
      "PlainYearMonth", "ZonedDateTime"];
    const TEMPORAL_CALENDAR = ["PlainDate", "PlainDateTime", "PlainMonthDay", "PlainYearMonth", "ZonedDateTime"];
    function intlRecord(object) {
      const [space, kind] = object.class.split(".");
      const raw = object.unsafeDereference();
      if (space === "Temporal") {
        if (!TEMPORAL_KINDS.includes(kind) || typeof Temporal !== "object") throw later(object.class);
        const options = TEMPORAL_CALENDAR.includes(kind) ? { calendarName: "always" } : undefined;
        const text = Temporal[kind].prototype.toString.call(raw, options);
        if (Temporal[kind].from(text).toString(options) !== text) throw new Error(object.class + " that its text does not give back");
        return Object.assign(common(object, types.temporal), { kind, text });
      }
      if (!INTL_KINDS.includes(kind) || typeof Intl[kind] !== "function") throw later(object.class);
      if (kind === "Locale") {
        const text = Intl.Locale.prototype.toString.call(raw);
        if (new Intl.Locale(text).toString() !== text) throw new Error("Intl.Locale that its text does not give back");
        return Object.assign(common(object, types.intl), { kind, locale: text, options: null });
      }
      const resolved = Intl[kind].prototype.resolvedOptions.call(raw);
      const { locale, ...options } = resolved;
      // (hour12 is hourCycle again, and passing both lets hour12 win; a list, PluralRules'
      // pluralCategories, is what the options give, not one)
      if (kind === "DateTimeFormat") delete options.hour12;
      for (const key of Object.keys(options)) if (Array.isArray(options[key])) delete options[key];
      for (const v of Object.values(options)) {
        if (!(typeof v === "string" || typeof v === "boolean" || Number.isFinite(v))) throw new Error(object.class + " option");
      }
      if (JSON.stringify(new Intl[kind](locale, options).resolvedOptions()) !== JSON.stringify(resolved)) {
        throw new Error(object.class + " whose options do not give it back");
      }
      return Object.assign(common(object, types.intl), { kind, locale, options });
    }

    // A scripted Proxy (task a6bb2): its target and handler, or for a revoked one whether it was
    // callable. Its traps are never called; it has no properties or prototype of its own.
    function proxyRecord(object) {
      counted("Proxy");
      const target = object.proxyTarget;
      if (target === null) return { type: types.proxy, target: null, handler: null, callable: object.callable };
      const result = { type: types.proxy, target: value(target), handler: value(object.proxyHandler), callable: object.callable };
      // (task cdad1) a proxy a JS-written interface branded (a CSSRuleList's): the prototype it was
      // branded with, which the loader registers again
      const brand = brandOf(object);
      if (brand !== undefined) result.brand = value(brand);
      return result;
    }

    // The record of an AbortSignal a native object holds (it may be one whose record is being made:
    // a source and its dependent hold each other).
    function signalRef(v, what) {
      const signal = debuggee(v);
      if (!(signal instanceof Debugger.Object) || signal.class !== "AbortSignal") throw new Error(what + " is not an AbortSignal");
      const ref = value(signal);
      if (ref[0] !== "r") throw new Error(what);
      return ref[1];
    }

    // A native object a JS-written interface branded (task e39c6: TaskSignal, TaskController) is
    // refused as that interface's runtime object.
    function unbranded(object) {
      if (brandOf(object) === undefined) return;
      throw new Error("runtime object " + (brandName(object) || "an unnamed interface") + " (task " + tasks.runtime + ")");
    }
    // The interface a native object was branded as, named by its prototype's constructor (these
    // prototypes are not in the interface table); undefined for one not branded.
    function brandName(object) {
      const brand = brandOf(object);
      if (brand === undefined) return undefined;
      const ctor = brand instanceof Debugger.Object ? own(brand, "constructor") : undefined;
      return ctor instanceof Debugger.Object && typeof ctor.name === "string" ? ctor.name : interfaceOf(brand);
    }

    // A range boundary (task 67c73): ["n", node ID], which needs no reflector, or ["r", the Attr's record].
    function boundary(node, attr) {
      if (attr === null || attr === undefined) {
        if (!Number.isInteger(node) || node <= 0) throw new Error("range boundary");
        return ["n", node];
      }
      const ref = value(debuggee(attr));
      if (ref[0] !== "r" || records[ref[1]].type !== types.attr) throw new Error("range boundary is not an Attr");
      return ref;
    }
    // A node or Attr a native object holds, as a reference to its record.
    function nodeOrAttr(v, what) {
      const ref = value(debuggee(v));
      if (ref[0] !== "r" || (records[ref[1]].type !== types.node && records[ref[1]].type !== types.attr)) throw new Error(what);
      return ref;
    }
    // An array of nodes and Attrs a native object holds (an XPathResult's nodes, a sequence parameter).
    function nodeItems(array, what) {
      const items = Array.from(array, v => nodeOrAttr(v, what));
      if (items.length > limits.entries) throw new Error("too many entries");
      return items;
    }
    // A traversal's filter: null, or the page's object or function.
    function filterValue(v) {
      const ref = value(debuggee(v));
      if (ref[0] !== "z" && ref[0] !== "r" && ref[0] !== "i") throw new Error("traversal filter");
      return ref;
    }

    // A reference to a list a native object holds (an Attr's childNodes): its record, or null.
    function listField(v) {
      if (v === null || v === undefined) return null;
      const ref = value(debuggee(v));
      if (ref[0] !== "r" || records[ref[1]].type !== types.NodeList) throw new Error("Attr childNodes is not a NodeList");
      return ref[1];
    }

    // A list, a map over an element (dataset, attributes), document.all or a CSS declaration (task
    // 0f662): how the loader makes it again (`make`, from nativeState), with its expandos and
    // prototype, which are on the proxy's target. A list the runtime keeps for a node and key is made
    // again for them; its members are read from the restored DOM. A static list keeps its members.
    function collectionRecord(object, cls) {
      const native = nativeOf(object);
      if (!native || native.kind !== "list") throw later(cls);
      switch (native.make) {
      case "rule": {
        // (task cdad1) a CSS rule's declaration: its rule, from the backend's parentRule (bridge.js's
        // ruleDeclaration), which the loader makes it again for
        const backend = debuggee(native.owner);
        const rule = backend instanceof Debugger.Object ? own(backend, "parentRule") : undefined;
        if (!(rule instanceof Debugger.Object) || brandOf(rule) === undefined) throw new Error("CSS rule declaration");
        counted(cls);
        const result = common(global.makeDebuggeeValue(native.target), types.lists[cls], native);
        Object.assign(result, { make: "rule", node: null, key: null, list: null, supported: null, iface: null, items: null, pseudo: null,
          preserved: native.preserved });
        const ref = value(rule);
        if (ref[0] !== "r") throw new Error("CSS rule declaration");
        result.rule = ref[1];
        return result;
      }
      case "unkeyed-query": {
        // (task cdad1) a form's RadioNodeList for a name: its collection and the name (bridge.js's
        // radioListOrigin), which the loader makes it again for
        const mrt = own(global, "__mrt");
        const hook = mrt instanceof Debugger.Object ? own(mrt, "radioListOrigin") : undefined;
        const origin = hook instanceof Debugger.Object && hook.script && isRuntimeScript(hook.script) ? hook.call(undefined, object).return : null;
        if (cls !== "RadioNodeList" || !(origin instanceof Debugger.Object)) throw new Error(cls + " over a runtime query (task " + tasks.runtime + ")");
        // (a form's images of a name: [form, name, true], made again over the form)
        const images = own(origin, "2") === true;
        const owner = value(own(origin, "0")), name = own(origin, "1");
        // (the owner's type is checked by the image check)
        if (owner[0] !== "r" || typeof name !== "string" || name === "" || name.length > limits.name) {
          throw new Error("RadioNodeList origin");
        }
        counted(cls);
        const result = common(global.makeDebuggeeValue(native.target), types.lists[cls], native);
        Object.assign(result, { make: images ? "images" : "radio", node: images ? owner[1] : null, key: name, list: null, supported: null,
          iface: null, items: null, pseudo: null, preserved: native.preserved });
        if (!images) result.collection = owner[1];
        return result;
      }
      case "keyed": case "query": case "arena": case "static": case "computed": break;
      default: throw new Error(cls + " without its owner");
      }
      counted(cls);
      const holder = global.makeDebuggeeValue(native.target);
      const result = common(holder, types.lists[cls], native);
      result.make = native.make;
      const owner = native.make === "arena" ? native.root : native.make === "computed" ? native.owner : native.node;
      result.node = native.make === "static" ? null : nodeField(owner, cls + " owner");
      result.key = typeof native.key === "string" ? native.key : null;
      if (result.key !== null && result.key.length > limits.name) throw new Error("list key too long");
      result.list = (native.make === "keyed" || native.make === "arena") && typeof native.listKind === "number" ?
        [native.listKind, native.iface, native.a, native.html, native.hasNs ? native.ns : null] : null;
      result.supported = native.supported ? Array.from(native.supported) : null;
      result.iface = native.make === "static" ? native.iface : null;
      result.items = native.make === "static" ? Array.from(native.items, v => value(debuggee(v))) : null;
      if (result.items && result.items.length > limits.entries) throw new Error("too many entries");
      result.pseudo = native.make === "computed" ? native.pseudo : null;
      result.preserved = native.preserved;
      return result;
    }

    // A script function: its source text, environment and own properties.
    function functionRecord(object, realm) {
      if (object.isBoundFunction) throw later("bound function");
      if (object.script && object.script.source.introductionType === "eventHandler") return handlerFunctionRecord(object);
      // (task a6bb2) a class, and a method, getter or setter of one, which its class makes
      if (object.isClassConstructor) return classRecord(object, realm);
      if (object.script && !object.isArrowFunction && isClassMember(object.script)) return memberRecord(object);
      if (!object.script) return nativeFunctionRecord(object);
      if (isRuntimeScript(object.script)) {
        // (task 11b1a) a closure the runtime made for a stream: a step, saved as its kind and args
        const made = streamStep(object);
        if (made !== null) return made;
        throw new Error("runtime function " + (object.name || object.displayName || "(anonymous)") + " (task " + tasks.runtime + ")");
      }
      const source = Function.prototype.toString.call(object.unsafeDereference());
      if (source.length > limits.source) throw new Error("function source too long");
      // (task a6bb2) a method or accessor written with method syntax in an object literal: made again
      // in an object literal of its own, from which the loader takes it. One that uses `super` needs
      // its home object.
      // A computed key is replaced by a placeholder string, which the loader takes the method by.
      let method = null;
      let saved = source;
      if (!isFunctionExpression(source)) {
        method = methodForm(source);
        if (method === "computed") {
          saved = placeholderKey(source, "$mrtCheckpointKey" + ids.get(object));
          method = saved === null ? null : methodForm(saved);
        }
        // (an arrow function using `super` parses only in its method: refused for good below)
        if (object.isArrowFunction && /\bsuper\b/.test(source)) throw new Error(ARROW_RELATIVES);
        if (!method || method === "computed") throw later("method or accessor function " + object.name);
      }
      // (a closure that names its class's private names would parse only inside that class)
      // (refused for good, task 602f2: its scope is made again outside its class body, where a private
      // name does not parse; making it inside would take evaluating the class there, which runs its
      // field initializers and static blocks)
      if (usesPrivateName(source)) throw new Error("closure using its class's private names");
      const env = environment(object.environment, scriptStrict(object.script), realm.index);
      const strict = env === null ? scriptStrict(object.script) : records[env].strict;
      // `this` and its relatives in an arrow function come from the enclosing function, which is
      // not restored as a function. Since task ad7a0 `this` is that call's, kept by its rebuilt scope
      // as a binding the saved source names instead; the others are refused for good.
      if (object.isArrowFunction && underFunction(object.environment)) {
        if (/\b(arguments|super)\b|\bnew\s*\.\s*target\b|\beval\b/.test(source)) {
          throw new Error(ARROW_RELATIVES);
        }
        const replaced = replaceLexicalThis(source);
        if (replaced === null) throw later("arrow function source");
        if (replaced !== source) {
          let bound = false;
          for (let e = env; e !== null && !bound; e = records[e].parent) bound = records[e].bindings.some(([name]) => name === THIS_BINDING);
          if (!bound) throw later("arrow function using this without its call's this");
          saved = replaced;
        }
      }
      // Strictness is inferred from directives; check it where the engine tells (ordinary functions).
      if (!object.isArrowFunction && !object.isAsyncFunction && !object.isGeneratorFunction && !method) {
        let actual;
        try {
          callerGetter.call(object.unsafeDereference());
          actual = false;
        } catch {
          actual = true;
        }
        // (refused for good, task ad7a0: the engine's strictness and the directives disagree, as in code
        // a host compiled strict without one)
        if (actual !== (strict || ownDirective(source))) throw new Error("function whose strictness its source does not tell");
      }
      const result = { type: types.function, source: saved, env, strict, proto: value(object.proto),
        extensible: object.isExtensible(), props: properties(object) };
      fetchInfo(object, source, result);
      if (method) result.method = method;
      // (task a6bb2) a method using `super`: its home object, which the loader makes as the object
      // literal of all its methods (homeObject: undefined when the engine cannot tell it)
      if (method && /\bsuper\b/.test(source)) {
        const home = debuggee(homeObject(object.unsafeDereference()));
        // (refused for good in a debug engine, whose homeObject cannot read the slot)
        if (!(home instanceof Debugger.Object)) throw new Error("method using super without its home object (debug engine)");
        const ref = value(home);
        if (ref[0] !== "r") throw later("method using super whose home object is no plain object");
        result.home = ref[1];
      }
      if (object.isArrowFunction && /\barguments\b/.test(source)) argumentArrows.push([ids.get(object), source]);
      return result;
    }

    // (task 11b1a) A step of a stream (prelude.js's streams piece): a runtime closure that runs one kind
    // of step over its args, the objects it works on. Saved as its kind and args: the loader makes it
    // again from its kind with the promises (`makeStreamStep`) and gives it its args once every object
    // exists (`fillStreamStep`), so they may be any values. Null for any other runtime function.
    function streamStep(object) {
      const mrt = own(realmOf(object).global, "__mrt");
      const hook = mrt instanceof Debugger.Object ? own(mrt, "streamStep") : undefined;
      if (!(hook instanceof Debugger.Object && hook.callable && hook.script && isRuntimeScript(hook.script))) return null;
      const made = hook.unsafeDereference()(object.unsafeDereference());
      if (made === null) return null;
      const [kind, args] = Array.from(made);
      const list = Array.from(args);
      if (typeof kind !== "string" || kind.length > limits.name || list.length > limits.entries) throw new Error("stream step");
      const result = Object.assign(common(object, types.step), { kind, args: [] });
      result.args = list.map(arg => value(debuggee(arg)));
      return result;
    }

    // A pending promise (task 06b7b): how the loader makes it and its reactions in order, from the
    // Debugger's getPromiseReactions. A promise with the engine's default resolving functions, or one
    // already resolved to another promise, is settled only by the reaction that made it ("then", the
    // result of a `then`) or that it follows ("follows", resolved to this promise): such a promise is
    // made "reaction", which the walk's end checks (promiseOrigins). Any other is made "executor", by
    // `new Promise`: its resolve and reject functions are RESOLVER records. A reaction that resumes a
    // frame (an await) is refused with the frames (task 5a535); one the engine made for
    // Promise.all, finally or a runtime's native code takes a native handler and is refused by it.
    function pendingPromiseRecord(object) {
      const raw = object.unsafeDereference();
      const id = ids.get(object);
      const [byDefault, used, async] = promiseFlags(raw);
      const handled = promiseHandled(raw);
      const result = Object.assign(common(object, types.promise),
        { pending: true, rejected: false, value: ["u"], handled: false, made: "executor", reactions: [] });
      pendingPromises.set(id, { byDefault, used, async });
      const reactions = object.getPromiseReactions();
      if (reactions.length > limits.entries) throw new Error("too many entries");
      if (handled && !reactions.length) throw later("pending Promise marked handled");
      result.handled = handled;
      const child = (promise, kind) => {
        const ref = value(promise);
        if (ref[0] !== "r" || records[ref[1]] === null || records[ref[1]].type !== types.promise || !records[ref[1]].pending) {
          throw new Error("Promise reaction");
        }
        if (promiseOrigins.has(ref[1])) throw new Error("Promise settled by two reactions");
        promiseOrigins.set(ref[1], [id, kind]);
        return ref[1];
      };
      reactions.forEach((reaction, index) => {
        if (reaction instanceof Debugger.Frame) {
          const callee = reaction.callee;
          throw new Error((callee && callee.isGeneratorFunction ? "suspended AsyncGenerator" : "async function in flight") +
            " (task " + tasks.resume + ")");
        }
        if (reaction instanceof Debugger.Object) {
          result.reactions.push(["follows", null, null, child(reaction, "follows")]);
          return;
        }
        // (task 602f2) a `then` whose result the script dropped has no promise (the engine skips it):
        // ["then", onFulfilled, onRejected, null]
        // (a handler the engine made, a native function no built-in, which no resolving function is)
        const handler = h => {
          if (h === undefined) return null;
          // (a bound function has no script either, task 602f2)
          if (h instanceof Debugger.Object && h.callable && !h.script && !h.isBoundFunction && !h.isProxy && !table.has(h) &&
              !resolvingFunction(h.unsafeDereference())) {
            // (refused for good, task 602f2: the engine keeps a combinator's values and count, and
            // finally's callback, in its functions' slots, which no engine API makes again)
            throw new Error("Promise reaction made by Promise.all, finally or the runtime");
          }
          return value(h);
        };
        const onFulfilled = handler(reaction.resolve), onRejected = handler(reaction.reject);
        result.reactions.push(["then", onFulfilled, onRejected,
          reaction.result instanceof Debugger.Object ? child(reaction.result, "then") : null]);
      });
      return result;
    }

    // A promise's resolve or reject function (task 06b7b): its pending promise, or none once either
    // of its pair ran (then it does nothing when called, as the loader's spent pair).
    function resolverRecord(object, state) {
      const result = Object.assign(common(object, types.resolver), { kind: state[0], promise: null });
      if (state[1] !== null) {
        const ref = value(debuggee(state[1]));
        if (ref[0] !== "r") throw new Error("resolving function");
        result.promise = ref[1];
        liveResolvers.push([ids.get(object), ref[1]]);
      }
      return result;
    }

    // A native function that is no built-in (task ad7a0). A Proxy's revoke function: its proxy, which
    // the loader makes revocable, or none once it ran (then it must look like one: anonymous, length 0,
    // no other properties). A promise's resolve or reject function (task 06b7b). Any other is refused
    // for good: a native function the engine made for one object (Promise.all's element functions, an
    // async iterator's steps) cannot be made again apart.
    function nativeFunctionRecord(object) {
      const resolving = resolvingFunction(object.unsafeDereference());
      if (resolving) return resolverRecord(object, resolving);
      const revoked = revokeTarget(object.unsafeDereference());
      const names = object.getOwnPropertyNames();
      const looks = object.name === undefined && own(object, "length") === 0 && names.every(n => n === "length" || n === "name") &&
        !object.getOwnPropertySymbols().length;
      if (!revoked || (revoked[0] === null && !looks)) throw new Error("native function " + (object.name || "(anonymous)") + " that is no built-in");
      const result = Object.assign(common(object, types.revoke), { proxy: null });
      if (revoked[0] !== null) {
        const ref = value(debuggee(revoked[0]));
        if (ref[0] !== "r") throw later("revoke function");
        // (the proxy's record may still be in the making: marked revocable once the walk is done)
        result.proxy = ref[1];
      }
      return result;
    }

    // A compiled event handler content attribute (task 994bc; prelude.js compileEventHandler, the
    // C++ layer's __mrtCompileEventHandler): compiled from a body with the element, its form and its
    // document as `with` scopes, none for a window's handler from <body>. Saved as what the loader
    // compiles again: the element (null for a window's), the scope objects innermost first, the name,
    // the argument names, the body and the URL. SpiderMonkey's CompileFunction source is
    // "function <name>(<args>) {\n" + body + "\n}" (JSFunction.h FunctionConstructorMedialSigils).
    function handlerFunctionRecord(object) {
      const script = object.script;
      const scope = [];
      // (the engine puts an empty non-syntactic lexical scope inside the `with` scopes)
      let env = object.environment;
      for (; env && !(env.type === "declarative" && env.scopeKind === "global"); env = env.parent) {
        if (env.type === "with") scope.push(env.object);
        else if (env.type !== "declarative" || env.names().length) throw later("event handler scope " + env.type);
      }
      if (!env) throw later("event handler scope");
      const name = object.name;
      const args = script.parameterNames;
      // (the source of a compiled body is the body; the function's text adds the header and the brace)
      const body = script.source.text;
      const header = "function " + name + "(" + args.join(", ") + ") {\n";
      const shown = Function.prototype.toString.call(object.unsafeDereference());
      if (typeof name !== "string" || !/^on[a-z]+$/i.test(name) || typeof body !== "string" || typeof script.url !== "string" ||
          shown !== header + body + "\n}") {
        throw later("event handler source");
      }
      if (body.length > limits.source) throw new Error("function source too long");
      const nodes = scope.map(o => {
        if (!nodeIds.has(o)) throw later("event handler scope object " + o.class);
        return reference(o)[1];
      });
      return { type: types.handlerFunction, element: scope.length ? nodes[0] : null, scope: nodes, name, args, body,
        url: script.url, proto: value(object.proto), extensible: object.isExtensible(), props: properties(object) };
    }

    // Whether a function's or method's source names a private name (`this.#x`, `#x in o`) of a class
    // it is not in itself (task ad7a0). One that does not parse alone does not count: it is refused
    // as it is.
    function usesPrivateName(source) {
      if (!source.includes("#")) return false;
      let program = null;
      for (const text of ["(\n" + source + "\n)", "({\n" + source + "\n})"]) {
        try {
          program = Reflect.parse(text);
          break;
        } catch {}
      }
      // (Reflect.parse gives a private name as an Identifier whose name starts with "#")
      const isPrivate = node => node && node.type === "Identifier" && String(node.name).startsWith("#");
      let found = false;
      const visit = (node, declared) => {
        if (found || !node || typeof node !== "object") return;
        if (Array.isArray(node)) {
          node.forEach(n => visit(n, declared));
          return;
        }
        if (isPrivate(node)) {
          if (!declared.has(node.name)) found = true;
          return;
        }
        if (node.type === "ClassStatement" || node.type === "ClassExpression") {
          // (a class in it declares its own)
          const inner = new Set(declared);
          for (const member of node.body) if (isPrivate(member.name)) inner.add(member.name.name);
          for (const k of Object.keys(node)) if (k !== "loc") visit(node[k], inner);
          return;
        }
        for (const k of Object.keys(node)) if (k !== "loc") visit(node[k], declared);
      };
      visit(program, new Set());
      return found;
    }

    // `source`, an arrow function, with each `this` of its own (not of a function, method, class
    // field or static block in it) replaced by THIS_BINDING (task ad7a0); `source` itself when it
    // has none, null when it does not parse.
    function replaceLexicalThis(source) {
      let expression;
      try {
        expression = Reflect.parse("(\n" + source + "\n)").body[0].expression;
      } catch {
        return null;
      }
      const starts = [0];
      for (let i = 0; i < source.length; i++) if (source[i] === "\n") starts.push(i + 1);
      const offset = position => starts[position.line - 2] + position.column - 1;
      const found = [];
      const visit = node => {
        if (Array.isArray(node)) {
          node.forEach(visit);
          return;
        }
        if (!node || typeof node !== "object" || typeof node.type !== "string") return;
        if (node.type === "ThisExpression") {
          found.push([offset(node.loc.start), offset(node.loc.end)]);
          return;
        }
        if (node.type === "FunctionExpression" || node.type === "FunctionDeclaration") return;
        if (node.type === "ClassStatement" || node.type === "ClassExpression") {
          // (its heritage and computed keys are evaluated where the class is; its members are not)
          visit(node.superClass);
          for (const member of node.body) if (member.name && member.name.type === "ComputedName") visit(member.name);
          return;
        }
        for (const key of Object.keys(node)) if (key !== "loc") visit(node[key]);
      };
      visit(expression.body);
      if (found.some(([start, end]) => source.slice(start, end) !== "this")) return null;
      let text = source;
      for (const [start, end] of found.sort((a, b) => b[0] - a[0])) text = text.slice(0, start) + THIS_BINDING + text.slice(end);
      return text;
    }

    // `source`, a method with a computed key, with the key replaced by the string `key` (task a6bb2);
    // null if it cannot be.
    function placeholderKey(source, key) {
      try {
        const text = "({\n" + source + "\n})";
        const property = Reflect.parse(text).body[0].expression.properties[0];
        const starts = [0];
        for (let i = 0; i < source.length; i++) if (source[i] === "\n") starts.push(i + 1);
        const offset = position => starts[position.line - 2] + position.column - 1;
        const [start, end] = [offset(property.key.loc.start), offset(property.key.loc.end)];
        if (source[start] !== "[" || source[end - 1] !== "]") return null;
        return source.slice(0, start) + "[" + JSON.stringify(key) + "]" + source.slice(end);
      } catch {
        return null;
      }
    }

    // `record`, that of a function or class with the text `source`, given what the import() calls in it use
    // (task 5d91cf8c): `fetch`, [base URL, withCredentials] of the script `object` is from. Only a text
    // that has an import, whose script has such an info, gets it.
    function fetchInfo(object, source, record) {
      const info = /\bimport\b/.test(source) ? scriptFetchInfo(object.unsafeDereference()) : null;
      if (info !== null) record.fetch = [info[0], info[1]];
    }

    // A class (task a6bb2): its text as classes.js rewrites it so that evaluating it runs no page code,
    // its members, its scope (outside its own class body and name scopes) and its prototype object.
    // Its span in its source tells its members, which may be reached first, their index.
    const classSpans = [];
    function classRecord(object, realm) {
      if (!object.script || isRuntimeScript(object.script)) throw new Error("runtime class (task " + tasks.runtime + ")");
      const source = Function.prototype.toString.call(object.unsafeDereference());
      if (source.length > limits.source) throw new Error("function source too long");
      const rewritten = classes.rewrite(source);
      // (refused for good, task ad7a0: the first of two members of one name is gone from the class)
      if (rewritten.error === "class with a member defined twice") throw new Error(rewritten.error);
      if (rewritten.error) throw later(rewritten.error);
      if (rewritten.members.length > limits.entries || rewritten.members.some(([, , key]) => key.length > limits.name)) {
        throw new Error("class too large");
      }
      const text = object.script.source.text;
      let start = sourceSpan(object.script)[0];
      if (text.slice(start, start + source.length) !== source) start = text.lastIndexOf(source, start);
      if (start < 0) throw later("class source");
      const { outer, body } = classScopes(object.environment, source, object);
      classSpans.push({ id: ids.get(object), cls: object, source: object.script.source, start, end: start + source.length,
        offsets: rewritten.offsets, body });
      const env = environment(outer, scriptStrict(object.script), realm.index);
      const strict = env === null ? scriptStrict(object.script) : records[env].strict;
      const result = { type: types.class, source: rewritten.source, members: rewritten.members, env, strict, prototype: null,
        proto: value(object.proto), extensible: object.isExtensible(), props: null };
      fetchInfo(object, source, result);
      // (task ad7a0) the keys it evaluated for its instance fields with computed keys, which its field
      // initializers use at each construction: kept in its class body scope's `.fieldKeys`
      if (rewritten.fieldKeys) {
        const kept = body ? fieldKeys(body) : undefined;
        const keys = kept && typeof kept === "object" ? debuggee(kept[0]) : undefined;
        if (!(keys instanceof Debugger.Object) || own(keys, "length") !== rewritten.fieldKeys) throw later("class field keys");
        result.fieldKeys = Array.from({ length: rewritten.fieldKeys }, (_, i) => {
          const key = own(keys, String(i));
          if (typeof key !== "string" && typeof key !== "symbol") throw later("class field key");
          return value(key);
        });
      }
      // (task ad7a0) a class with private elements: whether it is derived, and its static private
      // fields' values, which its helper assigns again
      if (rewritten.privates) {
        result.derived = rewritten.privates.derived;
        // (task 602f2) the arguments the loader constructs it with while it stamps
        result.stampArgs = rewritten.privates.args;
        const names = object.getOwnPrivateProperties();
        result.statics = rewritten.privates.statics.map(field => {
          const name = names.find(n => n.description === field);
          const desc = name && object.getOwnPropertyDescriptor(name);
          if (!desc || !("value" in desc)) throw later("static private field " + field);
          return value(desc.value);
        });
      }
      const proto = own(object, "prototype");
      const ref = proto instanceof Debugger.Object && !proto.isProxy ? value(proto) : null;
      // (its record may still be in the making: its type is checked once the walk is done)
      if (!ref || ref[0] !== "r") throw later("class prototype");
      result.prototype = ref[1];
      result.props = properties(object);
      return result;
    }

    // A class's own scopes from `env` outward: a hidden empty one, its class body and its name's (whose
    // binding is `cls`, when known), as the engine made them. Returns the scope outside them, in which
    // the class is evaluated again, and the class body scope or null.
    function classScopes(env, source, cls) {
      const id = Reflect.parse("(\n" + source + "\n)").body[0].expression.id;
      let outer = env, body = null, named = false;
      for (let i = 0; i < 4 && outer && outer.type === "declarative" && outer.scopeKind !== "global"; i++) {
        const names = outer.scopeKind === "lexical" ? outer.names() : null;
        if (outer.scopeKind === "class body" && !body) body = outer;
        else if (names && !names.length && !body) {}
        else if (names && id && cls && !named && names.length === 1 && names[0] === id.name && outer.getVariable(names[0]) === cls) named = true;
        else break;
        outer = outer.parent;
      }
      return { outer, body };
    }

    // A class the page no longer holds, made again from its text for a member it holds (task ad7a0):
    // its scope is the member's outside the class's own; it has no saved prototype or properties
    // (the loader leaves both as evaluating the text made them, but for its members, which the page
    // reaches only through the member: the class and its prototype get no own properties). One per
    // class text and scope.
    const phantoms = new Map();
    function phantomClass(object) {
      const script = object.script;
      const at = sourceSpan(script)[0];
      const span = isClassMember(script) && memberStarts.get(script.source).get(at);
      if (!span) throw later("method of a class the page does not hold");
      const source = script.source.text.slice(span[0], span[1]);
      if (source.length > limits.source) throw new Error("function source too long");
      const rewritten = classes.rewrite(source);
      if (rewritten.error) throw later(rewritten.error);
      // (whose static private fields the walk cannot read: task ad7a0)
      if (rewritten.privates) throw later("method of a class with private elements the page does not hold");
      const index = rewritten.offsets.indexOf(at - span[0]);
      if (index < 0) throw later("class member");
      const { outer } = classScopes(object.environment, source, null);
      const realm = realmOf(object);
      const key = [span[0], realm.index].join(" ");
      let known = (phantoms.get(script.source) || []).find(p => p.key === key && p.outer === outer);
      if (!known) {
        const env = environment(outer, scriptStrict(script), realm.index);
        const strict = env === null ? scriptStrict(script) : records[env].strict;
        const fnProto = own(own(realm.global, "Function"), "prototype");
        const record = { type: types.class, source: rewritten.source, members: rewritten.members, env, strict, prototype: null,
          proto: value(fnProto), extensible: true, props: [] };
        fetchInfo(object, source, record);
        if (realm.index) record.realm = realm.index;
        known = { key, outer, id: add(record) };
        if (!phantoms.has(script.source)) phantoms.set(script.source, []);
        phantoms.get(script.source).push(known);
      }
      return { cls: known.id, index };
    }

    // Whether `member` is a method, getter or setter of class `cls` as it now is: an own property of
    // the class or its prototype (read through descriptors: no page code runs).
    function memberOf(cls, member) {
      const proto = own(cls, "prototype");
      for (const holder of [cls, proto]) {
        if (!(holder instanceof Debugger.Object)) continue;
        for (const name of holder.getOwnPropertyNames().concat(holder.getOwnPropertySymbols())) {
          const desc = holder.getOwnPropertyDescriptor(name);
          if (desc.value === member || desc.get === member || desc.set === member) return true;
        }
      }
      return false;
    }

    // Where a script is in its source's text (task 10e9a): [start, end], UTF-16 indexes of
    // source.text. A script's sourceStart and sourceLength count the units its source was compiled
    // from: UTF-16 for page scripts, modules and handlers, UTF-8 bytes for what the runtime compiles
    // from UTF-8 (the driver's scripts, workers). In a source with non-ASCII text the two differ
    // after its first such character, so the source's encoding is decided once, by the first script
    // whose offset tells them apart: its line and column (counted in UTF-16 units) where its start
    // differs, else the end of the function Reflect.parse finds at its start. Until then, and for
    // an offset neither count explains, the offsets are used as they are.
    const sourceTexts = new Map();
    function sourceText(source) {
      let known = sourceTexts.get(source);
      if (!known) {
        const text = source.text;
        known = { text, utf8: /[^\x00-\x7f]/.test(text) ? undefined : false, bytes: null, lines: null, functions: null };
        sourceTexts.set(source, known);
      }
      return known;
    }
    function sourceSpan(script) {
      const known = sourceText(script.source);
      const start = script.sourceStart;
      const end = start + script.sourceLength;
      if (known.utf8 === undefined) decideEncoding(known, script);
      if (known.utf8 === true) {
        const from = fromBytes(known, start);
        const to = fromBytes(known, end);
        if (from >= 0 && to >= 0) return [from, to];
      }
      return [start, end];
    }
    function decideEncoding(known, script) {
      const start = script.sourceStart;
      const end = start + script.sourceLength;
      const startByBytes = fromBytes(known, start);
      const endByBytes = fromBytes(known, end);
      // (a UTF-8 source's offsets are character boundaries within its bytes)
      if (startByBytes < 0 || endByBytes < 0) {
        known.utf8 = false;
      } else if (startByBytes !== start) {
        const source = script.source;
        const line = script.startLine - source.startLine;
        const lines = textLines(known);
        const at = line >= 0 && line < lines.length ? lines[line] + script.startColumn - (line ? 1 : source.startColumn) : -1;
        if (at === startByBytes) known.utf8 = true;
        else if (at === start) known.utf8 = false;
      } else if (endByBytes !== end) {
        const at = functionEnd(known, start);
        if (at === endByBytes) known.utf8 = true;
        else if (at === end) known.utf8 = false;
      }
    }
    // The UTF-16 index of a UTF-8 byte offset of the text, or -1 for none (inside a character).
    function fromBytes(known, offset) {
      if (!known.bytes) {
        const text = known.text;
        const bytes = new Float64Array(text.length + 1);
        let at = 0;
        for (let i = 0; i < text.length; i++) {
          bytes[i] = at;
          const unit = text.charCodeAt(i);
          if (unit >= 0xd800 && unit < 0xdc00 && (text.charCodeAt(i + 1) & 0xfc00) === 0xdc00) {
            // (a surrogate pair is 4 bytes: its second unit is inside the character)
            bytes[++i] = at + 2;
            at += 4;
          } else {
            at += unit < 0x80 ? 1 : unit < 0x800 ? 2 : 3;
          }
        }
        bytes[text.length] = at;
        known.bytes = bytes;
      }
      const bytes = known.bytes;
      let low = 0;
      let high = bytes.length - 1;
      while (low <= high) {
        const middle = (low + high) >> 1;
        if (bytes[middle] === offset) return middle;
        if (bytes[middle] < offset) low = middle + 1;
        else high = middle - 1;
      }
      return -1;
    }
    // Where each line of the text starts, with the engine's line terminators.
    function textLines(known) {
      if (!known.lines) {
        const text = known.text;
        const lines = [0];
        for (let i = 0; i < text.length; i++) {
          const c = text[i];
          if (c === "\r" && text[i + 1] === "\n") i++;
          if (c === "\n" || c === "\r" || c === " " || c === " ") lines.push(i + 1);
        }
        known.lines = lines;
      }
      return known.lines;
    }
    // The end (a UTF-16 index) of the innermost function of the text whose head holds `start`, or
    // -1: the text is parsed once.
    function functionEnd(known, start) {
      if (!known.functions) {
        const functions = [];
        let program = null;
        try {
          program = Reflect.parse(known.text);
        } catch {}
        const lines = textLines(known);
        const offset = position => lines[position.line - 1] + position.column - 1;
        const visit = node => {
          if (Array.isArray(node)) {
            node.forEach(visit);
            return;
          }
          if (!node || typeof node !== "object") return;
          if ((node.type === "FunctionDeclaration" || node.type === "FunctionExpression" ||
               node.type === "ArrowFunctionExpression") && node.loc && node.body && node.body.loc) {
            functions.push([offset(node.loc.start), offset(node.body.loc.start), offset(node.loc.end)]);
          }
          for (const key of Object.keys(node)) if (key !== "loc") visit(node[key]);
        };
        visit(program);
        known.functions = functions;
      }
      let found = null;
      for (const f of known.functions) if (f[0] <= start && start < f[1] && (!found || f[0] >= found[0])) found = f;
      return found ? found[2] : -1;
    }

    // Whether `script` is a method, getter or setter of a class in its source: where a member's
    // parameters start in a class of the source's text, parsed once per source. (A member's scope is
    // its class body only when the class has one, for fields or private names.)
    const memberStarts = new Map();
    function isClassMember(script) {
      const source = script.source;
      if (!memberStarts.has(source)) {
        // (a member's start -> its class's [start, end] in the text, the innermost class: task ad7a0)
        const starts = new Map();
        const classes = [];
        const text = source.text;
        if (/\bclass\b/.test(text)) {
          let program = null;
          try {
            program = Reflect.parse(text);
          } catch {}
          const lines = textLines(sourceText(source));
          const offset = position => lines[position.line - 1] + position.column - 1;
          const visit = node => {
            if (Array.isArray(node)) {
              node.forEach(visit);
              return;
            }
            if (!node || typeof node !== "object") return;
            if (node.type === "ClassMethod" && node.name && node.name.loc) {
              starts.set(text.indexOf("(", offset(node.name.loc.end)), classes[classes.length - 1]);
            }
            const isClass = (node.type === "ClassStatement" || node.type === "ClassExpression") && node.loc;
            if (isClass) classes.push([offset(node.loc.start), offset(node.loc.end)]);
            for (const key of Object.keys(node)) if (key !== "loc") visit(node[key]);
            if (isClass) classes.pop();
          };
          visit(program);
        }
        memberStarts.set(source, starts);
      }
      return memberStarts.get(source).has(sourceSpan(script)[0]);
    }

    // A method, getter or setter of a class (task a6bb2): its class and index, found once the walk is
    // done (members are often reached before their class).
    const pendingMembers = [];
    function memberRecord(object) {
      const result = { type: types.member, cls: null, index: null, proto: value(object.proto), extensible: object.isExtensible(),
        props: properties(object) };
      pendingMembers.push([ids.get(object), object]);
      return result;
    }
    // Resolve the members whose class the walk has; a named class the page holds only through its
    // members is reached by its name's scope. Returns whether one was resolved.
    function resolveMembers() {
      let progress = false;
      for (let i = 0; i < pendingMembers.length; i++) {
        const [id, object] = pendingMembers[i];
        const at = sourceSpan(object.script)[0];
        let found = classSpans.filter(span => span.source === object.script.source && span.start <= at && at < span.end);
        // (task ad7a0) a member using `super` reaches its class through its home object: the class
        // itself for a static member, else the prototype its class's `prototype` names
        if (!found.length && /\bsuper\b/.test(Function.prototype.toString.call(object.unsafeDereference()))) {
          const home = debuggee(homeObject(object.unsafeDereference()));
          const ctor = home instanceof Debugger.Object ? (home.isClassConstructor ? home : own(home, "constructor")) : undefined;
          if (ctor instanceof Debugger.Object && ctor.isClassConstructor && !ids.has(ctor) &&
              (ctor === home || own(ctor, "prototype") === home)) {
            reference(ctor);
            progress = true;
            continue;
          }
        }
        if (!found.length) {
          let scope = object.environment;
          if (scope && scope.type === "declarative" && scope.scopeKind === "class body") scope = scope.parent;
          const names = scope && scope.type === "declarative" && scope.scopeKind === "lexical" ? scope.names() : [];
          const named = names.length === 1 ? scope.getVariable(names[0]) : undefined;
          if (named instanceof Debugger.Object && named.isClassConstructor && !ids.has(named)) {
            reference(named);
            progress = true;
          }
          continue;
        }
        // (the innermost class; one text made more than one class: the one of this class body)
        const size = Math.min(...found.map(span => span.end - span.start));
        found = found.filter(span => span.end - span.start === size);
        // (task ad7a0) the class whose member it still is, of those one text made; none: a class the
        // page does not hold, made again for it once the walk is done
        found = found.filter(span => memberOf(span.cls, object));
        if (found.length > 1) found = found.filter(span => span.body === object.environment);
        if (found.length !== 1) continue;
        const index = found[0].offsets.indexOf(at - found[0].start);
        if (index < 0) throw later("class member");
        Object.assign(records[id], { cls: found[0].id, index });
        pendingMembers.splice(i--, 1);
        progress = true;
      }
      return progress;
    }

    // A method's form (task a6bb2): [kind, key] for a method ("init"), getter or setter of an object
    // literal, "computed" for one with a computed key, null for any other source.
    function methodForm(source) {
      try {
        const program = Reflect.parse("({\n" + source + "\n})");
        const expression = program.body.length === 1 && program.body[0].type === "ExpressionStatement" && program.body[0].expression;
        const property = expression && expression.type === "ObjectExpression" && expression.properties.length === 1 && expression.properties[0];
        if (!property || property.type !== "Property" || property.value.type !== "FunctionExpression" ||
            !(property.kind === "get" || property.kind === "set" || (property.kind === "init" && property.method))) {
          return null;
        }
        if (property.key.type === "ComputedName") {
          // (a placeholder this writer put there: task a6bb2)
          const inner = property.key.name;
          const placed = inner && inner.type === "Literal" && typeof inner.value === "string" && inner.value.startsWith("$mrtCheckpointKey");
          return placed ? [property.kind, inner.value] : "computed";
        }
        const key = property.key.type === "Identifier" ? property.key.name : String(property.key.value);
        if (key.length > limits.name) throw new Error("property name too long");
        return [property.kind, key];
      } catch {
        return null;
      }
    }

    function isFunctionExpression(source) {
      try {
        const program = Reflect.parse("(\n" + source + "\n)");
        return program.body.length === 1 && program.body[0].type === "ExpressionStatement" &&
          ["FunctionExpression", "ArrowFunctionExpression"].includes(program.body[0].expression.type);
      } catch {
        return false;
      }
    }

    // Whether the function body or program `body` starts with a "use strict" directive.
    function directive(body) {
      for (const statement of body) {
        if (statement.type !== "ExpressionStatement" || statement.expression.type !== "Literal" ||
            typeof statement.expression.value !== "string") {
          return false;
        }
        if (statement.expression.value === "use strict") return true;
      }
      return false;
    }

    function ownDirective(source) {
      const expression = Reflect.parse("(\n" + source + "\n)").body[0].expression;
      return expression.body.type === "BlockStatement" && directive(expression.body.body);
    }

    const scriptStrictness = new Map();
    function scriptStrict(script) {
      const text = script.source.text;
      if (!scriptStrictness.has(text)) {
        let strict = false;
        try {
          strict = directive(Reflect.parse(text).body);
        } catch {}
        scriptStrictness.set(text, strict);
      }
      return scriptStrictness.get(text);
    }

    // The function a function environment belongs to, parsed: a FunctionExpression or an
    // ArrowFunctionExpression node, or null for scopes with no callee. Throws for a callee that is
    // not restorable as a function expression (a method, a class constructor).
    const callees = new Map();
    function callee(env) {
      const script = env.calleeScript;
      if (!script) return null;
      if (callees.has(script)) return callees.get(script);
      const text = script.source.text;
      const [start, end] = sourceSpan(script);
      const body = text.slice(start, end);
      const before = text.slice(Math.max(0, start - 200), start);
      const parse = source => {
        try {
          const program = Reflect.parse(source);
          return program.body.length === 1 ? program.body[0].expression : null;
        } catch {
          return null;
        }
      };
      let expression = null;
      // (task 935e0) an async function's or arrow function's script starts after its `async`
      const header = before.match(/(\basync\s+)?\bfunction\s*(\*?)\s*[\w$]*\s*$/);
      if (header) expression = parse("(" + (header[1] ? "async " : "") + "function" + header[2] + body + ")");
      // A scope a restore made for const bindings (task a6bb2): a generator marked by its directive,
      // which stands for an arrow function scope.
      if (expression && expression.type === "FunctionExpression" && expression.generator && !expression.params.length &&
          isLoaderScope(expression.body.body)) {
        expression = { type: "ArrowFunctionExpression", body: expression.body };
      }
      if (!expression || (expression.type !== "FunctionExpression" && expression.type !== "ArrowFunctionExpression")) {
        expression = parse("(" + (/\basync\s*$/.test(before) && !/\bfunction\s*$/.test(before) ? "async " : "") + body + ")");
        if (!expression || expression.type !== "ArrowFunctionExpression") expression = parse("(" + body + ")");
        if (!expression || expression.type !== "ArrowFunctionExpression") expression = methodCallee(script, body, parse);
      }
      callees.set(script, expression);
      return expression;
    }

    // The call scope of a method, getter, setter or class constructor, whose script starts at its
    // parameters, or of a class's field initializer or static block, whose script is the field or the
    // block (task ad7a0): a FunctionExpression node for callee(), which rebuilds it as any function's
    // scope. `classCode` marks a class's, which is strict whatever its directives; its text is not
    // parsed, since it may name private names, which parse only in their own class. Throws for any
    // other text.
    function methodCallee(script, body, parse) {
      const classCode = { type: "FunctionExpression", body: { type: "BlockStatement", body: [] }, classCode: true };
      if (isClassMember(script)) return classCode;
      // an object literal's method or accessor (async or a generator too)
      for (const prefix of ["", "async ", "*", "async *"]) {
        const expression = parse("({\n" + prefix + "m" + body + "\n})");
        const property = expression && expression.type === "ObjectExpression" && expression.properties[0];
        if (property && property.type === "Property" && property.value.type === "FunctionExpression") {
          return { type: "FunctionExpression", body: property.value.body, classCode: false };
        }
      }
      // a field initializer or a static block, whose scope gives `this` as a method's does
      if (/^(static\s*\{|[^({]*=)/.test(body)) {
        const expression = parse("(class {\n" + body.replace(/#/g, "_") + "\n})");
        const member = expression && expression.type === "ClassExpression" && expression.body.length === 1 && expression.body[0];
        if (member && (member.type === "ClassField" || member.type === "StaticClassBlock")) return classCode;
      }
      throw later("closure of a method or class");
    }

    function isLoaderScope(body) {
      const first = body[0];
      return !!first && first.type === "ExpressionStatement" && first.expression.type === "Literal" &&
        first.expression.value === "$mrtCheckpointScope";
    }

    function calleeStrict(env) {
      const expression = callee(env);
      // (a class's code is strict: task ad7a0)
      return !!expression && (!!expression.classCode || (expression.body.type === "BlockStatement" && directive(expression.body.body)));
    }

    // Whether a non-arrow function encloses `env`: it gives `this`, `arguments` and `new.target`.
    function underFunction(env) {
      for (; env && env.type === "declarative"; env = env.parent) {
        const expression = callee(env);
        if (expression && expression.type === "FunctionExpression") return true;
      }
      return false;
    }

    // The record of a function's environment, or null at the global level. Empty scopes are
    // skipped: a restored function gets scopes with the same bindings, not the same scope objects.
    // (task ad7a0) a class body scope, between a member's scope and its class's: the Debugger lists
    // none of its bindings (private names, the field initializers), so it is empty here.
    const allowedScopes = new Set(["function", "function body var", "lexical", "catch", "named lambda",
      "strict named lambda", "function lexical", "eval", "strict eval", "class body"]);
    // The binding a rebuilt function scope gives the arrow functions that used its `this` (task ad7a0).
    const THIS_BINDING = "$mrtCheckpointThis";
    // (refused for good, task ad7a0: the rebuilt scope of the call is no function or method, so it
    // has no arguments, home object, new.target or direct eval of that call's)
    const ARROW_RELATIVES = "arrow function using arguments, super, new.target or eval inside a function or method";
    // (task 602f2: a Unicode identifier, a letter-like start and letters or digits after it, as the
    // image check's binding_name accepts: no combining mark or connector other than _, which task
    // 3180d allowed after the first character too, as binding_name does)
    const identifier = /^(?:[$_]|(?=\p{Alphabetic})\p{ID_Start})(?:[$_\u200C\u200D]|(?=[\p{Alphabetic}\p{Nd}])\p{ID_Continue})*$/u;
    // (task 3180d) the words mod.rs's binding_name refuses (RESERVED), and those of them a sloppy
    // scope may declare (STRICT_RESERVED)
    const RESERVED = new Set(["arguments", "await", "break", "case", "catch", "class", "const", "continue", "debugger",
      "default", "delete", "do", "else", "enum", "eval", "export", "extends", "false", "finally", "for", "function", "if",
      "implements", "import", "in", "instanceof", "interface", "let", "new", "null", "package", "private", "protected",
      "public", "return", "static", "super", "switch", "this", "throw", "true", "try", "typeof", "undefined", "var", "void",
      "while", "with", "yield"]);
    const SLOPPY_NAMES = new Set(["implements", "interface", "package", "private", "protected", "public", "static"]);
    // (task 5da5c) `realm`: the window whose functions close over it; a scope is one window's.
    function environment(env, topStrict, realm) {
      if (!env) return null;
      if (env.type === "declarative" && env.scopeKind === "global") return null;
      // (task 1db3e) a module's scope, which the Debugger gives no scopeKind
      if (env.type === "declarative" && !env.scopeKind) {
        const index = moduleIndexOf(env);
        if (index >= 0) return moduleScope(env, index, realm);
      }
      if (env.type !== "declarative" || !allowedScopes.has(env.scopeKind)) {
        throw later((env.scopeKind || env.type) + " scope");
      }
      if (envIds.has(env)) {
        const known = envIds.get(env);
        if (known !== null && (records[known].realm || 0) !== realm) throw new Error("scope shared by two windows");
        return known;
      }
      // (task 3180d) A binding named `arguments` under a function (its arguments object, or a `var`
      // or `let` of that name) is left out: no restorable closure reads it. A function or method
      // within has its own, and an arrow function naming it there is refused for good
      // (ARROW_RELATIVES). The engine makes the object for a debuggee's calls that never name it
      // (testharness.js's outer function), so it is common. The object itself is saved where
      // something else holds it (argumentsRecord). Only a sloppy global-level block's `let
      // arguments` is read by a closure: refused.
      const names = env.names().filter(name => {
        if (name !== "arguments") return true;
        const bound = env.getVariable(name);
        if (bound && typeof bound === "object" && !(bound instanceof Debugger.Object) &&
            (bound.missingArguments || bound.optimizedOut)) {
          return false;
        }
        if (underFunction(env)) return false;
        throw later("binding named arguments outside a function");
      });
      if (env.scopeKind === "class body" && names.length) throw later("class body binding");
      // (task ad7a0) a function call's `this`, kept because an arrow function or eval uses it
      const callThis = env.scopeKind === "function" ? lexicalThis(env) : undefined;
      if (callThis === "uninitialized") throw new Error("this of a derived class's constructor before super()");
      if (callThis !== undefined && names.includes(THIS_BINDING)) throw new Error("binding name " + THIS_BINDING);
      const parent = environment(env.parent, topStrict, realm);
      const strict = (parent === null ? topStrict : records[parent].strict) || calleeStrict(env);
      // An empty scope is left out unless it makes its functions strict.
      if (!names.length && callThis === undefined && strict === (parent === null ? topStrict : records[parent].strict)) {
        envIds.set(env, parent);
        return parent;
      }
      if (names.length > limits.bindings) throw new Error("too many bindings");
      const result = { type: types.environment, parent, strict, bindings: null };
      if (realm) result.realm = realm;
      const id = add(result);
      envIds.set(env, id);
      result.bindings = names.map(name => {
        // (a restored scope's `this` binding, task ad7a0, is an ordinary one)
        // (task 3180d) a reserved word, as the image check's binding_name refuses: a sloppy scope's
        // may be one reserved only in strict code
        if (!identifier.test(name) || (name.startsWith("$mrtCheckpoint") && name !== THIS_BINDING) ||
            (RESERVED.has(name) && (strict || !SLOPPY_NAMES.has(name)))) {
          throw later("binding name " + name);
        }
        // (task 935e0) A scope its frame never made an object for, as nothing captured it: one the
        // Debugger made up while the frame ran (optimizedOut), and keeps after it ends. It reads the
        // values from the frame and refuses to assign them. No closure reads them: saved as
        // optimized out. (A suspended frame among them is refused where the walk reaches its
        // generator or promise; one it does not reach can never go on.)
        if (env.optimizedOut) return [name, null];
        const bound = env.getVariable(name);
        if (bound && typeof bound === "object" && !(bound instanceof Debugger.Object)) {
          // (task ad7a0) a binding not initialized yet: declared where the rebuilt scope never runs
          if (bound.uninitialized) return [name, null, "uninitialized"];
          return [name, null];  // optimized out: no closure reads it
        }
        const constant = isConst(env, name, bound);
        // (task 935e0) not held by the scope's object: optimized out
        if (constant === null) return [name, null];
        // (a named function expression's own name is immutable, not const: restored as before)
        return constant && !env.scopeKind.endsWith("named lambda") ? [name, value(bound), true] : [name, value(bound)];
      });
      if (callThis !== undefined) result.bindings.push([THIS_BINDING, value(debuggee(callThis[0]))]);
      return id;
    }

    // A module's scope (task 1db3e): an environment record with `module`, its index, at the global
    // level and strict, whose bindings are the module's own: its imports are the module entry's,
    // made again as imports. `export default` of an expression binds "*default*" (the Debugger
    // says "default"), saved as $mrtCheckpointDefault, the name the made module gives it; a module made by a restore has its
    // exported consts' aliases ($mrtCheckpointExport<n>) too. A module that ran to its end has no
    // binding left uninitialized.
    const MODULE_NAME = /^\$mrtCheckpoint(Default|Export[0-9]+)$/;
    function moduleScope(env, index, realm) {
      if (envIds.has(env)) return envIds.get(env);
      if (realm) throw later("module scope of a frame window");
      const shape = moduleShape(index);
      const imports = new Set(shape.imports.map(([local]) => local));
      const result = { type: types.environment, parent: null, strict: true, bindings: null, module: index };
      const id = add(result);
      envIds.set(env, id);
      moduleScopes.set(index, id);
      const names = env.names().filter(name => !imports.has(name));
      if (names.length > limits.bindings) throw new Error("too many bindings");
      result.bindings = names.map(name => {
        // (the Debugger names it "default", which no other binding can be named)
        const local = name === "*default*" || name === "default" ? "$mrtCheckpointDefault" : name;
        if (!identifier.test(local) || (local.startsWith("$mrtCheckpoint") && !MODULE_NAME.test(local)) ||
            (name !== local && names.includes(local))) {
          throw later("binding name " + name);
        }
        const bound = env.getVariable(name);
        if (bound && typeof bound === "object" && !(bound instanceof Debugger.Object)) {
          if (bound.uninitialized) throw later("uninitialized binding " + name + " of a module");
          return [local, null];  // optimized out: no closure reads it
        }
        // (the default export's binding, which no code can name, is made at the module's top level)
        const constant = isConst(env, name, bound);
        if (constant === null) throw later("binding " + name + " of a module that its scope does not hold");
        return local !== name || !constant ? [local, value(bound)] : [local, value(bound), true];
      });
      return id;
    }

    // A module's imports and exports, parsed from its source (task 1db3e): imports [local,
    // specifier, type, imported name or null for a namespace]; exports [name, local] of its own
    // bindings ("*default*" saved as $mrtCheckpointDefault); reexports [name, specifier, type,
    // imported name or null for a namespace] (a local export of an imported binding is one); stars
    // [specifier, type]. `type` is null, or "json" for an import with that type attribute. Its
    // specifiers are kept as written: the made module has the saved base URL, so they resolve to
    // the same modules.
    const moduleShapes = new Map();
    function moduleShape(index) {
      if (moduleShapes.has(index)) return moduleShapes.get(index);
      const text = moduleSources[index];
      if (typeof text !== "string") throw new Error("module source not found");
      const program = Reflect.parse(text, { target: "module" });
      const name = node => node.type === "Identifier" ? node.name : String(node.value);
      const request = r => {
        const specifier = r.source.value;
        let type = null;
        for (const attribute of r.attributes) {
          if (name(attribute.key) !== "type" || attribute.value.value !== "json" || type) throw later("module import attribute");
          type = "json";
        }
        if (typeof specifier !== "string" || specifier.length > limits.string) throw new Error("module specifier");
        return [specifier, type];
      };
      const bound = (pattern, out) => {
        if (!pattern) return out;
        switch (pattern.type) {
        case "Identifier": out.push(pattern.name); break;
        case "ObjectPattern":
          for (const p of pattern.properties) bound(p.type === "Property" ? p.value : p.expression || p.argument, out);
          break;
        case "ArrayPattern": for (const e of pattern.elements) bound(e, out); break;
        case "AssignmentExpression": bound(pattern.left, out); break;
        case "SpreadExpression": case "RestElement": bound(pattern.expression || pattern.argument, out); break;
        default: throw later("module export pattern");
        }
        return out;
      };
      const imports = [], exports = [], reexports = [], stars = [];
      for (const statement of program.body) {
        if (statement.type === "ImportDeclaration") {
          const [specifier, type] = request(statement.moduleRequest);
          for (const s of statement.specifiers) {
            imports.push([s.name.name, specifier, type, s.type === "ImportNamespaceSpecifier" ? null : name(s.id)]);
          }
        } else if (statement.type === "ExportDeclaration") {
          if (statement.moduleRequest) {
            const [specifier, type] = request(statement.moduleRequest);
            for (const s of statement.specifiers) {
              if (s.type === "ExportBatchSpecifier") stars.push([specifier, type]);
              else if (s.type === "ExportNamespaceSpecifier") reexports.push([name(s.name), specifier, type, null]);
              else reexports.push([name(s.name), specifier, type, name(s.id)]);
            }
          } else if (statement.declaration) {
            const d = statement.declaration;
            const named = (d.type === "FunctionDeclaration" || d.type === "ClassStatement") && d.id ? d.id.name : null;
            if (statement.isDefault) exports.push(["default", named || "$mrtCheckpointDefault"]);
            else if (named) exports.push([named, named]);
            else if (d.type === "VariableDeclaration") for (const declarator of d.declarations) for (const n of bound(declarator.id, [])) exports.push([n, n]);
            else throw later("module export declaration");
          } else {
            for (const s of statement.specifiers) exports.push([name(s.name), s.id.name]);
          }
        }
      }
      // (an export of an imported binding re-exports it)
      const imported = new Map(imports.map(entry => [entry[0], entry]));
      const own = exports.filter(([exported, local]) => {
        if (!imported.has(local)) return true;
        const [, specifier, type, from] = imported.get(local);
        reexports.push([exported, specifier, type, from]);
        return false;
      });
      for (const list of [imports, own, reexports]) {
        for (const entry of list) {
          if (String(entry[0]).length > limits.name || (entry[3] && entry[3].length > limits.name)) throw new Error("module name too long");
        }
      }
      const shape = { imports, exports: own, reexports, stars };
      moduleShapes.set(index, shape);
      return shape;
    }

    // Each module of the loader as the graph saves it (task 1db3e), its exports walked as roots: a
    // later import reaches them. {url, type, inline, base, state "evaluated" or "failed"}, with a
    // JavaScript module's `withCredentials` (whether its imports are fetched with credentials), shape and `scope`, its scope's record (made when a saved function reaches
    // it, see finishModules), and a JSON module's `value`. Refused by name: a module that did not
    // compile, link or run to its end, or one of a frame window; awaiting at its top level, with
    // the pending promises (task 06b7b).
    function captureModules() {
      return moduleList.map((m, index) => {
        if (m.state === "failed") return { url: m.url, type: m.type, inline: false, state: "failed" };
        if (!m.page) throw later("module script of a frame window");
        if (m.url.length > limits.string || m.base.length > limits.string) throw new Error("module URL too long");
        const entry = { url: m.url, type: m.type, inline: m.inline, base: m.base, state: "evaluated" };
        const ns = m.namespace ? debuggee(m.namespace) : null;
        const read = name => {
          const desc = ns.getOwnPropertyDescriptor(name);
          if (!desc || !("value" in desc)) throw new Error("module export " + name);
          return desc.value;
        };
        switch (m.state) {
        case "synthetic":
          entry.value = value(read("default"));
          return entry;
        case "evaluated": break;
        case "async": throw new Error("module awaiting at its top level (task " + tasks.resume + ")");
        // (refused for good, task 602f2: a made module cannot be left errored, unlinked or not run
        // without running the page's code again)
        case "errored": throw new Error("module script that threw");
        case "parse": throw new Error("module script that did not compile");
        default: throw new Error("module script that did not run");
        }
        entry.withCredentials = m.withCredentials;
        Object.assign(entry, moduleShape(index));
        entry.scope = null;
        // (the values of its own exports, for a module whose scope no saved function reaches)
        entry.values = entry.exports.map(([exported, local]) => [local, value(read(exported))]);
        return entry;
      });
    }
    // Once the walk is done (task 1db3e): a module whose scope a saved function reached has it as
    // `scope`, whose bindings hold its exports' values; any other keeps `values`, one per local.
    function finishModules(modules) {
      modules.forEach((entry, index) => {
        if (entry.state !== "evaluated" || entry.type !== "javascript") return;
        if (moduleScopes.has(index)) {
          entry.scope = moduleScopes.get(index);
          delete entry.values;
          return;
        }
        const seen = new Set();
        entry.values = entry.values.filter(([local]) => !seen.has(local) && seen.add(local));
      });
      return modules;
    }

    // Whether `name` is a const binding of `env` (task a6bb2): the Debugger refuses to assign a const
    // binding, and assigning any other its own value changes nothing. Null (task 935e0): the scope's
    // object does not hold the binding, which only the frame that ended had.
    function isConst(env, name, bound) {
      try {
        env.setVariable(name, bound);
        return false;
      } catch (error) {
        if (/\bconst\b|read-only/.test(String(error && error.message))) return true;
        // (task 935e0) A binding that no closure reads and whose frame has ended (a `let`, `class` or
        // function of a block or function body, unaliased): the engine kept it in the frame, not in
        // the scope's object, so the Debugger reads undefined and assigning tries to add a
        // property to that non-extensible object.
        if (bound === undefined && /is not extensible/.test(String(error && error.message))) return null;
        throw error;
      }
    }

    // The page's timers (task e39c6): prelude.js's queue, __mrt.shared.timers, by id. Saved with their
    // ids, due times on the page's clock (which the loader moves to the saved time, so a timer keeps
    // the time it had left), delays, nesting levels and queue order: setTimeout and setInterval with a
    // function ("function", the page's) or a string ("string": its source, [code, file, line]),
    // requestAnimationFrame ("frame", its callback), AbortSignal.timeout's ("native", its signal). The
    // refresh driver's tick is the runtime's, made again when a frame is wanted. A request in flight
    // refuses the page as its busy rule; any other task of the runtime's is returned in `runtimeTasks`
    // and refuses the page after the runtime check (which names live connections first).
    // A port's delivery task (bridge.js portDelivery), queued while a started port has messages: its
    // closure's `portSt` is the state of a port, which is saved with them. Fills `saved` and returns
    // true for one; the kind stays null if there is nothing left to deliver (the port was sent on).
    // The task that brings a message from another thread holds a `portSt` too, and the message as
    // `portMessage`: that one is workerTask's.
    function portDelivery(callback, saved) {
      if (!(callback instanceof Debugger.Object) || !callback.script || !isRuntimeScript(callback.script) || !callback.environment) return false;
      const scope = callback.environment.find("portSt");
      if (!scope || callback.environment.find("portMessage")) return false;
      const st = scope.getVariable("portSt");
      const port = st instanceof Debugger.Object ? own(st, "port") : undefined;
      if (!(port instanceof Debugger.Object) || own(st, "running") !== true || !portHooks.state || !ids.has(port)) return false;
      const state = portHooks.state(port.unsafeDereference());
      if (state === null) return false;
      const [, , messages, , , shipped] = Array.from(state);
      if (!shipped && messages !== "[]") {
        saved.kind = "portDelivery";
        saved.port = ids.get(port);
      }
      return true;
    }
    // (task 355af) A task carrying a message between the page and a worker: in a worker, the task of a
    // message from its parent (bridge.js workerMessageTask: `workerMessage`, the envelope's JSON); on the
    // page, the task giving a saved Worker what its worker handed over (workerItemTask: `workerItem`,
    // `madeWorker`). Fills `saved` and returns true for one; a message carrying ports is refused.
    // Whether `v` (a debuggee value) is plain JSON data: primitives (finite numbers), arrays and plain
    // objects of data properties, as a message's envelope is unless it holds a Blob or a buffer.
    function plainData(v, depth) {
      if (v === null || typeof v === "string" || typeof v === "boolean") return true;
      if (typeof v === "number") return Number.isFinite(v);
      if (!(v instanceof Debugger.Object) || depth > 64 || (v.class !== "Object" && v.class !== "Array") || v.callable) return false;
      const proto = v.proto;
      if (!(proto instanceof Debugger.Object) || (proto.class !== "Object" && proto.class !== "Array") || v.getOwnPropertySymbols().length) return false;
      return v.getOwnPropertyNames().every(name => {
        const desc = v.getOwnPropertyDescriptor(name);
        return name === "length" && v.class === "Array" ? true : desc && "value" in desc && plainData(desc.value, depth + 1);
      });
    }
    // (task 355af) the hub's nested workers: [tag, id, parent's id, ended] each
    function nestedWorkerList() {
      const list = nestedListRaw && !spec.worker ? Array.from(nestedListRaw(), entry => Array.from(entry)) : [];
      if (list.length > limits.entries || !list.every(([tag, id, parent, ended]) => typeof tag === "string" && tag.length <= limits.name &&
          Number.isSafeInteger(id) && id >= 0 && Number.isSafeInteger(parent) && parent >= 0 && typeof ended === "boolean")) {
        throw new Error("nested workers");
      }
      return list;
    }
    function workerTask(callback, saved) {
      if (!(callback instanceof Debugger.Object) || !callback.script || !isRuntimeScript(callback.script) || !callback.environment) {
        return false;
      }
      const env = callback.environment;
      const carriesPorts = envelope => envelope !== null && typeof envelope === "object" && Array.isArray(envelope.t) && envelope.t.length > 0;
      // (task 64af4) a message for a port from its other end in another runtime
      const framePortScope = spec.worker ? null : env.find("framePort");
      if (framePortScope) {
        const m = framePortScope.getVariable("framePort");
        if (!(m instanceof Debugger.Object) || !plainData(m, 0)) throw new Error("port message of another runtime");
        const raw = m.unsafeDereference();
        if (carriesPorts(raw.message)) throw new Error("port message of another runtime carrying a port (task 64af4)");
        const text = JSON.stringify(raw);
        if (typeof text !== "string" || text.length > limits.string) throw new Error("port message of another runtime");
        saved.kind = "framePort";
        saved.message = text;
        return true;
      }
      // (task 64af4) a message of another runtime, arrived (its dispatch) or not yet (its arrival)
      const arrivalScope = spec.worker ? null : env.find("frameMessage");
      const dispatchScope = spec.worker || arrivalScope ? null : env.find("frameDispatch");
      if (arrivalScope || dispatchScope) {
        const arrived = !arrivalScope;
        const message = arrived ? dispatchScope.getVariable("frameDispatch") : arrivalScope.getVariable("frameMessage");
        if (!(message instanceof Debugger.Object) || !plainData(message, 0)) throw new Error("message of another runtime");
        const raw = message.unsafeDereference();
        if (carriesPorts(raw.data)) throw new Error("message of another runtime carrying a port (task 64af4)");
        const text = JSON.stringify(raw);
        if (typeof text !== "string" || text.length > limits.string) throw new Error("message of another runtime");
        saved.kind = "frameMessage";
        saved.message = text;
        saved.arrived = arrived;
        return true;
      }
      const messageScope = spec.worker ? env.find("workerMessage") : null;
      if (messageScope) {
        const text = messageScope.getVariable("workerMessage");
        if (typeof text !== "string" || text.length > limits.string) throw new Error("worker message");
        const data = JSON.parse(text);
        if (data === null || typeof data !== "object" || carriesPorts(data)) throw new Error("message carrying a port to a worker (task " + tasks.frames + ")");
        saved.kind = "workerMessage";
        saved.message = text;
        return true;
      }
      // (a message for a port of this thread that came from another thread, the page's or a
      // worker's: its port saved, its message plain data carrying no port)
      const portScope = env.find("portMessage");
      if (portScope) {
        const message = portScope.getVariable("portMessage");
        const st = portScope.getVariable("portSt");
        const port = st instanceof Debugger.Object ? own(st, "port") : undefined;
        if (!(message instanceof Debugger.Object) || !(port instanceof Debugger.Object) || !ids.has(port) ||
            !portHooks.state || portHooks.state(port.unsafeDereference()) === null) {
          throw new Error("port message");
        }
        if (!plainData(message, 0)) throw new Error("port message of data a checkpoint cannot save (task " + tasks.frames + ")");
        const raw = message.unsafeDereference();
        if (carriesPorts(raw)) throw new Error("port message carrying a port (task " + tasks.frames + ")");
        const text = JSON.stringify(raw);
        if (typeof text !== "string" || text.length > limits.string) throw new Error("port message");
        saved.kind = "portMessage";
        saved.port = ids.get(port);
        saved.message = text;
        return true;
      }
      // (a window message, posted by a window of the page and not delivered yet: its envelope must be
      // plain data, its caller a window of the page)
      const windowScope = spec.worker ? null : env.find("windowMessage");
      if (windowScope) {
        // (from a window of another origin, task 64af4: the envelope and the caller are wrappers of
        // the sender's compartment)
        const unwrap = v => v instanceof Debugger.Object && !v.isProxy && v.unwrap() ? v.unwrap() : v;
        const message = unwrap(windowScope.getVariable("windowMessage"));
        const caller = windowScope.getVariable("windowCaller");
        const targetOrigin = windowScope.getVariable("targetOrigin");
        const callerOrigin = windowScope.getVariable("callerOrigin");
        if (!(message instanceof Debugger.Object) || typeof targetOrigin !== "string" || typeof callerOrigin !== "string" ||
            targetOrigin.length > limits.name || callerOrigin.length > limits.name) {
          throw new Error("window message");
        }
        if (!plainData(message, 0)) throw new Error("window message of data a checkpoint cannot save (task " + tasks.frames + ")");
        const raw = message.unsafeDereference();
        if (carriesPorts(raw)) throw new Error("window message carrying a port (task " + tasks.frames + ")");
        const text = JSON.stringify(raw);
        const from = value(caller);
        if (typeof text !== "string" || text.length > limits.string || from[0] !== "i" || from[1][0] !== "%Window%") {
          throw new Error("window message");
        }
        saved.kind = "windowMessage";
        saved.message = text;
        saved.origins = [targetOrigin, callerOrigin];
        saved.caller = from;
        return true;
      }
      const itemScope = spec.worker ? null : env.find("workerItem");
      const workerScope = itemScope && env.find("madeWorker");
      if (!itemScope || !workerScope) return false;
      const item = itemScope.getVariable("workerItem");
      const worker = workerScope.getVariable("madeWorker");
      if (!(item instanceof Debugger.Object) || !(worker instanceof Debugger.Object) || !ids.has(worker)) throw new Error("worker item");
      const raw = item.unsafeDereference();
      if (carriesPorts(raw.m)) throw new Error("message carrying a port from a worker (task " + tasks.frames + ")");
      const text = JSON.stringify(raw);
      if (typeof text !== "string" || text.length > limits.string) throw new Error("worker item");
      saved.kind = "workerItem";
      saved.worker = ids.get(worker);
      saved.item = text;
      return true;
    }
    // An idle request's task (task 80601): a runtime closure made by bridge.js's idleTasks, whose scope
    // holds the request's handle and the page's callback. Its timer is marked `idle` (its idle task)
    // or `idleTimeout` (its timeout's).
    function idleTask(callback, field, saved) {
      if (spec.worker || !(callback instanceof Debugger.Object) || !callback.script || !isRuntimeScript(callback.script) ||
          !callback.environment) {
        return false;
      }
      const scope = callback.environment.find("idleCallback");
      if (!scope) return false;
      const handle = scope.getVariable("idleRequest");
      const page = scope.getVariable("idleCallback");
      const idle = field("idle") === true, timeout = field("idleTimeout") === true;
      if (!Number.isInteger(handle) || handle < 1 || !(page instanceof Debugger.Object) || !page.callable || idle === timeout ||
          field("every")) {
        throw new Error("idle request");
      }
      saved.kind = "idle";
      saved.handle = handle;
      saved.idle = idle;
      saved.callback = value(page);
      return true;
    }
    // The observers a window's document registered (task 80601): the shared `name` state's documents
    // (bridge.js's entries, each with the window, its observers and its `hook` function) whose window
    // is the realm's; the document's list is `binding` in the hook's scope (prelude.js's lazy-load
    // entry has none, and is skipped). Each observer is saved as a record; returns their IDs.
    // The media query lists that window `realm`'s bridge.js watches, as references, in its order.
    function watchedMediaQueries(realm) {
      const mrt = own(realm.global, "__mrt");
      const unwrap = v => v instanceof Debugger.Object && !v.isProxy && v.unwrap() ? v.unwrap() : v;
      const hook = mrt instanceof Debugger.Object ? unwrap(own(mrt, "mediaChanged")) : undefined;
      const scope = hook instanceof Debugger.Object && hook.script && isRuntimeScript(hook.script) && hook.environment ?
        hook.environment.find("watchedMediaQueries") : null;
      const list = scope ? scope.getVariable("watchedMediaQueries") : undefined;
      if (!(list instanceof Debugger.Object) || list.class !== "Array") return [];
      const length = own(list, "length"), out = [];
      if (length > limits.entries) throw new Error("too many entries");
      for (let i = 0; i < length; i++) {
        const r = reference(own(list, String(i)));
        if (r[0] !== "r") throw new Error("watched media query list");
        out.push(r[1]);
      }
      return out;
    }
    function registeredObservers(realm, name, hook, binding) {
      const mrt = own(realm.global, "__mrt");
      const shared = mrt instanceof Debugger.Object ? own(mrt, "shared") : undefined;
      const state = shared instanceof Debugger.Object ? own(shared, name) : undefined;
      const docs = state instanceof Debugger.Object ? own(state, "docs") : undefined;
      if (!(docs instanceof Debugger.Object) || docs.class !== "Array") return [];
      const unwrap = v => v instanceof Debugger.Object && !v.isProxy && v.unwrap() ? v.unwrap() : v;
      const out = [];
      let found = false;
      for (let i = 0, n = own(docs, "length"); i < n; i++) {
        const entry = unwrap(own(docs, String(i)));
        const fn = entry instanceof Debugger.Object ? unwrap(own(entry, hook)) : undefined;
        const scope = fn instanceof Debugger.Object && fn.script && isRuntimeScript(fn.script) && fn.environment ?
          fn.environment.find(binding) : null;
        if (!scope || unwrap(own(entry, "win")) !== realm.global) continue;
        if (found) throw new Error("observers of a document registered twice");
        found = true;
        const list = scope.getVariable(binding);
        if (!(list instanceof Debugger.Object) || list.class !== "Array") throw new Error("registered observers");
        const length = own(list, "length");
        if (length > limits.entries) throw new Error("too many entries");
        for (let j = 0; j < length; j++) {
          const r = reference(own(list, String(j)));
          if (r[0] !== "r") throw new Error("registered observer");
          out.push(r[1]);
        }
      }
      return out;
    }
    // The scheduler's queued postTask tasks (task 80601), from the loop all the windows share
    // (bridge.js webTaskLoop): {order (the next enqueue order), list: [[realm, order, priority,
    // scheduled, callback, signal, promise]...]} in the loop's order. The task's promise is its record
    // when the page holds it or reacted to it (task 750b8), else null (made again by the task). Its
    // abort algorithm, which follows its signal, is made again with it (webTaskFollowers). Refused: a
    // scheduler.yield continuation (task 5a535).
    const webTaskFollowers = new Set();
    const webTaskIndex = new Map();
    // (task 750b8) the records of the tasks' promises the page sees, which the restored tasks settle
    const webTaskPromises = new Set();
    function captureWebTasks() {
      const out = { order: 0, list: [] };
      const mrt = own(global, "__mrt");
      const shared = mrt instanceof Debugger.Object ? own(mrt, "shared") : undefined;
      const loop = shared instanceof Debugger.Object ? own(shared, "webTaskLoop") : undefined;
      if (spec.worker || !(loop instanceof Debugger.Object)) return out;
      const order = own(loop, "order"), set = own(loop, "tasks");
      if (!Number.isInteger(order) || order < 0 || !(set instanceof Debugger.Object) || set.class !== "Set") throw new Error("postTask tasks");
      out.order = order;
      const entries = Array.from(Set.prototype.values.call(set.unsafeDereference()), debuggee);
      if (entries.length > limits.entries) throw new Error("too many entries");
      for (const t of entries) {
        if (!(t instanceof Debugger.Object)) throw new Error("postTask task");
        if (own(t, "continuation") === true) throw new Error("scheduler.yield continuation (task " + tasks.resume + ")");
        const run = own(t, "run"), promise = own(t, "promise"), abort = own(t, "abort"), source = own(t, "source");
        const scope = run instanceof Debugger.Object && run.script && isRuntimeScript(run.script) && run.environment ?
          run.environment.find("webTaskCallback") : null;
        if (!scope || !(promise instanceof Debugger.Object) || promise.class !== "Promise" || own(t, "settled") !== false) {
          throw new Error("postTask task");
        }
        // (task cdad1) a task whose priority follows its TaskSignal: the signal's record
        if (typeof source !== "string" && !(source instanceof Debugger.Object && brandName(source) === "TaskSignal")) throw new Error("postTask task");
        if (promise.promiseState !== "pending") throw new Error("postTask task");
        // (task 750b8) a promise the page holds or reacted to: saved as a pending promise `new Promise`
        // makes, whose pair the restored task settles; one nothing sees is made by the task again
        const seen = ids.has(promise) || promise.getPromiseReactions().length > 0;
        const realm = realmOf(run);
        const taskOrder = own(t, "order"), scheduled = own(t, "scheduled");
        if (!realm || !Number.isInteger(taskOrder) || taskOrder < 1 || taskOrder > order || typeof scheduled !== "boolean") {
          throw new Error("postTask task");
        }
        const callback = scope.getVariable("webTaskCallback"), signal = scope.getVariable("webTaskSignal");
        if (!(callback instanceof Debugger.Object) || !callback.callable) throw new Error("postTask task");
        if (signal !== null) {
          if (!(abort instanceof Debugger.Object)) throw new Error("postTask task");
          webTaskFollowers.add(abort);
        }
        webTaskIndex.set(t, out.list.length);
        if (typeof source !== "string" && source !== signal) throw new Error("postTask task");
        let promiseRef = null;
        if (seen) {
          promiseRef = value(promise);
          if (promiseRef[0] !== "r" || records[promiseRef[1]].type !== types.promise || !records[promiseRef[1]].pending) {
            throw new Error("postTask promise");
          }
          webTaskPromises.add(promiseRef[1]);
        }
        out.list.push([realm.index, taskOrder, typeof source === "string" ? source : value(source), scheduled, value(callback),
          signal === null ? null : value(signal), promiseRef]);
      }
      return out;
    }
    // A timer of the scheduler's (task 80601): a dispatched task's runnable (runNextTask), saved as
    // kind "webTask", or a delayed task's timer (delayedDispatch's), as kind "webTaskDelay" with its
    // task's index; a settled task's (a no-op) is left out (kind null). False for any other.
    function webTaskTimer(callback, saved) {
      if (spec.worker || !(callback instanceof Debugger.Object) || !callback.script || !isRuntimeScript(callback.script)) return false;
      // (an arrow function: its name is the binding's, which the Debugger gives as displayName)
      if ((callback.name || callback.displayName) === "runNextTask" && callback.environment && callback.environment.find("loop")) {
        saved.kind = "webTask";
        return true;
      }
      const scope = callback.environment && callback.environment.find("delayedTask");
      if (!scope) return false;
      const t = scope.getVariable("delayedTask");
      if (!(t instanceof Debugger.Object)) throw new Error("delayed postTask task");
      if (own(t, "settled") === true) return true;
      if (!webTaskIndex.has(t)) throw new Error("delayed postTask task");
      saved.kind = "webTaskDelay";
      saved.task = webTaskIndex.get(t);
      return true;
    }
    // An animation's task (task 7858b): a running animation's finish task (prelude.js finishTask, a
    // closure over `finishingAnimation`), saved as kind "animationFinish" with the animation; or the
    // task that fires its finish or cancel event (playbackEventTask, over `eventAnimation` and
    // `eventTask`, {type, init, event}), as kind "animationEvent" with the animation, the type and the
    // finish event's currentTime and timelineTime. False for any other.
    function animationTask(callback, saved) {
      if (spec.worker || !(callback instanceof Debugger.Object) || !callback.script || !isRuntimeScript(callback.script) ||
          !callback.environment) {
        return false;
      }
      const finishing = callback.environment.find("finishingAnimation");
      const eventScope = callback.environment.find("eventAnimation");
      if (!finishing && !eventScope) return false;
      const animation = (finishing || eventScope).getVariable(finishing ? "finishingAnimation" : "eventAnimation");
      const r = animation instanceof Debugger.Object ? reference(animation) : null;
      if (!r || r[0] !== "r" || records[r[1]].type !== types.object) throw new Error("animation task");
      saved.animation = r[1];
      if (finishing) {
        saved.kind = "animationFinish";
        return true;
      }
      // (the task record is a body binding: a scope of its own, inside the parameters')
      const taskScope = callback.environment.find("eventTask");
      const task = taskScope ? taskScope.getVariable("eventTask") : undefined;
      if (!(task instanceof Debugger.Object)) throw new Error("animation event");
      const type = own(task, "type"), init = own(task, "init");
      if (type === "cancel" && init === null) {
        saved.init = null;
      } else if (type === "finish" && init instanceof Debugger.Object) {
        const time = name => {
          const v = own(init, name);
          if (v !== null && !Number.isFinite(v)) throw new Error("animation event");
          return v;
        };
        saved.init = [time("currentTime"), time("timelineTime")];
      } else {
        throw new Error("animation event");
      }
      // (the event not dispatched yet, which the loader makes again: counted as saved in the census)
      const event = own(task, "event");
      if (!(event instanceof Debugger.Object) || ids.has(event)) throw new Error("animation event");
      counted(event.class);
      saved.kind = "animationEvent";
      saved.type = type;
      return true;
    }
    // A task bridge.js's makers made (task 750b8): eventTask's (kind "event": [target, type, init as
    // [[key, value]...] or null, interface name]), settleTask's ("settle": [resolving function,
    // value]) or callTask's ("call": [page callback, [arguments]]), told by their scopes' names. A
    // settled promise's record is in settledByTasks: the task, not the runtime's slots, settles it.
    function savedTask(callback, saved) {
      if (!(callback instanceof Debugger.Object) || !callback.script || !isRuntimeScript(callback.script) || !callback.environment) {
        return false;
      }
      const env = callback.environment;
      if (callback.name === "idbDelivery" && env.find("idbCallback")) throw new Error("pending IndexedDB request delivery");
      // (task 9f3f1) the document's load task: the page is still loading, which a save refuses for
      // good (task 30f05: Gecko's BFCacheStatus::PAGE_LOADING, until the document's pageshow)
      if (callback.name === "fireLoad" && env.find("loadFired")) throw new Error(spec.loading);
      // (task 9f3f1) a navigation the window started ("navigate": its pending record, [[key,
      // primitive]...], or null when window.stop() canceled it), or (task 0ae2a) a clicked link or a
      // javascript: URL that waits for its own task: the record of its step
      const step = callback.name === "navigationStep" ? env.find("navigationStepData") : null;
      if (step || (callback.name === "startNavigation" && env.find("navigation"))) {
        const navigation = step ? undefined : env.find("navigation").getVariable("navigation");
        const pending = step ? step.getVariable("navigationStepData") :
          navigation instanceof Debugger.Object ? own(navigation, "pending") : undefined;
        if (pending === null) {
          saved.navigate = null;
        } else if (pending instanceof Debugger.Object && pending.class === "Object" && !pending.getOwnPropertySymbols().length) {
          const keys = pending.getOwnPropertyNames();
          if (keys.length > limits.entries) throw new Error("too many entries");
          saved.navigate = keys.map(key => {
            const desc = pending.getOwnPropertyDescriptor(key);
            if (!desc || !("value" in desc) || desc.value instanceof Debugger.Object || key.length > limits.name) throw new Error("navigation task");
            return [key, value(desc.value)];
          });
        } else {
          throw new Error("navigation task");
        }
        saved.kind = "navigate";
        return true;
      }
      const names = env.names();
      const get = name => env.getVariable(name);
      if (names.includes("eventTaskTarget")) {
        const target = get("eventTaskTarget"), type = get("eventTaskType"), init = get("eventTaskInit"), iface = get("eventTaskInterface");
        if (!(target instanceof Debugger.Object) || typeof type !== "string" || type.length > limits.name ||
            !["Event", "HashChangeEvent", "TrackEvent", "CloseEvent"].includes(iface)) {
          throw new Error("event task");
        }
        const ref = value(target);
        if (ref[0] !== "r" && !(ref[0] === "i" && ref[1][0] === "%Window%")) throw new Error("event task of a runtime object (task " + tasks.runtime + ")");
        let entries = null;
        if (init !== null) {
          if (!(init instanceof Debugger.Object) || init.class !== "Object" || init.getOwnPropertySymbols().length) throw new Error("event task");
          const keys = init.getOwnPropertyNames();
          if (keys.length > limits.entries) throw new Error("too many entries");
          entries = keys.map(key => {
            const desc = init.getOwnPropertyDescriptor(key);
            if (!desc || !("value" in desc) || key.length > limits.name) throw new Error("event task");
            return [key, value(desc.value)];
          });
        }
        saved.kind = "event";
        saved.event = [ref, type, entries, iface];
        return true;
      }
      if (names.includes("settleTaskFunction")) {
        const fn = get("settleTaskFunction");
        if (!(fn instanceof Debugger.Object) || fn.script || !resolvingFunction(fn.unsafeDereference())) throw new Error("settle task");
        const ref = value(fn);
        if (ref[0] !== "r" || records[ref[1]].type !== types.resolver) throw new Error("settle task");
        if (records[ref[1]].promise !== null) settledByTasks.add(records[ref[1]].promise);
        saved.kind = "settle";
        saved.settle = [ref, value(get("settleTaskValue"))];
        return true;
      }
      if (names.includes("callTaskCallback")) {
        const fn = get("callTaskCallback"), args = get("callTaskArgs");
        if (!(fn instanceof Debugger.Object) || !fn.callable || (fn.script && isRuntimeScript(fn.script)) ||
            !(args instanceof Debugger.Object) || args.class !== "Array") {
          throw new Error("call task");
        }
        const length = own(args, "length");
        if (!Number.isInteger(length) || length > limits.entries) throw new Error("too many entries");
        saved.kind = "call";
        saved.call = [value(fn), Array.from({ length }, (_, i) => value(own(args, String(i))))];
        return true;
      }
      // (task 3c5e4) an image's load or error task ("image": [element, request, type]): the request a
      // record, the same object as the element's state's in bridge.js imageStates when it is still
      // current, so the restored task fires only then. (Like the guarded tasks below, saved even when
      // it will do nothing: what it holds stays alive in the source, and the image saves it.)
      if (names.includes("imageTaskElement")) {
        const el = get("imageTaskElement"), request = get("imageTaskRequest"), type = get("imageTaskType");
        if (!(el instanceof Debugger.Object) || !nodeIds.has(el) || !(request instanceof Debugger.Object) || !(type === "load" || type === "error")) {
          throw new Error("image task");
        }
        saved.kind = "image";
        saved.image = [value(el), value(request), type];
        return true;
      }
      // (task 3c5e4) a details', popover's or dialog's toggle ("toggle": [element, old state, new state,
      // dropped, which of the three, source or null]: one a newer toggle dropped does nothing); and a text control's selectionchange ("selectionchange": [element])
      if (names.includes("toggleTaskElement")) {
        const details = get("toggleTaskElement"), tracker = get("toggleTaskTracker"), state = get("toggleTaskNewState");
        const old = tracker instanceof Debugger.Object ? own(tracker, "oldState") : undefined;
        if (!(details instanceof Debugger.Object) || !nodeIds.has(details) || !["open", "closed"].includes(state) || !["open", "closed"].includes(old)) {
          throw new Error("details toggle task");
        }
        const dropped = own(tracker, "dropped"), of = own(tracker, "kind"), source = own(tracker, "source");
        if (typeof dropped !== "boolean" || !["details", "popover", "dialog"].includes(of) || (source !== null && !nodeIds.has(source))) throw new Error("details toggle task");
        saved.kind = "toggle";
        saved.toggle = [value(details), old, state, dropped, of, value(source)];
        return true;
      }
      // (task 3c5e4) a FileReader's step ("readerStep": [reader, read number, step]: one of a read an
      // abort or a newer read replaced does nothing); a Blob read's hop ("blobRead": [Blob, member,
      // resolving function, hop]), its promise settled by the task
      if (names.includes("readerStepReader")) {
        const reader = get("readerStepReader"), read = get("readerStepRead"), step = get("readerStepName");
        if (!(reader instanceof Debugger.Object) || !Number.isInteger(read) || read < 1 || !["start", "progress", "end"].includes(step)) {
          throw new Error("FileReader task");
        }
        const ref = value(reader);
        if (ref[0] !== "r") throw new Error("FileReader task");
        saved.kind = "readerStep";
        saved.readerStep = [ref, read, step];
        return true;
      }
      if (names.includes("blobReadBlob")) {
        const blob = get("blobReadBlob"), member = get("blobReadMember"), fn = get("blobReadResolve"), hop = get("blobReadHop");
        if (!(blob instanceof Debugger.Object) || !["text", "arrayBuffer", "bytes"].includes(member) || (hop !== 0 && hop !== 1) ||
            !(fn instanceof Debugger.Object) || fn.script || !resolvingFunction(fn.unsafeDereference())) {
          throw new Error("Blob read task");
        }
        const ref = value(blob), resolver = value(fn);
        if (ref[0] !== "r" || resolver[0] !== "r" || records[resolver[1]].type !== types.resolver) throw new Error("Blob read task");
        if (records[resolver[1]].promise !== null) settledByTasks.add(records[resolver[1]].promise);
        saved.kind = "blobRead";
        saved.blobRead = [ref, member, resolver, hop];
        return true;
      }
      if (names.includes("selectionTaskElement")) {
        const el = get("selectionTaskElement");
        if (!(el instanceof Debugger.Object) || !nodeIds.has(el)) throw new Error("selectionchange task");
        saved.kind = "selectionchange";
        saved.selectionchange = [value(el)];
        return true;
      }
      // (task 9f3f1) an inserted module script's run ("insertedModule": [element]) and a frame's load
      // ("frameLoad": [frame element, its HTML or null, url]), saved when the document's load has
      // fired (their unblocking is bridge.js's unblockNothing); one before it is refused by name
      const unblocksNothing = fn => fn instanceof Debugger.Object && fn.script && isRuntimeScript(fn.script) &&
        (fn.name || fn.displayName) === "unblockNothing";
      if (names.includes("moduleTaskNode")) {
        const el = get("moduleTaskNode");
        if (!(el instanceof Debugger.Object) || !nodeIds.has(el)) throw new Error("module script task");
        if (!unblocksNothing(get("moduleTaskUnblock"))) throw new Error(spec.loading);
        saved.kind = "insertedModule";
        saved.insertedModule = [value(el)];
        return true;
      }
      // (task 30f05) prelude.js's: a written document's load events ("writtenLoad": [document]); an
      // inserted module script's run on a page without the bridge ("moduleRun": [element])
      if (names.includes("writtenLoadDocument") || names.includes("moduleRunElement")) {
        const written = names.includes("writtenLoadDocument");
        const node = get(written ? "writtenLoadDocument" : "moduleRunElement");
        if (!(node instanceof Debugger.Object) || !nodeIds.has(node)) throw new Error(written ? "written document task" : "module script task");
        saved.kind = written ? "writtenLoad" : "moduleRun";
        saved[saved.kind] = [value(node)];
        return true;
      }
      if (names.includes("frameTaskElement")) {
        const el = get("frameTaskElement"), html = get("frameTaskHTML"), url = get("frameTaskURL"), turn = get("frameTaskTurn");
        if (!(el instanceof Debugger.Object) || !nodeIds.has(el) || !(html === null || (typeof html === "string" && html.length <= limits.string)) ||
            typeof url !== "string" || url.length > limits.string || !Number.isSafeInteger(turn)) {
          throw new Error("frame load task");
        }
        if (!unblocksNothing(get("frameTaskUnblock"))) throw new Error(spec.loading);
        saved.kind = "frameLoad";
        saved.frameLoad = [value(el), html, url, turn];
        return true;
      }
      // (task 9f3f1) the end of a SourceBuffer's append ("sourceBufferAppend": [SourceBuffer, the
      // append's token, an object whose identity tells whether an abort or a newer append replaced
      // it]) or remove ("sourceBufferRemove": [SourceBuffer])
      if (names.includes("appendTaskBuffer") || names.includes("removeTaskBuffer")) {
        const append = names.includes("appendTaskBuffer");
        const buffer = value(get(append ? "appendTaskBuffer" : "removeTaskBuffer"));
        const token = append ? value(get("appendTaskToken")) : null;
        if (buffer[0] !== "r" || (append && token[0] !== "r")) throw new Error("SourceBuffer task");
        saved.kind = append ? "sourceBufferAppend" : "sourceBufferRemove";
        saved[saved.kind] = append ? [buffer, token] : [buffer];
        return true;
      }
      // (task 30f05) a permission or geolocation answer ("permission": [call site, the answer as plain
      // data, the page's side]): a promise's resolving functions, which the task settles, or the
      // geolocation callbacks and the watch ({id, live}, a record)
      if (names.includes("permissionSite")) {
        const site = get("permissionSite"), args = get("permissionArgs");
        if (!["query", "storage", "persist", "geolocation", "requestNotification"].includes(site) || !(args instanceof Debugger.Object) ||
            args.class !== "Array") {
          throw new Error("permission answer task");
        }
        const length = own(args, "length");
        if (!Number.isInteger(length) || length > 3) throw new Error("permission answer task");
        const pageSide = Array.from({ length }, (_, i) => {
          const v = own(args, String(i));
          const ref = value(v);
          if (v instanceof Debugger.Object && !v.script && v.callable && resolvingFunction(v.unsafeDereference())) {
            if (ref[0] !== "r" || records[ref[1]].type !== types.resolver) throw new Error("permission answer task");
            if (records[ref[1]].promise !== null) settledByTasks.add(records[ref[1]].promise);
          }
          return ref;
        });
        const answer = answerData(get("permissionAnswer"), 0);
        if (answer === null || typeof answer !== "object" || Array.isArray(answer)) throw new Error("permission answer task");
        saved.kind = "permission";
        saved.permission = [site, answer, pageSide];
        return true;
      }
      // (task 9f3f1) a storage event at the window whose task it is ("storage": [key, old value, new
      // value, url], each a string or null but the url)
      if (names.includes("storageTaskKey")) {
        const fields = ["storageTaskKey", "storageTaskOld", "storageTaskNew", "storageTaskURL"].map(get);
        if (!fields.every((v, i) => typeof v === "string" ? v.length <= limits.string : v === null && i < 3)) throw new Error("storage event task");
        saved.kind = "storage";
        saved.storage = fields;
        return true;
      }
      return false;
    }
    const settledByTasks = new Set();
    // (task 30f05) a bridge answer as plain data: primitives, and arrays and plain objects of them,
    // at most four levels deep
    function answerData(v, depth) {
      if (v === null || typeof v === "boolean" || (typeof v === "number" && Number.isFinite(v))) return v;
      if (typeof v === "string") {
        if (v.length > limits.string) throw new Error("permission answer task");
        return v;
      }
      if (!(v instanceof Debugger.Object) || depth >= 4 || v.getOwnPropertySymbols().length) throw new Error("permission answer task");
      const keys = v.getOwnPropertyNames().filter(k => !(v.class === "Array" && k === "length"));
      if (keys.length > limits.entries) throw new Error("too many entries");
      const item = key => {
        const desc = v.getOwnPropertyDescriptor(key);
        if (!desc || !("value" in desc)) throw new Error("permission answer task");
        return answerData(desc.value, depth + 1);
      };
      if (v.class === "Array") return Array.from({ length: own(v, "length") }, (_, i) => item(String(i)));
      if (v.class !== "Object" || keys.some(k => k === "__proto__" || k.length > limits.name)) throw new Error("permission answer task");
      return Object.fromEntries(keys.map(k => [k, item(k)]));
    }
    function captureTimers() {
      const webTasks = captureWebTasks();
      const mrt = own(global, "__mrt");
      const shared = mrt instanceof Debugger.Object ? own(mrt, "shared") : undefined;
      const queue = shared instanceof Debugger.Object ? own(shared, "timers") : undefined;
      const clockObject = shared instanceof Debugger.Object ? own(shared, "clock") : undefined;
      if (!(queue instanceof Debugger.Object) || queue.class !== "Map" || !(clockObject instanceof Debugger.Object)) {
        throw new Error("runtime timers not found");
      }
      const entries = [];
      Map.prototype.forEach.call(queue.unsafeDereference(), (t, id) => entries.push([id, debuggee(t)]));
      if (entries.length > limits.entries) throw new Error("too many entries");
      const list = [];
      const runtimeTasks = [];
      const number = v => {
        if (typeof v !== "number" || !Number.isFinite(v) || v < 0) throw new Error("timer field");
        return v;
      };
      for (const [id, entry] of entries) {
        if (!(entry instanceof Debugger.Object)) throw new Error("timer");
        // (a timer of a window of another origin, task 64af4: the queue the windows share holds it
        // through a wrapper of its compartment)
        const t = entry.isProxy ? entry : entry.unwrap() || entry;
        // (and its callback, when another window's runtime made it: a message of another runtime
        // that the page's bridge.js queued for a root window of another origin)
        const field = name => {
          const v = own(t, name);
          return v instanceof Debugger.Object && !v.isProxy && v.unwrap() ? v.unwrap() : v;
        };
        const callback = field("callback");
        if (field("networkPoll")) throw new Error(spec.runtime.rules["prelude.js timers[].networkPoll"].slice(5));
        if (callback instanceof Debugger.Object && callback.script && isRuntimeScript(callback.script) &&
            ["refreshTick", "revealTick", "pollWebSockets", "pollNativeIdb"].includes(callback.name)) {
          continue;
        }
        const saved = { kind: null, callback: ["u"], args: [], source: null, at: number(field("at")), delay: number(field("delay")),
          every: number(field("every")), nesting: number(field("nesting")), timeout: !!field("timeout"),
          priority: number(field("priority")), order: number(field("order")) };
        const page = field("page") === true && field("win") !== null && !field("idle") && !field("idleTimeout") &&
          field("ahead") === undefined;
        const source = field("source");
        const native = callback instanceof Debugger.Object && !callback.script ? nativeOf(callback) : null;
        if (page && source instanceof Debugger.Object) {
          saved.kind = "string";
          saved.source = [own(source, "0"), own(source, "1"), own(source, "2")];
          if (typeof saved.source[0] !== "string" || typeof saved.source[1] !== "string" || !Number.isInteger(saved.source[2]) ||
              saved.source[0].length > limits.source || saved.source[1].length > limits.string) {
            throw new Error("string timer source");
          }
        } else if (page && field("frame") === true) {
          saved.kind = "frame";
          saved.callback = value(field("frameCallback"));
        } else if (page && callback instanceof Debugger.Object && callback.callable && !(callback.script && isRuntimeScript(callback.script))) {
          saved.kind = "function";
          saved.callback = value(callback);
        } else if (!field("page") && native && native.kind === "abortTimeout" && field("timeout") === true && !field("idleTimeout")) {
          saved.kind = "native";
          saved.signal = signalRef(native.signal, "AbortSignal.timeout signal");
        } else if (portDelivery(callback, saved)) {
          // a started port's next delivery (task 5da5c), in its place in the queue (task e991ef19)
          if (saved.kind === null) continue;
        } else if (callback instanceof Debugger.Object && callback.script && isRuntimeScript(callback.script) &&
                   callback.name === "intersectionDelivery" && !spec.worker) {
          // a document's IntersectionObserver entries queued for delivery (task 80601): its task
          // queued again by the loader, the entries saved with the observers' states
          saved.kind = "intersections";
        } else if (webTaskTimer(callback, saved)) {
          // a postTask task's runnable or a delayed task's timer (task 80601)
          if (saved.kind === null) continue;
        } else if (animationTask(callback, saved)) {
          // an animation's finish task, or its finish or cancel event's (task 7858b): made again by
          // prelude.js over the animation
        } else if (idleTask(callback, field, saved)) {
          // an idle request's idle task or its timeout's (task 80601): made again by bridge.js over
          // the page's callback, under the same handle
        } else if (savedTask(callback, saved)) {
          // (task 750b8) an event the runtime fires, a promise it settles or a page callback it calls:
          // made again by bridge.js's makers
        } else if (workerTask(callback, saved)) {
          // a message between the page and a worker on its way (task 355af): queued again by the
          // loader with what it carries, in its place
        } else if (!field("page") && callback instanceof Debugger.Object && callback.callable &&
                   !(callback.script && isRuntimeScript(callback.script)) && callback.script) {
          // (task 30f05) a closure of neither the runtime nor a page timer: the driver's own (a
          // __mrt.queueTimeout with its function), which only the driver can queue again
          throw new Error(spec.driverTask);
        } else {
          runtimeTasks.push(id);
          continue;
        }
        // (task 5da5c) the window whose timer it is: made again by that window's prelude.js
        const win = field("win");
        if (win instanceof Debugger.Object) {
          const r = reference(win);
          if (r[0] !== "i" || r[1][0] !== "%Window%") throw new Error("timer of another window");
          if (r[2]) saved.realm = r[2];
        }
        if (saved.kind !== "native" && saved.kind !== "frame" && saved.callback[0] !== "u" && saved.callback[0] !== "r" && saved.callback[0] !== "i") {
          throw new Error("timer callback");
        }
        const args = field("args");
        if (!(args instanceof Debugger.Object) || args.class !== "Array") throw new Error("timer arguments");
        const length = own(args, "length");
        if (length > limits.entries) throw new Error("too many entries");
        for (let i = 0; i < length; i++) saved.args.push(value(own(args, String(i))));
        list.push([id, saved]);
      }
      const next = own(clockObject, "next");
      if (!Number.isInteger(next) || next < 1) throw new Error("timer clock");
      // (by id, as the image lists them: a restored page's queue has each window's timers together,
      // put back window by window; `order` keeps the queue's order)
      list.sort((a, b) => a[0] - b[0]);
      return { timers: { next, list }, runtimeTasks, webTasks };
    }

    // The entries of the runtime's tables that a "nodes" rule names: [[name, [[node record, kind,
    // value]...]]...], kind "v" (a value: a primitive, or a page object's record) or "o" (a plain
    // object the runtime made, as [[name, primitive]...]), and only the node record for a set.
    const tablesDone = new Set();
    // (task b7da4) the "objects" tables, their entries pending until the walk saves their keys
    const objectTables = [];
    function captureTables(realm) {
      const rules = spec.runtime.rules;
      const { slots } = runtimeState(dbg, realm.global, realm.baseline.names, object => ids.has(object) || nodeIds.has(object),
        object => table.has(object));
      const out = [];
      // (a table the windows share is saved once, with the first window that reaches it: task 5da5c)
      const done = tablesDone;
      for (const [key, list] of slots) {
        const name = ruleKey(key);
        if (rules[name] !== "nodes" && rules[name] !== "objects" && rules[name] !== "list" && rules[name] !== "named" && rules[name] !== "data") continue;
        for (const slot of list) {
          const c = slot.value;
          // (a binding optimized out, which no closure reads)
          if (c === undefined || done.has(c) || (c !== null && typeof c === "object" && !(c instanceof Debugger.Object))) continue;
          if (!(c instanceof Debugger.Object) || !["WeakMap", "Map", "WeakSet", "Set"].includes(c.class)) {
            throw new Error("runtime table " + name);
          }
          done.add(c);
          const raw = c.unsafeDereference();
          const isMap = c.class === "Map" || c.class === "WeakMap";
          // (task b7da4) a weak table of an interface's objects: its entries are saved in the weak
          // fixpoint, for the keys the walk saved
          if (rules[name] === "objects") {
            if (c.class !== "WeakMap" && c.class !== "WeakSet") throw new Error("runtime table " + name);
            const result = [name, c.class, []];
            out.push(result);
            objectTables.push({ result, isMap, realm, pending: weakKeys(raw).map(k => [k, isMap ? WeakMap.prototype.get.call(raw, k) : undefined]) });
            continue;
          }
          // (task cdad1) a "list": a strong Set of the page's objects, each saved as a record, in order
          if (rules[name] === "list") {
            if (c.class !== "Set") throw new Error("runtime table " + name);
            const items = Array.from(Set.prototype.values.call(raw));
            if (items.length > limits.entries) throw new Error("too many entries");
            const entries = items.map(k => {
              const ref = value(debuggee(k));
              if (ref[0] !== "r") throw new Error("runtime table " + name + " value");
              return [ref[1]];
            });
            if (entries.length) out.push([name, c.class, entries]);
            continue;
          }
          // (task 9f3f1) a "data" table: a strong Map of plain objects of primitives by string, each
          // saved as [key, "d", [[name, primitive]...]] (bridge.js imageCache: the loaded images' sizes)
          if (rules[name] === "data") {
            if (c.class !== "Map") throw new Error("runtime table " + name);
            const keys = Array.from(Map.prototype.keys.call(raw));
            if (keys.length > limits.entries) throw new Error("too many entries");
            const entries = keys.map(k => {
              const v = tableValue(debuggee(Map.prototype.get.call(raw, k)), name, realm);
              if (typeof k !== "string" || k.length > limits.string || v[0] !== "o") throw new Error("runtime table " + name + " value");
              return [k, "d", v[1]];
            });
            if (entries.length) out.push([name, c.class, entries]);
            continue;
          }
          // (task cdad1) a "named" table: a strong Map of the page's objects by string
          if (rules[name] === "named") {
            if (c.class !== "Map") throw new Error("runtime table " + name);
            const keys = Array.from(Map.prototype.keys.call(raw));
            if (keys.length > limits.entries) throw new Error("too many entries");
            const entries = keys.map(k => {
              const ref = value(debuggee(Map.prototype.get.call(raw, k)));
              if (typeof k !== "string" || k.length > limits.string || ref[0] !== "r") throw new Error("runtime table " + name + " value");
              return [k, "n", ref[1]];
            });
            if (entries.length) out.push([name, c.class, entries]);
            continue;
          }
          const keys = c.class === "Map" ? Array.from(Map.prototype.keys.call(raw)) :
            c.class === "Set" ? Array.from(Set.prototype.values.call(raw)) : weakKeys(raw);
          if (keys.length > limits.entries) throw new Error("too many entries");
          const entries = keys.map(k => {
            const dk = debuggee(k);
            if (!(dk instanceof Debugger.Object) || !nodeIds.has(dk)) throw new Error("runtime table " + name + " keyed by other than a node");
            const ref = reference(dk)[1];
            if (!isMap) return [ref];
            const v = debuggee(c.class === "Map" ? Map.prototype.get.call(raw, k) : WeakMap.prototype.get.call(raw, k));
            return [ref].concat(tableValue(v, name, realm));
          });
          // (an empty table needs nothing from the loader, which then skips its runtime walk)
          if (entries.length) out.push([name, c.class, entries]);
        }
      }
      return out;
    }
    // A runtime table's value: ["v", value] for a primitive or a page object (saved as a record), or
    // ["o", [[name, primitive]...]] for a plain object the runtime made for the entry. An "objects"
    // table's plain object (`objects`) may also hold objects, saved as records (a DOMQuad's points).
    function tableValue(v, name, realm, objects = false) {
      if (!(v instanceof Debugger.Object)) return ["v", value(v)];
      const plain = v.class === "Object" && !v.isProxy && !nodeIds.has(v) && !ids.has(v) && brandOf(v) === undefined &&
        v.proto === own(own(realm.global, "Object"), "prototype") && v.getOwnPropertySymbols().length === 0;
      if (!plain) return ["v", reference(v)];
      return ["o", v.getOwnPropertyNames().map(key => {
        const desc = v.getOwnPropertyDescriptor(key);
        if (!("value" in desc) || (desc.value instanceof Debugger.Object && !objects)) throw new Error("runtime table " + name + " value");
        if (key.length > limits.name) throw new Error("property name too long");
        return [key, value(desc.value)];
      })];
    }

    // A handler table entry: [target, [[name, kind, payload]...]], kind "v" (a function or object,
    // or null: a null stops the lookup of an attribute no hook saw, so it is state) or "raw" ([body,
    // element node record]: a content attribute's handler not compiled yet).
    function handlerEntry(target, entries) {
      const table = debuggee(entries);
      if (!(table instanceof Debugger.Object) || table.class !== "Object" || table.proto !== null ||
          table.getOwnPropertySymbols().length) {
        throw new Error("runtime handler table");
      }
      const names = table.getOwnPropertyNames();
      if (names.length > limits.properties) throw new Error("too many properties");
      return [target, names.map(name => {
        const desc = table.getOwnPropertyDescriptor(name);
        if (!("value" in desc) || !name.startsWith("on") || name.length > limits.name) throw new Error("runtime handler table");
        const v = desc.value;
        if (v instanceof Debugger.Object && WeakSet.prototype.has.call(rawHandlersRaw, v.unsafeDereference())) {
          const body = own(v, "body"), element = own(v, "element");
          const text = value(body);
          if (text[0] !== "s" || !(element instanceof Debugger.Object)) throw new Error("raw event handler");
          return [name, "raw", [text[1], nodeField(element.unsafeDereference(), "raw handler element")]];
        }
        return [name, "v", value(v)];
      })];
    }

    // A reflector's record: its node ID, whether it is a legacy (proxy) one and preserved by the
    // wrapper cache, and its expandos and prototype (a legacy one's are on its target). A document's
    // DOMImplementation and the node's listener list come with it.
    function nodeRecord(id, reflector) {
      const native = nativeOf(reflector);
      if (!native || native.kind !== "node" || native.node !== id) throw new Error("node reflector " + id);
      const result = { type: types.node, node: id, legacy: native.legacy, preserved: native.preserved };
      const index = add(result);
      ids.set(reflector, index);
      const holder = native.legacy ? global.makeDebuggeeValue(native.target) : reflector;
      Object.assign(result, common(holder, types.node, native));
      if (native.listeners) listRecord(["r", index], native);
      if (native.implementation) reference(global.makeDebuggeeValue(native.implementation));
      return index;
    }
    for (const id of spec.preserved) {
      const reflector = reflectors.get(id);
      if (!reflector) throw new Error("preserved node " + id + " without a reflector");
      // (task 750b8: one an earlier node's walk reached is saved already)
      if (!ids.has(reflector)) nodeRecord(id, reflector);
    }
    // The Attrs the Attr cache keeps, and the DOMImplementations of live documents.
    for (let i = 0, n = own(preservedAttrs, "length"); i < n; i++) reference(own(preservedAttrs, String(i)));
    for (const [reflector] of nodeIds) {
      if (!ids.has(reflector) && (nativeOf(reflector) || {}).implementation) reference(reflector);
    }
    // The page registry's custom element definitions (task e39c6), in order, and the elements that have
    // one (node IDs: an element's reflector may not exist). A constructor written as a class, or
    // callbacks written as methods, are refused by the walk (task a6bb2).
    const ceState = customElementState();
    // (task 06b7b) the whenDefined promises waiting: the loader asks whenDefined for them again
    const whenDefined = Array.from(ceState.promises, pair => {
      const [name, promise] = Array.from(pair);
      if (typeof name !== "string" || name.length > limits.name) throw new Error("whenDefined promise");
      const ref = value(debuggee(promise));
      if (ref[0] !== "r" || records[ref[1]].type !== types.promise || !records[ref[1]].pending ||
          !pendingPromises.get(ref[1]).byDefault || promiseOrigins.has(ref[1])) {
        throw new Error("whenDefined promise");
      }
      records[ref[1]].made = "whenDefined";
      promiseOrigins.set(ref[1], [null, "whenDefined"]);
      return [name, ref[1]];
    });
    const customElements = {
      definitions: Array.from(ceState.definitions, d => {
        const [name, constructor, ...rest] = Array.from(d);
        const observed = Array.from(rest[5]);
        if (typeof name !== "string" || name.length > limits.name || observed.length > limits.entries ||
            observed.some(n => typeof n !== "string" || n.length > limits.name)) {
          throw new Error("custom element definition");
        }
        return [name, value(debuggee(constructor))].concat(rest.slice(0, 5).map(cb => value(debuggee(cb))), [observed], rest.slice(6, 9), rest.slice(9).map(cb => value(debuggee(cb))));
      }),
      elements: Array.from(ceState.elements, e => {
        const [node, index, ...key] = Array.from(e);
        if (index >= ceState.definitions.length) throw new Error("custom element of another registry");
        if (key.length && key[0].length > limits.name) return [node, index];
        return [node, index, ...key];
      }),
      keyed: Array.from(ceState.keyed, e => Array.from(e)).filter(e => e[1].length <= limits.name),
      whenDefined,
    };
    if (customElements.elements.length > limits.entries || customElements.keyed.length > limits.entries) throw new Error("too many entries");
    // The window's live blob: URLs (task e39c6): the process table's entries this window made.
    const blobURLs = Array.from(blobURLState(), entry => {
      // (a File's name and lastModified, none for a Blob)
      const [url, bytes, type, origin, ...file] = Array.from(entry);
      const view = Array.from(bytes);
      if (view.length > limits.buffer || url.length > limits.string || type.length > limits.name || origin.length > limits.name ||
          (file.length && file[0].length > limits.name)) {
        throw new Error("blob URL too large");
      }
      return [url, view, type, origin, ...file];
    });
    if (blobURLs.length > limits.entries) throw new Error("too many entries");
    // The mutation observers the runtime holds (they observe a node), which the page may not reach.
    for (const observer of Array.from(mutationObservers())) reference(debuggee(observer));
    // (task 80601) The ResizeObservers and IntersectionObservers each window's document registered, in
    // its order (the refresh tick runs them in it): the runtime holds them while they observe, so the
    // page may not reach them. [[realm, [record...]]...]; their states are in "objects" tables.
    const resizeObservers = [], intersectionObservers = [], mediaQueries = [];
    if (!spec.worker) {
      for (const realm of realms) {
        const resize = registeredObservers(realm, "resizeObservers", "notify", "resizeDocObservers");
        if (resize.length) resizeObservers.push([realm.index, resize]);
        const intersection = registeredObservers(realm, "intersectionObservers", "update", "intersectionDocObservers");
        if (intersection.length) intersectionObservers.push([realm.index, intersection]);
        // (task 40d2c) the media query lists with a `change` listener, which it holds in the same way
        const queries = watchedMediaQueries(realm);
        if (queries.length) mediaQueries.push([realm.index, queries]);
      }
    }
    // (task 7858b) The animations in effect (prelude.js's animations, a Set the windows share), in its
    // order, which is getAnimations' and the composite order: the runtime holds them while they are
    // in effect (running, paused, or finished and filling forwards), so the page may not reach them.
    const animations = [];
    if (!spec.worker) {
      const mrt = own(global, "__mrt");
      const shared = mrt instanceof Debugger.Object ? own(mrt, "shared") : undefined;
      const set = shared instanceof Debugger.Object ? own(shared, "animations") : undefined;
      if (set !== undefined) {
        if (!(set instanceof Debugger.Object) || set.class !== "Set") throw new Error("runtime animations");
        const members = Array.from(Set.prototype.values.call(set.unsafeDereference()), debuggee);
        if (members.length > limits.entries) throw new Error("too many entries");
        for (const animation of members) {
          const r = animation instanceof Debugger.Object ? reference(animation) : null;
          if (!r || r[0] !== "r" || records[r[1]].type !== types.object) throw new Error("runtime animation");
          animations.push(r[1]);
        }
      }
    }
    // The live ports (task 5da5c), which the runtime's registry keeps whether the page holds them or not
    // (their listeners and queued messages are the page's); none may wait on a port on its way or
    // belong to another runtime or a worker.
    // (task 355af) where the ports are (the page's hub: in a worker or here), and the ports a worker
    // sent out to the hub, so that messages keep going where they went
    let portRoutes = [];
    let portsOut = [];
    // (task 64af4) the ports whose other end is in another runtime
    let remotePorts = [];
    if (portHooks.busy) {
      const busy = portHooks.busy();
      if (busy) throw new Error(busy + " (task " + tasks.frames + ")");
      for (const port of Array.from(portHooks.live())) reference(debuggee(port));
      const name = id => typeof id === "string" && id.length > 0 && id.length <= limits.name;
      portRoutes = portHooks.routes ? Array.from(portHooks.routes(), pair => Array.from(pair)) : [];
      portsOut = portHooks.shippedOut ? Array.from(portHooks.shippedOut()) : [];
      remotePorts = portHooks.remote ? Array.from(portHooks.remote()) : [];
      if (remotePorts.length > limits.entries || !remotePorts.every(name)) throw new Error("ports of another runtime");
      if (portRoutes.length > limits.entries || portsOut.length > limits.entries ||
          !portRoutes.every(([id, where]) => name(id) && (where === "page" || Number.isSafeInteger(where))) || !portsOut.every(name)) {
        throw new Error("port routes");
      }
    }
    // (task 64af4) every live cross-origin view, held by the page or only by the runtime's tables:
    // the census counts each, and the loader makes each again
    if (liveViewsRaw) for (const view of Array.from(liveViewsRaw())) reference(debuggee(view));
    // Even a handle the page dropped can still have listeners on its owning window's live table.
    for (const realm of realms) {
      if (serviceHook(realm, "checkpointWebGLActive")?.()) throw new Error("live WebGL context");
      if (serviceHook(realm, "checkpointMediaActive")?.()) throw new Error("active viewer media link");
      const databases = serviceHook(realm, "checkpointDatabases");
      if (databases) {
        const live = databases();
        if (live === null) throw new Error("active IndexedDB transaction or request");
        for (const db of Array.from(live)) reference(realm.global.makeDebuggeeValue(db));
      }
      const sockets = serviceHook(realm, "checkpointLiveSockets");
      if (sockets) for (const ws of Array.from(sockets())) reference(realm.global.makeDebuggeeValue(ws));
    }
    // (task 64af4) each window's frames whose documents run in other runtimes, [the driver's id, the
    // frame element, its size and whether it prefers dark, the window's realm], and every proxy of such a window it made
    const remoteFrames = [];
    for (const realm of realms) {
      const hooks = realm.remote;
      if (!hooks.frames) continue;
      const state = hooks.frames();
      if (state === null) throw new Error("frame of another runtime still loading (task 64af4)");
      for (const entry of Array.from(state)) {
        const [id, el, size] = Array.from(entry);
        const ref = value(debuggee(el));
        const [w, h, dark] = Array.from(size);
        if (!Number.isSafeInteger(id) || id < 0 || ref[0] !== "r" || !Number.isFinite(w) || !Number.isFinite(h) || typeof dark !== "boolean") throw new Error("frame of another runtime");
        remoteFrames.push([id, ref, [w, h, dark], realm.index]);
      }
      for (const target of Array.from(hooks.targets())) {
        const proxy = hooks.window(target);
        reference(debuggee(proxy));
        // (task 7f4cfbed) windows with one embedder share its proxy, which one of them made. Each has a
        // Location of its own for it, a proxy that is made again with the window's access
        if (checkpointRealmOf(proxy) !== realm.index) counted("Proxy");
      }
    }
    // (task 64af4) the root windows this runtime runs for embedders in other runtimes: [the driver's
    // frame id, the window's realm, its requests' context]
    const rootWindows = [];
    const rootHook = realms[0].remote.roots;
    if (rootHook) {
      for (const entry of Array.from(rootHook())) {
        const [frame, win, context] = Array.from(entry);
        const realm = checkpointRealmOf(win);
        if (!Number.isSafeInteger(frame) || frame < 0 || realm < 1 || !realms[realm] || typeof context !== "string" || context.length > limits.name) {
          throw new Error("root window");
        }
        rootWindows.push([frame, realm, context]);
      }
    }
    // Each window's roots (task 5da5c: the frames' too): its listeners, the globals and global lexical
    // bindings its page added, and its runtime's tables keyed by nodes.
    for (const realm of realms) {
      const { global, baseline } = realm;
      // The window's listeners: the only symbol-keyed global the page may add is their holder.
      const windowNative = nativeOf(global);
      if (!windowNative || windowNative.kind !== "window" || windowNative.realm !== realm.index) throw new Error("window not found");
      const windowSymbols = global.getOwnPropertySymbols();
      if (windowSymbols.length !== baseline.symbols + (windowNative.listeners ? 1 : 0) ||
          (windowNative.listeners && !windowSymbols.includes(windowNative.listenersKey))) {
        throw new Error("symbol-keyed global");
      }
      if (windowNative.listeners) listRecord(windowValue(realm.index), windowNative);
      // (a window's index properties, window[i] for its frames: the global's resolve hook makes them on
      // first use, a native getter each, task 5da5c)
      const frameIndex = name => {
        if (!/^(0|[1-9][0-9]*)$/.test(name)) return false;
        const desc = global.getOwnPropertyDescriptor(name);
        return desc.get instanceof Debugger.Object && !desc.get.script && desc.get.name === "get" && desc.set === undefined &&
          desc.enumerable;
      };
      realm.globals = realm.added.filter(name => !realm.late.includes(name) && !frameIndex(name)).map(name => {
        if (name.length > limits.name) throw new Error("global name too long");
        const desc = global.getOwnPropertyDescriptor(name);
        const flags = (desc.writable ? 1 : 0) | (desc.enumerable ? 2 : 0) | (desc.configurable ? 4 : 0);
        if ("value" in desc) return [name, "d", value(desc.value), flags];
        return [name, "a", value(desc.get), value(desc.set), flags];
      });
      realm.builtins = builtinChanges(realm);
      const lexicalEnv = global.asEnvironment();
      const baselineLexicals = new Set(baseline.lexicals);
      realm.lexicals = lexicalEnv.names().filter(name => !baselineLexicals.has(name)).map(name => {
        if (!identifier.test(name) || name.startsWith("$mrtCheckpoint")) throw later("binding name " + name);
        const bound = lexicalEnv.getVariable(name);
        // (task 602f2) one not initialized yet (a script threw before its declaration): declared again
        // by a script that throws first
        if (bound && typeof bound === "object" && !(bound instanceof Debugger.Object)) {
          if (!bound.uninitialized) throw later("binding " + name);
          return [name, null, "uninitialized"];
        }
        const constant = isConst(lexicalEnv, name, bound);
        if (constant === null) throw later("binding " + name);
        return constant ? [name, value(bound), true] : [name, value(bound)];
      });
      // The runtime's tables keyed by nodes (rule "nodes": form control state, element scroll offsets,
      // the sheet objects of <style> and <link> elements): each entry with its node's record and its
      // value, a primitive, a page object's record or a plain runtime object's properties. Saved before
      // the weak fixpoint, since a value may be a page object a weak entry is keyed by.
      realm.tables = captureTables(realm);
    }
    const { globals, lexicals, tables } = realms[0];

    // (task 15e1b) A window's changed built-ins (bootstrapOf's `changed` and `windowChanged`) as the
    // graph's `builtins`: {path, props, proto, extensible, types} for each changed object, `props` all
    // its own properties as a global's are saved ([key, "d", value, flags] or [key, "a", get, set,
    // flags], a symbol key as a symbol value), which the loader makes the object's own properties (`types`: one
    // whose primitives the baseline compared by type, whose primitive values the fresh window keeps);
    // and {path: ["%Window%"], props, deleted} for the window's changed and deleted seed properties.
    // The values are roots: a page function put on a built-in is walked as any other. A property keyed
    // by a unique symbol of the runtime's (one the baseline's store holds) is left as the fresh
    // window has it: the page has no other way to that symbol than the runtime's.
    function builtinChanges(realm) {
      const prop = (object, key) => {
        const desc = object.getOwnPropertyDescriptor(key);
        const flags = (desc.writable ? 1 : 0) | (desc.enumerable ? 2 : 0) | (desc.configurable ? 4 : 0);
        if (typeof key === "string" && key.length > limits.name) throw new Error("built-in property name too long");
        const saved = typeof key === "symbol" ? symbolValue(key) : key;
        if ("value" in desc) return [saved, "d", value(desc.value), flags];
        return [saved, "a", value(desc.get), value(desc.set), flags];
      };
      const out = realm.changed.map(({ object, path, typesOnly }) => {
        const props = object.getOwnPropertyNames().concat(object.getOwnPropertySymbols().filter(key => !realm.symbols.includes(key)))
          .map(key => prop(object, key));
        const change = { path, props, proto: value(object.proto), extensible: object.isExtensible() };
        if (typesOnly) change.types = true;
        return change;
      });
      if (realm.windowChanged.length) {
        const present = realm.windowChanged.filter(name => realm.global.getOwnPropertyDescriptor(name));
        out.push({ path: ["%Window%"], props: present.map(name => prop(realm.global, name)),
          deleted: realm.windowChanged.filter(name => !present.includes(name)) });
      }
      if (out.length > limits.entries) throw new Error("too many changed built-ins");
      return out;
    }
    // (task 1db3e) the modules, whose exports are roots
    const modules = captureModules();
    const { timers, runtimeTasks, webTasks } = captureTimers();
    // The event handler table (task 994bc): prelude.js's eventHandlers, by target, a null-prototype
    // object of handler name -> value, found through __mrt.handlerGet's scope. A node's and the
    // window's entries are saved now, another target's (an EventTarget) when the walk reaches it.
    const handlerScope = (() => {
      const mrt = own(global, "__mrt");
      const get = mrt instanceof Debugger.Object ? own(mrt, "handlerGet") : undefined;
      return get instanceof Debugger.Object && get.environment;
    })();
    const handlerTable = handlerScope && handlerScope.find("eventHandlers");
    const rawTable = handlerScope && handlerScope.find("rawHandlers");
    if (!handlerTable || !rawTable) throw new Error("runtime event handlers not found");
    const handlersRaw = handlerTable.getVariable("eventHandlers").unsafeDereference();
    const rawHandlersRaw = rawTable.getVariable("rawHandlers").unsafeDereference();
    const handlers = [];
    const pendingHandlers = [];
    for (const key of weakKeys(handlersRaw)) {
      const target = debuggee(key);
      const entries = WeakMap.prototype.get.call(handlersRaw, key);
      if (!(target instanceof Debugger.Object)) throw new Error("runtime handler table key");
      const windowRealm = realmByGlobal.has(target) ? realmByGlobal.get(target).index :
        (target.class === "Window" || target.class === "Proxy") && (nativeOf(target) || {}).kind === "window" ? nativeOf(target).realm : -1;
      if (nodeIds.has(target)) handlers.push(handlerEntry(reference(target), entries));
      else if (windowRealm >= 0) {
        handlers.push(handlerEntry(windowValue(windowRealm), entries));
      } else {
        pendingHandlers.push([target, entries]);
      }
    }
    // The window's Selection (task 67c73): its slots as the page's calls left them, values whose
    // objects (its nodes, its range) are saved as records.
    for (const realm of realms) {
      realm.selectionState = null;
      if (!realm.selection) continue;
      const native = nativeOf(realm.selection);
      if (!native || native.kind !== "selection") throw new Error("selection");
      const field = v => value(debuggee(v));
      realm.selectionState = { type: field(native.type), text: field(native.text), anchor: field(native.anchor),
        anchorOffset: field(native.anchorOffset), focus: field(native.focus), focusOffset: field(native.focusOffset),
        range: field(native.range) };
    }
    const selection = realms[0].selectionState;
    const session = Array.from(sessionStorageState(), ([origin, items]) => {
      if (origin.length > limits.name) throw new Error("origin too long");
      if (items.length > limits.entries) throw new Error("too many sessionStorage items");
      return [origin, Array.from(items, ([k, v]) => [value(k)[1], value(v)[1]])];
    });
    // Each window's session history (task 0f663), through its bridge.js's historyState: the document's
    // URL, the entries (URL, the state's encoding or null, the scroll offset saved when it was left,
    // whether it is another document's, whether script made or changed it, and what the Navigation API
    // shows of it, each null when it has none: key, id, the navigation state's encoding; and what a frame's earlier
    // document is loaded again from, or null: task b7b43553), the current index and scrollRestoration, and `made`: null, or
    // the object made of the current state (task 3902e96d), a value because the page may hold it
    // (history.state) or have changed it. null when the window
    // has no bridge or its entries were never made (its URL is then the one the bridge loaded at).
    for (const realm of realms) {
      realm.history = null;
      const mrt = own(realm.global, "__mrt");
      const hook = mrt instanceof Debugger.Object ? own(mrt, "historyState") : undefined;
      if (!(hook instanceof Debugger.Object && hook.callable && hook.script && isRuntimeScript(hook.script))) continue;
      const pair = debuggee(hook.unsafeDereference()());
      const url = own(pair, "0"), state = own(pair, "1");
      const entries = own(state, "entries");
      if (entries === null) continue;
      const index = own(state, "index"), scrollRestoration = own(state, "scrollRestoration");
      const length = entries instanceof Debugger.Object && entries.class === "Array" ? own(entries, "length") : -1;
      if (typeof url !== "string" || url.length > limits.string || !(length >= 1 && length <= limits.entries) ||
          !Number.isSafeInteger(index) || index < 0 || index >= length || (scrollRestoration !== "auto" && scrollRestoration !== "manual")) {
        throw new Error("session history");
      }
      const list = [];
      for (let i = 0; i < length; i++) {
        const entry = own(entries, String(i));
        const href = entry instanceof Debugger.Object ? own(entry, "url") : undefined;
        if (typeof href !== "string" || href.length > limits.string) throw new Error("session history entry");
        const scroll = own(entry, "scroll");
        const offsets = scroll instanceof Debugger.Object ? [own(scroll, "0"), own(scroll, "1")] : null;
        if (offsets && !offsets.every(Number.isFinite)) throw new Error("session history entry");
        const encoded = own(entry, "state");
        if (encoded !== null && !(typeof encoded === "string" && encoded.length <= limits.string)) throw new Error("session history state");
        const shown = ["key", "id", "nav", "doc"].map(name => own(entry, name) ?? null);
        if (!shown.every(v => v === null || (typeof v === "string" && v.length <= limits.string))) throw new Error("session history entry");
        list.push([href, encoded, offsets, own(entry, "other") === true, own(entry, "rewritten") === true, ...shown]);
      }
      // (a frame window keeps its entries when its document changes: its current entry is then
      // another document's URL, which no restore can give it)
      if (list[index][0] !== url || list[index][3]) throw new Error("session history of an earlier document of a frame window");
      const made = own(state, "made");
      realm.history = { url, index, scrollRestoration, entries: list, made: made instanceof Debugger.Object ? value(own(made, "state")) : null };
    }
    // (task 9f3f1) Each window's focused element (a node record, or null after a blur) and its
    // number, through its bridge.js's focusState; null when nothing moved the focus
    for (const realm of realms) {
      realm.focus = null;
      const mrt = own(realm.global, "__mrt");
      const hook = mrt instanceof Debugger.Object ? own(mrt, "focusState") : undefined;
      if (!(hook instanceof Debugger.Object && hook.callable && hook.script && isRuntimeScript(hook.script))) continue;
      const pair = debuggee(hook.unsafeDereference()());
      const el = own(pair, "0"), seq = own(pair, "1");
      if (!Number.isSafeInteger(seq) || seq < 0 || (el !== null && !(el instanceof Debugger.Object && nodeIds.has(el)))) throw new Error("focused element");
      if (seq === 0 && el === null) continue;
      realm.focus = [value(el), seq];
    }
    // (task 750b8) The pending promises with the engine's resolving functions that no saved reaction
    // makes yet (a `then`'s result whose promise the walk did not reach): their parents, the pending
    // promises of the heap with a reaction making one, saved (reference), which gives each its
    // origin. True when one was found. A heap search, done only when such a promise is left. A
    // promise whose parent the heap no longer has (collected: nothing reached it) is settled by
    // nothing, and is made pending for good (searchedOrphans).
    let promiseSearches = 0;
    const searchedOrphans = new Set();
    function findPromiseParents() {
      const orphans = new Set();
      for (const [id, flags] of pendingPromises) {
        if (flags.byDefault && !flags.async && !promiseOrigins.has(id) && !webTaskPromises.has(id)) orphans.add(id);
      }
      if (!orphans.size || promiseSearches++ > limits.entries) return false;
      const objects = new Map();
      for (const [object, id] of ids) if (orphans.has(id)) objects.set(object, id);
      let found = false, combinators = false;
      for (const candidate of dbg.findObjects({ class: "Promise" })) {
        if (ids.has(candidate) || candidate.promiseState !== "pending") continue;
        const reactions = candidate.getPromiseReactions();
        const makes = reactions.some(r => r instanceof Debugger.Object ? objects.has(r) :
          !(r instanceof Debugger.Frame) && r.result instanceof Debugger.Object && objects.has(r.result));
        // (a reaction the engine made, Promise.all's, race's or finally's, whose functions keep the
        // promise they settle where the Debugger does not show it)
        const native = h => h instanceof Debugger.Object && h.callable && !h.script && !h.isBoundFunction && !h.isProxy &&
          !resolvingFunction(h.unsafeDereference());
        if (reactions.some(r => !(r instanceof Debugger.Object) && !(r instanceof Debugger.Frame) && (native(r.resolve) || native(r.reject)))) {
          combinators = true;
        }
        if (!makes) continue;
        reference(candidate);
        found = true;
      }
      if (found) return true;
      // None made by a reaction left: each is settled by nothing only if no promise the walk did not
      // reach has a reaction the engine made, and no resolving function of it is left in the heap
      // (one the page or a runtime holds, which a thenable's `then` was given).
      if (combinators) throw new Error("pending Promise settled outside the page: a Promise.all, race or finally of a promise not saved (task " + tasks.runtime + ")");
      for (const fn of dbg.findObjects({ class: "Function" })) {
        if (fn.script || ids.has(fn)) continue;
        const state = resolvingFunction(fn.unsafeDereference());
        if (state && state[1] !== null && orphans.has(ids.get(debuggee(state[1])))) {
          throw new Error("pending Promise settled outside the page: a resolving function not saved (task " + tasks.runtime + ")");
        }
      }
      for (const id of orphans) searchedOrphans.add(id);
      return false;
    }
    // Weak entries and handler table entries whose key the walk reached, until no entry adds a key.
    for (let progress = true; progress;) {
      progress = resolveMembers();
      for (let i = 0; i < pendingHandlers.length; i++) {
        const [target, entries] = pendingHandlers[i];
        if (!ids.has(target)) continue;
        pendingHandlers.splice(i--, 1);
        handlers.push(handlerEntry(["r", ids.get(target)], entries));
        progress = true;
      }
      // (task b7da4) an "objects" table's entries whose key the walk saved
      for (const t of objectTables) {
        t.pending = t.pending.filter(([key, v]) => {
          const k = debuggee(key);
          if (!(k instanceof Debugger.Object) || !ids.has(k)) return true;
          const ref = reference(k);
          if (ref[0] !== "r") throw new Error("runtime table " + t.result[0] + " keyed by a built-in");
          t.result[2].push(t.isMap ? [ref[1]].concat(tableValue(debuggee(v), t.result[0], t.realm, true)) : [ref[1]]);
          progress = true;
          return false;
        });
      }
      for (const collection of weak) {
        collection.pending = collection.pending.filter(([key, v]) => {
          // (a symbol key is reached when the walk saved it, or is well-known)
          if (typeof key === "symbol" ? !symbolIds.has(key) && !wellKnown.has(key) : !ids.has(key) && !table.has(key)) return true;
          const k = typeof key === "symbol" ? symbolValue(key) : reference(key);
          collection.result.entries.push(collection.isMap ? [k, value(debuggee(v))] : k);
          progress = true;
          return false;
        });
      }
      // (task ad7a0) once nothing else resolves them, the members whose class the page no longer
      // holds: their class made again from its text (whose scope may reach more of the page). One
      // using `super` is a member taken out of its class, whose `super` would then name another object.
      // (task 750b8) once nothing else adds a record, the promises whose `then` made a pending
      // promise the walk saved and which the walk did not reach: found in the heap and saved, so the
      // promise is made again by their reaction. One a runtime slot can settle is refused by the
      // runtime check (savedPending); one whose promise is gone stays pending for good, as it would.
      if (!progress) progress = findPromiseParents();
      if (!progress && pendingMembers.length) {
        for (const [id, object] of pendingMembers.splice(0)) {
          // (refused for good: its home object is a prototype the class makes again)
          if (/\bsuper\b/.test(Function.prototype.toString.call(object.unsafeDereference()))) {
            throw new Error("method using super taken out of its class");
          }
          Object.assign(records[id], phantomClass(object));
        }
        progress = true;
      }
    }

    // (an "objects" table none of whose keys the page holds needs nothing from the loader)
    for (const t of objectTables) {
      if (t.result[2].length) continue;
      const list = t.realm.tables;
      list.splice(list.indexOf(t.result), 1);
    }
    for (const t of objectTables) if (t.result[2].length > limits.entries) throw new Error("too many entries");

    // (task ad7a0) a proxy whose revoke function is saved is made revocable
    for (const record of records) {
      if (!record || record.type !== types.revoke || record.proxy === null) continue;
      const proxy = records[record.proxy];
      if (proxy.type !== types.proxy || proxy.target === null || proxy.revocable) throw later("revoke function");
      proxy.revocable = true;
    }

    // (task a6bb2) a home object is made as the object literal of its methods: a plain object no class
    // made, whose methods share one scope
    const homes = new Map();
    for (const record of records) {
      if (record && record.type === types.class && record.prototype !== null && records[record.prototype].type !== types.object) {
        throw later("class prototype");
      }
      if (!record || record.type !== types.function || record.home === undefined) continue;
      const home = records[record.home];
      if (home.type !== types.object || home.brand || home.port || home.channel || records.some(r => r && r.type === types.class && r.prototype === record.home)) {
        // (refused for good, task ad7a0: an object literal makes only plain objects; this home was
        // changed into something the loader cannot make as one)
        throw new Error("method using super whose home object is no plain object");
      }
      const first = homes.get(record.home);
      if (!first) homes.set(record.home, { record, keys: new Set([record.method.join(" ")]) });
      else {
        const clash = record.method[0] === "init" ? ["init", "get", "set"] : ["init", record.method[0]];
        if (first.record.env !== record.env || first.record.strict !== record.strict || (first.record.realm || 0) !== (record.realm || 0) ||
            clash.some(kind => first.keys.has(kind + " " + record.method[1]))) {
          // (refused for good, task ad7a0: no one object literal makes such methods)
          throw new Error("methods using super of one object made in different scopes");
        }
        first.keys.add(record.method.join(" "));
      }
    }
    // (after a GC: a target the page does not reach is the runtime's, and its handlers would be lost)
    for (const [target, entries] of pendingHandlers) {
      const table = debuggee(entries);
      if (table.getOwnPropertyNames().some(name => (table.getOwnPropertyDescriptor(name) || {}).value instanceof Debugger.Object)) {
        throw new Error("event handler of a runtime object " + target.class + " (task " + tasks.runtime + ")");
      }
    }
    // Each signal's followers (task e39c6), in order: a listener's as [its list's record, the entry's
    // id], which must be an entry added with this signal; any other is a runtime closure (the
    // scheduler's, Web Locks') the loader cannot make again.
    let followed = 0;
    for (const [self, saved, followers] of signalRecords) {
      for (const follower of Array.from(followers)) {
        const [listObject, id] = Array.from(follower);
        // (task 80601: a saved postTask task's abort algorithm, which the loader makes again with it)
        if (listObject === "other" && webTaskFollowers.has(debuggee(id))) continue;
        if (listObject === "other") throw new Error("abort algorithm of a runtime object (task " + tasks.runtime + ")");
        const list = listIndex.get(debuggee(listObject));
        if (list === undefined) throw new Error("abort follower of a listener list the walk did not reach");
        if (entrySignals.get(list + ":" + id) !== self) throw new Error("abort follower of another signal's listener");
        saved.push([list, id]);
        followed++;
      }
    }
    if (followed !== entrySignals.size) throw new Error("listener signal without its follower");
    // The order the observers were made in (delivery follows it): their records' IDs, sorted.
    const observers = observerOrder.sort((a, b) => a[1] - b[1]).map(([id]) => id);
    // (task a6bb2) The loader makes proxies, bound functions and promises before the native objects,
    // when what they take is a JS object, a node or another of them.
    const early = new Set([types.object, types.array, types.node, types.buffer, types.map, types.set, types.weakmap,
      types.weakset, types.blob, types.symbol, types.date, types.regexp, types.error, types.wrapper, types.typed,
      types.dataView, types.function, types.proxy, types.bound, types.promise, types.class, types.member, types.step]);
    // (task ad7a0) a settled promise's value the loader makes with methods, which could be a thenable
    // then: a class, a home object, an instance its classes construct (refused for good: making the
    // promise later would let the page's properties' getters and `then` run)
    for (const record of records) {
      if (record.type !== types.promise || record.rejected || record.value[0] !== "r") continue;
      const made = records[record.value[1]];
      if (made.type === types.class || made.stamp || homes.has(record.value[1])) {
        throw new Error("Promise fulfilled with a class or an object the loader makes with its methods");
      }
    }
    // (task 602f2) One that takes a native object, or another such one, is made after every native
    // object (restore.js `deferred`, which computes the same set). A native object, or other state the
    // loader makes before them, must then not take it (refused for good: the loader makes those in one
    // pass each, before these).
    const laterTypes = new Set([types.proxy, types.bound, types.promise, types.revoke, types.resolver, types.step]);
    // What each of those takes when the loader makes it; deferred when that is a record of no early or
    // later type, or a deferred one. A pending promise and the promises its reactions make are made
    // together, with those reactions' handlers.
    const parentOf = id => promiseOrigins.has(id) && promiseOrigins.get(id)[0] !== null ? [["r", promiseOrigins.get(id)[0]]] : [];
    const taken = (record, id) => record.type === types.proxy ? [record.target, record.handler] :
      record.type === types.bound ? [record.target, record.this, ...record.args] :
      record.type === types.promise && !record.pending ? [record.value] :
      record.type === types.promise ? record.reactions.flatMap(r => [r[1], r[2], r[3] === null ? null : ["r", r[3]]]).concat(parentOf(id)) :
      record.type === types.resolver && record.promise !== null ? [["r", record.promise]] :
      record.type === types.revoke && record.proxy !== null ? [["r", record.proxy]] : [];
    const deferred = new Set();
    for (let changed = true; changed;) {
      changed = false;
      records.forEach((record, id) => {
        if (deferred.has(id) || !laterTypes.has(record.type)) return;
        if (taken(record, id).some(v => v && v[0] === "r" &&
            (deferred.has(v[1]) || (!early.has(records[v[1]].type) && !laterTypes.has(records[v[1]].type))))) {
          deferred.add(id);
          changed = true;
        }
      });
    }
    if (deferred.size) {
      const after = new Set([types.listener]);
      const takes = (v, depth) => {
        if (depth > 64 || v === null || typeof v !== "object") return false;
        if (Array.isArray(v) && v.length === 2 && v[0] === "r" && deferred.has(v[1])) return true;
        return Object.values(v).some(item => takes(item, depth + 1));
      };
      records.forEach(record => {
        if (early.has(record.type) || laterTypes.has(record.type) || after.has(record.type)) return;
        for (const [key, field] of Object.entries(record)) {
          if (key === "props" || key === "proto" || key === "realm") continue;
          // (a native record's field may also be a bare record ID: taken as one, conservatively)
          if ((typeof field === "number" && deferred.has(field)) || takes(field, 0)) {
            throw new Error("native object holding a Proxy, bound function or Promise that holds a native object");
          }
        }
      });
    }
    // (task a6bb2) A scope with const bindings, or since task ad7a0 one not initialized yet, is made
    // again as a generator, whose own `arguments` an arrow function in it would see (refused for good:
    // such an arrow is outside any function, where `arguments` is only a global's name).
    for (const [id, source] of argumentArrows) {
      for (let e = records[id].env; e !== null; e = records[e].parent) {
        if (records[e].bindings.some(binding => binding.length === 3)) {
          throw new Error("arrow function naming arguments in a scope with const or uninitialized bindings");
        }
      }
    }
    if (strings > limits.strings) throw new Error("too much string data");
    // (task 06b7b) How each pending promise is made. One a reaction settles is made by it; the result
    // of a `then` has the engine's resolving functions (a Promise subclass's would have its own). One
    // with the engine's resolving functions that no saved reaction settles is settled by the runtime's
    // native code (a fetch, a stream) or by a promise the walk did not reach. A live resolving
    // function's promise is one `new Promise` made.
    for (const [id, flags] of pendingPromises) {
      const origin = promiseOrigins.get(id);
      if (origin && origin[1] === "whenDefined") continue;
      // (task 750b8) a postTask task's promise, settled by the restored task
      if (webTaskPromises.has(id)) {
        if (records[id].made !== "executor" || flags.byDefault || flags.async) throw new Error("postTask promise");
        continue;
      }
      if (origin) {
        if (origin[1] === "then" && !flags.byDefault) throw later("Promise reaction of a Promise subclass");
        records[id].made = "reaction";
        continue;
      }
      // (an async function's or async generator's, settled when its frame goes on)
      if (flags.async) throw new Error("async function in flight (task " + tasks.resume + ")");
      // (task 750b8) a `then`'s result whose promise the heap search did not find: no reaction will
      // settle it, as none will the one `new Promise` makes
      if (flags.byDefault && !searchedOrphans.has(id)) throw new Error("pending Promise settled outside the page (task " + tasks.runtime + ")");
    }
    for (const [, promise] of liveResolvers) {
      if (!pendingPromises.has(promise) || records[promise].made !== "executor") throw new Error("resolving function");
    }
    // The page's objects, which the runtime's slots may hold only where a rule allows.
    const isPage = object => ids.has(object) || nodeIds.has(object) || portStateObjects.has(object) ||
      (object.callable && !!object.script && !isRuntimeScript(object.script));
    for (const realm of realms) {
      Object.assign(realm, checkRuntime(realm, isPage, object => table.has(object), realm.lazy, spec.runtime.rules, tasks,
        promise => pendingPromises.has(ids.get(promise)) && !webTaskPromises.has(ids.get(promise)) && !settledByTasks.has(ids.get(promise))));
      // (task 5da5c) the window's name, through its own getter (bridge.js's; a page's replaces it with
      // a page function, which is not called)
      realm.name = "";
      const desc = realm.global.getOwnPropertyDescriptor("name");
      if (desc && desc.get) {
        if (!desc.get.script || !isRuntimeScript(desc.get.script)) throw new Error("window name accessor");
        const got = desc.get.call(realm.global);
        if (!got || typeof got.return !== "string" || got.return.length > limits.string) throw new Error("window name");
        realm.name = got.return;
      }
    }
    const { runtime, clock } = realms[0];
    // (after the runtime check, which names live connections, whose polls are such tasks)
    if (runtimeTasks.length) throw new Error("pending runtime task (task " + tasks.runtime + ")");
    // (task 5da5c) each frame window's own state, and its bootstrap as restore checks it
    const frames = realms.slice(1).map(realm => ({ globals: realm.globals, lexicals: realm.lexicals, runtime: realm.runtime,
      clock: realm.clock, tables: realm.tables, selection: realm.selectionState, url: realm.frameURL, name: realm.name,
      history: realm.history, focus: realm.focus, builtins: realm.builtins,
      bootstrap: { lazy: realm.lazy, hashes: Object.fromEntries(realm.lazy.map(name => [name, realm.hashes[name]])), made: realm.made } }));
    const shapes = compact(records);
    const heapCells = heapImage(records);
    return {
      graph: { records, shapes, ...(heapCells ? { heapCells } : {}), globals, lexicals, runtime, clock, tables, session, handlers, selection, timers, observers, customElements, blobURLs,
        resizeObservers, intersectionObservers, mediaQueries, webTasks, animations,
        frames, name: realms[0].name, history: realms[0].history, builtins: realms[0].builtins, focus: realms[0].focus, modules: finishModules(modules), portRoutes, portsOut, remotePorts, remoteFrames, rootWindows,
        nestedWorkers: nestedWorkerList() },
      bootstrap: { lazy, hashes: Object.fromEntries(lazy.map(name => [name, hashes[name]])), made: realms[0].made },
      counts,
    };
  }
})
