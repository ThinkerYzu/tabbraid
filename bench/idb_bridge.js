// IndexedDB requests from the mini runtime, run against the bridge tab's real IndexedDB (SPEC decision
// 12, DESIGN "IndexedDB, forwarded to Firefox"). mini_realsites.py runs this in Marionette's content
// sandbox "idb", kept between calls (new_sandbox=False), with clone_codec.js before it as CODEC. State
// lives in `globalThis.__mrtIdb`: Firefox's databases, transactions, open requests and cursors by id.
//
// A transaction stays open across calls by a chain of requests: each `get` of a key no record has
// re-issues itself from its success callback, which is the only moment Firefox accepts new requests
// for an inactive transaction. Requests the runtime sends wait in the transaction's queue and are
// issued from that callback. Stopping the chain (commit) lets Firefox commit after the last request,
// as it does a page's transaction. When the runtime's transaction is not active, a request is made
// directly, outside the chain, so that Firefox raises its own TransactionInactiveError.
//
// Every reply carries `events`: what Firefox fired at the caller's databases meanwhile (versionchange, close),
// `others`: the clients that have events to fetch and were not named before, which the runtime tells to
// poll, as an idle window or worker makes no call on this route,
// and `answers`: those that earlier calls of the same client left pending and Firefox has given since,
// in Firefox's order.
const [req] = arguments;
const done = arguments[arguments.length - 1];
const W = window.wrappedJSObject;
const KEEP = "\u0000mrt-keepalive";
const TEMP_STORE = "\u0000mrt-keepalive";
// ids start at the time the sandbox was made, so that a bridge tab made after another one was dropped
// never gives an id the runtime still holds from the old one (bridge.js bridgeLost)
const S = globalThis.__mrtIdb || (globalThis.__mrtIdb = { next: Date.now() * 1000, objs: new Map(), events: [] });
// The answers Firefox has given and no reply has taken yet, in its order, by the runtime's client (a
// window or worker): answer()
if (!S.answers) S.answers = new Map();
// The open and delete requests whose `blocked` waits for the runtime's windows: settleBlocked()
if (!S.blocked) S.blocked = new Set();
// Each window of the tab runs this in a sandbox of its own, with its own S: a runtime's window of another
// origin than the page's has an <iframe> of its own. Firefox's connections of such windows still block each
// other's requests, so a window asks the others of its origin what became of theirs.
//
// The question and the answer are events with JSON in them, dispatched at the other window: that is
// synchronous, and needs nothing of the other sandbox but its listener. Firefox partitions storage by the
// top-level site, so the windows of one origin in the tab share their databases.
const ASK = "mrt-idb-ask", ANSWER = "mrt-idb-answer";
if (!S.listens) {
  S.listens = true;
  window.addEventListener(ASK, ev => {
    window.dispatchEvent(new window.CustomEvent(ANSWER, { detail: JSON.stringify(answerHere(JSON.parse(ev.detail))) }));
  });
}
// This window's answer: a list for every question.
function answerHere({ about, name }) {
  const connections = [...S.objs.values()].filter(o => "told" in o);
  const told = connections.filter(d => d.told && d.name === name);
  switch (about) {
    // the connections to `name` that got a versionchange event
    case "told": return told.map(d => ({ order: d.order, told: d.told, closed: d.closed }));
    // the request that sent those events is settled
    case "settled": for (const d of told) d.told = null; return [];
    // the clients that have events to fetch and were not named before
    case "due": {
      const due = S.events.filter(ev => !ev.named);
      for (const ev of due) ev.named = true;
      return due.map(ev => ev.client);
    }
    // the places of the connections in the order they were made
    case "orders": return connections.map(d => d.order);
  }
}
// The answers of every window of this origin in the tab, this one's first, in one list. The runtime's
// <iframe>s are all children of the tab's own window (mini_realsites.py Frames). One that has not used
// IndexedDB does not listen.
function askWindows(question) {
  const answers = answerHere(question), top = window.top;
  for (const w of [top, ...Array.from({ length: top.length }, (_, i) => top[i])]) {
    if (w === window) continue;
    try { if (!w.document) continue; } catch (e) { continue; } // another origin's
    const hear = ev => { answers.push(...JSON.parse(ev.detail)); };
    w.addEventListener(ANSWER, hear);
    w.dispatchEvent(new w.CustomEvent(ASK, { detail: JSON.stringify(question) }));
    w.removeEventListener(ANSWER, hear);
  }
  return answers;
}
const put = o => { const id = S.next++; S.objs.set(id, o); return id; };
const get = id => {
  const o = S.objs.get(id);
  if (!o) throw new Error("idb: no object " + id);
  return o;
};
const errOf = e => (e ? { name: String(e.name), message: String(e.message) } : null);
const unwrap = v => (v && typeof v === "object" && v.wrappedJSObject) || v;
const FAIL = {};
// a buffer's bytes, viewed in the buffer's own realm: a request's result is the page's (typed array data
// cannot be read over Xrays), a cursor's value is this sandbox's (Gecko deserializes it for the caller)
const bytes = (b, o, l) => (b instanceof ArrayBuffer ? new Uint8Array(b, o, l) : unwrap(new W.Uint8Array(b, o, l)));
// A Blob in a result is read through a Response of this sandbox (Firefox reads a Blob only
// asynchronously); the reads of one reply are collected in `blobReads`, and the reply waits for them
let blobReads = null;
// Whether `v` is an object of a DOM interface, of the page's realm or of this sandbox's (a cursor's value),
// by a getter of the interface that throws for anything else: instanceof knows one realm only
const implementer = (name, member) => {
  const getter = Object.getOwnPropertyDescriptor(window[name].prototype, member).get;
  return v => { try { getter.call(v); return true; } catch (e) { return false; } };
};
const isBlob = implementer("Blob", "size"), isFileList = implementer("FileList", "length");
const readBlob = (v, set) => {
  if (!isBlob(v)) return false;
  blobReads.push(new window.Response(v).arrayBuffer().then(ab => set(bytes(ab, 0, ab.byteLength))));
  return true;
};
const readFileList = v => (isFileList(v) ? Array.from({ length: v.length }, (_, i) => v[i]) : null);
// a FileList of the page's realm: only a DataTransfer makes one that has files
const makeFileList = files => {
  const transfer = new W.DataTransfer();
  for (const file of files) transfer.items.add(file);
  return transfer.files;
};
const enc = v => CODEC.encode(v, { unwrap, bytes, readBlob, readFileList, fail: FAIL });
// A key's buffers made in this sandbox: Gecko's Key::EncodeJSVal takes a binary key only when it is an
// ArrayBuffer or view of the caller's compartment (ArrayBufferOrView::fromObject does not unwrap), so a
// buffer of the page's realm is not a valid key here (DataError); the rest of a key is the page's
const KEY_G = new Proxy(W, { get: (w, name) => (/^(\w+Array|ArrayBuffer|DataView)$/.test(name) && name !== "Array" ? globalThis[name] : w[name]) });
// the arguments that are values, not keys: put's and add's first, a cursor's update
const VALUE_ARG = { put: 0, add: 0, update: 0 };
// an argument: a key range, a key, a value (`isValue`), or a value the runtime could not encode (Firefox
// raises its own DataCloneError for a function)
const arg = (a, isValue) => {
  if (a.fail) return () => {};
  if (!a.range) return CODEC.decode(a.v, isValue ? W : KEY_G, { makeFileList });
  const [lower, upper, lowerOpen, upperOpen] = a.range.map((x, i) => (i < 2 ? CODEC.decode(x, KEY_G, { makeFileList }) : x));
  if (lower === undefined) return window.IDBKeyRange.upperBound(upper, upperOpen);
  if (upper === undefined) return window.IDBKeyRange.lowerBound(lower, lowerOpen);
  return window.IDBKeyRange.bound(lower, upper, lowerOpen, upperOpen);
};
const list = l => Array.from(l);
const keyPath = k => (k === null ? null : typeof k === "string" ? k : Array.from(unwrap(k)));
const storeInfo = s => ({ name: s.name, keyPath: keyPath(s.keyPath), autoIncrement: s.autoIncrement, indexNames: list(s.indexNames) });
const indexInfo = i => ({ name: i.name, keyPath: keyPath(i.keyPath), unique: i.unique, multiEntry: i.multiEntry });
const dbInfo = (db, id) => ({ id, name: db.name, version: db.version, stores: list(db.objectStoreNames).filter(n => n !== TEMP_STORE) });

// `told`: what became of a versionchange event Firefox fired at the connection: "waiting" until the runtime's
// window has run it, then "open", or "closed" when the event closed the connection; else null.
// `order`: its place among the connections of all windows, in the order they were made
function watchDatabase(db) {
  const rec = { db, client: req.client, name: db.name, closed: false, told: null, order: Math.max(0, ...askWindows({ about: "orders" })) + 1 }, id = put(rec);
  db.onversionchange = ev => {
    rec.told = "waiting";
    S.events.push({ client: rec.client, db: id, type: "versionchange", oldVersion: ev.oldVersion, newVersion: ev.newVersion });
  };
  db.onclose = () => { rec.closed = true; rec.told = null; S.events.push({ client: rec.client, db: id, type: "close" }); settleBlocked(); };
  return id;
}
// Firefox fires `blocked` when no connection closed inside its versionchange event, which none can here: the
// runtime's window runs the event later. So the request gets its `blocked` state once every connection to its
// database that was told has run the event, and only when the last of them (in the order they were made) left it
// open: when a close is the last report, Gecko sends no `blocked` (idb.rs settle_blocked has the rule).
// The connections can be other windows', whose reports do not come here: nextState looks again.
function settleBlocked() {
  for (const o of S.blocked) {
    const told = askWindows({ about: "told", name: o.name }).sort((a, b) => a.order - b.order);
    if (told.some(d => d.told === "waiting")) continue;
    const last = told.filter(d => d.told === "closed" || !d.closed).pop();
    if (last && last.told === "open") o.push(o.blocked);
    askWindows({ about: "settled", name: o.name });
    o.blocked = null;
    S.blocked.delete(o);
  }
}
function closeDatabase(rec) {
  rec.closed = true;
  rec.db.close();
}
// A window of the runtime went away, a removed frame's: its connections close and its transactions abort, as
// Gecko's do with their window (nsGlobalWindowInner::FreeInnerObjects). The tab's own window stays.
function release(client) {
  for (const o of S.objs.values()) {
    if (o.client !== client) continue;
    if (o.tx) {
      o.done = true;
      if (!o.finished) { try { o.tx.abort(); } catch (e) {} }
    } else if (o.states) o.released = true;
  }
  for (const o of S.objs.values()) {
    if (o.client !== client || !("told" in o)) continue;
    o.told = null;
    closeDatabase(o);
  }
  settleBlocked();
  S.events = S.events.filter(ev => ev.client !== client);
  S.answers.delete(client);
}
function takeEvents() {
  const own = S.events.filter(ev => ev.client === req.client);
  S.events = S.events.filter(ev => ev.client !== req.client);
  return own;
}
// The other windows are asked only for an open or a delete, which their connections can hold up: the runtime
// asks for its state until it is answered.
function takeOthers() {
  const question = { about: "due" };
  return [...new Set(["open", "deleteDatabase", "openWait"].includes(req.call) ? askWindows(question) : answerHere(question))];
}

// A transaction kept open until the runtime commits or aborts it.
function keepOpen(tx, db, versionChange) {
  // the store and index objects the page holds are Firefox's own, kept per transaction: after the
  // transaction ends Firefox's objectStore() fails, but a store the page got earlier still answers
  // (TransactionInactiveError for a request)
  const rec = { tx, db, client: req.client, q: [], done: false, finished: false, temp: false, stores: new Map(), indexes: new Map() };
  rec.result = new Promise(resolve => {
    tx.addEventListener("complete", () => { rec.finished = true; resolve({ complete: true }); });
    tx.addEventListener("abort", () => { rec.finished = true; resolve({ aborted: errOf(tx.error) }); });
  });
  rec.keepStore = list(tx.objectStoreNames)[0];
  if (rec.keepStore === undefined) {
    // a versionchange transaction of a database with no store: a temporary one until the page makes
    // its first (keepStoreChanged), so that Firefox's view of the stores (their order in its error
    // messages) is the page's
    db.createObjectStore(TEMP_STORE);
    rec.temp = true;
    rec.keepStore = TEMP_STORE;
  }
  const spin = () => {
    // counted for the bridge's memory (task 4898: a transaction kept open while the runtime waits spins)
    rec.spins = (rec.spins || 0) + 1;
    while (rec.q.length) rec.q.shift()();
    // S.stopSpin (BRIDGE_IDB_STOP, task 4898): no more keep-alive requests, so Firefox commits it
    if (rec.done || S.stopSpin) {
      if (rec.temp) { try { db.deleteObjectStore(TEMP_STORE); } catch (e) {} }
      return;
    }
    try {
      const r = tx.objectStore(rec.keepStore).get(KEEP);
      r.onsuccess = spin;
      r.onerror = ev => { ev.preventDefault(); spin(); };
    } catch (e) {
      // the transaction finished (Firefox aborted it): what is queued runs and fails
      while (rec.q.length) rec.q.shift()();
    }
  };
  spin();
  return rec;
}

// After a schema change in a versionchange transaction: the chain needs a store that exists, and the
// temporary one goes once the page has one of its own.
function storeOf(rec, name) {
  if (!rec.stores.has(name)) rec.stores.set(name, rec.tx.objectStore(name));
  return rec.stores.get(name);
}
function indexOf(rec, store, name) {
  const k = store + "\u0000" + name;
  if (!rec.indexes.has(k)) rec.indexes.set(k, storeOf(rec, store).index(name));
  return rec.indexes.get(k);
}

function keepStoreChanged(rec) {
  const names = list(rec.db.objectStoreNames).filter(n => n !== TEMP_STORE);
  if (rec.temp && names.length) {
    rec.db.deleteObjectStore(TEMP_STORE);
    rec.temp = false;
  }
  if (!rec.temp && !names.includes(rec.keepStore)) {
    if (names.length) rec.keepStore = names[0];
    else {
      rec.db.createObjectStore(TEMP_STORE);
      rec.temp = true;
      rec.keepStore = TEMP_STORE;
    }
  }
}

// Runs `fn(resolve)` inside the transaction (from the chain), or at once when the runtime's
// transaction is not active or Firefox's has finished. A synchronous throw is Firefox's error.
function inTx(rec, inactive, fn) {
  return new Promise(resolve => {
    const run = () => { try { fn(resolve); } catch (e) { resolve({ throw: errOf(e) }); } };
    if (inactive || rec.finished) run();
    else rec.q.push(run);
  });
}

// An answer Firefox may not have yet: a transaction waits for an earlier one on the same stores to
// finish, and that one may be waiting for the runtime's next task (its commit, a connection it closes
// on versionchange). The runtime's thread is blocked in this call, so the call waits only QUICK ms,
// long enough for an answer Firefox has at hand. What is not there gets an id: a request's or commit's
// answer goes with a later reply (`answers`; the runtime polls when it makes no other call), an open's
// next state is asked for again ("openWait") after the reply's `ms`. The runtime runs its other tasks
// meanwhile (task 80d08: waiting 200 ms, or an open's 5 s, inside the call kept Facebook's page thread
// blocked for two minutes on answers that waited on that thread).
const QUICK = 25;
// The retry delay of a pending open, growing with each ask up to 2 s: an ask holds the runtime's thread
// for a round trip (about 12 ms on the phone, task 80d08)
const retry = o => (o.asks = Math.min(2000, (o.asks || 5) * 2));
// Waits up to `ms` for `done()`, through message-port turns: a hidden tab's timers run at most once a
// second (and under budget throttling far later), but a port's messages are not delayed
function within(ms, done) {
  const until = Date.now() + ms;
  return new Promise(resolve => {
    if (done()) return resolve();
    const ch = new window.MessageChannel();
    ch.port1.onmessage = () => {
      if (done() || Date.now() >= until) { ch.port1.close(); resolve(); }
      else ch.port2.postMessage(0);
    };
    ch.port2.postMessage(0);
  });
}
// The answer itself when Firefox gives it in time and before any other the client has not taken yet;
// else a pending id. An answer behind others stays in the list, so that the runtime delivers it after
// them: one transaction's `complete` after that of the transaction it waited for (B561).
async function answer(promise) {
  const client = req.client, o = { id: S.next++, done: false, value: null };
  promise.then(value => {
    o.done = true;
    o.value = value;
    if (!S.answers.has(client)) S.answers.set(client, []);
    S.answers.get(client).push(o);
  });
  await within(QUICK, () => o.done);
  const given = S.answers.get(client);
  if (!given || given[0] !== o) return { pending: o.id };
  given.shift();
  return o.value;
}
function takeAnswers() {
  const given = S.answers.get(req.client) || [];
  S.answers.delete(req.client);
  return given.map(o => ({ id: o.id, value: o.value }));
}

// The states of an open or delete request, in the order Firefox fires them.
function watchOpen(r, name, isDelete) {
  const o = { r, name, client: req.client, states: [], wake: null, blocked: null, released: false };
  const push = st => { o.states.push(st); if (o.wake) { const w = o.wake; o.wake = null; w(); } };
  o.push = push;
  r.onblocked = ev => {
    o.blocked = { kind: "blocked", oldVersion: ev.oldVersion, newVersion: ev.newVersion };
    S.blocked.add(o);
    settleBlocked();
  };
  r.onerror = ev => { ev.preventDefault(); push({ kind: "error", error: errOf(r.error) }); };
  if (isDelete) {
    r.onsuccess = ev => push({ kind: "success", oldVersion: ev.oldVersion, newVersion: ev.newVersion });
  } else {
    r.onupgradeneeded = ev => {
      if (o.released) return r.transaction.abort();
      const db = r.result, id = watchDatabase(db);
      o.db = id;
      const rec = keepOpen(r.transaction, db, true);
      push({ kind: "upgradeneeded", oldVersion: ev.oldVersion, newVersion: ev.newVersion, db: dbInfo(db, id), tx: put(rec) });
    };
    r.onsuccess = () => {
      if (o.released) return r.result.close();
      const db = r.result, id = o.db || watchDatabase(db);
      push({ kind: "success", db: dbInfo(db, id) });
    };
  }
  return put(o);
}
async function nextState(id, ms) {
  const o = get(id);
  if (o.blocked) settleBlocked();
  await within(ms, () => o.states.length > 0 || o.blocked);
  if (o.states.length) return o.states.shift();
  // the windows run their versionchange events soon: asked again from 10 ms on
  if (o.blocked && !o.waited) { o.waited = true; o.asks = 0; }
  return { kind: "pending", retryMs: retry(o) };
}

// A request's result, or the cursor's next position.
function settle(r, resolve, cursor) {
  // a result the codec cannot carry is reported, never left unanswered (an exception here would also
  // abort Firefox's transaction)
  const failed = e => resolve({ error: { name: "UnknownError", message: "bridge: " + e + " at " + String(e && e.stack).split("\n").slice(0, 4).join(" | ") } });
  r.onsuccess = () => {
    blobReads = [];
    try {
      const out = reply(), reads = blobReads;
      if (reads.length) Promise.all(reads).then(() => resolve(out), failed);
      else resolve(out);
    } catch (e) { failed(e); }
    blobReads = null;
  };
  const reply = () => {
    if (!cursor) return { result: enc(r.result) };
    const c = r.result;
    if (!c) return { result: null };
    cursor.c = c;
    const out = { cursor: cursor.id, key: enc(c.key), primaryKey: enc(c.primaryKey) };
    if (cursor.withValue) out.value = enc(c.value);
    return out;
  };
  r.onerror = ev => { ev.preventDefault(); resolve({ error: errOf(r.error) }); };
}

async function run() {
  switch (req.call) {
    case "open": {
      const r = req.version === undefined ? window.indexedDB.open(req.name) : window.indexedDB.open(req.name, req.version);
      const id = watchOpen(r, String(req.name), false);
      return { req: id, state: await nextState(id, QUICK) };
    }
    case "reopen": {
      // a database the page had open when its bridge tab was dropped, opened again at its version in
      // this one (bridge.js reopenDatabases): its new id, or closed when the version moved on (VersionError)
      // or the database was deleted meanwhile (an upgrade from 0, aborted so that nothing is made)
      const r = window.indexedDB.open(req.name, req.version);
      return new Promise(resolve => {
        r.onupgradeneeded = () => { r.transaction.abort(); };
        r.onerror = ev => { ev.preventDefault(); resolve({ closed: errOf(r.error) }); };
        r.onsuccess = () => resolve({ id: watchDatabase(r.result) });
      });
    }
    case "deleteDatabase": {
      const id = watchOpen(window.indexedDB.deleteDatabase(req.name), String(req.name), true);
      return { req: id, state: await nextState(id, QUICK) };
    }
    case "openWait":
      return { state: await nextState(req.req, 0) };
    case "databases": {
      const l = await window.indexedDB.databases();
      return Array.from(l, d => ({ name: d.name, version: d.version }));
    }
    case "cmp":
      return window.indexedDB.cmp(arg(req.a), arg(req.b));
    case "keyRange": {
      // the runtime's IDBKeyRange is checked by Firefox's (DataError for a bad key or order)
      const args = req.args.map(a => arg(a));
      window.IDBKeyRange[req.method](...args);
      return null;
    }
    case "includes":
      return arg(req.range).includes(arg(req.key));
    case "close":
      closeDatabase(get(req.db));
      return null;
    case "versionchanged": {
      // the runtime's window has run the connection's versionchange event, or had none to run as the
      // connection was closed already (`skipped`)
      const rec = get(req.db);
      if (rec.told) rec.told = req.skipped ? null : rec.closed ? "closed" : "open";
      settleBlocked();
      return null;
    }
    case "release":
      release(req.client);
      return null;
    case "transaction": {
      const { db } = get(req.db);
      const tx = req.durability ? db.transaction(req.stores, req.mode, { durability: req.durability }) : db.transaction(req.stores, req.mode);
      const rec = keepOpen(tx, db, false);
      const stores = list(tx.objectStoreNames).map(n => storeInfo(storeOf(rec, n)));
      return { tx: put(rec), stores, mode: tx.mode, durability: tx.durability };
    }
    case "store": {
      const rec = get(req.tx);
      return storeInfo(storeOf(rec, req.store));
    }
    case "index": {
      const rec = get(req.tx);
      return indexInfo(indexOf(rec, req.store, req.name));
    }
    case "request": {
      const rec = get(req.tx);
      return answer(inTx(rec, req.inactive, resolve => {
        let src;
        if (req.cursor) src = get(req.cursor).c;
        else {
          src = req.index != null ? indexOf(rec, req.store, req.index) : storeOf(rec, req.store);
        }
        const r = src[req.method](...req.args.map((a, i) => arg(a, VALUE_ARG[req.method] === i)));
        const cursor = req.method === "openCursor" || req.method === "openKeyCursor" ? { withValue: req.method === "openCursor" } : null;
        if (cursor) cursor.id = put(cursor);
        settle(r, resolve, cursor);
      }));
    }
    case "cursor": {
      // continue, advance or continuePrimaryKey: the same request fires again
      const rec = get(req.tx), cursor = get(req.cursor);
      return answer(inTx(rec, req.inactive, resolve => {
        cursor.c[req.method](...req.args.map((a, i) => arg(a, VALUE_ARG[req.method] === i)));
        settle(cursor.c.request, resolve, cursor);
      }));
    }
    case "schema": {
      // createObjectStore, deleteObjectStore, createIndex, deleteIndex, and renames, in a
      // versionchange transaction
      const rec = get(req.tx);
      return inTx(rec, req.inactive, resolve => {
        switch (req.method) {
          case "createObjectStore": {
            const store = rec.db.createObjectStore(req.name, req.options);
            rec.stores.set(req.name, store);
            keepStoreChanged(rec);
            resolve(storeInfo(store));
            break;
          }
          case "deleteObjectStore": rec.db.deleteObjectStore(req.name); rec.stores.delete(req.name); keepStoreChanged(rec); resolve(null); break;
          case "renameStore": {
            const store = storeOf(rec, req.store);
            store.name = req.name;
            rec.stores.delete(req.store);
            rec.stores.set(req.name, store);
            keepStoreChanged(rec);
            resolve(null);
            break;
          }
          case "createIndex": {
            const index = storeOf(rec, req.store).createIndex(req.name, req.keyPath, req.options);
            rec.indexes.set(req.store + "\u0000" + req.name, index);
            resolve(indexInfo(index));
            break;
          }
          case "deleteIndex": storeOf(rec, req.store).deleteIndex(req.name); resolve(null); break;
          case "renameIndex": indexOf(rec, req.store, req.index).name = req.name; resolve(null); break;
        }
      });
    }
    case "commit": {
      const rec = get(req.tx);
      rec.done = true;
      return answer(rec.result);
    }
    case "poll":
      return null; // for the reply's events and answers
    case "abort": {
      const rec = get(req.tx);
      rec.done = true;
      try { rec.tx.abort(); } catch (e) { return { throw: errOf(e) }; }
      return answer(rec.result);
    }
  }
  throw new Error("idb: unknown call " + req.call);
}

// `ms`: how long Firefox took over the call, which the runtime lets pass on its clock before it
// delivers the answer (SPEC decision 20); for a pending open, when to ask again (`retryMs`)
const t0 = Date.now();
const took = ok => {
  const r = ok && ok.state && ok.state.retryMs;
  if (!r) return Date.now() - t0;
  delete ok.state.retryMs;
  return r;
};
run().then(ok => done({ ok: { value: ok === undefined ? null : ok, events: takeEvents(), others: takeOthers(), answers: takeAnswers(), ms: took(ok) } }),
           e => done({ ok: { throw: errOf(e), events: takeEvents(), others: takeOthers(), answers: takeAnswers(), ms: Date.now() - t0 } }));
