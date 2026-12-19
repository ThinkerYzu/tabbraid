// Stage 6, phase 1: the page's view of the services Firefox provides, forwarded through the bridge
// (DESIGN "The bridge, as built in phase 1"). Run after prelude.js, only when the page has a bridge.
// `__mrtBridge(json)` sends one request to the driver, which runs it in the bridge tab (the site's
// origin, its JS off) and returns the reply. Also here: the page's URL objects, script loading, and
// the missing-API log. Pure-JS pieces the sites need before anything else (URL, atob, TextEncoder)
// are written here too; Firefox has them in C++ or Rust.
"use strict";
(function (global) {
  // The interface objects this file uses that prelude.js's and the C++ layer's made, as they were when it loaded: a page may
  // delete or replace the window's properties (dom/interface-objects.html deletes them all), and
  // Firefox's DOM, in C++, still works (undefined in a worker, which has none of them).
  const { Event, CustomEvent, EventTarget, Node, Document, DocumentFragment, ProcessingInstruction, DocumentType, Element, CharacterData, Text, Comment, DOMImplementation, DOMTokenList } = global;
  // The built-ins' static functions as the window had them when this file loaded (GAPS B259). Code
  // that runs after the page's scripts calls these, not a replacement the page put in Array.isArray
  // or Object.assign: Firefox's DOM, in C++, never sees such replacements. New code here uses these
  // names too (webgl.js and canvas2d.js, put into this file's scope, share them). Still the page's: prototype methods (a.map, s.split), iteration and the global
  // constructors themselves (GAPS B261).
  const objectAssign = Object.assign, objectCreate = Object.create,
    objectDefineProperty = Object.defineProperty, objectEntries = Object.entries,
    objectFreeze = Object.freeze, objectFromEntries = Object.fromEntries,
    objectGetOwnPropertyDescriptor = Object.getOwnPropertyDescriptor,
    objectGetOwnPropertyDescriptors = Object.getOwnPropertyDescriptors,
    objectGetOwnPropertyNames = Object.getOwnPropertyNames, objectGetPrototypeOf = Object.getPrototypeOf,
    objectIs = Object.is, objectKeys = Object.keys, objectSetPrototypeOf = Object.setPrototypeOf;
  const arrayFrom = Array.from.bind(Array), arrayIsArray = Array.isArray;
  const numberIsFinite = Number.isFinite, numberIsInteger = Number.isInteger, numberIsNaN = Number.isNaN,
    numberIsSafeInteger = Number.isSafeInteger;
  const stringFromCharCode = String.fromCharCode;
  const promiseReject = Promise.reject.bind(Promise), promiseResolve = Promise.resolve.bind(Promise);
  const reflectApply = Reflect.apply, reflectConstruct = Reflect.construct,
    reflectDefineProperty = Reflect.defineProperty, reflectDeleteProperty = Reflect.deleteProperty,
    reflectGet = Reflect.get, reflectGetOwnPropertyDescriptor = Reflect.getOwnPropertyDescriptor,
    reflectHas = Reflect.has, reflectOwnKeys = Reflect.ownKeys, reflectSet = Reflect.set;
  const jsonParse = JSON.parse, jsonStringify = JSON.stringify;
  const bridgeNative = global.__mrtBridge;
  delete global.__mrtBridge;
  const checkpointBridge = global.__mrtCheckpointBridge;
  delete global.__mrtCheckpointBridge;
  const checkpointServicesOrigin = global.__mrtCheckpointServicesOrigin;
  delete global.__mrtCheckpointServicesOrigin;
  const requireCheckpointServices = () => {
    const origin = checkpointServicesOrigin();
    if (origin === null) throw new TypeError("checkpoint access required");
    return origin;
  };
  // Marks an event the runtime fires as trusted, just before its dispatch (prelude.js's trustEvent)
  const trustEvent = global.__mrt.events.trust;
  // Tasks of the runtime's own that a persistent checkpoint saves and makes again (task 750b8,
  // src/checkpoint/capture.js savedTask, which knows each by its scope's names; RUNTIME_RULES
  // "timers"): an event fired at a target (`Event`, or the window's interface of that name when it
  // runs) with its init dictionary or null; a promise's resolving function called with a value; a
  // page callback called with arguments.
  const eventTask = (eventTaskTarget, eventTaskType, eventTaskInit, eventTaskInterface) => () =>
    eventTaskTarget.dispatchEvent(trustEvent(eventTaskInterface === "Event" ? new Event(eventTaskType, eventTaskInit ?? undefined) :
      new global[eventTaskInterface](eventTaskType, eventTaskInit ?? undefined)));
  const settleTask = (settleTaskFunction, settleTaskValue) => () => { settleTaskFunction(settleTaskValue); };
  const callTask = (callTaskCallback, callTaskArgs) => () => { global.__mrt.callPage(callTaskCallback, undefined, callTaskArgs); };
  global.__mrt.savedTask = (kind, a, b, c, d) => {
    if (kind === "event" && typeof b === "string" && (c === null || typeof c === "object") && (d === "Event" || d === "HashChangeEvent" || d === "TrackEvent" || d === "CloseEvent")) {
      return eventTask(a, b, c, d);
    }
    if (kind === "settle" && typeof a === "function") return settleTask(a, b);
    if (kind === "call" && typeof a === "function" && arrayIsArray(b)) return callTask(a, b);
    // (task 3c5e4) an image's load or error for its request; a details toggle, its tracker entry put
    // back unless a newer toggle dropped it; a text control's selectionchange, its pending mark put back
    if (kind === "image" && a && typeof a === "object" && b && typeof b === "object" && (c === "load" || c === "error")) {
      return imageEventTask(a, b, c);
    }
    if (kind === "toggle" && a && typeof a === "object" && (b === "open" || b === "closed") && (c === "open" || c === "closed") && typeof d === "boolean") {
      const tracker = { oldState: b, dropped: d };
      if (!d) detailsToggles.set(a, tracker);
      return detailsToggleTask(a, tracker, c);
    }
    if (kind === "selectionchange" && a && typeof a === "object") {
      selectionChangePending.add(a);
      return selectionChangeTask(a);
    }
    // (task 3c5e4) a FileReader's step of a read; a Blob read's hop
    if (kind === "readerStep" && a && typeof a === "object" && typeof b === "number" && (c === "start" || c === "progress" || c === "end")) {
      return readerStepTask(a, b, c);
    }
    if (kind === "blobRead" && a && typeof a === "object" && (b === "text" || b === "arrayBuffer" || b === "bytes") && typeof c === "function" && (d === 0 || d === 1)) {
      return blobReadTask(a, b, c, d);
    }
    // (task 9f3f1) a storage event at this window; a navigation this window started, its pending
    // record put back (null: one window.stop() canceled, which does nothing)
    const nullableString = v => v === null || typeof v === "string";
    if (kind === "storage" && nullableString(a) && nullableString(b) && nullableString(c) && typeof d === "string") {
      return storageEventTask(a, b, c, d);
    }
    // (task 9f3f1) an inserted module script's run; a frame's load (its HTML, or null for its URL's);
    // both started after the document's load, which nothing blocks any more
    if (kind === "insertedModule" && a && typeof a === "object" && !isWorker) return insertedModuleTask(a, unblockNothing);
    if (kind === "frameLoad" && a && typeof a === "object" && (b === null || typeof b === "string") && typeof c === "string" && !isWorker) {
      return global.__mrt.frameLoadTask(a, b, c, unblockNothing);
    }
    // (task 9f3f1) the end of a SourceBuffer's append (its token) or remove, with no media link
    if (kind === "sourceBufferAppend" && a && typeof a === "object" && b && typeof b === "object" && !isWorker) return sourceBufferAppendTask(a, b);
    if (kind === "sourceBufferRemove" && a && typeof a === "object" && !isWorker) return sourceBufferRemoveTask(a);
    // (task 30f05) a permission or geolocation answer: its site, the answer, the page's side; a
    // geolocation watch put back in its table while the task waits
    if (kind === "permission" && typeof a === "string" && a in permissionSettlers && b && typeof b === "object" && arrayIsArray(c)) {
      if (a === "geolocation" && c[2] && c[2].live) global.__mrt.restoreGeoWatch(c[2]);
      return permissionAnswerTask(a, b, c);
    }
    if (kind === "navigate" && (a === null || (a && typeof a === "object")) && !isWorker) {
      navigation.pending = a;
      navigation.queued = true;
      return startNavigation;
    }
    throw new TypeError("checkpoint runtime task");
  };
  // Registers a platform object this file makes with the interfaces of its prototype, for the members'
  // receiver checks (prelude.js, "receiver checks"; guarded at the end of this file)
  const { brand, implementsInterface, guardInterface, nameMembers, nameGlobal, forwardToReceiverRealm, realmMember, supersedeInterface, lazyGlobals, onHTMLInterface, nativeNodeMember, nativeReflect, lazyMember, lazyInterfaceName } = global.__mrt.brands;
  // A piece of this file made on first use (task 4c904; DESIGN "Bindings made on first use"): the
  // text between a "// @PIECE name" line and its "// @END name" line is compiled once as a function
  // of the names of this scope it uses (glue/pieces.txt, tools/gen_pieces.py), and
  // loadPiece(name) gives this window's instance of it; the build puts the call in its place.
  const loadPiece = global.__mrtPiece;
  delete global.__mrtPiece;
  const legacyFactoryNative = global.__mrtLegacyFactory;
  delete global.__mrtLegacyFactory;
  // The members whose implementations are pieces (native_html.h, task bd9f6): a native stand-in per
  // member per prototype calls __mrt.pieceMember(piece, key) once, which makes the piece (lazyPieces:
  // its maker by index) and gives the implementation the piece put in lazyImpls under the member's
  // key, "<interface>.<label>" ("HTMLElement.get tabIndex", "HTMLElement.showPopover").
  const LAZY_HTML_MEMBERS = 0, LAZY_HTML_NUMBERS = 1, LAZY_TABLES = 2, LAZY_HTML_TEXT = 3, LAZY_TEXTAREA = 4, LAZY_SELECTION = 5,
    LAZY_INPUT = 6, LAZY_OPTIONS = 7, LAZY_VALIDATION = 8, LAZY_FORM = 9, LAZY_LABELS = 10, LAZY_SUBMIT = 11,
    LAZY_IMAGES = 12, LAZY_MEDIA = 13, LAZY_MISC = 14, LAZY_CANVAS = 15;
  // (what a piece registers its implementations with: an attribute's getter and setter, an operation)
  const lazyDef = (iface, name, get, set) => {
    lazyImpls[iface + ".get " + name] = get;
    if (set) lazyImpls[iface + ".set " + name] = set;
  };
  const lazyDefM = (iface, name, f) => { lazyImpls[iface + "." + name] = f; };
  const lazyPieces = [], lazyImpls = { __proto__: null };
  global.__mrt.pieceMember = (piece, key) => {
    const make = lazyPieces[piece];
    if (make) { lazyPieces[piece] = null; make(); }
    return lazyImpls[key];
  };
  // (a window's: marks the end of this file, from which enumerating the window names every HTML
  // element interface; see the end of this file)
  const bindingsLoaded = global.__mrtBindingsLoaded;
  delete global.__mrtBindingsLoaded;
  const mathAbs = Math.abs, mathCeil = Math.ceil, mathCos = Math.cos, mathExp = Math.exp,
    mathFloor = Math.floor, mathFround = Math.fround, mathMax = Math.max, mathMin = Math.min,
    mathRandom = Math.random, mathRound = Math.round, mathSin = Math.sin, mathSqrt = Math.sqrt,
    mathTrunc = Math.trunc;

  // Object.defineProperty with a copy of the descriptor's own fields in a null-prototype object: a
  // descriptor literal inherits from Object.prototype, and a get, set or value the page put there
  // would join it (making a data descriptor invalid, or replacing an accessor's half) when the
  // descriptor is made after the page's scripts (GAPS B256). The function is the one the window had
  // at load, so the page cannot replace it either.
  const descOwn = Function.prototype.call.bind(Object.prototype.hasOwnProperty);
  const DESCRIPTOR_FIELDS = ["value", "writable", "get", "set", "enumerable", "configurable"];
  function defineOwn(obj, key, desc) {
    const copy = { __proto__: null };
    for (let i = 0; i < DESCRIPTOR_FIELDS.length; i++) {
      const field = DESCRIPTOR_FIELDS[i];
      if (desc !== null && typeof desc === "object" && descOwn(desc, field)) copy[field] = desc[field];
    }
    return objectDefineProperty(obj, key, desc !== null && typeof desc === "object" ? copy : desc);
  }
  // Web IDL's conversion of `v` to a sequence<T> (#js-sequence, #create-sequence-from-iterable),
  // `each` converting one element to T: @@iterator is read once, the iterator's next once, and
  // only the page's iterator runs, so a replaced Array.prototype[Symbol.iterator] or
  // %ArrayIteratorPrototype%.next is called exactly as the text says and the glue's own iteration
  // (for-of, spread) is not involved. `method`, when given, is the @@iterator already read by a
  // union's conversion (#es-union, step 11). Throws `fail()` (a TypeError with Gecko's message)
  // when `v` is not an object or not iterable.
  const iteratorSymbol = Symbol.iterator;
  // Appends `v` to the glue's own array `list` as an own data property (CreateDataProperty), not by
  // [[Set]], which a page's accessor or read-only index on Array.prototype would catch
  const appendOwn = (list, v) => {
    reflectDefineProperty(list, list.length, { __proto__: null, value: v, writable: true, enumerable: true, configurable: true });
  };
  const webidlSequence = (v, each, fail, method) => {
    if (method === undefined) {
      if (v === null || (typeof v !== "object" && typeof v !== "function")) throw fail();
      method = v[iteratorSymbol];
      if (method === undefined || method === null) throw fail();
    }
    if (typeof method !== "function") throw new TypeError("@@iterator is not callable");
    const iterator = reflectApply(method, v, []);
    if (iterator === null || (typeof iterator !== "object" && typeof iterator !== "function")) throw new TypeError("@@iterator returned a non-object");
    const next = iterator.next;
    const out = [];
    for (;;) {
      const result = reflectApply(next, iterator, []);
      if (result === null || (typeof result !== "object" && typeof result !== "function")) throw new TypeError("iterator.next() returned a non-object");
      if (result.done) return out;
      appendOwn(out, each(result.value));
    }
  };
  const define = (obj, name, value) =>
    defineOwn(obj, name, { __proto__: null, value, writable: true, configurable: true, enumerable: false });
  const getter = (obj, name, get, set) =>
    defineOwn(obj, name, { __proto__: null, get, set, configurable: true, enumerable: true });

  // What all the runtime's windows share (prelude.js): the counts of the report, and the state
  // Gecko keeps on a node (DESIGN, "Same-origin frames: the build plan", S3).
  const shared = global.__mrt.shared;
  // the runtime's own console reports, past the page's console object (prelude.js)
  const report = global.__mrt.report;
  const share = (name, make) => (Object.prototype.hasOwnProperty.call(shared, name) ? shared[name] : (shared[name] = make()));
  // a frame's window (CreateFrameWindow gave it the page's shared state)
  const isFrameWindow = global.__mrt.isFrameWindow;
  // a dedicated worker's global (prelude.js): [Exposed=Window]-only statements are guarded
  const isWorker = typeof __mrtWorkerScope === "object";

  // ---- the bridge ----

  const calls = share("calls", () => ({}));
  let fetchDocument = 0;
  // The window's own context in the bridge tab, which the driver serves its requests in: a frame
  // window of another origin than the runtime's first window has one of its own (its cookies and
  // storage partition; SPEC decision 19), a frame window of its parent's origin uses its parent's.
  let bridgeContext = null;
  // (for the pieces, which take this scope's bindings as parameters: the context as it is now)
  const currentBridgeContext = () => bridgeContext;
  // Whether another site's frame is above this window although its own site is the top-level
  // site's (an A frame in a B frame in an A page): a root window of the page's runtime and the
  // windows under it. Its requests say so (`ancestor`), and the API process gives it the partition
  // key's foreign-ancestor bit, a third party's cookies and storage; the bridge tab ignores it.
  let foreignAncestor = false;
  if (isFrameWindow) {
    try {
      const parent = __mrtWindows(2);
      if (parent !== global && parent.__mrt && typeof parent.__mrt.bridgeContext === "function") {
        bridgeContext = parent.__mrt.bridgeContext();
        foreignAncestor = parent.__mrt.foreignAncestor();
      }
    } catch (e) {
      // a parent of another origin: its view throws (a window of another origin gets its context
      // from setBridgeContext)
    }
  }
  // The bridge tab this global last talked to: the driver's generation of it (SPEC decision 14: a
  // hibernated page's bridge is dropped, and a new one made when the page needs it). A request names
  // it; when the driver has made a new tab since, it runs nothing and answers `bridgeNew`, and this
  // global first gives up what lived in the old tab (bridgeLost), then sends the request again.
  // Each request carries the time it is made at (`t`), for the driver's record of when the
  // page needed a bridge again.
  let bridgeGen = null;
  // (the wall clock as prelude.js found it, before a page could replace Date)
  const bridgeWallNow = shared.wallNow;
  // set once the page's address is known (below)
  let referrerURL = () => "";
  // the policy of the document's last <meta name=referrer> (set below)
  let docMetaReferrer = () => "";
  const bridgeLostHooks = [];
  const bridgeClock = global.performance.now;
  // A request is built with object literals and spread, which define its properties, never with
  // Object.assign or assignment, which would run a setter (or throw at a getter-only accessor) that
  // the page put on Object.prototype under the same name; and it is sent with the JSON the window
  // had before the page's scripts, which the page cannot replace. Firefox's own requests are out of
  // the page's reach (GAPS B250). The reply's members are read only as its own.
  const bridgeStringify = jsonStringify, bridgeParse = jsonParse;
  const bridgeOwn = Function.prototype.call.bind(Object.prototype.hasOwnProperty);
  // JSON.stringify's text for a request, except that a toJSON the page put on Object.prototype or
  // Array.prototype (where the runtime has none) is neither read nor called, at any depth: the native
  // stringify would call it on the request and on every object and array in it (GAPS B256). Any
  // other toJSON (a Date's, the runtime's URL) runs as before, so the text is what it was. Requests
  // hold no Number, String or Boolean objects, which JSON.stringify would unwrap.
  const bridgeKeys = objectKeys, bridgeIsArray = arrayIsArray, bridgeProtoOf = objectGetPrototypeOf;
  const bridgeDescOf = objectGetOwnPropertyDescriptor, bridgeIsFinite = numberIsFinite;
  const bridgeObjectProto = Object.prototype, bridgeArrayProto = Array.prototype;
  const bridgeCall = Function.prototype.call.bind(Function.prototype.call);
  const bridgeToJSON = v => {
    for (let o = v; o !== null && o !== bridgeObjectProto && o !== bridgeArrayProto; o = bridgeProtoOf(o)) {
      const d = bridgeDescOf(o, "toJSON");
      if (d) return bridgeOwn(d, "value") ? d.value : d.get === undefined ? undefined : bridgeCall(d.get, v);
    }
    return undefined;
  };
  function bridgeEncode(value) {
    // the objects being written, by depth (no array: the page may have put an indexed setter on
    // Array.prototype)
    const stack = { __proto__: null };
    let depth = 0;
    // the text of `v` (the member `key` of its holder), or undefined where JSON leaves it out
    const walk = (key, v) => {
      if (v !== null && (typeof v === "object" || typeof v === "bigint")) {
        const toJSON = bridgeToJSON(v);
        if (typeof toJSON === "function") v = bridgeCall(toJSON, v, key);
      }
      if (v === null || typeof v !== "object") {
        if (typeof v === "number") return bridgeIsFinite(v) ? bridgeStringify(v) : "null";
        return typeof v === "function" ? undefined : bridgeStringify(v);
      }
      for (let i = 0; i < depth; i++) if (stack[i] === v) throw new TypeError("cyclic object value");
      stack[depth++] = v;
      let out;
      if (bridgeIsArray(v)) {
        out = "[";
        for (let i = 0, n = v.length; i < n; i++) out += (i ? "," : "") + (walk("" + i, v[i]) ?? "null");
        out += "]";
      } else {
        out = "{";
        let first = true;
        const keys = bridgeKeys(v);
        for (let i = 0; i < keys.length; i++) {
          const k = keys[i], text = walk(k, v[k]);
          if (text === undefined) continue;
          out += (first ? "" : ",") + bridgeStringify(k) + ":" + text;
          first = false;
        }
        out += "}";
      }
      depth--;
      return out;
    };
    return walk("", value);
  }
  function bridge(op, args) {
    calls[op] = (calls[op] || 0) + 1;
    let req = { op, t: bridgeClock(), ...(bridgeContext !== null ? { ctx: bridgeContext } : {}), ...(bridgeGen !== null ? { gen: bridgeGen } : {}),
      ...(foreignAncestor ? { ancestor: true } : {}), ...args };
    // a request made in the API process (mini_realsites.py API_PROCESS) needs whose it is: the
    // global's origin and its document's URL, the referrer (the tab's fetch takes both from its own
    // document and ignores them)
    // and the referrer policy its <meta name=referrer> set; a worker from the network has none of its
    // document's policies (`docless`: its own response would set them), a blob: or data: one inherits
    // (webgl: the images its textures load, GAPS B169; mediaResource: a media element's, loaded by
    // the HTTP viewer through the API process, GAPS B172)
    if (op === "fetch" || op === "image" || op === "webgl" || op === "mediaResource") {
      const meta = docMetaReferrer();
      req = { ...req, origin: global.origin, referrer: referrerURL(), ...(meta ? { metaReferrer: meta } : {}),
        ...(isWorker && !/^(blob|data):/i.test(referrerURL()) ? { docless: true } : {}) };
    }
    // as do a WebSocket (its origin, whether it is a secure context: the mixed-content check, and
    // its document's policies: connect-src) and the browser's identity (the interface names differ
    // by the kind of global)
    else if (op === "ws" && args.call === "open") {
      req = { ...req, origin: global.origin, secure: global.isSecureContext,
        ...(isWorker && !/^(blob|data):/i.test(referrerURL()) ? { docless: true } : {}) };
    }
    else if (op === "idb") req = { ...req, origin: global.origin, client: idbClient };
    else if (op === "checkpointKeys") {
      const origin = requireCheckpointServices();
      if (origin === "null") throw new Error("checkpoint key has an opaque origin");
      req = { ...req, origin };
    }
    else if (op === "permissions") req = { ...req, origin: global.origin, secure: global.isSecureContext, worker: isWorker };
    else if (op === "env") req = { ...req, secure: global.isSecureContext, isolated: global.crossOriginIsolated };
    // the wait for the answer is not the page's time (prelude.js clockNow): Firefox answers in process
    const sent = bridgeWallNow();
    const liveJob = (op === "fetch" || op === "image") &&
      (req.call === "start" || req.call === "poll" || req.call === "cancel");
    // a window's WebGL batch, which the runtime may send over the same channel (MRT_DIRECT_WEBGL, task f6d0a)
    const glBatch = op === "webgl" && !isWorker;
    // a window's document.cookie, which the runtime may ask its API process directly (task ba430)
    const cookieCall = op === "cookie" && !isWorker;
    // a window's or a worker's Web Crypto operation, likewise (task 4ea38), and WebSocket call (task 8b043)
    const cryptoCall = op === "crypto" && typeof args.call === "string";
    const wsCall = op === "ws" && typeof args.call === "string";
    // a window's localStorage call (task fe183; a worker has none)
    const storageCall = op === "storage" && !isWorker && typeof args.call === "string";
    // a window's or a worker's IndexedDB call (task 9a797)
    const idbCall = op === "idb" && typeof args.call === "string";
    // a window's or a worker's permissions call: navigator.permissions, Notification's permission,
    // geolocation's answer and navigator.storage (task 6a3e0)
    const permissionsCall = op === "permissions" && typeof args.call === "string";
    if ((liveJob || glBatch || cookieCall || cryptoCall || wsCall || storageCall || idbCall || permissionsCall) && !fetchDocument) {
      const documents = share("fetchDocuments", () => ({next: 0}));
      fetchDocument = ++documents.next;
    }
    // (env: the runtime may ask its API process first, MRT_DIRECT_ENV, task 3ff29)
    const marker = liveJob ? "!" + (op === "image" ? "image-" : "") + req.call + "/" + fetchDocument + ":" :
      glBatch ? "!webgl/" + fetchDocument + ":" : op === "env" ? "!env/0:" :
      cookieCall ? "!cookie-" + (bridgeOwn(args, "value") ? "set" : "get") + "/" + fetchDocument + ":" :
      cryptoCall ? "!crypto-" + args.call + "/" + fetchDocument + ":" :
      wsCall ? "!ws-" + args.call + "/" + fetchDocument + ":" :
      storageCall ? "!storage-" + args.call + "/" + fetchDocument + ":" :
      idbCall ? "!idb-" + args.call + "/" + fetchDocument + ":" :
      permissionsCall ? "!permissions-" + args.call + "/" + fetchDocument + ":" : "";
    const answer = (op === "checkpointKeys" ? checkpointBridge : bridgeNative)(marker + bridgeEncode(req));
    global.__mrt.bridgeTime(bridgeWallNow() - sent);
    const reply = bridgeParse(answer);
    if (reply && bridgeOwn(reply, "bridgeNew") && reply.bridgeNew !== undefined) {
      bridgeGen = reply.bridgeNew;
      calls["bridge-new"] = (calls["bridge-new"] || 0) + 1;
      for (const hook of bridgeLostHooks) hook();
      calls[op]--;
      // a WebSocket poll asks the old tab for news, and a release (windowClosed) closes its
      // connections: its sockets are closed now, and asking the new tab would make it for nothing
      if (op === "ws" && (args.call === "poll" || args.call === "release")) return {};
      return bridge(op, args);
    }
    if (reply && bridgeOwn(reply, "gen") && reply.gen !== undefined) bridgeGen = reply.gen;
    if (reply && bridgeOwn(reply, "err")) throw new TypeError(`${op}: ${reply.err}`);
    return bridgeOwn(reply, "ok") ? reply.ok : undefined;
  }
  // the page's bridge tab dropped, as at hibernation under memory pressure (realsite's MRT_BRIDGE_DROP;
  // a bridge case calls it): the driver closes the tab and makes a new one when a request needs it
  if (!isFrameWindow && !isWorker) global.__mrt.dropBridge = () => bridge("bridgeDrop", {});
  // the browser's identity and the API names, asked once for all windows
  const env = share("env", () => bridge("env", {}));
  // Touch events as the bridge tab's Firefox has them: Gecko exposes TouchEvent and HTMLElement's
  // ontouch* only with a touchscreen or the pref forced on (TouchEvent::PrefEnabled,
  // nsGenericHTMLElement::LegacyTouchAPIEnabled), so desktop Firefox under Xvfb has neither and
  // Fenix has both. X draws its touch layout (a pull-to-refresh wrapper) when `"ontouchstart" in
  // div` (task 3843). Kept when the bridge did not list its names.
  const touchEnabled = !env.names || !env.names.HTMLElement || env.names.HTMLElement.includes("ontouchstart");
  // (prelude.js's default passive listeners: Gecko knows the touch types only then, GAPS B145)
  shared.touchEvents = touchEnabled;

  // ---- URL and URLSearchParams (enough for resolving and reading URLs) ----

  const { URL_RE, removeDots, resolve } = global.__mrt.url;
  // A pair iterable's entries, keys, values and @@iterator (Web IDL #es-iterable, #es-default-
  // iterator-object): each returns a default iterator object of the interface's own iterator
  // prototype, "<Interface> Iterator", whose [[Prototype]] is %IteratorPrototype% and whose next is
  // enumerable and accepts only that interface's iterators. An iterator reads its target's pairs
  // (pairsOf) again at each step, so it sees changes made while iterating.
  function pairIterable(C, iface, pairsOf) {
    const states = new WeakMap(), tag = `${iface} Iterator`;
    const proto = objectCreate(objectGetPrototypeOf(objectGetPrototypeOf([][Symbol.iterator]())));
    const next = { next() {
      const st = this !== null && typeof this === "object" ? states.get(this) : undefined;
      if (st === undefined) throw new TypeError(`'next' called on an object that does not implement interface ${tag}.`);
      const pairs = pairsOf(st.target);
      if (st.index >= pairs.length) return { value: undefined, done: true };
      const pair = pairs[st.index++];
      return { value: st.kind === "key" ? pair[0] : st.kind === "value" ? pair[1] : [pair[0], pair[1]], done: false };
    } }.next;
    defineOwn(proto, "next", { value: next, writable: true, enumerable: true, configurable: true });
    defineOwn(proto, Symbol.toStringTag, { value: tag, configurable: true });
    const methods = {
      entries() { const it = objectCreate(proto); states.set(it, { target: this, kind: "key+value", index: 0 }); return it; },
      keys() { const it = objectCreate(proto); states.set(it, { target: this, kind: "key", index: 0 }); return it; },
      values() { const it = objectCreate(proto); states.set(it, { target: this, kind: "value", index: 0 }); return it; },
      // (the pairs read again at each step: Web IDL #es-forEach)
      forEach(callback, thisArg = undefined) {
        if (typeof callback !== "function") throw new TypeError(`${iface}.forEach: Argument 1 is not callable.`);
        for (let i = 0; i < pairsOf(this).length; i++) {
          const pair = pairsOf(this)[i];
          reflectApply(callback, thisArg, [pair[1], pair[0], this]);
        }
      },
    };
    for (const key of ["entries", "keys", "values", "forEach"]) defineOwn(C.prototype, key, { value: methods[key], writable: true, enumerable: true, configurable: true });
    defineOwn(C.prototype, Symbol.iterator, { value: methods.entries, writable: true, enumerable: false, configurable: true });
  }
  class URLSearchParams {
    constructor(init = "") {
      brand(this, URLSearchParams);
      this._list = [];
      // a primitive is the USVString branch
      if (init === null || (typeof init !== "object" && typeof init !== "function")) init = String(init);
      if (typeof init === "string") {
        for (const part of init.replace(/^\?/, "").split("&")) {
          if (!part) continue;
          const i = part.indexOf("=");
          const dec = s => { try { return decodeURIComponent(s.replace(/\+/g, " ")); } catch (e) { return s; } };
          this._list.push(i < 0 ? [dec(part), ""] : [dec(part.slice(0, i)), dec(part.slice(i + 1))]);
        }
      } else if (init !== null && (typeof init === "object" || typeof init === "function")) {
        // (sequence<sequence<USVString>> or record<USVString, USVString> or USVString), Web IDL's
        // union conversion: an object with an @@iterator is the sequence (read once, #es-union
        // step 11), each element a sequence of exactly two; any other object the record
        const fail = what => () => new TypeError(`URLSearchParams constructor: ${what} can't be converted to a sequence.`);
        const method = init[iteratorSymbol];
        if (method !== undefined && method !== null) {
          const pairs = webidlSequence(init, pair => webidlSequence(pair, String, fail("Element of sequence<sequence<USVString>> branch of (sequence<sequence<USVString>> or record<USVString, USVString> or USVString)")), fail("sequence<sequence<USVString>> branch of (sequence<sequence<USVString>> or record<USVString, USVString> or USVString)"), method);
          for (let i = 0; i < pairs.length; i++) {
            if (pairs[i].length !== 2) throw new TypeError("URLSearchParams constructor: Expected a sequence of length 2");
            appendOwn(this._list, pairs[i]);
          }
        } else {
          const entries = objectEntries(init);
          for (let i = 0; i < entries.length; i++) appendOwn(this._list, [String(entries[i][0]), String(entries[i][1])]);
        }
      }
    }
    get(k) { const e = this._list.find(p => p[0] === k); return e ? e[1] : null; }
    getAll(k) { return this._list.filter(p => p[0] === k).map(p => p[1]); }
    has(k) { return this._list.some(p => p[0] === k); }
    set(k, v) { this.delete(k); this._list.push([String(k), String(v)]); this._update(); }
    append(k, v) { this._list.push([String(k), String(v)]); this._update(); }
    delete(k) { this._list = this._list.filter(p => p[0] !== k); this._update(); }
    forEach(f, self) { for (const [k, v] of this._list) f.call(self, v, k, this); }
    keys() { return this._list.map(p => p[0])[Symbol.iterator](); }
    values() { return this._list.map(p => p[1])[Symbol.iterator](); }
    entries() { return this._list.map(p => [p[0], p[1]])[Symbol.iterator](); }
    [Symbol.iterator]() { return this.entries(); }
    get size() { return this._list.length; }
    // the application/x-www-form-urlencoded serializer: a space as "+", and !'()~ escaped too
    toString() { return this._list.map(([k, v]) => formEncode(k) + "=" + formEncode(v)).join("&"); }
    _update() { if (this._url) this._url._search = this._list.length ? "?" + this.toString() : ""; }
  }
  const formEncode = v => encodeURIComponent(String(v).isWellFormed() ? v : String(v).toWellFormed())
    .replace(/[!'()~]/g, c => "%" + c.charCodeAt(0).toString(16).toUpperCase()).replace(/%20/g, "+");
  // The URL Standard's userinfo percent-encode set: C0 controls, space, '"#<>?`{}' (the path set)
  // and '/:;=@[\\]^|', DEL and every non-ASCII code point (as UTF-8); the rest is kept
  const USERINFO_SET = /[\u0000-\u0020"#<>?`{}\/:;=@[\\\]^|\u007f-\uffff]/;
  const encodeUserinfo = v => arrayFrom(v, c => (USERINFO_SET.test(c) ? encodeURIComponent(c.isWellFormed() ? c : "\ufffd") : c)).join("");
  const SPECIAL_DEFAULT_PORTS = { "http:": 80, "https:": 443, "ws:": 80, "wss:": 443, "ftp:": 21 };
  class URL {
    constructor(input, base = undefined) {
      brand(this, URL);
      const href = base === undefined ? String(input) : resolve(input, base instanceof URL ? base.href : resolve(String(base), "about:blank"));
      const m = URL_RE.exec(href.trim());
      if (!m) throw new TypeError("Invalid URL: " + href);
      [, this.protocol, this._user, this.hostname, this.port, this._path, this._search, this._hash] = m;
      this.protocol = this.protocol.toLowerCase();
      this.hostname = (this.hostname || "").toLowerCase();
      // the URL Standard's host parser: a bracketed host is an IPv6 address; any other host has no
      // forbidden host code point ("http://[::1" fails, as in Firefox)
      if (this.hostname.startsWith("[") ? !/^\[[0-9a-f:.]+\]$/.test(this.hostname) : /[\u0000\t\n\r #/:<>?@[\\\]^|]/.test(this.hostname)) {
        throw new TypeError("Invalid URL: " + href);
      }
      // the URL Standard's port state: a number up to 65535, and none when it is the special scheme's
      // default ("https://a:443/" is "https://a/", so its origin is "https://a")
      if (this.port) {
        const port = Number(this.port);
        if (port > 65535) throw new TypeError("Invalid URL: " + href);
        this.port = port === SPECIAL_DEFAULT_PORTS[this.protocol] ? "" : String(port);
      }
      this.port = this.port || "";
      this._user = this._user || "";
      this._path = this.hostname ? removeDots(this._path || "/") : this._path;
      this._search = this._search && this._search !== "?" ? this._search : "";
      this.hash = this._hash || "";
    }
    get host() { return this.hostname + (this.port ? ":" + this.port : ""); }
    // the URL Standard's origin: a blob: URL's is its path's, when that is an http(s) URL; a special
    // scheme's (not file:) is its scheme, host and port; any other's is opaque ("foo://a.com" is "null")
    get origin() {
      if (this.protocol === "blob:") {
        try { const inner = new URL(this._path); return /^https?:$/.test(inner.protocol) ? inner.origin : "null"; } catch (e) { return "null"; }
      }
      return this.hostname && this.protocol in SPECIAL_DEFAULT_PORTS ? this.protocol + "//" + this.host : "null";
    }
    get pathname() { return this._path; }
    set pathname(p) { this._path = p.startsWith("/") ? p : "/" + p; }
    // An empty fragment serializes as a trailing #, although URL.hash reads as "".
    get hash() { return this._hash === "#" ? "" : this._hash; }
    set hash(h) {
      h = String(h);
      if (!h) { this._hash = ""; return; }
      const fragment = (h.startsWith("#") ? h.slice(1) : h).toWellFormed();
      this._hash = "#" + arrayFrom(fragment, c => /[\u0000-\u0020"<>`\u007f-\uffff]/.test(c) || c.codePointAt(0) > 0xffff ? encodeURIComponent(c) : c).join("");
    }
    get search() { return this._search; }
    set search(s) { s = String(s); this._search = s && s !== "?" ? (s.startsWith("?") ? s : "?" + s) : ""; delete this._params; }
    get searchParams() {
      if (!this._params) { this._params = new URLSearchParams(this._search); this._params._url = this; }
      return this._params;
    }
    get username() { return this._user.split(":")[0]; }
    get password() { return this._user.split(":")[1] || ""; }
    // the URL Standard's username and password setters: nothing for a URL that cannot have them (no
    // host, or file:), else the value percent-encoded with the userinfo set
    set username(v) { if (this.hostname && this.protocol !== "file:") this._setUserinfo(encodeUserinfo(String(v)), this.password); }
    set password(v) { if (this.hostname && this.protocol !== "file:") this._setUserinfo(this.username, encodeUserinfo(String(v))); }
    _setUserinfo(user, password) { this._user = user + (password ? ":" + password : ""); }
    get href() {
      const auth = this._user ? this._user + "@" : "";
      return this.protocol + (this.hostname ? "//" + auth + this.host : "") + this._path + this._search + this._hash;
    }
    set href(v) { objectAssign(this, new URL(v)); }
    toString() { return this.href; }
    toJSON() { return this.href; }
    static canParse(u, b) { try { new URL(u, b); return true; } catch (e) { return false; } }
  }
  define(global, "URL", URL);
  // ([LegacyWindowAlias=webkitURL])
  if (!isWorker) define(global, "webkitURL", URL);
  pairIterable(URLSearchParams, "URLSearchParams", o => o._list);
  define(global, "URLSearchParams", URLSearchParams);

  // ---- the page's address, the browser's identity ----

  let pageURL = new URL("about:blank");
  // (the pieces' view of it as it is now)
  const currentPageURL = () => pageURL;
  // the document's principal URL, which document.cookie reads (its host and path): the URL it was
  // loaded at, not where pushState moved it; an about:blank or about:srcdoc frame's is its parent's
  let principalURL = null;
  const inheritedPrincipal = () => {
    try { return global.parent.__mrt.principalURL(); } catch (e) { return global.parent.location.href; }
  };
  // Document::GetDocumentURIAsReferrer: the document's URL, as pushState moved it; an about:srcdoc
  // frame's is its parent's (a worker's: its script's URL)
  referrerURL = () => {
    if (isWorker || pageURL.href !== "about:srcdoc") return pageURL.href;
    try { return global.parent.location.href; } catch (e) { return ""; }
  };
  // The document's referrer policy from <meta name=referrer> (HTMLMetaElement::MetaAddedOrChanged,
  // Document::UpdateReferrerInfoFromMeta): each such element put in the document, or whose content
  // changed, since the last request sets it, in document order, when its content is a policy (the
  // legacy tokens too); removing one does not undo it. An about: frame without one has its parent's.
  {
    let policy = "";
    const seen = new WeakMap();
    const LEGACY = new Map([["never", "no-referrer"], ["default", "no-referrer-when-downgrade"], ["always", "unsafe-url"],
      ["origin-when-crossorigin", "origin-when-cross-origin"]]);
    const POLICIES = new Set(["no-referrer", "no-referrer-when-downgrade", "origin", "origin-when-cross-origin", "same-origin",
      "strict-origin", "strict-origin-when-cross-origin", "unsafe-url"]);
    docMetaReferrer = () => {
      if (isWorker || !global.document) return "";
      const metas = global.document.getElementsByTagName("meta");
      for (let i = 0; i < metas.length; i++) {
        const m = metas[i], name = m.getAttribute("name");
        if (name === null || name.toLowerCase() !== "referrer") continue;
        const content = m.getAttribute("content");
        if (seen.has(m) && seen.get(m) === content) continue;
        seen.set(m, content);
        const v = (content || "").replace(/^[\t\n\f\r ]+|[\t\n\f\r ]+$/g, "").toLowerCase();
        const p = LEGACY.get(v) || (POLICIES.has(v) ? v : "");
        if (p) policy = p;
      }
      if (!policy && isFrameWindow && pageURL.protocol === "about:") {
        try { return global.parent.__mrt.metaReferrer(); } catch (e) {}
      }
      return policy;
    };
    global.__mrt.metaReferrer = () => docMetaReferrer();
  }
  // Location (Location.webidl): a setter or method that changes the URL navigates (navigateTo,
  // below): to another document through the driver, or in this one when only the fragment differs.
  // A part's setter navigates to the URL with that part changed (Location::SetProtocol and the rest).
  // The object is a Location (an illegal constructor whose prototype holds nothing else) and its
  // members are its own, as Location.webidl's [LegacyUnforgeable] makes them (made non-configurable
  // at the end of this file, once named; GAPS B289).
  const withPart = (part, v) => { const u = new URL(pageURL.href); u[part] = String(v); return u.href; };
  const Location = { Location: function () { throw new TypeError("Illegal constructor."); } }.Location;
  defineOwn(Location.prototype, Symbol.toStringTag, { value: "Location", configurable: true });
  if (!isWorker) define(global, "Location", Location);
  const location = brand(objectSetPrototypeOf({
    get href() { return pageURL.href; },
    set href(v) { navigateTo(String(v), {}); },
    get origin() { return pageURL.origin; },
    get protocol() { return pageURL.protocol; },
    set protocol(v) { navigateTo(withPart("protocol", v), {}); },
    get host() { return pageURL.host; },
    set host(v) { navigateTo(withPart("host", v), {}); },
    get hostname() { return pageURL.hostname; },
    set hostname(v) { navigateTo(withPart("hostname", v), {}); },
    get port() { return pageURL.port; },
    set port(v) { navigateTo(withPart("port", v), {}); },
    get pathname() { return pageURL.pathname; },
    set pathname(v) { navigateTo(withPart("pathname", v), {}); },
    get search() { return pageURL.search; },
    set search(v) { navigateTo(withPart("search", v), {}); },
    get hash() { return pageURL.hash; },
    // (Location::SetHash: a fragment navigation, also to the same fragment)
    set hash(h) { h = String(h); navigateTo(pageURL.href.replace(/#.*$/s, "") + "#" + (h.startsWith("#") ? h.slice(1) : h), {}); },
    assign(u) { navigateTo(String(u), {}); },
    replace(u) { navigateTo(String(u), { replace: true }); },
    reload() { navigateTo(pageURL.href, { replace: true, reload: true }); },
    toString() { return pageURL.href; },
  }, Location.prototype));
  defineOwn(location, "valueOf", { value: Object.prototype.valueOf, writable: true, enumerable: false, configurable: true });
  defineOwn(location, Symbol.toPrimitive, { value: undefined, writable: false, enumerable: false, configurable: false });
  getter(global, "location", () => location, v => location.assign(v));
  // a document without a browsing context (createHTMLDocument's, DOMParser's) has no location
  if (!isWorker) getter(Document.prototype, "location", function () { return this === global.document ? location : null; },
    function (v) { if (this === global.document) location.assign(v); });
  // a document createHTMLDocument, createDocument or new Document() made is at about:blank
  // (DOC_ABOUT_BLANK, 32), one made from the page (DOMParser's, XHR's) at the page's URL
  const documentURL = doc => (__mrtNodeFlags(doc) & 32 ? "about:blank" : pageURL.href);
  if (!isWorker) getter(Document.prototype, "URL", function () { return documentURL(this); });
  if (!isWorker) getter(Document.prototype, "documentURI", function () { return documentURL(this); });
  // Node.baseURI (WebIDL: on Node, not Document): the node's base URL (nodeBase, below)
  if (!isWorker) getter(Node.prototype, "baseURI", function () { return nodeBase(this); });
  // document.domain (HTML #relaxing-the-same-origin-restriction, Gecko's Document::GetDomain and
  // SetDomain): the origin's effective domain, the domain a setter left on the window's principal
  // (__mrtWindows 18) or else the host. Setting it to the host or a dot-suffix of it no shorter
  // than its registrable domain makes that the origin domain, so two windows of one site that both
  // set it are same origin-domain and reach each other's documents (SameOriginGlobals in the C++
  // layer). Thrown at as Gecko does: a document without a browsing context (not its window's), an
  // empty value, an opaque origin, any other value; ignored in an origin-keyed agent cluster (a
  // cross-origin isolated one; Firefox's Origin-Agent-Cluster default is off). The runtime has no
  // sandboxing flags (the sandboxed document.domain browsing context flag) nor Permissions-Policy.
  const effectiveDomain = () => __mrtWindows(18) ?? pageURL.hostname;
  if (!isWorker) getter(Document.prototype, "domain", () => effectiveDomain(), function (v) {
    const value = String(v);
    const deny = () => new DOMException("The operation is insecure.", "SecurityError");
    if (this !== global.document || __mrtWindows(5, global) || value === "" || global.origin === "null") throw deny();
    // the value as a host (Gecko's CreateInheritingURIForHost: the port and credentials dropped)
    let host;
    try {
      const u = new URL(`${pageURL.protocol}//${value}/`);
      if (u.pathname !== "/" || u.search || u.hash) throw 0;
      host = u.hostname;
    } catch (e) { throw deny(); }
    const current = effectiveDomain();
    let ok = current === host;
    if (!ok && current.length > host.length && current.endsWith("." + host)) {
      // no shorter than the host's registrable domain (the eTLD service's base domain; an IP
      // address has none)
      const site = siteOf(`${pageURL.protocol}//${current}/`);
      const base = site === null ? null : site.slice(site.indexOf("://") + 3);
      ok = base !== null && current.endsWith(base) && host.length >= base.length;
    }
    if (!ok) throw deny();
    if (global.crossOriginIsolated) return;
    __mrtWindows(17, host);
  });
  // (a navigated document's: the referrer its request sent, mini_realsites.py's env `navigation`)
  if (!isWorker) getter(Document.prototype, "referrer", () => (!isFrameWindow && env.navigation && env.navigation.referrer) || "");
  let readyState = "loading";
  if (!isWorker) getter(Document.prototype, "readyState", () => readyState);

  // ---- the load event: what blocks it (Gecko's Document::BlockOnload and the document's load group) ----
  //
  // The window's load waits for what the document started loading before it: a script inserted by
  // script, until it has run and fired its load or error (its channel is in the document's load
  // group); an async XMLHttpRequest, until loadend; a stylesheet link inserted by script, until its
  // load or error; a frame, until its own load (nsDocShell blocks the parent document while a frame
  // loads; a cross-origin frame until its load reaches the embedder, BrowserBridgeChild's
  // UnblockOwnerDocsLoadEvent). fetch() blocks nothing here: the bridge answers it at once. Once the
  // document is parsed (documentLoaded), the load fires when nothing blocks it, in a task after the
  // last unblocking (Document::UnblockOnload posts DoUnblockOnload). A new document in the window
  // (a frame navigated) starts again; the old one's unblockings then do nothing.
  let onloadBlockCount = 0, loadArmed = false, loadFired = false, onLoaded = null, loadGeneration = 0;
  // what blocks it now, by what it is (__mrt.onloadBlockers, for looking into a site)
  const onloadBlockers = new Set();
  // the unblocking of what started after the load event: nothing (task 9f3f1: capture.js knows it by
  // name, so a load the runtime queued after the load event is saved)
  const unblockNothing = () => {};
  // Blocks the load event; the function returned unblocks it (once). Nothing after the load.
  function blockOnload(what = "") {
    if (loadFired) return unblockNothing;
    const generation = loadGeneration;
    onloadBlockCount++;
    const blocker = { what };
    onloadBlockers.add(blocker);
    let done = false;
    return () => {
      if (done || generation !== loadGeneration) return;
      done = true;
      onloadBlockers.delete(blocker);
      if (--onloadBlockCount === 0 && loadArmed) global.__mrt.queueTask(fireLoad);
    };
  }
  function fireLoad() {
    if (loadFired || !loadArmed || onloadBlockCount !== 0) return;
    scrollInitialFragment();
    loadFired = true;
    global.__mrt.setReadyState("complete");
    global.__mrt.fireWindowLoad();
    const then = onLoaded;
    onLoaded = null;
    if (then) then();
  }
  if (!isWorker) define(Document.prototype, "hasFocus", () => true);
  let currentScript = null;
  if (!isWorker) getter(Document.prototype, "currentScript", () => currentScript);
  // (the url is for an API process, SPEC decision 27; the bridge tab reads its own document's)
  const cookiePrincipal = () => principalURL === null ? (isFrameWindow ? inheritedPrincipal() : pageURL.href) : principalURL;
  if (!isWorker) getter(Document.prototype, "cookie", () => bridge("cookie", { url: cookiePrincipal() }), v => { bridge("cookie", { url: cookiePrincipal(), value: String(v) }); });

  // navigator is a Navigator: what is set on it here is moved to Navigator.prototype at the end of
  // this file (navigatorMembers), where Gecko's bindings have them (GAPS B289)
  const Navigator = { Navigator: function () { throw new TypeError("Illegal constructor."); } }.Navigator;
  defineOwn(Navigator.prototype, Symbol.toStringTag, { value: "Navigator", configurable: true });
  if (!isWorker) define(global, "Navigator", Navigator);
  const navigator = objectAssign(brand(objectCreate(Navigator.prototype)), env.navigator);
  navigator.webdriver = false;
  navigator.javaEnabled = () => false;
  // A beacon is queued and the call returns (B222): in the HTTP viewer it is a live fetch job of
  // the API process, polled to its end in timer tasks and never answered to the page, so the task
  // that sent it (Google's click handlers send several) does not wait for the transfer.
  navigator.sendBeacon = (url, data) => {
    try {
      const request = { url: resolve(url, pageURL.href), method: "POST", body: data == null ? null : String(data), noBody: true };
      if (env.fetchAsync) request.call = "start";
      const r = bridge("fetch", request);
      if (r && r.job) receiveResponse(r).catch(() => {});
      return true;
    } catch (e) { return false; }
  };
  // Media Session: nothing plays, so what a site sets is kept and never used
  navigator.mediaSession = { metadata: null, playbackState: "none", setActionHandler() {}, setPositionState() {}, setMicrophoneActive() {}, setCameraActive() {} };
  define(global, "MediaMetadata", class MediaMetadata { constructor(init = {}) { objectAssign(this, { title: "", artist: "", album: "", artwork: [] }, init); } });
  // navigator.plugins and navigator.mimeTypes (Gecko's nsPluginArray, nsPluginElement, nsMimeTypeArray,
  // nsMimeType): the HTML spec's hard-coded PDF viewer plugins, five plugins sharing two MIME types,
  // none when the PDF viewer is off (ForceNoPlugins, Firefox's navigator.pdfViewerEnabled). Indexed
  // items are own read-only enumerable properties, named items own unenumerable ones
  // ([LegacyUnenumerableNamedProperties]); expandos stay. X's Castle reads them as its module loads.
  if (!isWorker) {
    const states = new WeakMap();
    // the interface, its members from each object in turn, in WebIDL's order (getters copied as getters)
    const iface = (name, ...members) => {
      const C = { [name]: function () { throw new TypeError("Illegal constructor."); } }[name];
      for (const m of members) {
        for (const [key, value] of objectEntries(objectGetOwnPropertyDescriptors(m))) {
          defineOwn(C.prototype, key, { ...value, enumerable: true });
        }
      }
      defineOwn(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
      define(global, name, C);
      return C;
    };
    const state = (self, member, name) => {
      const st = self !== null && typeof self === "object" ? states.get(self) : undefined;
      if (!st || st.iface !== name) throw new TypeError(`'${member}' called on an object that does not implement interface ${name}.`);
      return st;
    };
    const args = (n, name, member) => {
      if (n < 1) throw new TypeError(`${name}.${member}: At least 1 argument required, but only 0 passed`);
    };
    // an indexed and named collection's members (IndexedGetter, NamedGetter, Length)
    const collection = name => ({
      item(index) { args(arguments.length, name, "item"); return state(this, "item", name).items[Number(index) >>> 0] || null; },
      namedItem(n) { args(arguments.length, name, "namedItem"); const st = state(this, "namedItem", name); return st.items.find(x => states.get(x).name === String(n)) || null; },
    });
    const length = name => ({ get length() { return state(this, "get length", name).items.length; } });
    const PluginArray = iface("PluginArray", { refresh() { state(this, "refresh", "PluginArray"); } }, collection("PluginArray"), length("PluginArray"));
    const Plugin = iface("Plugin", collection("Plugin"), {
      get description() { state(this, "get description", "Plugin"); return "Portable Document Format"; },
      get filename() { state(this, "get filename", "Plugin"); return "internal-pdf-viewer"; },
      get name() { return state(this, "get name", "Plugin").name; },
    }, length("Plugin"));
    const MimeTypeArray = iface("MimeTypeArray", collection("MimeTypeArray"), length("MimeTypeArray"));
    const MimeType = iface("MimeType", {
      get type() { return state(this, "get type", "MimeType").name; },
      get description() { state(this, "get description", "MimeType"); return "Portable Document Format"; },
      get suffixes() { state(this, "get suffixes", "MimeType"); return "pdf"; },
      get enabledPlugin() { return state(this, "get enabledPlugin", "MimeType").plugin; },
    });
    for (const C of [PluginArray, Plugin, MimeTypeArray]) {
      defineOwn(C.prototype, Symbol.iterator, { value: Array.prototype.values, writable: true, configurable: true });
    }
    // an object of the interface, its items as own properties: indexes, then names
    const make = (C, st, items) => {
      const o = brand(objectCreate(C.prototype));
      states.set(o, objectAssign(st, { iface: C.name, items }));
      items.forEach((x, i) => defineOwn(o, i, { value: x, writable: false, enumerable: true, configurable: true }));
      for (const x of items) defineOwn(o, states.get(x).name, { value: x, writable: false, enumerable: false, configurable: true });
      return o;
    };
    const on = env.navigator.pdfViewerEnabled !== false;
    const names = ["PDF Viewer", "Chrome PDF Viewer", "Chromium PDF Viewer", "Microsoft Edge PDF Viewer", "WebKit built-in PDF"];
    const mimeTypes = [], plugins = [];
    const main = brand(objectCreate(Plugin.prototype));
    for (const type of ["application/pdf", "text/pdf"]) {
      const m = brand(objectCreate(MimeType.prototype));
      states.set(m, { iface: "MimeType", name: type, plugin: main });
      mimeTypes.push(m);
    }
    const mimeTypeItems = on ? mimeTypes : [];
    // each plugin's items are the MIME type array's (nsPluginElement::IndexedGetter)
    const pluginOf = (o, name) => {
      states.set(o, { iface: "Plugin", name, items: mimeTypeItems });
      mimeTypeItems.forEach((x, i) => defineOwn(o, i, { value: x, writable: false, enumerable: true, configurable: true }));
      for (const x of mimeTypeItems) defineOwn(o, states.get(x).name, { value: x, writable: false, enumerable: false, configurable: true });
      return o;
    };
    plugins.push(pluginOf(main, names[0]));
    for (const name of names.slice(1)) plugins.push(pluginOf(brand(objectCreate(Plugin.prototype)), name));
    navigator.plugins = make(PluginArray, {}, on ? plugins : []);
    navigator.mimeTypes = make(MimeTypeArray, {}, mimeTypeItems);
  }
  define(global, "navigator", navigator);
  define(global, "screen", objectAssign({}, env.screen));
  define(global, "devicePixelRatio", 1);
  // The window's viewport in CSS px (DESIGN, "The frames' layout (S5)"): the page's is the bridge
  // tab's; a frame window's is its frame element's content box in its parent's layout (flushed), and
  // 0 by 0 while the element has no frame (nsGlobalWindowOuter::GetInnerSize with no pres shell). A
  // runtime of its own for a cross-origin frame has the frame's size as its page's (--viewport).
  const viewportSize = isFrameWindow
    ? () => { const v = __mrtViewport(global.document); return v ? { width: v[0], height: v[1] } : { width: 0, height: 0 }; }
    : () => ({ width: env.innerWidth, height: env.innerHeight });
  // The layout viewport (the initial containing block), which the root's client size and width media
  // queries use: the window's inner size, except in the top window of a page Firefox zooms out
  // (task 32794: a page with no <meta name=viewport> on Fenix is laid out 980 px wide, its innerWidth
  // and innerHeight are the zoomed-out visual viewport, 1002 x 1874 on Amazon); realsite --viewport
  // is its layout size then, and env's inner size Firefox's
  const layoutSize = isFrameWindow
    ? viewportSize
    : () => { const v = __mrtViewport(global.document); return v ? { width: v[0], height: v[1] } : viewportSize(); };
  if (isFrameWindow) {
    // [Replaceable] attributes: a page's assignment makes an own value
    const replaceable = (name, get) => getter(global, name, get, v => define(global, name, v));
    replaceable("innerWidth", () => viewportSize().width);
    replaceable("innerHeight", () => viewportSize().height);
  } else {
    define(global, "innerWidth", env.innerWidth);
    define(global, "innerHeight", env.innerHeight);
  }
  define(global, "outerWidth", env.outerWidth ?? env.innerWidth);
  define(global, "outerHeight", env.outerHeight ?? env.innerHeight);
  // The page document's root scroll position in CSS px (task 846d): the bridge tab's in interactive
  // mode (each event the tab sends carries its offset), or where the page's own scrolling put it; a
  // frame window's document does not scroll here (0, 0). Layout reads follow it (__mrtRootScroll:
  // the canvas frame placed at minus it, so boxes, elementFromPoint and IntersectionObserver are in
  // client coordinates while fixed boxes stay). A change by the page posts one `scroll` at the
  // document for the next refresh tick (ScrollContainerFrame::PostScrollEvent), `scrollend` right
  // after it (an instant scroll ends there; Firefox delivers it before that tick's
  // IntersectionObserver entries), and numbers itself
  // (`seq`) for the tab (mirrorFlush's "scroll" op): an offset from the tab counts only once the tab
  // has applied the page's last change. Instant only: `behavior: "smooth"` jumps (GAPS B155).
  // Reading x or y first takes what scroll anchoring moved (takeScrollAdjustments, below).
  // `anchors`: the numbers scroll anchoring took since the page's last own scroll (anchorDelta).
  const rootScroll = {
    _x: 0, _y: 0, seq: 0, sent: 0, posted: false, anchors: [],
    get x() { syncScrollAdjustments(false); return this._x; },
    get y() { syncScrollAdjustments(false); return this._y; },
  };
  const setRootScroll = (x, y) => {
    syncScrollAdjustments(false);
    rootScroll._x = x;
    rootScroll._y = y;
    __mrtRootScroll(x, y);
    // the next refresh tick updates the intersection observations (the scroll moved the targets)
    if (shared.intersectionObservers) shared.intersectionObservers.scheduled = true;
  };
  // the scroll range: the scrolling element's scroll size less the scroll port (the viewport)
  const scrollRange = () => {
    const el = document.scrollingElement;
    if (!el) return [0, 0];
    const v = viewportSize();
    return [mathMax(0, el.scrollWidth - v.width), mathMax(0, el.scrollHeight - v.height)];
  };
  // ScrollContainerFrame::ScrollToCSSPixels, instant: clamped to the range, whole pixels (`round`:
  // half up, or half down for scrollIntoView, whose range lets Gecko take the lower pixel)
  function pageScrollTo(x, y, round = mathRound) {
    if (isFrameWindow || isWorker) return;
    const [mx, my] = scrollRange();
    x = round(mathMin(mathMax(0, x), mx));
    y = round(mathMin(mathMax(0, y), my));
    if (x === rootScroll.x && y === rootScroll.y) return;
    setRootScroll(x, y);
    rootScroll.seq++;
    rootScroll.anchors.length = 0;
    postRootScrollEvents();
  }
  // one scroll and scrollend at the document for the next refresh tick, for a change of the root offset
  function postRootScrollEvents() {
    if (rootScroll.posted) return;
    rootScroll.posted = true;
    global.__mrt.requestScroll(() => {
      rootScroll.posted = false;
      // a WidgetGUIEvent: a UIEvent, cancelable; scrollend is not cancelable
      for (const [type, cancelable] of [["scroll", true], ["scrollend", false]]) {
        const e = new UIEvent(type, { bubbles: true, cancelable, view: global });
        trustEvent(e);
        document.dispatchEvent(e);
      }
    });
  }
  // the arguments of scroll(), scrollTo() and scrollBy() (window's and Element's): (x, y) or
  // ScrollToOptions, as [left, top] with undefined for a member not given; non-finite numbers are 0
  // (mozilla::ToZeroIfNonfinite)
  function scrollArgs(args, what) {
    const num = v => { const n = Number(v); return numberIsFinite(n) ? n : 0; };
    if (args.length >= 2) return [num(args[0]), num(args[1])];
    const o = args[0];
    if (o === undefined || o === null) return [undefined, undefined];
    if (typeof o !== "object" && typeof o !== "function") throw new TypeError(`${what}: Argument 1 can't be converted to a dictionary.`);
    return [o.left === undefined ? undefined : num(o.left), o.top === undefined ? undefined : num(o.top)];
  }
  const scrollTo = (args, what) => { const [l, t] = scrollArgs(args, what); pageScrollTo(l ?? rootScroll.x, t ?? rootScroll.y); };
  const scrollBy = (args, what) => { const [l, t] = scrollArgs(args, what); pageScrollTo(rootScroll.x + (l ?? 0), rootScroll.y + (t ?? 0)); };
  // Element scroll containers (task 0bec4): an element with a frame whose `overflow` is not `visible`
  // or `clip` (other than the scrolling element) scrolls its content by its own offset in CSS px,
  // kept here per element and shared by the windows (`byElement`: {x, y, seq, sent, posted}). Layout
  // reads follow it (__mrtElementScroll: the container's children moved by minus it). A change by the
  // page posts one `scroll` and `scrollend` at the element for the next refresh tick, not bubbling
  // (ScrollContainerFrame::FireScrollEvent for an element), and numbers itself (`seq`) for the tab
  // (mirrorFlush's "escroll" op); the tab's own scrolling of the element comes back as its scroll
  // event with the offset (fireViewerInput). Smooth scrolling below (elementSmoothScrollTo); no
  // snapping (GAPS B155).
  const elementScroll = share("elementScroll", () => ({ byElement: new Map(), seq: 0, changed: false, anchors: new Map() }));
  const isScrollContainer = el => {
    if (isWorker || !el.isConnected || isScrollingElement(el) || __mrtBorderBox(el) === null) return false;
    const style = el.ownerDocument.defaultView?.getComputedStyle(el);
    const scrolls = v => v !== "visible" && v !== "clip";
    return !!style && (scrolls(style.overflowX) || scrolls(style.overflowY));
  };
  const elementOffset = el => (syncScrollAdjustments(false), elementScroll.byElement.get(el) || { x: 0, y: 0 });
  const setElementScroll = (el, x, y) => {
    syncScrollAdjustments(false);
    let state = elementScroll.byElement.get(el);
    if (!state) elementScroll.byElement.set(el, state = { x: 0, y: 0, seq: 0, sent: 0, posted: false });
    state.x = x;
    state.y = y;
    __mrtElementScroll(el, x, y);
    if (shared.intersectionObservers) shared.intersectionObservers.scheduled = true;
    return state;
  };
  // an offset clamped to the element's scroll range (scroll size less client size), whole pixels as
  // pageScrollTo
  const clampElementScroll = (el, x, y, round) => {
    const [cw, ch, sw, sh] = __mrtClientScroll(el);
    return [round(mathMin(mathMax(0, x), mathMax(0, sw - cw))), round(mathMin(mathMax(0, y), mathMax(0, sh - ch)))];
  };
  // the page moved the element: its new offset, numbered for the tab's "escroll"
  const moveElementScroll = (el, x, y) => {
    const state = setElementScroll(el, x, y);
    state.seq = ++elementScroll.seq;
    elementScroll.changed = true;
    elementScroll.anchors.delete(el);
    return state;
  };
  // ScrollContainerFrame::ScrollToCSSPixels on an element's, instant: clamped to its scroll range.
  // It ends a smooth scroll of the element going on (CompleteAsyncScroll), even when it does not move.
  function elementScrollTo(el, x, y, round = mathRound) {
    [x, y] = clampElementScroll(el, x, y, round);
    const old = elementOffset(el);
    if (old.smooth) old.smooth = null;
    if (x === old.x && y === old.y) return;
    postElementScrollEvents(el, moveElementScroll(el, x, y));
  }
  // one scroll and scrollend at element `el` (scroll state `state`) for the next refresh tick
  function postElementScrollEvents(el, state) {
    if (state.posted) return;
    state.posted = true;
    global.__mrt.requestScroll(() => {
      state.posted = false;
      for (const [type, cancelable] of [["scroll", true], ["scrollend", false]]) {
        const e = new UIEvent(type, { bubbles: false, cancelable, view: null });
        trustEvent(e);
        el.dispatchEvent(e);
      }
    });
  }
  // CSS scroll anchoring (GAPS B429, task f8bfa): the layout keeps each scroll container's anchor node
  // where it was in the scroll port, after a flush whose changes moved it (mrt-layout
  // ScrollAnchorContainer.rs), and moves the runtime's offset itself. What it moved is taken here
  // before the scroll state is read or changed (rootScroll's x and y, elementOffset, setRootScroll,
  // setElementScroll), and becomes a scroll of the page's: numbered for the tab (its "scroll" and
  // "escroll" ops, so that the tab's older offsets do not undo it), with a scroll and scrollend for
  // the next refresh tick (Gecko's ScrollToInternal, ScrollOrigin::Relative, instant). With `flush`
  // the page's layout is flushed first, as reading an offset does in Gecko. The page window takes
  // them for every window of the page (anchorSync): the root's offset is its own.
  //
  // An adjustment is relative, as in Gecko (GAPS B433, task bc1ac): an offset the tab had before it
  // is still the owner's, in the layout from before the change (the owner scrolled the copy while the
  // change was on its way). Each adjustment since the page's own last scroll of the container is kept
  // as {from, dx, dy} (`from`: the container's number before it): the tab's offset at number `from`
  // or later is taken with the adjustments after it added (anchorDelta), and the tab is sent what
  // they moved with the offset, which it adds to its own (the "scroll" and "escroll" ops' delta).
  const anchorSync = share("anchorSync", () => ({ take: null, taking: false }));
  const ANCHORS_KEPT = 64;
  const keepAnchor = (list, from, dx, dy) => {
    list.push({ from, dx, dy });
    if (list.length > ANCHORS_KEPT) list.shift();
  };
  // What the adjustments in `list` moved after number `seq`: [dx, dy], or null when something other
  // than scroll anchoring changed the offset since (the page's own scroll), or nothing did
  function anchorDelta(list, seq) {
    const at = list ? list.findIndex(a => a.from === seq) : -1;
    if (at < 0) return null;
    let dx = 0, dy = 0;
    for (let i = at; i < list.length; i++) { dx += list[i].dx; dy += list[i].dy; }
    return [dx, dy];
  }
  function takeScrollAdjustments(flush) {
    if (anchorSync.taking) return;
    anchorSync.taking = true;
    let moved;
    try { moved = __mrtScrollAdjustments(flush); } finally { anchorSync.taking = false; }
    if (moved === null) return;
    for (let i = 0; i < moved.length; i += 3) {
      const el = moved[i], x = moved[i + 1], y = moved[i + 2];
      if (el === null) {
        if (x === rootScroll._x && y === rootScroll._y) continue;
        keepAnchor(rootScroll.anchors, rootScroll.seq, x - rootScroll._x, y - rootScroll._y);
        rootScroll._x = x;
        rootScroll._y = y;
        rootScroll.seq++;
        postRootScrollEvents();
      } else {
        let state = elementScroll.byElement.get(el);
        if (!state) elementScroll.byElement.set(el, state = { x: 0, y: 0, seq: 0, sent: 0, posted: false });
        if (x === state.x && y === state.y) continue;
        let anchors = elementScroll.anchors.get(el);
        if (!anchors) elementScroll.anchors.set(el, anchors = []);
        keepAnchor(anchors, state.seq, x - state.x, y - state.y);
        state.x = x;
        state.y = y;
        state.seq = ++elementScroll.seq;
        elementScroll.changed = true;
        postElementScrollEvents(el, state);
      }
      if (shared.intersectionObservers) shared.intersectionObservers.scheduled = true;
    }
  }
  if (!isWorker && !isFrameWindow) {
    anchorSync.take = takeScrollAdjustments;
    // the refresh tick's paint flushes a scrolled page whose DOM changed since (prelude.js)
    let syncedGeneration = -1;
    const scrolled = () => rootScroll._x !== 0 || rootScroll._y !== 0 || elementScroll.byElement.size > 0;
    shared.refresh.scrollSync = {
      wanted: () => scrolled() && __mrtRefresh(1) !== syncedGeneration,
      run() {
        if (!scrolled()) return;
        syncedGeneration = __mrtRefresh(1);
        takeScrollAdjustments(true);
      },
    };
  }
  function syncScrollAdjustments(flush) {
    if (!isWorker && anchorSync.take) anchorSync.take(flush);
  }
  // Smooth scrolling of an element (task 2b594): Gecko's ScrollAnimationMSDPhysics, which
  // scrollIntoView, scroll, scrollTo, scrollBy and the scrollTop/scrollLeft setters use for
  // `behavior: "smooth"`, or for "auto" on an element styled `scroll-behavior: smooth`. The offset
  // follows a critically damped spring (layout.css.scroll-behavior.spring-constant 250, damping
  // ratio 1) from where it is to the clamped destination: what is left after t ms is
  // (1 + wt) e^(-wt) of the way, w = sqrt(250) / 1000. Each refresh tick moves it and fires one
  // `scroll` at the element; `scrollend` follows once it is there (within half a pixel). A smooth
  // scroll during one starts again from where it is (Gecko keeps the velocity); an instant one ends
  // it. YouTube's shorts feed needs the scroll events of the frames between: its scroll handler
  // reacts one animation frame later, and only its second reaction puts the feed back after a Next
  // it was not ready for. Not done: snapping (GAPS B155), smooth scrolling of the document.
  const SPRING_W = mathSqrt(250) / 1000;
  const smoothBehavior = (el, behavior) =>
    behavior === "smooth" || ((behavior === undefined || behavior === "auto") &&
      el.ownerDocument.defaultView?.getComputedStyle(el).scrollBehavior === "smooth");
  function elementSmoothScrollTo(el, x, y, round = mathRound) {
    [x, y] = clampElementScroll(el, x, y, round);
    const old = elementOffset(el);
    if (x === old.x && y === old.y && !old.smooth) return;
    if (!elementScroll.byElement.has(el)) setElementScroll(el, old.x, old.y);
    const state = elementScroll.byElement.get(el);
    const smooth = state.smooth = { fromX: state.x, fromY: state.y, toX: x, toY: y, start: performance.now() };
    const step = () => {
      if (state.smooth !== smooth || !el.isConnected) return;
      const t = mathMax(0, performance.now() - smooth.start);
      const left = (1 + SPRING_W * t) * mathExp(-SPRING_W * t);
      const done = mathAbs(smooth.toX - smooth.fromX) * left < 0.5 && mathAbs(smooth.toY - smooth.fromY) * left < 0.5;
      const nx = done ? smooth.toX : mathRound(smooth.toX - (smooth.toX - smooth.fromX) * left);
      const ny = done ? smooth.toY : mathRound(smooth.toY - (smooth.toY - smooth.fromY) * left);
      const types = [];
      if (nx !== state.x || ny !== state.y) {
        moveElementScroll(el, nx, ny);
        types.push(["scroll", true]);
      }
      if (done) {
        state.smooth = null;
        types.push(["scrollend", false]);
      } else {
        global.__mrt.requestScroll(step);
      }
      for (const [type, cancelable] of types) {
        const e = new UIEvent(type, { bubbles: false, cancelable, view: null });
        trustEvent(e);
        el.dispatchEvent(e);
      }
    };
    global.__mrt.requestScroll(step);
  }
  // an element's scroll to (x, y): smooth or instant as `behavior` and its style say
  const scrollElement = (el, x, y, behavior, round) =>
    (smoothBehavior(el, behavior) ? elementSmoothScrollTo : elementScrollTo)(el, x, y, round);
  {
    // [Replaceable] attributes: a page's assignment makes an own value
    const replaceable = (name, get) => getter(global, name, get, v => define(global, name, v));
    // nsGlobalWindowOuter::GetScrollXY: a scrolled window flushes layout first (content that got
    // shorter, or scroll anchoring, may move the offset)
    const scrollXY = () => {
      if (rootScroll.x || rootScroll.y) syncScrollAdjustments(true);
      return rootScroll;
    };
    replaceable("scrollX", () => scrollXY().x);
    replaceable("scrollY", () => scrollXY().y);
    replaceable("pageXOffset", () => scrollXY().x);
    replaceable("pageYOffset", () => scrollXY().y);
  }
  // a frame's about:blank or about:srcdoc has its parent's origin (the principal it inherits)
  getter(global, "origin", () => (isFrameWindow && pageURL.protocol === "about:" ? global.parent.origin : pageURL.origin));
  // isSecureContext and crossOriginIsolated are defined by the C++ layer from the realm's options
  // (Firefox's answers for the page, mrt_js_new)
  // top, parent, frames, opener and closed are prelude.js's (the windows' relations)
  // window.name, the window's browsing-context name, kept by window in the windows' shared state so a
  // parent finds its frames by name whatever their origin (the named properties, "frames by name"
  // below). A frame's starts as its element's name attribute; Gecko keeps it in the BrowsingContext,
  // so a frame's navigations keep it (openSameSiteFrame carries it to a new window). `version` counts
  // the changes, for the parents' caches.
  const contextNames = share("contextNames", () => ({ byWindow: new WeakMap(), version: 0 }));
  const setContextName = (win, name) => { contextNames.byWindow.set(win, String(name)); contextNames.version++; };
  if (!isWorker) {
    if (isFrameWindow) {
      // (the initial about:blank is of its parent's origin, so its frame element is visible here)
      const frame = __mrtWindows(3);
      if (frame) setContextName(global, Element.prototype.getAttribute.call(frame, "name") ?? "");
    } else if (env.navigation && typeof env.navigation.name === "string") {
      // A frame of another site runs as this runtime's main window: its name is the one its
      // embedder's runtime gave with frameOpen (B390). Google's SafeFrame reads its ad from it.
      setContextName(global, env.navigation.name);
    }
    getter(global, "name", () => contextNames.byWindow.get(global) ?? "", v => setContextName(global, v));
  }

  // ---- base64 and text encoding ----

  const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  define(global, "btoa", s => {
    s = String(s);
    let out = "";
    for (let i = 0; i < s.length; i += 3) {
      const a = s.charCodeAt(i), b = s.charCodeAt(i + 1), c = s.charCodeAt(i + 2);
      if (a > 255 || b > 255 || c > 255) throw new DOMException("String contains an invalid character", "InvalidCharacterError");
      const n = (a << 16) | ((b || 0) << 8) | (c || 0);
      out += B64[n >> 18] + B64[(n >> 12) & 63] + (i + 1 < s.length ? B64[(n >> 6) & 63] : "=") + (i + 2 < s.length ? B64[n & 63] : "=");
    }
    return out;
  });
  define(global, "atob", s => {
    s = String(s).replace(/[\s=]/g, "");
    let out = "", bits = 0, n = 0;
    for (const ch of s) {
      const v = B64.indexOf(ch === "-" ? "+" : ch === "_" ? "/" : ch);
      if (v < 0) throw new DOMException("String contains an invalid character", "InvalidCharacterError");
      n = (n << 6) | v;
      bits += 6;
      if (bits >= 8) { bits -= 8; out += stringFromCharCode((n >> bits) & 255); }
    }
    return out;
  });
  // TextEncoder and TextDecoder are in the prelude

  // ---- fetch and XMLHttpRequest ----

  class Headers {
    constructor(init = undefined) {
      brand(this, Headers);
      this._map = new Map();
      if (init instanceof Headers) init.forEach((v, k) => this.append(k, v));
      else if (arrayIsArray(init)) for (const [k, v] of init) this.append(k, v);
      else if (init && typeof init === "object") for (const k of objectKeys(init)) this.append(k, init[k]);
    }
    append(k, v) { k = String(k).toLowerCase(); this._map.set(k, this._map.has(k) ? this._map.get(k) + ", " + v : String(v)); }
    set(k, v) { this._map.set(String(k).toLowerCase(), String(v)); }
    get(k) { const v = this._map.get(String(k).toLowerCase()); return v === undefined ? null : v; }
    has(k) { return this._map.has(String(k).toLowerCase()); }
    delete(k) { this._map.delete(String(k).toLowerCase()); }
    forEach(f, self) { for (const [k, v] of this._map) f.call(self, v, k, this); }
    keys() { return this._map.keys(); }
    values() { return this._map.values(); }
    entries() { return this._map.entries(); }
    [Symbol.iterator]() { return this._map.entries(); }
  }
  const bodyText = body => (body == null ? null : typeof body === "string" ? body : body instanceof URLSearchParams ? body.toString() : String(body));
  // Bodies keep their bytes (Gecko's BodyExtractor): an ArrayBuffer or a view is copied, text stays
  // a string until bytes are asked for; binary answers cross the bridge as base64 (YouTube's video
  // segments, which the page hands to a SourceBuffer)
  // (`label` names the argument for Web IDL's [AllowResizable] check, prelude.js's bufferChecks)
  const bufferChecks = global.__mrt.bufferChecks;
  const bytesOf = (v, label = "Value") => (bufferChecks(v, label), v instanceof ArrayBuffer ? new Uint8Array(v.slice(0))
    : ArrayBuffer.isView(v) ? new Uint8Array(v.buffer.slice(v.byteOffset, v.byteOffset + v.byteLength))
    : blobImplOf(v) ? readBlobImpl(blobImplOf(v)) : null);
  // BodyExtractor's content type for a Blob body: its type, when it has one
  // (task 33941) and a string's or URLSearchParams' type, as Fetch's "extract a body" gives them
  // (`made`: the page made it; fetch's Responses keep the network's headers)
  const setBlobContentType = (headers, body, made = true) => {
    if (headers.has("content-type")) return;
    if (!made) body = blobImplOf(body) ? body : null;
    if (typeof body === "string") { headers.set("content-type", "text/plain;charset=UTF-8"); return; }
    if (body instanceof URLSearchParams) { headers.set("content-type", "application/x-www-form-urlencoded;charset=UTF-8"); return; }
    const impl = blobImplOf(body);
    if (impl && impl.contentType) headers.set("content-type", impl.contentType);
  };
  // a body's bytes (a Request's or a Response's), and a Blob of them typed by the content type
  const bodyBlob = (bytes, headers) => createBlob(new MemoryBlobImpl(bytes, makeValidBlobType(headers.get("content-type") || "")));
  const fromBase64 = s => { const bin = atob(s), b = new Uint8Array(bin.length); for (let i = 0; i < bin.length; i++) b[i] = bin.charCodeAt(i); return b; };
  const toBase64 = b => { let bin = ""; for (let i = 0; i < b.length; i += 0x8000) bin += stringFromCharCode.apply(null, b.subarray(i, i + 0x8000)); return btoa(bin); };
  const bodyAsText = b => (typeof b === "string" ? b : new TextDecoder().decode(b));
  const bodyAsBytes = b => (typeof b === "string" ? new TextEncoder().encode(b) : b);
  // ---- the encodings XMLHttpRequest decodes its text with (Encoding::ForLabel, the Encoding
  // Standard's labels). Only these: a label of another legacy encoding (Shift_JIS, GBK, ...) is
  // decoded as UTF-8 (GAPS B127) ----
  const ENCODING_LABELS = {
    "utf-8": ["unicode-1-1-utf-8", "unicode11utf8", "unicode20utf8", "utf-8", "utf8", "x-unicode20utf8"],
    "windows-1252": ["ansi_x3.4-1968", "ascii", "cp1252", "cp819", "csisolatin1", "ibm819", "iso-8859-1", "iso-ir-100",
      "iso8859-1", "iso88591", "iso_8859-1", "iso_8859-1:1987", "l1", "latin1", "us-ascii", "windows-1252", "x-cp1252"],
    "utf-16le": ["csunicode", "iso-10646-ucs-2", "ucs-2", "unicode", "unicodefeff", "utf-16", "utf-16le"],
    "utf-16be": ["unicodefffe", "utf-16be"],
    "x-user-defined": ["x-user-defined"],
  };
  const encodingOfLabel = new Map();
  for (const [name, labels] of objectEntries(ENCODING_LABELS)) for (const l of labels) encodingOfLabel.set(l, name);
  // windows-1252's 0x80 to 0x9F (the rest of its bytes are their code points)
  const WINDOWS_1252_HIGH = [0x20ac, 0x81, 0x201a, 0x192, 0x201e, 0x2026, 0x2020, 0x2021, 0x2c6, 0x2030, 0x160, 0x2039,
    0x152, 0x8d, 0x17d, 0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014, 0x2dc, 0x2122, 0x161, 0x203a,
    0x153, 0x9d, 0x17e, 0x178];
  // String.fromCharCode over an array of UTF-16 code units, in slices that fit the argument limit
  const fromCodeUnits = units => {
    let s = "";
    for (let i = 0; i < units.length; i += 0x8000) s += stringFromCharCode.apply(null, units.subarray(i, i + 0x8000));
    return s;
  };
  // Decode a whole body as Encoding::NewDecoder does: a BOM picks UTF-8 or UTF-16 over `encoding`
  // and is dropped (with `sniffBOM` false, only a BOM of `encoding` itself is dropped:
  // NewDecoderWithBOMRemoval); malformed input becomes U+FFFD.
  const decodeBody = (bytes, encoding, sniffBOM) => {
    let start = 0;
    if (bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf && (sniffBOM || encoding === "utf-8")) { encoding = "utf-8"; start = 3; }
    else if (bytes[0] === 0xfe && bytes[1] === 0xff && (sniffBOM || encoding === "utf-16be")) { encoding = "utf-16be"; start = 2; }
    else if (bytes[0] === 0xff && bytes[1] === 0xfe && (sniffBOM || encoding === "utf-16le")) { encoding = "utf-16le"; start = 2; }
    const b = bytes.subarray(start);
    if (encoding === "utf-8") return new TextDecoder("utf-8", { ignoreBOM: true }).decode(b);
    if (encoding === "x-user-defined" || encoding === "windows-1252") {
      const units = new Uint16Array(b.length);
      for (let i = 0; i < b.length; i++) {
        const c = b[i];
        units[i] = c < 0x80 ? c : encoding === "x-user-defined" ? 0xf700 + c : c < 0xa0 ? WINDOWS_1252_HIGH[c - 0x80] : c;
      }
      return fromCodeUnits(units);
    }
    // UTF-16: code units as they come, a lone surrogate U+FFFD; an odd last byte is one U+FFFD, also
    // with a lead surrogate before it (the Encoding Standard's end of queue with both pending)
    let n = b.length >> 1;
    const le = encoding === "utf-16le", unit = i => (le ? b[2 * i] | (b[2 * i + 1] << 8) : (b[2 * i] << 8) | b[2 * i + 1]);
    const odd = b.length & 1;
    if (odd && n > 0 && (unit(n - 1) & 0xfc00) === 0xd800) n--;
    const units = new Uint16Array(n);
    for (let i = 0; i < n; i++) units[i] = unit(i);
    return fromCodeUnits(units).toWellFormed() + (odd ? "�" : "");
  };
  // A Content-Type's charset parameter (net_ParseContentType), or null
  const charsetOf = contentType => {
    for (const param of String(contentType || "").split(";").slice(1)) {
      const eq = param.indexOf("=");
      if (eq < 0 || param.slice(0, eq).trim().toLowerCase() !== "charset") continue;
      return param.slice(eq + 1).trim().replace(/^"([^]*)"$/, "$1");
    }
    return null;
  };
  const freshBuffer = b => b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength);
  // a body read from a ReadableStream (Gecko's BodyConsumer over the stream's reader): Uint8Array
  // chunks only; an errored stream gives the consumer's abort
  // A body's bytes as a consuming method gives them (BodyConsumer). (task 11b1a) A stream body is read
  // to its end by the streams piece's steps, which a save keeps, and converted by a step that calls
  // this (`__mrt.bodyAs`), so a Response being read goes on after a restore.
  const bodyAs = (method, b, response) => method === "text" ? bodyAsText(b) : method === "json" ? jsonParse(bodyAsText(b)) :
    method === "arrayBuffer" ? freshBuffer(bodyAsBytes(b)) : method === "bytes" ? new Uint8Array(freshBuffer(bodyAsBytes(b))) :
    bodyBlob(bodyAsBytes(b), response.headers);
  global.__mrt.bodyAs = bodyAs;
  class Response {
    constructor(body = null, init = {}) {
      brand(this, Response);
      // a ReadableStream body (BodyExtractor's stream case): read when the body is consumed
      if (body !== null && typeof body === "object" && global.__mrt.isReadableStream(body)) {
        if (body._disturbed || body._reader) throw new TypeError("Response constructor: Body has already been consumed.");
        this._stream = body;
        this._fromStream = true;
        body = null;
      }
      this._body = init.bodyBase64 != null ? fromBase64(init.bodyBase64) : body == null ? "" : bytesOf(body, "Response constructor: Argument 1") || bodyText(body);
      // (task 33941) a null body: reading it leaves bodyUsed false, as Gecko's (no stream to disturb)
      this._nullBody = body == null && !this._fromStream && init.bodyBase64 == null;
      this.status = init.status === undefined ? 200 : init.status;
      this.statusText = init.statusText || "";
      this.headers = new Headers(init.headers);
      setBlobContentType(this.headers, body, init.type === undefined);
      this.url = init.url || "";
      this.redirected = !!init.redirected;
      // (B416) a Response the page makes is of type "default", as Gecko's; fetch passes its own
      this.type = init.type || "default";
      this.bodyUsed = false;
    }
    get ok() { return this.status >= 200 && this.status < 300; }
    // the body as a stream of one chunk, its bytes; null for a response without a body (a null
    // body status)
    get body() {
      if (this.type === "opaque" || this.type === "error" || [101, 103, 204, 205, 304].includes(this.status)) return null;
      if (!this._stream) {
        const bytes = bodyAsBytes(this._body);
        this._stream = global.__mrt.bytesStream(bytes);
      }
      return this._stream;
    }
    _consume(method) {
      if (this._stream && (this._stream._disturbed || (this._fromStream && this._stream._reader))) {
        return promiseReject(new TypeError(`Response.${method}: Body has already been consumed.`));
      }
      if (!this._nullBody) this.bodyUsed = true;
      return this._fromStream ? global.__mrt.readAllBytes(this._stream, method, this) : promiseResolve(this._body).then(b => bodyAs(method, b, this));
    }
    text() { return this._consume("text"); }
    json() { return this._consume("json"); }
    arrayBuffer() { return this._consume("arrayBuffer"); }
    bytes() { return this._consume("bytes"); }
    blob() { return this._consume("blob"); }
    clone() {
      let body = this._body;
      if (this._fromStream) [this._stream, body] = this._stream.tee();
      return new Response(body, { status: this.status, statusText: this.statusText, headers: this.headers, url: this.url, type: this.type, redirected: this.redirected });
    }
    // (B416) a network error (Fetch #concept-network-error): type "error", status 0, no body
    static error() { return new Response(null, { status: 0, type: "error" }); }
  }
  // The checks FetchUtil::StreamResponseToJS makes, in its order, on the value a
  // WebAssembly.compileStreaming or instantiateStreaming call resolved to (for mrt_js.cpp's
  // ConsumeStream): the failed check's name ("value", ["mime", type], "cors", "status", "used",
  // "stream"), or [the body's bytes, the response's URL, its SourceMap header or null], the body
  // then used. The Content-Type is the raw header value, ASCII-lowercased, so "application/wasm;
  // charset=..." is refused as Firefox refuses it. A ReadableStream body is taken only when all of
  // it is queued already: it must be handed over before ConsumeStream returns (see there); else
  // "stream".
  global.__mrt.wasmStreamBody = r => {
    if (!implementsInterface(r, "Response")) return "value";
    const type = String(r.headers.get("content-type") ?? "").replace(/[A-Z]+/g, c => c.toLowerCase());
    if (type !== "application/wasm") return ["mime", type];
    if (r.type !== "basic" && r.type !== "cors" && r.type !== "default") return "cors";
    if (!(r.status >= 200 && r.status < 300)) return "status";
    if (r.bodyUsed || (r._stream && r._stream._disturbed)) return "used";
    const bytes = r._fromStream ? global.__mrt.takeQueuedBytes(r._stream) : bodyAsBytes(r._body);
    if (bytes === null) return "stream";
    r.bodyUsed = true;
    return [bytes, r.url, r.headers.get("sourcemap")];
  };
  function requestBaseURL() {
    return isWorker ? pageURL.href : documentBase();
  }
  // The request lives in a private field, as Gecko's Request holds an InternalRequest; the
  // attributes are getters on the prototype over it. Request::Constructor and FetchRequest take
  // an input Request's internal request, never its JS properties: YouTube's ad-blocker check
  // fetches new Request("data:...") with url, method and mode redefined on the instance, and
  // Firefox fetches the data: URL
  let internalRequest, requestStateOf, setRequestState;
  class Request {
    #request;
    static {
      internalRequest = r => r.#request;
      // (a persistent checkpoint's, task b7da4: below)
      requestStateOf = v => (v !== null && typeof v === "object" && #request in v ? v.#request : null);
      setRequestState = (r, st) => { r.#request = st; };
    }
    constructor(input, init = {}) {
      brand(this, Request);
      const inputReq = input instanceof Request ? input.#request : null;
      const from = (k, d) => (init[k] !== undefined ? init[k] : inputReq ? inputReq[k] : d);
      this.#request = {
        url: inputReq ? inputReq.url : resolve(input, requestBaseURL()),
        method: (init.method || (inputReq ? inputReq.method : "GET")).toUpperCase(),
        headers: new Headers(init.headers || (inputReq ? inputReq.headers : undefined)),
        body: init.body !== undefined ? bufferChecks(init.body, "Request constructor: 'body' member of RequestInit") : inputReq ? inputReq.body : null,
        credentials: from("credentials", "same-origin"),
        mode: from("mode", "cors"),
        cache: from("cache", "default"),
        redirect: from("redirect", "follow"),
        referrerPolicy: from("referrerPolicy", ""),
        keepalive: !!from("keepalive", false),
      };
      // Request's constructor (MSG_ONLY_IF_CACHED_WITHOUT_SAME_ORIGIN)
      if (this.#request.cache === "only-if-cached" && this.#request.mode !== "same-origin")
        throw new TypeError(`Request constructor: Request mode '${this.#request.mode}' was used, but request cache mode 'only-if-cached' can only be used with request mode 'same-origin'.`);
      setBlobContentType(this.#request.headers, this.#request.body);
      // a blob: URL's revoked flag, taken when it is parsed (BlobURLProtocolHandler::CreateNewURI)
      if (isBlobURL(this.#request.url)) this.#request.blobLive = inputReq ? inputReq.blobLive : __mrtBlobURL(3, this.#request.url);
    }
    get url() { return this.#request.url; }
    get method() { return this.#request.method; }
    get headers() { return this.#request.headers; }
    get credentials() { return this.#request.credentials; }
    get mode() { return this.#request.mode; }
    get cache() { return this.#request.cache; }
    get redirect() { return this.#request.redirect; }
    get referrerPolicy() { return this.#request.referrerPolicy; }
    get keepalive() { return this.#request.keepalive; }
    get bodyUsed() { return false; }
    clone() { return new Request(this); }
    // the body mixin, over the body the request was made with
    _bodyBytes() { const b = this.#request.body; return b == null ? new Uint8Array(0) : bytesOf(b) || bodyAsBytes(bodyText(b)); }
    text() { return promiseResolve(bodyAsText(this._bodyBytes())); }
    json() { return this.text().then(jsonParse); }
    arrayBuffer() { return promiseResolve(freshBuffer(this._bodyBytes())); }
    bytes() { return promiseResolve(new Uint8Array(freshBuffer(this._bodyBytes()))); }
    blob() { return promiseResolve(bodyBlob(this._bodyBytes(), this.#request.headers)); }
  }
  // credentials as the page asked: fetch's default is same-origin, XHR's include only with
  // withCredentials (a credentialed request fails CORS where the server answers "*")
  // the request's mode, cache, redirect, referrer policy and keepalive go with it: a no-cors request
  // (analytics pings) gets an opaque response in Firefox where a cors one would fail
  // A network answer reaches the page `ms` after its request on the clock (SPEC decision 20):
  // the recorded duration in a replay, else the time the bridge tab's fetch took (mini_realsites.py
  // op). As a task, as Gecko's network events are, not as a page timeout (no nesting clamp).
  const clockNow = global.performance.now;
  const afterNetwork = (r, fn) => global.__mrt.queueAt(fn, clockNow() + ((r && r.ms) || 0));
  // the tag of the worker whose blob: URLs this global makes ("" in a window): its end revokes them
  let blobURLOwner = "";
  // A blob: URL loaded from this global (BlobURLChannel): GET only, from the origin that made it; a
  // URL revoked since it was parsed loads for RELEASING_TIMER more (`parsedLive`, the URL's revoked
  // flag when its Request or XHR was made). A response {status, headers, bytes, ...} or null.
  const blobResponse = (url, method, parsedLive) => {
    if (method !== "GET") return null;
    const entry = __mrtBlobURL(2, url, global.origin, !!parsedLive, clockNow());
    if (!entry) return null;
    const [bytes, type] = entry, length = String(bytes.length);
    return { status: 200, statusText: "OK", url: url.replace(/#[^]*$/, ""), type: "basic", bytes,
      headers: [["content-type", type], ["content-length", length]], rawHeaders: [["Content-Type", type], ["Content-Length", length]] };
  };
  const isBlobURL = url => /^blob:/i.test(url);
  function forward(url, method, headers, body, credentials, options = {}) {
    const bytes = bytesOf(body);
    const sent = bytes ? { body: null, bodyBase64: toBase64(bytes) } : { body: bodyText(body) };
    // BodyExtractor's type for URLSearchParams, when the page set none
    const typed = body instanceof URLSearchParams && !headers.has("content-type")
      ? [["content-type", "application/x-www-form-urlencoded;charset=UTF-8"]] : [];
    const request = objectAssign({ url, method, headers: [...headers, ...typed], credentials }, sent, options);
    if (options.async && env.fetchAsync) request.call = "start";
    return bridge("fetch", request);
  }
  // Live native jobs retain their response past the old five-second cutoff.
  // Poll in timer tasks so input, other APIs and viewer replacement keep running.
  // `op`: the job's kind, "fetch" or "image" (an image load, B218).
  // A poll is a cheap round trip, so the next one comes a quarter of the job's age later (8 to 100
  // ms): a short request is seen soon after it ends (B222: Google's preview fetch and the full-size
  // image each waited up to 100 ms on a fixed interval), a long one costs few polls.
  // The age and the next poll's time count from the last poll's due time, not from when it ran:
  // when tasks run late (a busy page on a loaded host), the polls keep their place among the
  // timers by due time, as Firefox runs a response's task before the timers due after it arrived,
  // and each step also halves the poll's lag, so a lag of 2 s costs a few polls. Counted from
  // when a poll ran, the next one came after a timeout the page had set with the request: Yahoo
  // Finance's search suggestions give their fetch 1.5 s, and the answer was dropped though it had
  // arrived long before (task 79471).
  const nextPoll = (started, due) => {
    const step = mathMin(100, mathMax(8, (due - started) / 4));
    return due + mathMax(step, (clockNow() - due) / 2);
  };
  function receiveResponse(initial, aborted = () => false, op = "fetch") {
    return new Promise((resolve, reject) => {
      const id = initial?.job;
      const started = clockNow();
      let due = started;
      const poll = () => {
        try {
          if (aborted()) {
            if (id) bridge(op, {call: "cancel", id});
            resolve(null); return;
          }
          const response = id ? bridge(op, {call: "poll", id}) : initial;
          if (response?.job) { due = nextPoll(started, due); global.__mrt.queueNetworkPoll(poll, due); return; }
          // Legacy measuring/privileged bridge long polls still have no late delivery.
          if (response?.pending) return;
          // A live job's answer settles the request in the task that saw it, as Firefox's response
          // task does. One more task queued at the clock's now would run after every task overdue
          // by then, a timeout the page set with the request included (task 79471); a replayed
          // answer still waits its recorded network time.
          if (id && !response?.ms) resolve(response);
          else afterNetwork(response, () => resolve(response));
        } catch (error) { reject(error); }
      };
      if (id) global.__mrt.queueNetworkPoll(poll, clockNow()); else poll();
    });
  }
  function fetch(input, init = {}) {
    try {
      const req = internalRequest(new Request(input, init));
      if (isBlobURL(req.url)) {
        const r = blobResponse(req.url, req.method, req.blobLive);
        if (!r) throw new TypeError("NetworkError when attempting to fetch resource.");
        return new Promise(resolve => afterNetwork(r, () => resolve(new Response(r.bytes, r))));
      }
      const r = forward(req.url, req.method, req.headers, req.body, req.credentials,
        { bytes: true, async: true, mode: req.mode, cache: req.cache, redirect: req.redirect, referrerPolicy: req.referrerPolicy, keepalive: req.keepalive });
      if (r.job) return receiveResponse(r).then(response => new Response(response.body, response));
      if (r.pending) return new Promise(() => {});
      return new Promise(resolve => afterNetwork(r, () => resolve(new Response(r.body, r))));
    } catch (e) {
      return promiseReject(e);
    }
  }
  // (Fetch #concept-header-list-sort-and-combine: by name)
  pairIterable(Headers, "Headers", o => [...o._map].sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0)));
  // (task 33941) their class strings, "[object Response]" as in Firefox
  for (const C of [Headers, Response, Request]) defineOwn(C.prototype, Symbol.toStringTag, { __proto__: null, value: C.name, configurable: true });
  define(global, "Headers", Headers);
  define(global, "Response", Response);
  define(global, "Request", Request);
  define(global, "fetch", fetch);

  // ---- Cache Storage (GAPS B418, task 33941; Gecko's dom/cache) ----
  //
  // caches, CacheStorage and Cache in a secure context's window or worker. The named caches and
  // their entries are the API process's (mrt-api cache.rs, op "cache"), kept by origin in the
  // partition's store; the checks, the matching and the objects are here. An answer settles its
  // promise in a microtask (Gecko's comes back over IPC, a later task). An opaque origin's calls
  // reject with SecurityError, as Gecko's CacheStorage made with NS_ERROR_DOM_SECURITY_ERR.
  if (global.isSecureContext) {
    const CACHE_TOKEN = {};
    const cacheCall = (call, args) => bridge("cache", { call, origin: global.origin, ...args });
    // a promise for what `f` returns, or rejected with what it throws (Web IDL's promise operations)
    const cacheOp = f => { try { return promiseResolve(f()); } catch (e) { return promiseReject(e); } };
    const insecure = () => { if (global.origin === "null") throw new DOMException("The operation is insecure.", "SecurityError"); };
    const argCount = (member, n, need) => {
      if (n < need) throw new TypeError(`${member}: At least ${need} argument${need > 1 ? "s" : ""} required, but only ${n} passed`);
    };
    // RequestInfo: a Request as it is, anything else its string's Request (internalRequest's url,
    // method and headers)
    const toRequest = r => internalRequest(r instanceof Request ? r : new Request(String(r)));
    const withoutFragment = u => u.replace(/#[^]*$/, "");
    const withoutQuery = u => u.replace(/\?[^]*$/, "");
    const headerPairs = h => [...h].sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
    const headerOf = (pairs, name) => { const p = pairs.find(([k]) => k === name); return p ? p[1] : null; };
    // Cache's "request matches cached item" (Service Workers #request-matches-cached-item), with Vary
    const entryMatches = (req, entry, options = {}) => {
      if (!options.ignoreMethod && req.method !== "GET") return false;
      let a = withoutFragment(req.url), b = withoutFragment(entry.url);
      if (options.ignoreSearch) { a = withoutQuery(a); b = withoutQuery(b); }
      if (a !== b) return false;
      if (options.ignoreVary) return true;
      const vary = headerOf(entry.respHeaders, "vary");
      if (vary === null) return true;
      for (const name of vary.split(",").map(n => n.trim().toLowerCase()).filter(Boolean)) {
        if (name === "*") return false;
        if (headerOf(entry.reqHeaders, name) !== req.headers.get(name)) return false;
      }
      return true;
    };
    const queryOptions = o => (o == null ? {} : { ignoreSearch: !!o.ignoreSearch, ignoreMethod: !!o.ignoreMethod, ignoreVary: !!o.ignoreVary });
    // the Response a cached entry gives (each call a new object, as Gecko's)
    const cachedResponse = (cache, entry) => {
      const [body] = cacheCall("bodies", { cache, ids: [entry.id] });
      return new Response(entry.nullBody ? null : fromBase64(body || ""), { status: entry.status, statusText: entry.statusText,
        headers: entry.respHeaders, url: entry.respUrl, type: entry.type, redirected: entry.redirected });
    };
    const cachedRequest = entry => new Request(entry.url, { method: entry.method, headers: entry.reqHeaders });
    // the entry `put` stores for a request and a response whose bytes are `bytes`
    const newEntry = (req, response, bytes) => ({ url: withoutFragment(req.url), method: req.method, reqHeaders: headerPairs(req.headers),
      status: response.status, statusText: response.statusText, type: response.type, respUrl: response.url,
      redirected: response.redirected, respHeaders: headerPairs(response.headers), nullBody: !!response._nullBody, body: toBase64(bytes) });
    const badStatus = (prefix, response) =>
      new TypeError(`${prefix}Cache got ${response.type} response with bad status ${response.status} while trying to add request ${response.url}`);
    // Cache.put's and addAll's checks of a request (method, then scheme)
    const checkMethod = (member, req) => { if (req.method !== "GET") throw new TypeError(`${member}: Invalid request method ${req.method}.`); };
    const checkScheme = (member, req) => {
      if (!/^https?:/i.test(req.url)) throw new TypeError(`${member}: Request URL ${withoutFragment(req.url)} must be either http:// or https://.`);
    };
    const hasVaryStar = response => response.type !== "opaque" &&
      String(response.headers.get("vary") ?? "").split(",").some(n => n.trim() === "*");
    // stores [request, response] pairs at once: each replaces the entries it matches (with Vary)
    const putAll = (cache, pairs) => {
      const entries = cacheCall("entries", { cache });
      const remove = [];
      for (const [req] of pairs) for (const e of entries) if (entryMatches(req, e)) remove.push(e.id);
      return Promise.all(pairs.map(([req, response]) => response._consume("bytes").then(bytes => [req, response, bytes])))
        .then(read => { cacheCall("put", { cache, remove, add: read.map(([req, response, bytes]) => newEntry(req, response, bytes)) }); });
    };

    // Gecko's FetchHandler: every request fetched, each response ok and without Vary: *, then all
    // stored at once; any failure stores none
    const fetchAll = (id, list) => Promise.all(list.map(r => fetch(r))).then(responses => {
      for (const response of responses) {
        if (!response.ok || response.status === 206) throw badStatus("", response);
        if (hasVaryStar(response)) throw new TypeError("Invalid Response object with a 'Vary: *' header.");
      }
      return putAll(id, list.map((r, i) => [internalRequest(r), responses[i]]));
    });

    // (the optional arguments' defaults give the members Firefox's lengths)
    class Cache {
      constructor(token, id) {
        if (token !== CACHE_TOKEN) throw new TypeError("Illegal constructor.");
        brand(this, Cache);
        // the API process's id of the cache (a field, as Response's own state)
        defineOwn(this, "_cacheId", { __proto__: null, value: id });
      }
      match(request, options = undefined) {
        return cacheOp(() => {
          argCount("Cache.match", arguments.length, 1);
          const req = toRequest(request), o = queryOptions(options);
          const e = cacheCall("entries", { cache: this._cacheId }).find(e => entryMatches(req, e, o));
          return e ? cachedResponse(this._cacheId, e) : undefined;
        });
      }
      matchAll(request = undefined, options = undefined) {
        return cacheOp(() => {
          const req = request === undefined ? null : toRequest(request), o = queryOptions(options);
          return cacheCall("entries", { cache: this._cacheId }).filter(e => req === null || entryMatches(req, e, o)).map(e => cachedResponse(this._cacheId, e));
        });
      }
      add(request) {
        return cacheOp(() => {
          argCount("Cache.add", arguments.length, 1);
          if (request instanceof Request) checkMethod("Cache.add", internalRequest(request));
          const req = toRequest(request);
          checkScheme("Cache.add", req);
          return fetchAll(this._cacheId, [request instanceof Request ? request : new Request(String(request))]);
        });
      }
      addAll(requests) {
        return cacheOp(() => {
          argCount("Cache.addAll", arguments.length, 1);
          if (requests === null || typeof requests !== "object" || typeof requests[Symbol.iterator] !== "function")
            throw new TypeError("Cache.addAll: Argument 1 can't be converted to a sequence.");
          const list = [];
          for (const r of requests) {
            if (r instanceof Request) checkMethod("Cache.addAll", internalRequest(r));
            const made = r instanceof Request ? r : new Request(String(r));
            checkScheme("Cache.addAll", internalRequest(made));
            list.push(made);
          }
          return fetchAll(this._cacheId, list);
        });
      }
      put(request, response) {
        return cacheOp(() => {
          argCount("Cache.put", arguments.length, 2);
          if (response === null || (typeof response !== "object" && typeof response !== "function")) throw new TypeError("Cache.put: Argument 2 is not an object.");
          if (!(response instanceof Response)) throw new TypeError("Cache.put: Argument 2 does not implement interface Response.");
          if (request instanceof Request) checkMethod("Cache.put", internalRequest(request));
          if (response.status === 206) throw badStatus("Cache.put: ", response);
          const req = toRequest(request);
          checkScheme("Cache.put", req);
          if (response.bodyUsed || (response._stream && response._stream._disturbed)) throw new TypeError("Cache.put: Body has already been consumed.");
          if (hasVaryStar(response)) throw new TypeError("Cache.put: Invalid Response object with a 'Vary: *' header.");
          return putAll(this._cacheId, [[req, response]]);
        });
      }
      delete(request, options = undefined) {
        return cacheOp(() => {
          argCount("Cache.delete", arguments.length, 1);
          const req = toRequest(request), o = queryOptions(options);
          const ids = cacheCall("entries", { cache: this._cacheId }).filter(e => entryMatches(req, e, o)).map(e => e.id);
          if (ids.length) cacheCall("remove", { cache: this._cacheId, ids });
          return ids.length > 0;
        });
      }
      keys(request = undefined, options = undefined) {
        return cacheOp(() => {
          const req = request === undefined ? null : toRequest(request), o = queryOptions(options);
          return cacheCall("entries", { cache: this._cacheId }).filter(e => req === null || entryMatches(req, e, o)).map(cachedRequest);
        });
      }
    }
    class CacheStorage {
      constructor(token) {
        if (token !== CACHE_TOKEN) throw new TypeError("Illegal constructor.");
        brand(this, CacheStorage);
      }
      match(request, options = undefined) {
        return cacheOp(() => {
          argCount("CacheStorage.match", arguments.length, 1);
          insecure();
          const req = toRequest(request), o = queryOptions(options);
          const names = options != null && options.cacheName !== undefined ? [String(options.cacheName)] : cacheCall("keys", {});
          for (const name of names) {
            if (!cacheCall("has", { name })) continue;
            const cache = cacheCall("open", { name });
            const e = cacheCall("entries", { cache }).find(e => entryMatches(req, e, o));
            if (e) return cachedResponse(cache, e);
          }
          return undefined;
        });
      }
      has(cacheName) {
        return cacheOp(() => { argCount("CacheStorage.has", arguments.length, 1); insecure(); return cacheCall("has", { name: String(cacheName) }); });
      }
      open(cacheName) {
        return cacheOp(() => {
          argCount("CacheStorage.open", arguments.length, 1);
          insecure();
          return new Cache(CACHE_TOKEN, cacheCall("open", { name: String(cacheName) }));
        });
      }
      delete(cacheName) {
        return cacheOp(() => { argCount("CacheStorage.delete", arguments.length, 1); insecure(); return cacheCall("delete", { name: String(cacheName) }); });
      }
      keys() { return cacheOp(() => { insecure(); return cacheCall("keys", {}); }); }
    }
    for (const C of [Cache, CacheStorage]) {
      defineOwn(C.prototype, Symbol.toStringTag, { __proto__: null, value: C.name, configurable: true });
      define(global, C.name, C);
    }
    const cacheStorage = new CacheStorage(CACHE_TOKEN);
    getter(global, "caches", () => cacheStorage);
  }

  // XMLHttpRequest's interfaces as Gecko's (XMLHttpRequestEventTarget.webidl): XMLHttpRequest and
  // XMLHttpRequestUpload inherit the progress event handlers from XMLHttpRequestEventTarget, an
  // EventTarget that cannot be constructed
  const xhrToken = {};
  class XMLHttpRequestEventTarget extends EventTarget {
    constructor(token) {
      if (token !== xhrToken) throw new TypeError("Illegal constructor.");
      super();
      brand(this, XMLHttpRequestEventTarget);
    }
  }
  global.__mrt.defineEventHandlers(XMLHttpRequestEventTarget.prototype,
    ["onloadstart", "onprogress", "onabort", "onerror", "onload", "ontimeout", "onloadend"]);
  class XMLHttpRequestUpload extends XMLHttpRequestEventTarget {}
  class XMLHttpRequest extends XMLHttpRequestEventTarget {
    constructor() {
      super(xhrToken);
      this.readyState = 0;
      this.status = 0;
      this.statusText = "";
      this.responseText = "";
      this.response = "";
      this.responseType = "";
      this.responseURL = "";
      this.responseXML = null;
      this.withCredentials = false;
      this.timeout = 0;
      this._headers = new Headers();
      this._responseHeaders = new Headers();
      // nothing is sent as a body stream, so it gets no events
      this.upload = new XMLHttpRequestUpload(xhrToken);
    }
    open(method, url, async = true) {
      this._fetchGeneration = null;
      this._method = String(method).toUpperCase();
      this._url = resolve(url, requestBaseURL());
      this._blobLive = isBlobURL(this._url) && __mrtBlobURL(3, this._url);
      this._async = async !== false;
      this.readyState = 1;
    }
    setRequestHeader(k, v) { this._headers.append(k, v); }
    getResponseHeader(k) { return this._responseHeaders.get(k); }
    getAllResponseHeaders() { return (this._rawHeaders || [...this._responseHeaders]).map(([k, v]) => `${k}: ${v}\r\n`).join(""); }
    // XMLHttpRequestMainThread::OverrideMimeType: kept for the text's charset (DetectCharset); the
    // type itself changes nothing here, as responseXML is not made
    overrideMimeType(mime) {
      if (arguments.length < 1) throw new TypeError("XMLHttpRequest.overrideMimeType: At least 1 argument required, but only 0 passed");
      if (this.readyState === 3 || this.readyState === 4)
        throw new DOMException("Cannot call 'overrideMimeType()' on XMLHttpRequest after 'send()' (when its state is LOADING or DONE).", "InvalidStateError");
      this._overrideMimeType = String(mime);
    }
    // DetectCharset: the charset of the final MIME type (the overriding type's when it has one, as
    // HttpBaseChannel::SetContentType keeps the response's otherwise), UTF-8 when there is none or
    // it is unknown; "json" is always UTF-8 and only its own BOM is dropped
    _decodeText(bytes) {
      if (this.responseType === "json") return decodeBody(bytes, "utf-8", false);
      const label = charsetOf(this._overrideMimeType) ?? charsetOf(this._responseHeaders.get("content-type"));
      return decodeBody(bytes, encodingOfLabel.get(String(label ?? "").trim().toLowerCase()) || "utf-8", true);
    }
    // XHR #document-response: an XML MIME type's text as an XML document (null when it is not
    // well-formed), text/html's as an HTML one for responseType "document" only, else null. Its
    // final MIME type is the overriding one's, if any (scripts are not run, as DOMParser's).
    _documentResponse() {
      const mime = this._overrideMimeType || this._responseHeaders.get("content-type") || "text/xml";
      const essence = mime.split(";")[0].trim().toLowerCase();
      const url = this.responseURL || this._url;
      // from the response's bytes, decoded by XHR's rules (B282); from its text when there are none
      const bytes = this._responseBytes;
      if (essence === "text/html") {
        if (this.responseType !== "document") return null;
        return bytes ? __mrtResponseDocument(bytes, mime, url, true, false) : __mrtParseDocument(this.responseText);
      }
      if (!(essence === "text/xml" || essence === "application/xml" || essence.endsWith("+xml"))) return null;
      return bytes ? __mrtResponseDocument(bytes, mime, url, false, true) : __mrtParseXML(this.responseText, mime, url, true);
    }
    abort() { this._aborted = true; }
    send(body = null) {
      // the request goes out at send(), as in Firefox; an async one completes when its answer arrives
      // (afterNetwork), a sync one at once
      const request = () => {
        if (isBlobURL(this._url)) return blobResponse(this._url, this._method, this._blobLive);
        // Keep bytes until the final response type and charset are known.
        try { return forward(this._url, this._method, this._headers, body, this.withCredentials ? "include" : "same-origin", { bytes: true, async: this._async }); }
        catch (e) { report("console", "error", ["XMLHttpRequest:", e]); return null; }
      };
      const complete = r => {
        if (this._aborted) return;
        // a long poll Firefox has not answered: the request stays in flight, no events
        if (r && r.pending) return;
        // an async answer goes through HEADERS_RECEIVED and LOADING first, each with its
        // readystatechange (XMLHttpRequestMainThread::ChangeState)
        if (r && this._async) {
          this.readyState = 2;
          this.status = r.status;
          this.statusText = r.statusText;
          this.responseURL = r.url;
          this._responseHeaders = new Headers(r.headers);
          this._rawHeaders = r.rawHeaders || null;
          this.dispatchEvent(trustEvent(new Event("readystatechange")));
          if (this._aborted) return;
          this.readyState = 3;
          this.dispatchEvent(trustEvent(new Event("readystatechange")));
          if (this._aborted) return;
        }
        this.readyState = 4;
        if (r) {
          this.status = r.status;
          this.statusText = r.statusText;
          this.responseURL = r.url;
          this._responseHeaders = new Headers(r.headers);
          this._rawHeaders = r.rawHeaders || null;
          const bytes = r.bodyBase64 != null ? fromBase64(r.bodyBase64) : r.bytes || null;
          this._responseBytes = bytes;
          this.responseText = bytes ? this._decodeText(bytes) : r.body == null ? "" : r.body;
          if (this.responseType === "json") { try { this.response = jsonParse(this.responseText); } catch (e) { this.response = null; } }
          else if (this.responseType === "arraybuffer") this.response = freshBuffer(bytes || bodyAsBytes(this.responseText));
          else if (this.responseType === "blob") this.response = bodyBlob(bytes || bodyAsBytes(this.responseText), this._responseHeaders);
          else if (this.responseType === "document") this.response = this.responseXML = this._documentResponse();
          else this.response = this.responseText;
          if (this.responseType === "") this.responseXML = this._documentResponse();
        }
        for (const type of ["readystatechange", r ? "load" : "error", "loadend"]) {
          this.dispatchEvent(trustEvent(new Event(type)));
        }
      };
      if (this._async) {
        const unblock = blockOnload("xhr " + this._url);
        const r = request();
        if (r?.job) {
          const generation = this._fetchGeneration = {};
          this._aborted = false;
          receiveResponse(r, () => this._aborted || this._fetchGeneration !== generation).then(response => {
            if (this._fetchGeneration === generation) complete(response);
          }, error => {
            if (this._fetchGeneration !== generation || this._aborted) return;
            report("console", "error", ["XMLHttpRequest:", error]); complete(null);
          }).finally(unblock);
        } else {
          if (r && r.pending) { unblock(); return; }
          afterNetwork(r, () => { try { complete(r); } finally { unblock(); } });
        }
      } else complete(request());
    }
  }
  global.__mrt.defineEventHandlers(XMLHttpRequest.prototype, ["onreadystatechange"]);
  objectAssign(XMLHttpRequest, { UNSENT: 0, OPENED: 1, HEADERS_RECEIVED: 2, LOADING: 3, DONE: 4 });
  for (const C of [XMLHttpRequestEventTarget, XMLHttpRequestUpload, XMLHttpRequest]) {
    defineOwn(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    define(global, C.name, C);
  }

  // ---- WebSocket, forwarded to Firefox (GAPS B70; DESIGN "WebSocket, forwarded to Firefox") ----
  //
  // The connection is a real WebSocket of the bridge tab (mini_realsites.py WS_SCRIPT, sandbox "ws"),
  // made in this window's context, so Firefox checks the URL and protocols, connects, and fails as it
  // does for the page. Here, as Gecko's WebSocket: readyState, the events as tasks in Gecko's order,
  // Send's and Close's checks. Firefox's events come back with their time since the connection was
  // made; each is delivered at that time on the clock, never earlier than now. While a
  // connection is not closed this window asks Firefox for new events every WS_POLL_MS.
  // What Gecko throws for an nsresult that is not a DOM error (a WebSocket that CSP refuses:
  // NS_ERROR_CONTENT_BLOCKED): an Exception (dom/bindings/Exceptions.cpp, Exceptions.webidl), an
  // interface with no interface object, so its prototype's constructor is Object's. Its `message` is
  // the one the code gave (none here); its stringifier falls back to the nsresult's default text.
  const geckoException = (() => {
    const members = new WeakMap();
    const get = (o, k) => { const m = members.get(o); if (!m) throw new TypeError("'" + k + "' getter called on an object that does not implement interface Exception."); return m[k]; };
    const proto = {};
    for (const k of ["message", "result", "name", "filename", "lineNumber", "columnNumber", "data", "stack"])
      defineOwn(proto, k, { get: defineOwn(function () { return get(this, k); }, "name", { value: "get " + k }), enumerable: true, configurable: true });
    defineOwn(proto, "toString", { value: function toString() {
      const m = members.get(this);
      if (!m) throw new TypeError("'toString' called on an object that does not implement interface Exception.");
      const location = m.filename ? `JS frame :: ${m.filename} :: ${m.caller} :: line ${m.lineNumber}` : "<unknown>";
      return `[Exception... "${m.message || m.defaultMessage}"  nsresult: "0x${(m.result >>> 0).toString(16)} (${m.name})"  location: "${location}"  data: no]`;
    }, writable: true, enumerable: true, configurable: true });
    defineOwn(proto, Symbol.toStringTag, { value: "Exception", configurable: true });
    // message: Exception's own message (XPConnect's report of a JS component's error), else ""
    return (name, result, defaultMessage, message = "") => {
      const e = objectCreate(proto);
      const stack = String(new Error().stack).split("\n").filter(f => f && !/@(bridge|prelude)\.js:/.test(f));
      const at = stack.map(f => /^(.*)@(.*):(\d+):(\d+)$/.exec(f)).find(Boolean);
      members.set(e, { name, result, message, defaultMessage, data: null, stack: stack.map(f => f + "\n").join(""),
                       filename: at ? at[2] : "", lineNumber: at ? +at[3] : 0, columnNumber: at ? +at[4] : 0, caller: at ? at[1] || "<TOP_LEVEL>" : "" });
      return e;
    };
  })();
  // (and the C++ layer's, for the natives that throw one: native_xpath.h)
  global.__mrt.geckoException = geckoException;
  // what this window's WebSockets do when the window goes (set by the piece; windowClosed)
  const wsRelease = { run: null };
  // the rest is a piece (task 4c904), made when the page first names WebSocket: until then no
  // socket is open, so nothing polls or is lost with the bridge tab
  lazyGlobals(["WebSocket"], () => {
  // @PIECE websocket
  // How often live connections are polled: an event waits for the next poll, where Firefox's comes
  // at once (task 69f00: 250 ms put an echo 250 ms late; 50 ms costs about 0.5% more CPU on an
  // idle page with a socket)
  const WS_POLL_MS = 50;
  const CONNECTING = 0, OPEN = 1, CLOSING = 2, CLOSED = 3;
  const wsStates = new WeakMap();
  const liveSockets = new Set();
  let wsPolling = false;
  global.__mrt.checkpointLiveSockets = () => { requireCheckpointServices(); return arrayFrom(liveSockets); };
  global.__mrt.checkpointSocketState = ws => {
    requireCheckpointServices();
    const st = wsStates.get(ws);
    if (!st || st.readyState === CONNECTING || st.readyState === CLOSING) return null;
    return [st.url, st.protocol, st.extensions, st.binaryType, st.bufferedAmount, liveSockets.has(ws)];
  };
  global.__mrt.restoreCheckpointSocket = (ws, data) => {
    requireCheckpointServices();
    const [url, protocol, extensions, binaryType, bufferedAmount, wasLive] = data;
    wsStates.set(ws, { url, protocol, extensions, binaryType, bufferedAmount,
      readyState: CLOSED, closedInFirefox: true, closeDispatched: true });
    if (wasLive) global.__mrt.queueTask(eventTask(ws, "close", {code: 1001, reason: "", wasClean: false}, "CloseEvent"));
  };
  const wsState = (ws, member) => {
    const st = wsStates.get(ws);
    if (!st) throw new TypeError(`'${member}' called on an object that does not implement interface WebSocket.`);
    return st;
  };
  const wsBridge = (call, args) => {
    const r = bridge("ws", { call, ...args });
    if (r && r.throws && r.throws.result !== undefined) throw geckoException(r.throws.name, r.throws.result, r.throws.message);
    if (r && r.throws) throw new DOMException(r.throws.message, r.throws.name);
    return r;
  };
  // A connection's age on the wall clock, for a time on the page clock: the page time since it was
  // made plus the time the runtime waited for the bridge since then (clockNow leaves that wait out;
  // the network's clock, which stamps an event's `ms`, does not)
  const wsWallAge = (st, pageAt) => pageAt - st.madeAt + (global.__mrt.bridgeWaitMs() - st.blockedAt);
  // Firefox's events for a connection, each a task at its time (WebSocketImpl's runnables): its
  // arrival (`ms` since the connection was made, wall time) put on the page clock (task 69f00, B414:
  // read as page time, an event came late by every bridge wait since; Discord's gateway READY 21 s).
  // A wait after the event arrived only moves its time back, before now, and it runs now.
  function deliverWsEvents(ws, events) {
    const st = wsStates.get(ws);
    for (const e of events) {
      if (e.type === "error" || e.type === "close") st.closedInFirefox = true;
      const now = clockNow();
      const at = mathMax(now, now + e.ms - wsWallAge(st, now));
      st.lastAt = mathMax(st.lastAt || 0, at);
      global.__mrt.queueAt(() => { if (!st.failed) dispatchWsEvent(ws, e); }, at);
    }
    if (st.closedInFirefox) liveSockets.delete(ws);
  }
  function dispatchWsEvent(ws, e) {
    const st = wsStates.get(ws);
    if (st.closeDispatched) return;
    if (e.type === "open") {
      // WebSocketImpl::OnStart: the established protocol and extensions, then OPEN, then the event
      st.protocol = e.protocol || "";
      st.extensions = e.extensions || "";
      if (st.readyState === CONNECTING) st.readyState = OPEN;
      ws.dispatchEvent(trustEvent(new Event("open")));
    } else if (e.type === "message") {
      // DoOnMessageAvailable: dispatched only while OPEN; dropped while CLOSING
      if (st.readyState !== OPEN) return;
      let data = e.data;
      if (e.binary) {
        const bytes = fromBase64(e.data);
        data = st.binaryType === "arraybuffer" ? freshBuffer(bytes) : newBlob(new MemoryBlobImpl(bytes, ""));
      }
      ws.dispatchEvent(trustEvent(new MessageEvent("message", { data, origin: st.origin })));
    } else if (e.type === "error") {
      // DispatchConnectionCloseEvents: CLOSED, then error (a failed connection), then close
      st.readyState = CLOSED;
      ws.dispatchEvent(trustEvent(new Event("error")));
    } else if (e.type === "close") {
      st.readyState = CLOSED;
      st.closeDispatched = true;
      ws.dispatchEvent(trustEvent(new CloseEvent("close", { wasClean: !!e.wasClean, code: e.code | 0, reason: e.reason || "" })));
    }
  }
  // The bridge tab dropped (bridge()'s bridgeLost): its sockets went with it. Each live connection
  // ends as one whose TCP connection the network ended without a close frame does in Firefox
  // (WebSocketImpl::OnStop with NS_BASE_STREAM_CLOSED: CLOSED, no error event, close 1006 not clean),
  // after the events Firefox had already received for it
  bridgeLostHooks.push(() => {
    for (const ws of [...liveSockets]) {
      const st = wsStates.get(ws);
      liveSockets.delete(ws);
      st.closedInFirefox = true;
      calls["ws-lost"] = (calls["ws-lost"] || 0) + 1;
      global.__mrt.queueAt(() => { if (!st.failed) dispatchWsEvent(ws, { type: "close", code: 1006, reason: "", wasClean: false }); },
                           mathMax(clockNow(), st.lastAt || 0));
    }
  });
  // (nsGlobalWindowInner::FreeInnerObjects: WebSocketImpl's inner-window-destroyed observer closes
  // each connection with 1001, going away) this window is gone, a removed frame's: its live
  // connections close in the process that holds them, on every route, and are polled no more; no
  // event reaches the page (task a02c9). On the direct route the channel's end would close them too
  // (ws.rs disconnect); the launcher's route has no other word of the window's end.
  wsRelease.run = () => {
    const ids = [];
    for (const ws of liveSockets) ids.push(wsStates.get(ws).id);
    liveSockets.clear();
    if (ids.length) { try { wsBridge("release", { ids }); } catch (e) {} }
  };
  function pollWebSockets() {
    wsPolling = false;
    if (!liveSockets.size) return;
    let r;
    // with each connection's age as the page has seen it, on the wall clock (wsWallAge): the API
    // process waits until the network has had as long (mrt-api ws.rs; the bridge tab ignores it)
    const live = [...liveSockets].map(ws => wsStates.get(ws));
    try { r = wsBridge("poll", { ids: live.map(st => st.id), ages: live.map(st => wsWallAge(st, clockNow())) }); }
    catch (e) { report("console", "error", ["WebSocket poll:", e]); return; }
    for (const ws of [...liveSockets]) {
      const events = r[wsStates.get(ws).id];
      if (events && events.length) deliverWsEvents(ws, events);
    }
    scheduleWsPoll();
  }
  function scheduleWsPoll() {
    if (wsPolling || !liveSockets.size) return;
    wsPolling = true;
    global.__mrt.queueAt(pollWebSockets, clockNow() + WS_POLL_MS);
  }
  class WebSocketImpl extends EventTarget {
    constructor(url) {
      const protocols = arguments[1];
      if (arguments.length < 1) throw new TypeError("WebSocket constructor: At least 1 argument required, but only 0 passed");
      super();
      url = String(url);
      // a relative URL against the document's (WebSocketImpl::ParseURL); the rest is Firefox's to check
      if (!/^[a-z][a-z0-9+.-]*:/i.test(url)) { try { url = resolve(url, currentPageURL().href); } catch (e) {} }
      const list = protocols === undefined ? undefined : typeof protocols === "string" ? [protocols] : arrayFrom(protocols, String);
      const r = wsBridge("open", list === undefined ? { url } : { url, protocols: list });
      const st = { id: r.id, url: r.url, readyState: CONNECTING, protocol: "", extensions: "", binaryType: "blob",
                   bufferedAmount: 0, madeAt: clockNow(), blockedAt: global.__mrt.bridgeWaitMs(), closedInFirefox: false, closeDispatched: false, failed: false, origin: "" };
      // a message event's origin is the connection URL's (WebSocketImpl::mUTF16Origin)
      try { st.origin = new URL(r.url).origin; } catch (e) {}
      wsStates.set(this, st);
      brand(this, WebSocketImpl);
      liveSockets.add(this);
      deliverWsEvents(this, r.events || []);
      scheduleWsPoll();
    }
    get url() { return wsState(this, "get url").url; }
    get readyState() { return wsState(this, "get readyState").readyState; }
    get bufferedAmount() { return wsState(this, "get bufferedAmount").bufferedAmount; }
    get extensions() { return wsState(this, "get extensions").extensions; }
    get protocol() { return wsState(this, "get protocol").protocol; }
    get binaryType() { return wsState(this, "get binaryType").binaryType; }
    set binaryType(v) {
      const st = wsState(this, "set binaryType");
      // an enumeration attribute: a value outside it is ignored
      if (v === "blob" || v === "arraybuffer") st.binaryType = v;
    }
    // WebSocket::Send: InvalidStateError while CONNECTING; counted in bufferedAmount and dropped once
    // CLOSING or CLOSED; else sent by Firefox's socket (acknowledged at once here)
    send(data) {
      const st = wsState(this, "send");
      if (arguments.length < 1) throw new TypeError("WebSocket.send: At least 1 argument required, but only 0 passed");
      if (st.readyState === CONNECTING) throw new DOMException("An attempt was made to use an object that is not, or is no longer, usable", "InvalidStateError");
      let bytes = bytesOf(data, "WebSocket.send: Argument 1"), text = null;
      if (!bytes) text = String(data);
      const length = bytes ? bytes.length : bodyAsBytes(text).length;
      if (st.readyState === CLOSING || st.readyState === CLOSED) { st.bufferedAmount += length; return; }
      // closed in Firefox, its close not delivered yet: nothing to send it on
      if (st.closedInFirefox) return;
      wsBridge("send", bytes ? { id: st.id, dataBase64: toBase64(bytes) } : { id: st.id, data: text });
    }
    // WebSocket::Close: the code and reason checked, nothing once CLOSING or CLOSED; else CLOSING and
    // Firefox's socket closes (or fails, while connecting), its events coming back as usual
    close(code, reason) {
      const st = wsState(this, "close");
      if (code !== undefined) {
        code = Number(code) & 0xffff;
        if (code !== 1000 && (code < 3000 || code > 4999)) throw new DOMException("A parameter or an operation is not supported by the underlying object", "InvalidAccessError");
      }
      if (reason !== undefined && bodyAsBytes(String(reason)).length > 123) throw new DOMException("An invalid or illegal string was specified", "SyntaxError");
      if (st.readyState === CLOSING || st.readyState === CLOSED) return;
      const connecting = st.readyState === CONNECTING;
      st.readyState = CLOSING;
      if (connecting) {
        // FailConnection: the connection fails here, whatever Firefox's socket has reached meanwhile
        // (it may be open already: its open event is not delivered yet); error and close 1006 come as
        // a task, and Firefox's own events for it are dropped
        st.failed = true;
        liveSockets.delete(this);
        global.__mrt.queueTask(() => {
          dispatchWsEvent(this, { type: "error" });
          dispatchWsEvent(this, { type: "close", code: 1006, reason: "", wasClean: false });
        });
      }
      if (st.closedInFirefox) return;
      const args = { id: st.id };
      if (code !== undefined) args.code = code;
      if (reason !== undefined) args.reason = String(reason);
      wsBridge("close", args);
      scheduleWsPoll();
    }
  }
  // the interface object: a function, so that its length is WebIDL's (1) and a call without `new`
  // throws Gecko's TypeError; its prototype is the class's
  const WebSocket = function WebSocket(url) {
    if (!new.target) throw new TypeError("WebSocket constructor: 'new' is required");
    return reflectConstruct(WebSocketImpl, arguments, new.target);
  };
  objectSetPrototypeOf(WebSocket, EventTarget);
  defineOwn(WebSocket, "prototype", { value: WebSocketImpl.prototype, writable: false });
  define(WebSocketImpl.prototype, "constructor", WebSocket);
  global.__mrt.defineEventHandlers(WebSocket.prototype, ["onopen", "onerror", "onclose", "onmessage"]);
  for (const [k, v] of objectEntries({ CONNECTING, OPEN, CLOSING, CLOSED })) {
    defineOwn(WebSocket, k, { value: v, enumerable: true });
    defineOwn(WebSocket.prototype, k, { value: v, enumerable: true });
  }
  for (const name of ["url", "readyState", "bufferedAmount", "extensions", "protocol", "binaryType", "send", "close"]) {
    defineOwn(WebSocket.prototype, name, objectAssign(objectGetOwnPropertyDescriptor(WebSocket.prototype, name), { enumerable: true }));
  }
  defineOwn(WebSocket.prototype, Symbol.toStringTag, { value: "WebSocket", configurable: true });
  define(global, "WebSocket", WebSocket);
  // @END websocket
  }, ["WebSocket"]);

  // ---- storage ----

  // Storage (dom/webidl/Storage.webidl). localStorage is the origin's and lives in Firefox's profile:
  // forwarded to the bridge tab's. sessionStorage is the tab's, page state: SessionStorage translated
  // in the glue (__mrtSessionStorage, by origin; SPEC decision 14). Each is a legacy platform object
  // with a named getter, setter and deleter (getItem, setItem, removeItem), made with a Proxy as the
  // WebIDL bindings' DOMProxyHandler behaves: a named property is visible unless the object or its
  // prototype chain has a property of that name (Storage is not [LegacyOverrideBuiltIns]); assigning
  // or defining any string property sets an item.
  const storageBackend = new WeakMap();
  const quotaExceeded = () => new QuotaExceededError("The quota has been exceeded.");
  // the document's URI when the window first used localStorage (the storage events' url)
  let storageURL = null;
  const lsBridge = (call, args) => {
    if (storageURL === null && !isWorker) storageURL = global.document.URL;
    return bridge("storage", { origin: global.origin, area: "localStorage", call, args });
  };
  // This window's snapshot of localStorage for the current task (B222), as Gecko's LSSnapshot: made
  // at the first access, filled with every item when they come to at most 16384 UTF-16 units
  // (dom.storage.snapshot_prefill), else one key at a time; writes go through to the API process
  // and into the snapshot; it ends at the next microtask checkpoint (Gecko: the stable state).
  // Google reads the same items hundreds of times a click, each a round trip to the API process.
  let lsSnapshot = null;
  const snapshot = () => {
    if (lsSnapshot) return lsSnapshot;
    // (a bridge tab without the call, as in the privileged mode: one key at a time)
    let items = null;
    try { items = lsBridge("items", [16384]); } catch (e) {}
    lsSnapshot = { values: new Map(items || []), complete: !!items, names: items ? items.map(i => i[0]) : null };
    promiseResolve().then(() => { lsSnapshot = null; });
    return lsSnapshot;
  };
  const ls = (call, args) => {
    const snap = snapshot();
    switch (call) {
      case "getItem":
        if (!snap.complete && !snap.values.has(args[0])) snap.values.set(args[0], lsBridge(call, args));
        return snap.values.has(args[0]) ? snap.values.get(args[0]) : null;
      case "names":
        if (!snap.names) snap.names = lsBridge(call, args);
        return snap.names.slice();
      case "length":
        return snap.names ? snap.names.length : lsBridge(call, args);
      case "key":
        return snap.names ? (snap.names[args[0]] ?? null) : lsBridge(call, args);
    }
    const r = lsBridge(call, args);
    if (call === "setItem" && r) {
      // (a new key goes last, an overwritten one keeps its place)
      if (snap.names && !snap.names.includes(args[0])) snap.names.push(args[0]);
      snap.values.set(args[0], args[1]);
    } else if (call === "removeItem") {
      if (snap.names) snap.names = snap.names.filter(n => n !== args[0]);
      if (snap.complete) snap.values.delete(args[0]); else snap.values.set(args[0], null);
    } else if (call === "clear") {
      lsSnapshot = objectAssign(snap, { values: new Map(), complete: true, names: [] });
    }
    return r;
  };
  // The storage event (Storage::NotifyChange, StorageNotifierService::Broadcast, nsGlobalWindowInner::
  // ObserveStorageNotification): a change to localStorage reaches every other window of the runtime
  // with the same origin and partition, each as a task, and not the window that made it. Its url is
  // the changing window's document URI when it first used localStorage (LSObject::mDocumentURI). The
  // old value is asked for first only when there is such a window (Gecko's snapshot has it at hand).
  // Windows of other runtimes (another tab of the site) get none.
  const storageWindows = share("storageWindows", () => []);
  if (!isWorker) storageWindows.push(global);
  const storageReceivers = () => {
    for (let i = storageWindows.length - 1; i >= 0; i--) if (__mrtWindows(5, storageWindows[i])) storageWindows.splice(i, 1);
    return storageWindows.filter(w => {
      if (w === global) return false;
      // (a window of another origin may refuse to be looked at)
      try { return w.origin === global.origin && w.__mrt.foreignAncestor() === foreignAncestor; } catch (e) { return false; }
    });
  };
  // (task 9f3f1: a maker whose scope capture.js savedTask knows, kind "storage"; each receiving
  // window queues it with its own bridge.js, through its __mrt.queueStorageEvent)
  const storageEventTask = (storageTaskKey, storageTaskOld, storageTaskNew, storageTaskURL) => () => {
    global.dispatchEvent(trustEvent(new global.StorageEvent("storage",
      { key: storageTaskKey, oldValue: storageTaskOld, newValue: storageTaskNew, url: storageTaskURL, storageArea: global.localStorage })));
  };
  if (!isWorker) {
    global.__mrt.queueStorageEvent = (key, oldValue, newValue, url) => global.__mrt.queueTask(storageEventTask(key, oldValue, newValue, url));
  }
  const notifyStorage = (receivers, key, oldValue, newValue) => {
    for (const w of receivers) w.__mrt.queueStorageEvent(key, oldValue, newValue, storageURL);
  };
  const lsChange = (change, key, newValue) => {
    const receivers = storageReceivers();
    if (!receivers.length) return change();
    // clear() notifies when there was an item (LSSnapshot::Clear), the others when the value changed
    const before = key === null ? ls("length", []) : ls("getItem", [key]);
    change();
    if (key === null ? before > 0 : before !== newValue) notifyStorage(receivers, key, key === null ? null : before, newValue);
  };
  const backends = {
    localStorage: {
      length: () => ls("length", []),
      key: i => ls("key", [i]),
      getItem: k => ls("getItem", [k]),
      setItem: (k, v) => lsChange(() => { if (!ls("setItem", [k, v])) throw quotaExceeded(); }, k, v),
      removeItem: k => lsChange(() => { ls("removeItem", [k]); }, k, null),
      clear: () => lsChange(() => { ls("clear", []); }, null, null),
      names: () => ls("names", []),
    },
    sessionStorage: {
      length: () => __mrtSessionStorage(pageURL.origin, "length"),
      key: i => __mrtSessionStorage(pageURL.origin, "key", i),
      getItem: k => __mrtSessionStorage(pageURL.origin, "getItem", k),
      setItem: (k, v) => { if (!__mrtSessionStorage(pageURL.origin, "setItem", k, v)) throw quotaExceeded(); },
      removeItem: k => { __mrtSessionStorage(pageURL.origin, "removeItem", k); },
      clear: () => { __mrtSessionStorage(pageURL.origin, "clear"); },
      names: () => __mrtSessionStorage(pageURL.origin, "names"),
    },
  };
  const backendOf = (obj, member) => {
    const b = storageBackend.get(obj);
    if (!b) throw new TypeError("'" + member + "' called on an object that does not implement interface Storage.");
    return b;
  };
  class Storage {
    constructor() { throw new TypeError("Illegal constructor."); }
    get length() { return backendOf(this, "length").length(); }
    key(index) { return backendOf(this, "key").key(index >>> 0); }
    getItem(key) { return backendOf(this, "getItem").getItem(String(key)); }
    setItem(key, value) { backendOf(this, "setItem").setItem(String(key), String(value)); }
    removeItem(key) { backendOf(this, "removeItem").removeItem(String(key)); }
    clear() { backendOf(this, "clear").clear(); }
  }
  for (const m of ["length", "key", "getItem", "setItem", "removeItem", "clear"]) {
    defineOwn(Storage.prototype, m, { enumerable: true });
  }
  defineOwn(Storage.prototype, Symbol.toStringTag, { value: "Storage", configurable: true });
  const makeStorage = area => {
    const target = objectCreate(Storage.prototype);
    const b = backends[area];
    // the named property visibility algorithm: a supported name, not an own property of the
    // target, not on the prototype chain
    const visible = (t, k) => typeof k === "string" && !Object.prototype.hasOwnProperty.call(t, k) && !(k in Storage.prototype) && b.getItem(k) !== null;
    const proxy = new Proxy(target, {
      get(t, k, receiver) { return visible(t, k) ? b.getItem(k) : reflectGet(t, k, receiver); },
      set(t, k, v, receiver) {
        if (typeof k === "string" && receiver === proxy) { b.setItem(k, String(v)); return true; }
        return reflectSet(t, k, v, receiver);
      },
      has(t, k) { return visible(t, k) || reflectHas(t, k); },
      deleteProperty(t, k) {
        if (visible(t, k)) { b.removeItem(k); return true; }
        return reflectDeleteProperty(t, k);
      },
      defineProperty(t, k, desc) {
        if (typeof k === "string") {
          // a named setter takes only data properties (DOMProxyHandler::defineProperty's error)
          if ("get" in desc || "set" in desc) throw new TypeError("can't define a getter/setter for element '" + jsonStringify(k) + "' of Storage object");
          b.setItem(k, String(desc.value));
          return true;
        }
        return reflectDefineProperty(t, k, desc);
      },
      getOwnPropertyDescriptor(t, k) {
        if (visible(t, k)) return { value: b.getItem(k), writable: true, enumerable: true, configurable: true };
        return reflectGetOwnPropertyDescriptor(t, k);
      },
      // the supported property names, then the target's own keys
      ownKeys(t) { return [...b.names().filter(k => visible(t, k)), ...Reflect.ownKeys(t)]; },
    });
    storageBackend.set(proxy, b);
    return proxy;
  };
  define(global, "Storage", Storage);
  define(global, "localStorage", makeStorage("localStorage"));
  define(global, "sessionStorage", makeStorage("sessionStorage"));
  // a navigated document's origin gets the items its last document of that origin left in the tab's
  // sessionStorage (the driver keeps them: one runtime a document)
  if (!isWorker && !isFrameWindow && env.navigation && env.navigation.sessionStorage) {
    const { origin, items } = env.navigation.sessionStorage;
    for (const [k, v] of items) __mrtSessionStorage(origin, "setItem", k, v);
  }

  // ---- script loading ----

  // A module's source for the C++ layer's module loader: data: URLs in the prelude; the others
  // fetched by the bridge tab's page as Firefox fetches a module script (CORS mode, credentials
  // same-origin; the content type must be the module type's). {url, text} or null.
  const fetchDataModule = global.__mrt.fetchModule;
  const moduleRequest = (url, moduleType) => ({ url, method: "GET",
    headers: [["accept", moduleType === "json" ? "application/json,*/*;q=0.5" : "*/*"]], body: null, credentials: "same-origin" });
  // The fetches of the imports one module asked for, started together as live fetch jobs of the API
  // process (mrt_js.cpp LoadImportGroup, task 79471): "<type> <url>" -> job id. Gecko fetches a
  // module's imports in parallel; one after another, Yahoo Finance's quote route waited 2-3 s for
  // about 100 modules. Only with live jobs (env.fetchAsync, the HTTP viewer).
  const modulePrefetches = new Map();
  global.__mrt.prefetchModules = list => {
    if (!env.fetchAsync) return;
    for (const [url, moduleType] of list) {
      const key = moduleType + " " + url;
      if (modulePrefetches.has(key) || url.startsWith("data:") || isBlobURL(url)) continue;
      let r;
      try { r = bridge("fetch", { ...moduleRequest(url, moduleType), call: "start" }); } catch (e) { continue; }
      if (r && r.job) modulePrefetches.set(key, r.job);
    }
  };
  // The answer of live fetch job `id`, waited for (each poll blocks up to 20 ms in the API process);
  // undefined when its job failed.
  const waitForJob = id => {
    try {
      for (;;) {
        const r = bridge("fetch", { call: "poll", id, wait: 20 });
        if (!(r && r.job)) return r;
      }
    } catch (e) { return undefined; }
  };
  // The prefetched answer for a module; undefined when there is none or its job failed, and the
  // module is fetched as before.
  const takeModulePrefetch = (url, moduleType) => {
    const key = moduleType + " " + url, id = modulePrefetches.get(key);
    if (id === undefined) return undefined;
    modulePrefetches.delete(key);
    return waitForJob(id);
  };
  global.__mrt.fetchModule = (url, moduleType) => {
    if (url.startsWith("data:")) return fetchDataModule(url, moduleType);
    if (isBlobURL(url)) {
      const entry = __mrtBlobURL(2, url, global.origin, blobModuleParsedLive(url), clockNow());
      if (!entry || !global.__mrt.mimeTypeMatches(entry[1], moduleType)) return null;
      return { url, text: new TextDecoder().decode(entry[0]) };
    }
    let r;
    try {
      r = takeModulePrefetch(url, moduleType);
      if (r === undefined) r = bridge("fetch", moduleRequest(url, moduleType));
    } catch (e) { report("console", "error", ["module fetch:", url, e]); return null; }
    if (!(r.status >= 200 && r.status < 300) || r.body == null) return null;
    const type = (r.headers.find(([k]) => k.toLowerCase() === "content-type") || [, ""])[1];
    if (!global.__mrt.mimeTypeMatches(type, moduleType)) return null;
    return { url: r.url || url, text: r.body };
  };
  // (a module script resolves against the fallback base: an srcdoc frame's is its parent's, B383)
  global.__mrt.baseURL = () => fallbackBase();
  // whether a blob: module's URL was live when parsed: a module worker's own script's, from its
  // constructor; an import's is parsed as it is fetched
  let blobModuleParsedLive = () => false;

  const scripts = { inline: 0, external: 0, dynamic: 0, failed: 0, module: 0, module_failed: 0, module_fetch_failed: 0,
    nomodule: 0, not_js: 0, fetch_failed: 0 };
  const ran = share("ran", () => new WeakSet());
  const CLASSIC = new Set(["", "text/javascript", "application/javascript", "text/ecmascript", "application/x-javascript", "module"]);
  // A script element's source fetched ahead of running it (an inserted script: SPEC decision 20)
  const prefetched = new WeakMap();
  // (with the element's referrerpolicy: ScriptLoader takes an invalid one as the document's)
  const scriptRequest = (el, name) =>
    ({ url: name, method: "GET", headers: [], body: null, script: true, dest: "script", referrerPolicy: el.getAttribute("referrerpolicy") || "" });
  // (`parsed`: a script the parser reached, whose fetch the preload scan may have started)
  function fetchScriptSource(el, parsed = false) {
    const src = el.getAttribute("src");
    if (src === null) return null;
    const name = resolve(src, fallbackBase());
    const request = scriptRequest(el, name);
    let r = parsed ? takeParsedPrefetch(request) : undefined;
    if (r === undefined) {
      r = null;
      try { r = bridge("fetch", request); }
      catch (e) { report("console", "error", ["script fetch:", name, e]); }
    }
    const f = { name, r };
    prefetched.set(el, f);
    return f;
  }
  // An inserted script's source as a live fetch job of the API process (the HTTP viewer), settled
  // with { name, r } in the task that sees its answer (r null for a network error), as
  // ScriptLoader's load completes beside the page's other work; false when no job could start, and
  // the source is fetched as before. Fetched synchronously, each of Yahoo's script-inserted chunks
  // and ad scripts held the page's thread 100-450 ms while the viewer's owner scrolled (B366).
  function startScriptJob(el, settle) {
    if (!env.fetchAsync) return false;
    const src = el.getAttribute("src");
    if (src === null) return false;
    const name = resolve(src, fallbackBase());
    let job = null;
    try { job = bridge("fetch", { ...scriptRequest(el, name), call: "start" }); } catch (e) { job = null; }
    if (!(job && job.job)) return false;
    const done = r => { const f = { name, r }; prefetched.set(el, f); settle(f); };
    receiveResponse(job).then(done, e => { report("console", "error", ["script fetch:", name, e]); done(null); });
    return true;
  }
  // a script's source: its child text content (HTML #prepare-the-script-element, step 4: the
  // data of its Text children, CDATA sections included, not of a script element nested in it)
  const childText = el => {
    let text = "";
    for (let c = el.firstChild; c !== null; c = c.nextSibling) if (c.nodeType === 3 || c.nodeType === 4) text += c.data;
    return text;
  };
  global.__mrt.scriptText = childText;
  function runScriptElement(el, dynamic) {
    if (ran.has(el)) return;
    // an external or module script raises its document's ignore-destructive-writes counter while it
    // runs (ScriptLoader::EvaluateScriptElement step 5): a document.write it makes with no insertion
    // point is ignored (prelude.js)
    const doc = el.ownerDocument;
    const ignore = el.hasAttribute("src") || isModule(el);
    if (ignore) global.__mrt.ignoreWrites(doc, 1);
    try { runScriptElementNow(el, dynamic); } finally { if (ignore) global.__mrt.ignoreWrites(doc, -1); }
  }
  function runScriptElementNow(el, dynamic) {
    // an inline script with no text is not started (HTML #prepare-the-script-element, step 5,
    // before "already started" is set): it runs once it gets children (its children changed
    // steps, prelude.js's scriptChildrenChanged)
    if (!el.hasAttribute("src") && childText(el) === "") return;
    ran.add(el);
    const type = (el.getAttribute("type") || "").trim().toLowerCase();
    if (!CLASSIC.has(type)) { scripts.not_js++; return; }
    if (type === "module") {
      const r = global.__mrt.runModuleScript(el);
      if (r === 1) scripts.module_fetch_failed++;
      else if (r === 2) scripts.module_failed++;
      else scripts.module++;
      return;
    }
    // Firefox runs module scripts, so it skips the fallbacks marked nomodule
    if (el.hasAttribute("nomodule")) { scripts.nomodule++; return; }
    const src = el.getAttribute("src");
    let text = null, name = null;
    if (src !== null) {
      const f = prefetched.get(el) || fetchScriptSource(el, !dynamic);
      prefetched.delete(el);
      name = f.name;
      const r = f.r;
      if (r && r.status >= 200 && r.status < 300 && r.body != null) text = r.body;
      if (text === null) {
        scripts.fetch_failed++;
        el.dispatchEvent(trustEvent(new Event("error")));
        return;
      }
      if (dynamic) scripts.dynamic++;
      else scripts.external++;
    } else {
      text = childText(el);
      scripts.inline++;
    }
    // its place for its errors and stacks (ScriptLoader::FillCompileOptionsForRequest): an external
    // script's URL from line 1; an inline one's document from where the parser found it, or from line
    // 1 for one a script made, with that script's place when it is on the stack (an inline script
    // inserted runs at once)
    const position = __mrtScriptPosition(el);
    const prev = currentScript;
    currentScript = el;
    // a callback of the page's: its microtasks run before its load event when nothing else of the
    // page's is on the stack (ScriptLoader::EvaluateScript's nsAutoMicroTask, after the exception
    // is reported)
    // (what it throws is reported at this window by __mrtClassicScript, which knows the place a
    // thrown value that is not an Error came from)
    const lead = `uncaught exception in a script: ${name || "inline"}`;
    global.__mrt.enterCallback();
    let threw;
    if (name) threw = __mrtClassicScript(text, name, 1, 0, undefined, undefined, lead);
    else if (position) threw = __mrtClassicScript(text, pageURL.href, position[0], position[1], undefined, undefined, lead);
    else {
      const caller = String(new Error().stack).split("\n").map(f => /@(.*):(\d+):\d+$/.exec(f))
        .find(at => at && at[1] !== "bridge.js" && at[1] !== "prelude.js");
      if (caller) threw = __mrtClassicScript(text, pageURL.href, 1, 0, caller[1], +caller[2], lead);
      else threw = __mrtClassicScript(text, pageURL.href, 1, 0, undefined, undefined, lead);
    }
    if (threw) scripts.failed++;
    global.__mrt.leaveCallback();
    currentScript = prev;
    if (src !== null) el.dispatchEvent(trustEvent(new Event("load")));
  }
  // A script element inserted by script (the prelude's appendChild and insertBefore call this once it
  // is in the document): with a src it loads and runs on a 0 ms timer, as an async script does; an
  // inline classic one runs at once, as in Firefox, an inline module one in a task of its own
  // (ModuleLoader::AsyncExecuteInlineModule).
  const isModule = global.__mrt.isModuleScript;
  // script elements whose async was set by script: no longer force-async (HTMLScriptElement::SetAsync)
  const nonAsync = share("nonAsyncScripts", () => new WeakSet());
  global.__mrt.scriptAsyncSet = el => nonAsync.add(el);
  // the ordered inserted scripts in insertion order: each runs once it has arrived and those before
  // it have run
  // (`ready`: when its answer is there; Infinity while its live fetch job is under way, until the
  // job settles it and runs the list)
  const orderedScripts = [];
  const runOrderedScripts = () => {
    while (orderedScripts.length && orderedScripts[0].ready <= clockNow()) orderedScripts.shift().run();
    if (orderedScripts.length && orderedScripts[0].ready !== Infinity) global.__mrt.queueAt(runOrderedScripts, orderedScripts[0].ready);
  };
  // An inserted module script's run, in a task. (task 9f3f1: a maker whose scope capture.js savedTask
  // knows, kind "insertedModule"; saved when the document's load has fired, so its unblocking does
  // nothing)
  const insertedModuleTask = (moduleTaskNode, moduleTaskUnblock) => () => {
    try { runScriptElement(moduleTaskNode, true); } finally { moduleTaskUnblock(); }
  };
  global.__mrt.insertedScript = node => {
    if (ran.has(node)) return;
    if (isModule(node)) {
      global.__mrt.queueTask(insertedModuleTask(node, blockOnload("script module")));
    } else if (node.hasAttribute("src")) {
      // fetched now, run when its answer arrives (SPEC decision 20); a script whose async was set to
      // false by script keeps its place among the others like it (Gecko's ordered async list:
      // ScriptLoader::mNonAsyncExternalScriptInsertedRequests)
      const unblock = blockOnload("script " + node.getAttribute("src"));
      const run = () => { try { runScriptElement(node, true); } finally { unblock(); } };
      const ordered = !node.hasAttribute("async") && nonAsync.has(node);
      // with live jobs: run in the task that sees the answer, an ordered one once those before it ran
      const entry = ordered ? { node, ready: Infinity, run } : null;
      if (startScriptJob(node, () => {
        if (!entry) { run(); return; }
        entry.ready = clockNow();
        if (orderedScripts[0] === entry) runOrderedScripts();
      })) {
        if (entry) orderedScripts.push(entry);
        return;
      }
      const f = fetchScriptSource(node);
      if (ordered) {
        const ready = clockNow() + ((f.r && f.r.ms) || 0);
        orderedScripts.push({ node, ready, run });
        if (orderedScripts.length === 1) global.__mrt.queueAt(runOrderedScripts, ready);
      } else afterNetwork(f.r, run);
    }
    else if (childText(node)) runScriptElement(node, true);
  };

  // ---- reflected attributes (Firefox's bindings reflect these; the mini ones only id and class) ----

  // Each on the prototypes of the interfaces that declare it in Gecko's WebIDL, as in Firefox
  // (html_interfaces.js, generated); Element's own (slot, role) on Element.prototype.
  // @HTML_INTERFACES@
  // fn(proto) for each owner's prototype, an HTML element interface's when the window makes it
  // (prelude.js's onHTMLInterface, task 4c904)
  const forOwners = (name, fn) => {
    const owners = HTML_ATTRIBUTE_OWNERS[name];
    if (!owners) return fn(Element.prototype);
    for (const n of owners) {
      if (n === "HTMLElement") fn(HTMLElement.prototype);
      else onHTMLInterface(n, C => fn(C.prototype));
    }
  };
  const reflect = (name, get, set) => forOwners(name, proto => {
    if (!Object.prototype.hasOwnProperty.call(proto, name)) getter(proto, name, get, set);
  });
  // The same for a reflected attribute the C++ layer writes (native_html.h, task bd9f6): `spec` is
  // [kind, content attribute, ...], what its native accessors reflect
  const reflectAs = (name, spec) => forOwners(name, proto => {
    if (!Object.prototype.hasOwnProperty.call(proto, name)) nativeReflect(proto, name, spec);
  });

  // Event handler IDL attributes (GlobalEventHandlers and the others): HTMLElement's on its
  // prototype, from Gecko's WebIDL (html_interfaces.js); the window's on the window itself (it is
  // the [Global]), in the order release Firefox 157 lists them. The handler is called with the event,
  // also window.onerror (Gecko's OnErrorEventHandler passes the error's parts; no error event reaches
  // the window yet, B31). A page that set one as an own property before is unchanged: dispatch reads
  // either (prelude.js).
  if (!isWorker) {
    const handlers = objectKeys(HTML_ATTRIBUTE_OWNERS).filter(n => n.startsWith("on") && HTML_ATTRIBUTE_OWNERS[n].includes("HTMLElement") && (touchEnabled || !n.startsWith("ontouch")));
    // Document includes GlobalEventHandlers too (Document.webidl). React tests
    // "oninput" in document before choosing its modern input-event path.
    for (const proto of [HTMLElement.prototype, Document.prototype]) global.__mrt.defineEventHandlers(proto, handlers, proto === HTMLElement.prototype);
    // WindowEventHandlers on <body> and <frameset>, which forward them to the window
    for (const iface of ["HTMLBodyElement", "HTMLFrameSetElement"]) onHTMLInterface(iface, ({ prototype: proto }) => {
      const own = objectKeys(HTML_ATTRIBUTE_OWNERS).filter(n => n.startsWith("on") && HTML_ATTRIBUTE_OWNERS[n].includes(iface));
      global.__mrt.defineEventHandlers(proto, own.filter(n => !Object.prototype.hasOwnProperty.call(proto, n)), "all");
    });
  }
  const WINDOW_EVENT_HANDLERS = ["ondevicemotion", "ondeviceorientation", "ondeviceorientationabsolute", "onabort", "onblur", "onfocus", "oncancel", "onauxclick", "onbeforeinput", "onbeforematch", "onbeforetoggle", "oncanplay", "oncanplaythrough", "onchange", "onclick", "onclose", "oncontentvisibilityautostatechange", "oncontextlost", "oncontextmenu", "oncommand", "oncontextrestored", "oncopy", "oncuechange", "oncut", "ondblclick", "ondrag", "ondragend", "ondragenter", "ondragexit", "ondragleave", "ondragover", "ondragstart", "ondrop", "ondurationchange", "onemptied", "onended", "onformdata", "oninput", "oninvalid", "onkeydown", "onkeypress", "onkeyup", "onload", "onloadeddata", "onloadedmetadata", "onloadstart", "onmousedown", "onmouseenter", "onmouseleave", "onmousemove", "onmouseout", "onmouseover", "onmouseup", "onwheel", "onpaste", "onpause", "onplay", "onplaying", "onprogress", "onratechange", "onreset", "onresize", "onscroll", "onscrollend", "onsecuritypolicyviolation", "onseeked", "onseeking", "onselect", "onslotchange", "onstalled", "onsubmit", "onsuspend", "ontimeupdate", "onvolumechange", "onwaiting", "onselectstart", "onselectionchange", "ontoggle", "onpointercancel", "onpointerdown", "onpointerup", "onpointermove", "onpointerout", "onpointerover", "onpointerenter", "onpointerleave", "ongotpointercapture", "onlostpointercapture", "onmozfullscreenchange", "onmozfullscreenerror", "onanimationcancel", "onanimationend", "onanimationiteration", "onanimationstart", "ontransitioncancel", "ontransitionend", "ontransitionrun", "ontransitionstart", "onwebkitanimationend", "onwebkitanimationiteration", "onwebkitanimationstart", "onwebkittransitionend", "onerror", "onafterprint", "onbeforeprint", "onbeforeunload", "onhashchange", "onlanguagechange", "onmessage", "onmessageerror", "onoffline", "ononline", "onpagehide", "onpageshow", "onpopstate", "onrejectionhandled", "onstorage", "onunhandledrejection", "onunload", "ongamepadconnected", "ongamepaddisconnected"];
  global.__mrt.defineEventHandlers(global, WINDOW_EVENT_HANDLERS.filter(n => !Object.prototype.hasOwnProperty.call(global, n)));

  const URL_ATTRS = ["src", "href", "action", "poster", "data"];
  // A resolved URL's path, query and fragment with every non-ASCII code point percent-encoded as
  // UTF-8, as the URL Standard's serializer gives them (the document's encoding is UTF-8 for every
  // document here, so the query's too): "http://example.org/?ä" is "http://example.org/?%C3%A4"
  const URL_PREFIX = /^[a-zA-Z][a-zA-Z0-9+.-]*:(?:\/\/[^\/?#]*)?/;
  const encodeNonASCII = url => {
    if (!/[^\u0000-\u007f]/.test(url)) return url;
    const prefix = (URL_PREFIX.exec(url) || [""])[0];
    return prefix + arrayFrom(url.slice(prefix.length).toWellFormed(), c => (c.codePointAt(0) > 0x7f ? encodeURIComponent(c) : c)).join("");
  };
  // the native URL attributes' resolution (native_html.h's adapter): `v` against the document's base
  // URL (its first <base href>: Gecko's nsGenericHTMLElement::GetURIAttr uses the element's base URI),
  // non-ASCII percent-encoded with `encode`; `v` itself when it does not resolve. (The adapter is not
  // given the element: one in another document, createHTMLDocument's or DOMParser's, resolves
  // against the window's document's base too, where Firefox uses that document's URL: GAPS B404.)
  global.__mrt.reflectURL = (v, encode) => {
    try { const r = resolve(v, documentBase()); return encode ? encodeNonASCII(r) : r; } catch (e) { return v; }
  };
  if (!isWorker) for (const name of URL_ATTRS) reflectAs(name, ["url", name, "true"]);
  const STRING_ATTRS = { type: "type", rel: "rel", charset: "charset", crossOrigin: "crossorigin", integrity: "integrity",
    nonce: "nonce", name: "name", content: "content", media: "media", alt: "alt", title: "title", lang: "lang",
    target: "target", value: "value", placeholder: "placeholder", width: "width", height: "height", as: "as", referrerPolicy: "referrerpolicy",
    loading: "loading", dir: "dir", slot: "slot", srcdoc: "srcdoc" };
  // (crossOrigin: null without the attribute, removed when set to null)
  // `type` is an enumerated attribute on input and button (Gecko's kInputTypeTable and
  // kButtonTypeTable: the keyword lowercased, "text" or "submit" when missing or invalid; React
  // handles onChange only for an input whose type is a text type, task ff330: Outlook's search box
  // has no type attribute) and a fixed string on textarea, output and fieldset (over the piece
  // "html-members"); a string on the others
  const TYPE_ENUMS = {
    HTMLInputElement: ["enum", "type", "button checkbox color date datetime-local email file hidden image month number password radio range reset search submit tel text time url week", "text"],
    HTMLButtonElement: ["enum", "type", "submit reset button", "submit"],
  };
  const FIXED_TYPES = { HTMLTextAreaElement: "textarea", HTMLOutputElement: "output", HTMLFieldSetElement: "fieldset" };
  if (!isWorker) for (const [prop, attr] of objectEntries(STRING_ATTRS)) {
    if (prop !== "type") { reflectAs(prop, [prop === "crossOrigin" ? "nullable" : "string", attr]); continue; }
    for (const n of HTML_ATTRIBUTE_OWNERS.type) onHTMLInterface(n, ({ prototype: proto }) => {
      if (Object.prototype.hasOwnProperty.call(proto, "type")) return;
      if (FIXED_TYPES[n]) lazyMember(proto, "type", "getter", 0, LAZY_HTML_MEMBERS);
      else nativeReflect(proto, "type", TYPE_ENUMS[n] || ["string", "type"]);
    });
  }
  // The frames' legacy attributes (HTMLFrameSetElement.webidl, HTMLFrameElement.webidl,
  // HTMLIFrameElement.webidl; GAPS B387): a frameset's rows and cols (only its own: textarea's are
  // numbers), frameBorder and scrolling, marginHeight and marginWidth ([LegacyNullToEmptyString]),
  // and a frame's noResize.
  if (!isWorker) {
    onHTMLInterface("HTMLFrameSetElement", ({ prototype: proto }) => {
      for (const name of ["cols", "rows"]) if (!Object.prototype.hasOwnProperty.call(proto, name)) nativeReflect(proto, name, ["string", name]);
    });
    for (const [prop, attr] of objectEntries({ frameBorder: "frameborder", scrolling: "scrolling" })) reflectAs(prop, ["string", attr]);
    for (const [prop, attr] of objectEntries({ marginHeight: "marginheight", marginWidth: "marginwidth" })) reflectAs(prop, ["string", attr, "null-empty"]);
    reflectAs("noResize", ["bool", "noresize"]);
  }
  // Numeric reflected attributes (GAPS B11), as Gecko's getters read the attribute its element's
  // ParseAttribute stored: an integer (nsContentUtils::ParseHTMLInteger: whitespace, a sign, digits,
  // anything after them ignored), a non-negative or positive one, a clamped one, a dimension (the
  // leading integer of "7", "7px" or "50%"), or a double (the whole value). The setters write the
  // converted number back (SetHTMLIntAttr, SetUnsignedIntAttr: above 2^31 - 1 the default,
  // SetDoubleAttr), with the IndexSizeErrors of Gecko's limited setters.
  if (!isWorker) {
    // (taken now: the piece below reads and writes attributes through these, never the page's)
    const getAttribute = Element.prototype.getAttribute, setAttribute = Element.prototype.setAttribute;
    // long: parse, default; setter ToInt32, with the limited length check against `limited`
    // ([other attribute, min first]); native (native_html.h)
    const longAttr = (C, prop, attr, parse, dflt, limited) =>
      nativeReflect(C.prototype, prop, ["long", attr, parse, `${dflt}`, ...(limited ? [limited[0], `${limited[1]}`] : [])]);
    // unsigned long: parse, default, clamped; setter ToUint32, above 2^31 - 1 the default; native
    const unsignedAttr = (C, prop, attr, parse, dflt, { clamp, onZero } = {}) =>
      nativeReflect(C.prototype, prop, ["unsigned", attr, parse, `${dflt}`, clamp ? `${clamp[0]}` : "", clamp ? `${clamp[1]}` : "", onZero || ""]);
    // the members with rules of their own (input width/height, marquee loop, meter and progress,
    // valueAsNumber): native stand-ins over the piece "html-numbers" (native_html.h, task bd9f6)
    const L = (proto, name) => lazyMember(proto, name, "accessor", 0, LAZY_HTML_NUMBERS);
    // fn(C) once the window makes HTML element interface `name`
    const H = (name, fn) => onHTMLInterface(name, fn);
    for (const name of ["HTMLInputElement", "HTMLTextAreaElement"]) H(name, C => {
      longAttr(C, "maxLength", "maxlength", "nonneg", -1, ["minlength", false]);
      longAttr(C, "minLength", "minlength", "nonneg", -1, ["maxlength", true]);
    });
    H("HTMLInputElement", I => {
      unsignedAttr(I, "size", "size", "positive", 20, { onZero: "throw" });
      for (const name of ["width", "height"]) L(I.prototype, name);
    });
    H("HTMLTextAreaElement", T => {
      // GetColsOrDefault and Rows: a value that is not a positive integer is the default
      unsignedAttr(T, "cols", "cols", "positive", 20, { onZero: "default" });
      unsignedAttr(T, "rows", "rows", "positive", 2, { onZero: "default" });
    });
    H("HTMLSelectElement", C => unsignedAttr(C, "size", "size", "positive", 0));
    H("HTMLLIElement", C => longAttr(C, "value", "value", "int", 0));
    H("HTMLOListElement", C => longAttr(C, "start", "start", "int", 1));
    H("HTMLPreElement", C => longAttr(C, "width", "width", "int", 0));
    for (const name of ["HTMLVideoElement", "HTMLSourceElement"]) H(name, C => { for (const p of ["width", "height"]) unsignedAttr(C, p, p, "dimension", 0); });
    for (const name of ["HTMLObjectElement", "HTMLMarqueeElement"]) H(name, C => { for (const p of ["hspace", "vspace"]) unsignedAttr(C, p, p, "dimension", 0); });
    H("HTMLMarqueeElement", M => {
      unsignedAttr(M, "scrollAmount", "scrollamount", "nonneg", 6);
      unsignedAttr(M, "scrollDelay", "scrolldelay", "nonneg", 85);
      L(M.prototype, "loop");
    });
    H("HTMLTableCellElement", C => {
      // ParseClampedNonNegativeInt: colspan in [1, 1000], rowspan in [0, 65534], both 1 when invalid
      unsignedAttr(C, "colSpan", "colspan", "nonneg", 1, { clamp: [1, 1000] });
      unsignedAttr(C, "rowSpan", "rowspan", "nonneg", 1, { clamp: [0, 65534] });
    });
    H("HTMLTableColElement", C => unsignedAttr(C, "span", "span", "nonneg", 1, { clamp: [1, 1000] }));
    H("HTMLMeterElement", M => { for (const name of ["min", "max", "value", "low", "high", "optimum"]) L(M.prototype, name); });
    H("HTMLProgressElement", P => { for (const name of ["max", "value"]) L(P.prototype, name); });
    H("HTMLInputElement", I => L(I.prototype, "valueAsNumber"));
    // HTMLLabelElement.htmlFor reflects for
    H("HTMLLabelElement", C => nativeReflect(C.prototype, "htmlFor", ["string", "for"]));
    lazyPieces[LAZY_HTML_NUMBERS] = () => {
      // @PIECE html-numbers
      const def = (iface, name, get, set) => {
        lazyImpls[iface + ".get " + name] = get;
        lazyImpls[iface + ".set " + name] = set;
      };
      const parseInteger = v => {
        const m = v === null ? null : /^[\t\n\f\r ]*([-+]?)(\d+)/.exec(v);
        if (!m) return null;
        const n = Number(m[2]) * (m[1] === "-" ? -1 : 1);
        return n > 2147483647 || n < -2147483648 ? null : n;
      };
      const parseDouble = v => {
        if (v === null || !/^[\t\n\f\r ]*[-+]?(\d+(\.\d+)?|\.\d+)([eE][-+]?\d+)?[\t\n\f\r ]*$/.test(v)) return null;
        const n = Number(v.trim());
        return numberIsFinite(n) ? n : null;
      };
      const dimension = v => { const m = v === null ? null : /^[\t\n\f\r ]*(\d+)/.exec(v); return m && Number(m[1]) <= 2147483647 ? Number(m[1]) : null; };
      const attrOf = (el, name) => reflectApply(getAttribute, el, [name]);
      const writeAttr = (el, name, v) => reflectApply(setAttribute, el, [name, `${v}`]);
      const toInt32 = v => Number(v) | 0, toUint32 = v => Number(v) >>> 0;
      const toDouble = (v, what) => { const n = Number(v); if (!numberIsFinite(n)) throw new TypeError(`${what} is not a finite floating-point value.`); return n; };
      // HTMLInputElement::Width and Height: the image's size for an image input, else 0 (no layout
      // here: an image input's attribute)
      for (const name of ["width", "height"]) def("HTMLInputElement", name, function () {
        if ((attrOf(this, "type") || "").toLowerCase() !== "image") return 0;
        const n = dimension(attrOf(this, name)); return n === null ? 0 : n;
      }, function (v) { const n = toUint32(v); writeAttr(this, name, n > 2147483647 ? 0 : n); });
      // Loop: 0 or below is -1; the setter takes only -1 and positive values
      def("HTMLMarqueeElement", "loop", function () { const n = parseInteger(attrOf(this, "loop")); return n === null || n <= 0 ? -1 : n; },
        function (v) { const n = toInt32(v); if (n === -1 || n > 0) writeAttr(this, "loop", n); });
      // HTMLMeterElement's and HTMLProgressElement's doubles, with their clamping
      const doubleAttr = (iface, prop, get, positive) => def(iface, prop, function () { return get(this); }, function (v) {
        const n = toDouble(v, `${iface}.${prop}`);
        if (positive && n <= 0) return;
        writeAttr(this, prop, n);
      });
      const num = (el, name) => parseDouble(attrOf(el, name));
      {
        const min = el => num(el, "min") ?? 0;
        const max = el => mathMax(num(el, "max") ?? 1, min(el));
        const clamp = (el, v) => { const lo = min(el), hi = max(el); return v <= lo ? lo : mathMin(v, hi); };
        const low = el => { const v = num(el, "low"); return v === null ? min(el) : clamp(el, v); };
        doubleAttr("HTMLMeterElement", "min", min);
        doubleAttr("HTMLMeterElement", "max", max);
        doubleAttr("HTMLMeterElement", "value", el => clamp(el, num(el, "value") ?? 0));
        doubleAttr("HTMLMeterElement", "low", low);
        doubleAttr("HTMLMeterElement", "high", el => { const hi = max(el), v = num(el, "high"); return v === null ? hi : v >= hi ? hi : mathMax(v, low(el)); });
        doubleAttr("HTMLMeterElement", "optimum", el => { const v = num(el, "optimum"); return v === null ? (min(el) + max(el)) / 2 : clamp(el, v); });
      }
      {
        const max = el => { const v = num(el, "max"); return v === null || v <= 0 ? 1 : v; };
        doubleAttr("HTMLProgressElement", "max", max, true);
        doubleAttr("HTMLProgressElement", "value", el => { const v = num(el, "value"); return v === null || v < 0 ? 0 : mathMin(v, max(el)); });
      }
      // HTMLInputElement.valueAsNumber for number, range and date inputs (time, datetime-local, month
      // and week read NaN here: GAPS B277); InvalidStateError on setting one it does not
      // apply to
      const NUMERIC_TYPES = ["date", "month", "week", "time", "datetime-local", "number", "range"];
      const inputType = el => (attrOf(el, "type") || "").toLowerCase();
      def("HTMLInputElement", "valueAsNumber", function () {
        const type = inputType(this), v = this.value;
        if (type === "number") return parseDouble(v) ?? NaN;
        if (type === "range") {
          const lo = parseDouble(attrOf(this, "min")) ?? 0, hi0 = parseDouble(attrOf(this, "max")) ?? 100, hi = hi0 < lo ? lo : hi0;
          const n = parseDouble(v);
          return n === null ? lo + (hi - lo) / 2 : mathMin(mathMax(n, lo), hi);
        }
        if (type === "date") { const m = /^(\d{4,})-(\d\d)-(\d\d)$/.exec(v); return m ? Date.UTC(+m[1], +m[2] - 1, +m[3]) : NaN; }
        return NaN;
      }, function (v) {
        const type = inputType(this), n = Number(v);
        if (!NUMERIC_TYPES.includes(type)) throw new DOMException("An attempt was made to use an object that is not, or is no longer, usable", "InvalidStateError");
        if (n === Infinity || n === -Infinity) throw new TypeError("HTMLInputElement.valueAsNumber setter: Value being assigned is not a finite floating-point value.");
        if (type === "number" || type === "range") this.value = numberIsNaN(n) ? "" : `${n}`;
        else if (type === "date") this.value = numberIsNaN(n) ? "" : new Date(n).toISOString().slice(0, 10);
      });
      // @END html-numbers
    };
  }
  // The image's legacy and newer attributes (HTMLImageElement.h): plain strings (GetHTMLAttr), URLs
  // (GetURIAttr: resolved, "" when absent), the enumerated ones (GetEnumAttr: the keyword in its
  // table's case, else the default) and hspace and vspace (GetDimensionAttrAsUnsignedInt: the
  // leading digits of "10px", "50%", "+100"; 0 when there are none). Each on the interfaces that
  // declare it, except sizes, which is a DOMTokenList on <link>. x and y need the layout (GAPS B139).
  if (!isWorker) {
    for (const [prop, attr] of objectEntries({ align: "align", border: "border", useMap: "usemap", srcset: "srcset" })) reflectAs(prop, ["string", attr]);
    for (const name of ["HTMLImageElement", "HTMLSourceElement"]) onHTMLInterface(name, C => {
      if (!Object.prototype.hasOwnProperty.call(C.prototype, "sizes")) nativeReflect(C.prototype, "sizes", ["string", "sizes"]);
    });
    for (const [prop, attr] of objectEntries({ longDesc: "longdesc", lowsrc: "lowsrc" })) reflectAs(prop, ["url", attr, "false"]);
    reflectAs("decoding", ["enum", "decoding", "sync async auto", "auto"]);
    reflectAs("fetchPriority", ["enum", "fetchpriority", "high low auto", "auto"]);
    onHTMLInterface("HTMLImageElement", ({ prototype: proto }) => {
      for (const name of ["hspace", "vspace"]) nativeReflect(proto, name, ["imgdim", name]);
    });
  }
  if (!isWorker) for (const [prop, attr] of objectEntries({ async: "async", defer: "defer", noModule: "nomodule", hidden: "hidden", disabled: "disabled",
    checked: "checked", selected: "selected", required: "required", readOnly: "readonly", multiple: "multiple", autofocus: "autofocus",
    open: "open", inert: "inert", reversed: "reversed", noValidate: "novalidate", formNoValidate: "formnovalidate",
    allowFullscreen: "allowfullscreen", isMap: "ismap", default: "default",
    loop: "loop", autoplay: "autoplay", controls: "controls", defaultMuted: "muted" })) {
    reflectAs(prop, ["bool", attr]);
  }
  // HTMLDialogElement's returnValue and operations (after `open`, in the IDL's order), over the piece
  // "html-members" below. modalDialogs: the window's open modal dialogs, the last opened last (the
  // close watchers an Escape asks, fireInputDefault's closeRequest)
  const modalDialogs = [];
  // a dialog's returnValue, by its element (at the top level, where a persistent checkpoint's runtime
  // walk finds it on a fresh page: task 750b8, RUNTIME_RULES "nodes")
  const dialogReturn = new WeakMap();
  if (!isWorker) onHTMLInterface("HTMLDialogElement", ({ prototype: proto }) => {
    lazyMember(proto, "returnValue", "accessor", 0, LAZY_HTML_MEMBERS);
    for (const name of ["requestClose", "show", "showModal", "close"]) lazyMember(proto, name, "method", 0, LAZY_HTML_MEMBERS);
  });
  // SVGAElement's target and SVGURIReference's href, over the same piece
  if (!isWorker) for (const name of ["target", "href"]) lazyMember(SVGAElement.prototype, name, "getter", 0, LAZY_HTML_MEMBERS);
  // The rest of HTMLElement's and Element's members that release Firefox has (B237: YouTube's
  // BotGuard samples members of an element it makes and folds their typeof into its key; a member
  // missing here made it decode garbage). As Gecko's nsGenericHTMLElement and Element:
  // - tabIndex: the attribute's integer, else TabIndexDefault (0 for a, area, button, input, select,
  //   textarea, object, iframe, frame, dialog, the details' main summary; -1 otherwise)
  // - draggable: draggable="true"; an image, and a link with an href, unless draggable="false"
  // - translate and spellcheck: the closest ancestor's attribute ("yes"/"no", "true"/"false"),
  //   translate true and spellcheck false without one; autocorrect true unless "off"
  // - accessKey (a string), accessKeyLabel (Alt+Shift+key on Linux), the enumerated inputMode,
  //   enterKeyHint, autocapitalize and popover (null without the attribute)
  // - the popover methods (NotSupportedError on an element that is not a popover), attachInternals
  //   (NotSupportedError: no ElementInternals here), requestFullscreen (rejected, fullscreenerror, as
  //   for a request without user activation), mozRequestFullScreen, requestPointerLock (no lock:
  //   pointerlockerror), setCapture/releaseCapture/hasPointerCapture (no capture), checkVisibility
  //   (rendered boxes, with the options' visibility and opacity checks), mozMatchesSelector (matches),
  //   getHTML/setHTMLUnsafe (the innerHTML serializer and parser; no shadow roots, GAPS B306), setHTML (scripts, handlers and
  //   javascript: URLs dropped first), ariaNotify (nothing to announce)
  // - prefix, part (a DOMTokenList), scrollTopMax/scrollLeftMax, currentCSSZoom (1),
  //   customElementRegistry (the window's), onfullscreenchange/onfullscreenerror, and ARIAMixin:
  //   role and the aria-* strings (null without the attribute), the element references (null
  //   unless set). HTMLImageElement's x and y: the offset from its offset parent (GAPS B139:
  //   Gecko's GetXY measures to the closest layer). CSS Typed OM (attributeStyleMap,
  //   computedStyleMap) is not built (B144).
  if (!isWorker) {
    const HE = HTMLElement.prototype, EP = Element.prototype;
    // The members below with JS state or JS services are native stand-ins (native_html.h, task bd9f6)
    // over the piece "html-members", made when a window first calls one of them
    const L = (proto, name, kind, length = 0) => lazyMember(proto, name, kind, length, LAZY_HTML_MEMBERS);
    for (const name of ["tabIndex", "draggable", "translate", "spellcheck", "autocorrect"]) L(HE, name, "accessor");
    // SVGElement's members of the HTMLOrForeignElement mixin (task ff330): tabIndex (Gecko's
    // SVGElement and SVGAElement TabIndexDefault: 0 for an <a>, -1 otherwise), autofocus and nonce
    // as HTMLElement's
    L(SVGElement.prototype, "tabIndex", "accessor");
    nativeReflect(SVGElement.prototype, "autofocus", ["bool", "autofocus"]);
    nativeReflect(SVGElement.prototype, "nonce", ["string", "nonce"]);
    nativeReflect(HE, "accessKey", ["string", "accesskey"]);
    L(HE, "accessKeyLabel", "getter");
    nativeReflect(HE, "inputMode", ["enum", "inputmode", "none text decimal numeric tel search email url", ""]);
    nativeReflect(HE, "enterKeyHint", ["enum", "enterkeyhint", "enter done go next previous search send", ""]);
    L(HE, "autocapitalize", "accessor");
    L(HE, "popover", "accessor");
    // (the JS members made a WeakSet here and a WeakMap below, which put the engine's lazily resolved
    // classes on a frame's global at these places: kept for the key order the fixture pins)
    void WeakSet;
    for (const name of ["showPopover", "hidePopover", "togglePopover", "attachInternals"]) L(HE, name, "method", 0);
    // (the first three reject their promise for a `this` of another interface: prelude.js's PROMISE_MEMBERS)
    for (const name of ["requestFullscreen", "mozRequestFullScreen", "requestPointerLock"]) L(EP, name, "promise", 0);
    for (const [name, length] of [["setCapture", 0], ["releaseCapture", 0], ["hasPointerCapture", 1], ["checkVisibility", 0], ["mozMatchesSelector", 1],
      ["getHTML", 0], ["setHTMLUnsafe", 1], ["setHTML", 1], ["ariaNotify", 1]]) L(EP, name, "method", length);
    // (Element.part is the C++ layer's, native_lists.h)
    nativeNodeMember("Element", "part");
    // HTML's DOMTokenList attributes and their supported tokens (Gecko: Element::sAnchorAndFormRelValues,
    // HTMLLinkElement's sSupportedRelValueCombinations with dom.manifest.enabled and
    // network.modulepreload as release has them, HTMLIFrameElement::sSupportedSandboxTokens)
    // a [PutForwards=value] DOMTokenList attribute on HTML element interface `name`'s prototype once
    // the window makes it, native (native_html.h's "tokens" kind, over native_lists.h's token lists)
    const tokenListOf = (name, prop, attr, supported) => onHTMLInterface(name, C => nativeReflect(C.prototype, prop, ["tokens", attr, supported ? supported.join(" ") : undefined]));
    const anchorRel = ["noreferrer", "noopener", "opener"];
    const linkRel = ["modulepreload", "manifest", "preload", "prefetch", "dns-prefetch", "stylesheet", "next", "alternate", "preconnect", "icon", "search"];
    const sandbox = ["allow-same-origin", "allow-forms", "allow-scripts", "allow-top-navigation", "allow-top-navigation-by-user-activation",
      "allow-pointer-lock", "allow-orientation-lock", "allow-popups", "allow-modals", "allow-popups-to-escape-sandbox", "allow-presentation",
      "allow-storage-access-by-user-activation", "allow-downloads", "allow-top-navigation-to-custom-protocols"];
    tokenListOf("HTMLAnchorElement", "relList", "rel", anchorRel);
    tokenListOf("HTMLAreaElement", "relList", "rel", anchorRel);
    tokenListOf("HTMLFormElement", "relList", "rel", anchorRel);
    tokenListOf("HTMLLinkElement", "relList", "rel", linkRel);
    tokenListOf("HTMLLinkElement", "sizes", "sizes");
    tokenListOf("HTMLOutputElement", "htmlFor", "for");
    tokenListOf("HTMLIFrameElement", "sandbox", "sandbox", sandbox);
    for (const name of ["scrollTopMax", "scrollLeftMax", "currentCSSZoom", "customElementRegistry"]) L(EP, name, "getter");
    L(Document.prototype, "customElementRegistry", "getter");
    L(ShadowRoot.prototype, "customElementRegistry", "getter");
    // document.body's setter (HTML #dom-document-body): a body or frameset element replaces the
    // body, or is appended to the root element when there is none; anything else (null, a missing
    // argument) is a HierarchyRequestError, as is a document without a root element
    // (the native getter, taken here; the accessor is a native stand-in over "html-members")
    const bodyGet = objectGetOwnPropertyDescriptor(Document.prototype, "body").get;
    L(Document.prototype, "body", "accessor");
    // DOM's ShadowRoot.onslotchange
    global.__mrt.defineEventHandlers(ShadowRoot.prototype, ["onslotchange"]);
    global.__mrt.defineEventHandlers(EP, ["onfullscreenchange", "onfullscreenerror"].filter(n => !(n in EP)));
    // ARIAMixin (ARIAMixin.webidl): role and the aria-* attributes as nullable strings; the
    // element-reference ones hold what was set (Gecko's explicitly set attr-elements), null by default
    const ARIA = ["Atomic", "AutoComplete", "BrailleLabel", "BrailleRoleDescription", "Busy", "Checked", "ColCount", "ColIndex", "ColIndexText", "ColSpan",
      "Current", "Description", "Disabled", "Expanded", "HasPopup", "Hidden", "Invalid", "KeyShortcuts", "Label", "Level", "Live", "Modal", "MultiLine",
      "MultiSelectable", "Orientation", "Placeholder", "PosInSet", "Pressed", "ReadOnly", "Relevant", "Required", "RoleDescription", "RowCount",
      "RowIndex", "RowIndexText", "RowSpan", "Selected", "SetSize", "Sort", "ValueMax", "ValueMin", "ValueNow", "ValueText"];
    const nullableString = (prop, attr) => nativeReflect(EP, prop, ["nullable", attr]);
    nullableString("role", "role");
    for (const n of ARIA) if (!Object.prototype.hasOwnProperty.call(EP, "aria" + n)) nullableString("aria" + n, "aria-" + n.toLowerCase());
    void WeakMap;
    for (const n of ["ActiveDescendantElement", "ControlsElements", "DescribedByElements", "DetailsElements", "ErrorMessageElements", "FlowToElements",
      "LabelledByElements", "OwnsElements"]) L(EP, "aria" + n, "accessor");
    for (const name of ["x", "y"]) L(HTMLImageElement.prototype, name, "getter");
    lazyPieces[LAZY_HTML_MEMBERS] = () => {
      // @PIECE html-members
      const def = (iface, name, get, set) => {
        lazyImpls[iface + ".get " + name] = get;
        if (set) lazyImpls[iface + ".set " + name] = set;
      };
      const defM = (iface, name, f) => { lazyImpls[iface + "." + name] = f; };
      const notSupported = msg => new DOMException(msg, "NotSupportedError");
      const isMainSummary = el => el.localName === "summary" && el.parentElement && el.parentElement.localName === "details" &&
        el.parentElement.querySelector(":scope > summary") === el;
      const TAB_ZERO = new Set(["a", "area", "button", "input", "select", "textarea", "object", "iframe", "frame", "dialog"]);
      const tabIndexAttr = el => {
        const v = el.getAttribute("tabindex");
        const m = v === null ? null : /^[\t\n\f\r ]*([+-]?[0-9]+)/.exec(v);
        if (m) { const n = Number(m[1]); if (n >= -2147483648 && n <= 2147483647) return n; }
        return null;
      };
      const setTabIndex = function (v) { this.setAttribute("tabindex", String(Number(v) | 0)); };
      def("HTMLElement", "tabIndex", function () {
        return tabIndexAttr(this) ?? (TAB_ZERO.has(this.localName) || isMainSummary(this) ? 0 : -1);
      }, setTabIndex);
      def("SVGElement", "tabIndex", function () { return tabIndexAttr(this) ?? (this.localName === "a" ? 0 : -1); }, setTabIndex);
      for (const [iface, type] of objectEntries(FIXED_TYPES)) def(iface, "type", function () { return type; });
      def("HTMLElement", "draggable", function () {
        const v = (this.getAttribute("draggable") || "").toLowerCase();
        if (this.localName === "img" || (this.localName === "a" && this.hasAttribute("href"))) return v !== "false";
        return v === "true";
      }, function (v) { this.setAttribute("draggable", v ? "true" : "false"); });
      const inherited = (el, attr, on, off) => {
        for (let e = el; e && e.nodeType === 1; e = e.parentElement) {
          const v = e.getAttribute(attr);
          if (v === null) continue;
          const l = v.toLowerCase();
          if (on.includes(l)) return true;
          if (off.includes(l)) return false;
        }
        return null;
      };
      def("HTMLElement", "translate", function () { return inherited(this, "translate", ["yes", ""], ["no"]) ?? true; },
        function (v) { this.setAttribute("translate", v ? "yes" : "no"); });
      def("HTMLElement", "spellcheck", function () { return inherited(this, "spellcheck", ["true", ""], ["false"]) ?? false; },
        function (v) { this.setAttribute("spellcheck", v ? "true" : "false"); });
      def("HTMLElement", "autocorrect", function () { return (this.getAttribute("autocorrect") || "").toLowerCase() !== "off"; },
        function (v) { this.setAttribute("autocorrect", v ? "on" : "off"); });
      def("HTMLElement", "accessKeyLabel", function () { const k = this.getAttribute("accesskey"); return k ? "Alt+Shift+" + k : ""; });
      const enumAttr = (prop, attr, map, missing, nullable) => def("HTMLElement", prop, function () {
        const v = this.getAttribute(attr);
        if (v === null) return nullable ? null : missing;
        const k = map[v.toLowerCase()];
        return k === undefined ? (nullable ? "manual" : missing) : k;
      }, function (v) { if (v === null && nullable) this.removeAttribute(attr); else this.setAttribute(attr, String(v)); });
      // (an invalid autocapitalize keyword is "sentences": Gecko's default for a present attribute)
      def("HTMLElement", "autocapitalize", function () {
        const v = this.getAttribute("autocapitalize");
        if (v === null) return "";
        return { off: "none", none: "none", on: "sentences", sentences: "sentences", words: "words", characters: "characters" }[v.toLowerCase()] ?? "sentences";
      }, function (v) { this.setAttribute("autocapitalize", String(v)); });
      enumAttr("popover", "popover", { "": "auto", auto: "auto", manual: "manual", hint: "hint" }, null, true);
      const openPopovers = new WeakSet();
      // (HTMLElement::CheckPopoverValidity: a popover attribute, then a connected element)
      const popoverCheck = (el, name) => {
        if (!el.hasAttribute("popover")) throw notSupported(`HTMLElement.${name}: Element is not a popover`);
        if (!el.isConnected) throw new DOMException(`HTMLElement.${name}: Element is not connected`, "InvalidStateError");
      };
      defM("HTMLElement", "showPopover", function () { popoverCheck(this, "showPopover"); openPopovers.add(this); }, 0);
      defM("HTMLElement", "hidePopover", function () { popoverCheck(this, "hidePopover"); openPopovers.delete(this); }, 0);
      defM("HTMLElement", "togglePopover", function (force) {
        popoverCheck(this, "togglePopover");
        const open = force === undefined ? !openPopovers.has(this) : !!(typeof force === "object" && force !== null ? force.force ?? !openPopovers.has(this) : force);
        if (open) openPopovers.add(this); else openPopovers.delete(this);
        return open;
      }, 0);
      // HTMLDialogElement (Gecko's HTMLDialogElement::Show, ShowModal, Close, RequestClose): open is
      // the attribute; the modal flag and returnValue are kept here. Yahoo Finance opens its overlay
      // with showModal() in a Svelte update; when it was missing, the throw dropped every other
      // pending update (task 2b4ea, B362). Not done: no top layer (a modal dialog is laid out where it
      // is and the rest of the document is not inert), no beforetoggle or toggle events, no focusing
      // steps, no close watcher (Escape does not cancel), showModal() does not refuse an open popover,
      // and an `open` removed by script leaves the modal flag set until close().
      const isModal = d => modalDialogs.includes(d);
      const dialogInvalid = (member, message) => new DOMException(`HTMLDialogElement.${member}: ${message}`, "InvalidStateError");
      def("HTMLDialogElement", "returnValue", function () { return dialogReturn.get(this) ?? ""; },
        function (v) { dialogReturn.set(this, String(v)); });
      defM("HTMLDialogElement", "show", function () {
        if (this.hasAttribute("open")) {
          if (isModal(this)) throw dialogInvalid("show", "Cannot call show() on an open modal dialog.");
          return;
        }
        this.setAttribute("open", "");
      }, 0);
      defM("HTMLDialogElement", "showModal", function () {
        if (this.hasAttribute("open")) {
          if (isModal(this)) return;
          throw dialogInvalid("showModal", "Cannot call showModal() on an open non-modal dialog.");
        }
        if (!this.isConnected) throw dialogInvalid("showModal", "Dialog element is not connected");
        this.setAttribute("open", "");
        modalDialogs.push(this);
      }, 0);
      // (close the dialog: the return value when one is given, and `close` queued, not bubbling)
      const dialogClose = (dialog, returnValue) => {
        if (!dialog.hasAttribute("open")) return;
        dialog.removeAttribute("open");
        const i = modalDialogs.indexOf(dialog);
        if (i >= 0) modalDialogs.splice(i, 1);
        if (returnValue !== undefined) dialogReturn.set(dialog, String(returnValue));
        global.__mrt.queueTask(eventTask(dialog, "close", null, "Event"));
      };
      defM("HTMLDialogElement", "close", function (returnValue) { dialogClose(this, returnValue); }, 0);
      // (the close watcher's request to close: a cancelable `cancel`, then close unless it was canceled)
      defM("HTMLDialogElement", "requestClose", function (returnValue) {
        if (!this.hasAttribute("open")) return;
        if (this.dispatchEvent(trustEvent(new Event("cancel", { cancelable: true })))) dialogClose(this, returnValue);
      }, 0);
      // SVGAElement's target and href: an SVGAnimatedString each, the same object on every read (as
      // Gecko's tear-offs, while the element lives). href reads `href`, else `xlink:href`, and writes
      // the one that is there (`href` when neither is), as SVGAElement::Href and SVGAnimatedString's
      // base value (Gecko's write of xlink:href also drops its prefix; setAttributeNS here keeps it). animVal is baseVal (no SMIL animation here). The
      // SVGAnimatedString interface itself is not a global (GAPS B281).
      const XLINK_NS = "http://www.w3.org/1999/xlink";
      const hrefAttr = el => (el.hasAttribute("href") || !el.hasAttributeNS(XLINK_NS, "href") ? null : XLINK_NS);
      const animatedTargets = new WeakMap();
      const animatedState = (a, member) => {
        const s = animatedTargets.get(a);
        if (s === undefined) throw new TypeError(`'${member}' called on an object that does not implement interface SVGAnimatedString.`);
        return s;
      };
      const SVGAnimatedStringProto = {};
      defineOwn(SVGAnimatedStringProto, "baseVal", { get() { return animatedState(this, "get baseVal").get(); },
        set(v) { animatedState(this, "set baseVal").set(String(v)); }, enumerable: true, configurable: true });
      defineOwn(SVGAnimatedStringProto, "animVal", { get() { return animatedState(this, "get animVal").get(); }, enumerable: true, configurable: true });
      defineOwn(SVGAnimatedStringProto, Symbol.toStringTag, { value: "SVGAnimatedString", configurable: true });
      const animatedOf = (cache, el, get, set) => {
        let a = cache.get(el);
        if (a === undefined) {
          a = { __proto__: SVGAnimatedStringProto };
          animatedTargets.set(a, { get, set });
          cache.set(el, a);
        }
        return a;
      };
      const svgTargets = new WeakMap(), svgHrefs = new WeakMap();
      def("SVGAElement", "target", function () {
        const el = this;
        return animatedOf(svgTargets, el, () => el.getAttribute("target") ?? "", v => el.setAttribute("target", v));
      });
      def("SVGAElement", "href", function () {
        const el = this;
        return animatedOf(svgHrefs, el, () => el.getAttributeNS(hrefAttr(el), "href") ?? "", v => el.setAttributeNS(hrefAttr(el), "href", v));
      });
      defM("HTMLElement", "attachInternals", function () {
        throw notSupported("HTMLElement.attachInternals: Cannot attach ElementInternals to a customized built-in or non-custom element.");
      }, 0);
      const later = (target, type) => global.__mrt.queueTask(eventTask(target, type, { bubbles: true, composed: true }, "Event"));
      defM("Element", "requestFullscreen", function () {
        later(this, "fullscreenerror");
        return promiseReject(new TypeError("Fullscreen request denied"));
      }, 0);
      defM("Element", "mozRequestFullScreen", function () { later(this, "mozfullscreenerror"); }, 0);
      defM("Element", "requestPointerLock", function () { later(this.ownerDocument || document, "pointerlockerror"); }, 0);
      defM("Element", "setCapture", function () {}, 0);
      defM("Element", "releaseCapture", function () {}, 0);
      defM("Element", "hasPointerCapture", function (pointerId) {
        if (arguments.length < 1) throw new TypeError("Element.hasPointerCapture: At least 1 argument required, but only 0 passed");
        return false;
      }, 1);
      defM("Element", "checkVisibility", function (options = {}) {
        if (!this.isConnected || this.getClientRects().length === 0) return false;
        const o = options || {};
        const cs = global.getComputedStyle(this);
        if ((o.checkVisibilityCSS || o.visibilityProperty) && cs.visibility !== "visible") return false;
        if ((o.checkOpacity || o.opacityProperty)) for (let e = this; e && e.nodeType === 1; e = e.parentElement) if (Number(global.getComputedStyle(e).opacity) === 0) return false;
        return true;
      }, 0);
      defM("Element", "mozMatchesSelector", function (selector) { return EP.matches.apply(this, arguments); }, 1);
      // (innerHTML as the element has it: its accessor is on the element's own interface chain)
      const innerHTMLDesc = { get: function () { return this.innerHTML; }, set: function (v) { this.innerHTML = v; } };
      defM("Element", "getHTML", function (options) { return innerHTMLDesc.get.call(this); }, 0);
      defM("Element", "setHTMLUnsafe", function (html) {
        if (arguments.length < 1) throw new TypeError("Element.setHTMLUnsafe: At least 1 argument required, but only 0 passed");
        innerHTMLDesc.set.call(this, html);
      }, 1);
      defM("Element", "setHTML", function (html, options) {
        if (arguments.length < 1) throw new TypeError("Element.setHTML: At least 1 argument required, but only 0 passed");
        const doc = document.implementation.createHTMLDocument("");
        const box = doc.createElement("div");
        innerHTMLDesc.set.call(box, String(html));
        for (const el of [...box.querySelectorAll("*")]) {
          if (["script", "iframe", "object", "embed", "frame", "frameset", "noscript", "template", "style", "link", "meta", "base"].includes(el.localName)) { el.remove(); continue; }
          for (const name of el.getAttributeNames()) {
            if (name.startsWith("on") || (/^(href|src|action|formaction|xlink:href)$/.test(name) && /^\s*javascript:/i.test(el.getAttribute(name)))) el.removeAttribute(name);
          }
        }
        this.replaceChildren(...[...box.childNodes].map(n => document.importNode(n, true)));
      }, 1);
      defM("Element", "ariaNotify", function (announcement) {
        if (arguments.length < 1) throw new TypeError("Element.ariaNotify: At least 1 argument required, but only 0 passed");
      }, 1);
      def("Element", "scrollTopMax", function () { return mathMax(0, this.scrollHeight - this.clientHeight); });
      def("Element", "scrollLeftMax", function () { return mathMax(0, this.scrollWidth - this.clientWidth); });
      def("Element", "currentCSSZoom", function () { return 1; });
      def("Element", "customElementRegistry", function () {
        const win = this.ownerDocument && this.ownerDocument.defaultView;
        return win ? win.customElements : null;
      });
      // DOM #dom-documentorshadowroot-customelementregistry: the document's registry is its window's
      // (a document without a browsing context has none); a shadow root's is its host's document's
      // (the runtime has no scoped registries)
      def("Document", "customElementRegistry", function () {
        const win = this.defaultView;
        return win ? win.customElements : null;
      });
      def("ShadowRoot", "customElementRegistry", function () {
        const win = this.ownerDocument && this.ownerDocument.defaultView;
        return win ? win.customElements : null;
      });
      const refs = new WeakMap();
      for (const [n, list] of [["ActiveDescendantElement", false], ["ControlsElements", true], ["DescribedByElements", true], ["DetailsElements", true],
        ["ErrorMessageElements", true], ["FlowToElements", true], ["LabelledByElements", true], ["OwnsElements", true]]) {
        def("Element", "aria" + n, function () { const r = refs.get(this); return r && r[n] !== undefined ? r[n] : null; }, function (v) {
          let r = refs.get(this);
          if (!r) refs.set(this, (r = {}));
          r[n] = v === null || v === undefined ? null : list ? objectFreeze(arrayFrom(v)) : v;
        });
      }
      for (const name of ["x", "y"]) {
        def("HTMLImageElement", name, function () { return this.isConnected ? (name === "x" ? this.offsetLeft : this.offsetTop) : 0; });
      }
      // document.body's setter (HTML #dom-document-body): a body or frameset element replaces the
      // body, or is appended to the root element when there is none; anything else (null, a missing
      // argument) is a HierarchyRequestError, as is a document without a root element
      const isBodyLike = v => v !== null && typeof v === "object" && v.namespaceURI === HTML_NS && (v.localName === "body" || v.localName === "frameset");
      def("Document", "body", bodyGet, function (v) {
        if (v !== null && v !== undefined && !(v instanceof HTMLElement)) throw new TypeError("Document.body setter: Value being assigned is not an object.");
        if (!isBodyLike(v)) throw new DOMException("Node cannot be inserted at the specified point in the hierarchy", "HierarchyRequestError");
        const old = reflectApply(bodyGet, this, []);
        if (old === v) return;
        if (old !== null) { old.parentNode.replaceChild(v, old); return; }
        const root = this.documentElement;
        if (root === null) throw new DOMException("Node cannot be inserted at the specified point in the hierarchy", "HierarchyRequestError");
        root.appendChild(v);
      });
      // @END html-members
    };
  }
  // Setting a script's async clears its force-async (HTMLScriptElement::SetAsync): inserted without
  // the attribute, it then runs in insertion order with the others like it (insertedScript). The
  // getter still reads the attribute only, not force-async.
  // (a native stand-in over the piece "html-misc", over the reflected accessor taken here)
  const scriptAsync = isWorker ? undefined : objectGetOwnPropertyDescriptor(HTMLScriptElement.prototype, "async");
  if (!isWorker) lazyMember(HTMLScriptElement.prototype, "async", "accessor", 0, LAZY_MISC);
  // dataset: Gecko's nsDOMStringMap, the C++ layer's (native_lists.h, task e9dce): a legacy platform
  // object with a named getter, setter and deleter over the element's data-* attributes, one per
  // element. The interface's name goes on the global here, where the global's key order has it.
  // As focus() and blur() (HTMLOrForeignElement), SVG elements have it too (task ff330: Outlook's
  // boot reads dataset of every element under <body>).
  if (!isWorker) if (!("dataset" in HTMLElement.prototype)) {
    global.__mrt.nativeInterface("DOMStringMap");
    nativeNodeMember("HTMLElement", "dataset");
    nativeNodeMember("SVGElement", "dataset");
  }
  // `text` is the content of a, script and title (option's is below; on body it is a legacy color attribute)
  // (native stand-ins over the piece "html-text", below; native_html.h, task bd9f6)
  if (!isWorker) for (const name of ["HTMLAnchorElement", "HTMLScriptElement", "HTMLTitleElement"]) onHTMLInterface(name, C => {
    lazyMember(C.prototype, "text", "accessor", 0, LAZY_HTML_TEXT);
  });

  // ---- DOM APIs written in JS over the native ones (DESIGN "The DOM APIs"; phase 2 moves the
  // ones that hold memory to C++) ----

  // APIs answered by an approximation; counted, so the report shows where the page saw less than
  // Firefox gives it
  const stubbed = share("stubbed", () => new Map());
  const stub = name => stubbed.set(name, (stubbed.get(name) || 0) + 1);
  global.__mrt.stub = stub;

  // A method written here that makes several DOM changes runs as one [CEReactions] method: the
  // custom element reactions of all its changes run once, at its end (glue/mrt_js.cpp)
  const ceReactions = fn => function (...a) { return __mrtCEReactions(fn, this, ...a); };

  // HTML's fragment serialization, XMLSerializer, innerHTML, outerHTML and insertAdjacentHTML,
  // insertAdjacentElement and insertAdjacentText are the C++ layer's (native_nodes.h, task 13f40); the
  // names here are put where the JS ones were
  const XHTML_NS = "http://www.w3.org/1999/xhtml", HTML_NS = XHTML_NS;
  // (the page's markup for the bridge tab's render: native, the noscript elements left out)
  const nativeSerialize = global.__mrtSerialize;
  delete global.__mrtSerialize;
  if (!isWorker) global.__mrt.nativeInterface("XMLSerializer");
  if (!isWorker) {
    for (const iface of ["Element", "DocumentFragment"]) nativeNodeMember(iface, "innerHTML");
    nativeNodeMember("Element", "outerHTML");
    for (const name of ["insertAdjacentHTML", "insertAdjacentElement", "insertAdjacentText"]) nativeNodeMember("Element", name);
  }
  // Attr and NamedNodeMap are the C++ layer's (native_attrs.h, task e9dce): an Attr wraps its
  // element's attribute (GAPS B65), the same object while the attribute is there, detached with its
  // last value when the attribute is removed by any path; NamedNodeMap is one live object per element.
  // Their names, and Element's attribute-node members, go where the global's and Element.prototype's
  // key orders have them.
  // the node type of a node of any window, 0 for anything else (the native getter's brand check)
  const nativeNodeType = isWorker ? null : objectGetOwnPropertyDescriptor(Node.prototype, "nodeType").get;
  const nodeTypeOf = o => { try { return reflectApply(nativeNodeType, o, []); } catch (e) { return 0; } };
  // (a worker has none, as in Gecko)
  if (!isWorker) global.__mrt.nativeInterface("Attr");
  // createAttribute and createAttributeNS are the C++ layer's (native_nodes.h)
  if (!isWorker) for (const name of ["createAttribute", "createAttributeNS"]) nativeNodeMember("Document", name);
  if (!isWorker) for (const name of ["getAttributeNode", "getAttributeNodeNS", "setAttributeNode", "setAttributeNodeNS", "removeAttributeNode"]) {
    nativeNodeMember("Element", name);
  }
  // getElementsByTagNameNS: the C++ layer's live HTMLCollection (native_lists.h, task e9dce)
  if (!isWorker) for (const iface of ["Element", "Document"]) nativeNodeMember(iface, "getElementsByTagNameNS");
  if (!isWorker) {
    global.__mrt.nativeInterface("NamedNodeMap");
    nativeNodeMember("Element", "attributes");
  }
  // innerText and outerText (HTMLElement.webidl, nsGenericHTMLElement): the getters are
  // __mrtInnerText (Host::inner_text: GetInnerText's rendered text over the layout's frames, or
  // textContent when the element is not rendered); the setters make TextToNode's nodes.
  if (!isWorker) {
    lazyMember(HTMLElement.prototype, "innerText", "accessor", 0, LAZY_HTML_TEXT);
    lazyMember(HTMLElement.prototype, "outerText", "accessor", 0, LAZY_HTML_TEXT);
    // The piece "html-text" (native_html.h, task bd9f6): innerText and outerText, a, script and
    // title's text, and the URL parts of a link (HTMLHyperlinkElementUtils), whose stand-ins are below
    lazyPieces[LAZY_HTML_TEXT] = () => {
      // @PIECE html-text
      const def = (iface, name, get, set) => {
        lazyImpls[iface + ".get " + name] = get;
        if (set) lazyImpls[iface + ".set " + name] = set;
      };
      const { createTextNode, createElementNS, createDocumentFragment } = Document.prototype;
      const appendChild = Node.prototype.appendChild;
      const checkThis = (self, what) => {
        if (!(self instanceof HTMLElement)) throw new TypeError(`'${what}' called on an object that does not implement interface HTMLElement.`);
      };
      // [LegacyNullToEmptyString] DOMString
      const domString = v => (v === null ? "" : `${v}`);
      // TextToNode: text runs as Text nodes, each \r, \n or \r\n a <br>; one node alone, more in a
      // fragment, null for ""
      const textToNode = (doc, value) => {
        let str = "", fragment = null;
        const add = node => {
          if (!fragment) fragment = createDocumentFragment.call(doc);
          appendChild.call(fragment, node);
        };
        for (let i = 0; ; i++) {
          // a \r\n pair should only generate one <br>, so just skip the \r
          if (i < value.length && value[i] === "\r" && i + 1 < value.length && value[i + 1] === "\n") i++;
          if (i === value.length || value[i] === "\r" || value[i] === "\n") {
            if (str) {
              const text = createTextNode.call(doc, str);
              if (!fragment && i === value.length) return text;
              add(text);
            }
            if (i === value.length) break;
            str = "";
            const br = createElementNS.call(doc, "http://www.w3.org/1999/xhtml", "br");
            if (!fragment && i + 1 === value.length) return br;
            add(br);
          } else {
            str += value[i];
          }
        }
        return fragment;
      };
      // MergeWithNextTextNode
      const mergeWithNextTextNode = text => {
        const next = text.nextSibling;
        if (!(next instanceof Text)) return;
        text.appendData(next.data);
        next.remove();
      };
      def("HTMLElement", "innerText", function () {
        checkThis(this, "get innerText");
        return __mrtInnerText(this);
      }, ceReactions(function (v) {
        checkThis(this, "set innerText");
        __mrtReplaceChildren(this, textToNode(this.ownerDocument, domString(v)));
      }));
      def("HTMLElement", "outerText", function () {
        checkThis(this, "get outerText");
        return __mrtInnerText(this);
      }, ceReactions(function (v) {
        // SetOuterText
        checkThis(this, "set outerText");
        const value = domString(v);
        const parent = this.parentNode;
        if (!parent) throw new DOMException("HTMLElement.outerText setter: Element has no parent", "NoModificationAllowedError");
        const next = this.nextSibling, previous = this.previousSibling;
        // an empty Text node for "" (https://github.com/whatwg/html/issues/7508)
        const node = textToNode(this.ownerDocument, value) || createTextNode.call(this.ownerDocument, "");
        // (Node.prototype.replaceChild is defined further down)
        Node.prototype.replaceChild.call(parent, node, this);
        if (next && next.previousSibling instanceof Text) mergeWithNextTextNode(next.previousSibling);
        if (previous instanceof Text) mergeWithNextTextNode(previous);
      }));
      // `text` is the content of a, script and title
      for (const name of ["HTMLAnchorElement", "HTMLScriptElement", "HTMLTitleElement"]) {
        def(name, "text", function () { return this.textContent; }, function (v) { this.textContent = String(v); });
      }
      // the URL parts of a link (HTMLHyperlinkElementUtils), from its href, against its base URL
      // (nodeBase: <base href> applies)
      for (const part of HYPERLINK_PARTS) for (const name of HTML_ATTRIBUTE_OWNERS[part] || ["Element"]) {
        def(name, part, function () {
          const href = this.getAttribute("href");
          if (href === null) return "";
          try { return new URL(href, nodeBase(this))[part]; } catch (e) { return ""; }
        }, function (v) {
          try { const u = new URL(this.getAttribute("href") || "", nodeBase(this)); u[part] = v; this.setAttribute("href", u.href); } catch (e) {}
        });
      }
      // @END html-text
    };
  }
  const HYPERLINK_PARTS = ["protocol", "host", "hostname", "port", "pathname", "search", "hash", "origin", "username", "password"];
  // DOM #dom-element-toggleattribute: the name checked first, whatever is then done
  if (!isWorker) nativeNodeMember("Element", "toggleAttribute");
  // the URL parts of a link (HTMLHyperlinkElementUtils), from its href
  // (native stand-ins over the piece "html-text", above; native_html.h, task bd9f6)
  if (!isWorker) for (const part of HYPERLINK_PARTS) forOwners(part, proto => {
    if (!Object.prototype.hasOwnProperty.call(proto, part)) lazyMember(proto, part, "accessor", 0, LAZY_HTML_TEXT);
  });
  // nodeValue is the C++ layer's (native_nodes.h)
  if (!isWorker) nativeNodeMember("Node", "nodeValue");
  // The CSSOM of style sheets (Gecko's StyleSheet, ServoCSSRuleList and css::Rule): a sheet's rules
  // are Stylo's, parsed, changed and serialized in the runtime (__mrtCssom, mrt_style::cssom), so the
  // rules a sheet starts with are parsed into cssRules, and a rule a script inserts is parsed at the
  // call (a SyntaxError as Gecko's) and reaches the style. What a script does to the sheet of a
  // <style> or <link> is page state in the arena (SPEC decision 13): its rules once changed, and
  // `disabled`. CSSStyleRule.style edits reach the same parsed rules and arena operation log.
  // Other rule setters and CSSGroupingRule mutation remain GAPS B117.
  const CSSOM = { generation: 0, rules: 1, insert: 2, remove: 3, setDisabled: 4, disabled: 5, replace: 6, create: 7, declaration: 8, sourceText: 9 };
  // how many times script changed the rules of each <style> or <link>'s sheet, for the bridge tab's
  // copy of the document (mirrorFlush), which takes the rules again when the count moves
  const cssomEdits = new WeakMap();
  const constructedEdits = new WeakMap();
  // (and the owners edited since the copy's last flush, which an incremental flush checks)
  const cssomTouched = new Set();
  const noteSheetEdit = (owner, sheet) => {
    if (owner) { cssomEdits.set(owner, (cssomEdits.get(owner) || 0) + 1); cssomTouched.add(owner); }
    if (sheet && sheet._constructed) constructedEdits.set(sheet, (constructedEdits.get(sheet) || 0) + 1);
  };
  const internal = Symbol("internal");
  const illegal = () => { throw new TypeError("Illegal constructor."); };
  // a refused insertRule or deleteRule: "!" and the DOMException's name (Gecko's messages)
  const ruleMessages = {
    SyntaxError: "An invalid or illegal string was specified",
    IndexSizeError: "Index or size is negative or greater than the allowed amount",
    HierarchyRequestError: "Node cannot be inserted at the specified point in the hierarchy",
    InvalidStateError: "An attempt was made to use an object that is not, or is no longer, usable",
  };
  // (Gecko's messages come from the nsresult, with no method name)
  const cssomCall = (op, target, text, n) => {
    const r = __mrtCssom(op, target, text, n);
    if (r[0] === "!") {
      const name = r.slice(1);
      throw new DOMException(ruleMessages[name] || name, name);
    }
    return r;
  };
  const requireArgs = (n, have, what) => {
    if (have < n) throw new TypeError(`${what}: At least ${n} argument required, but only ${have} passed`);
  };
  // WebIDL's unsigned long
  const unsignedLong = v => Number(v) >>> 0;
  // CSSRuleList: a live list over its owner's rule objects (a sheet's, or a grouping rule's
  // children), indexed as Gecko's. Every list's proxy has the one handler below, made with the
  // bridge, and the list keeps its owner (task cdad1: a checkpoint saves the proxy with the handler
  // as a path, %made.cssRuleListHandler%, and the list's state, its own properties).
  const ruleListRules = t => t._owner instanceof CSSStyleSheet ? t._owner._ruleObjects() : childRules(t._owner);
  const cssRuleListHandler = objectFreeze({
    __proto__: null,
    get(t, k, r) {
      if (typeof k === "string" && /^(0|[1-9]\d*)$/.test(k)) return ruleListRules(t)[Number(k)];
      return reflectGet(t, k, r);
    },
    has(t, k) {
      if (typeof k === "string" && /^(0|[1-9]\d*)$/.test(k)) return Number(k) < ruleListRules(t).length;
      return reflectHas(t, k);
    },
    ownKeys(t) { return [...ruleListRules(t).keys()].map(String).concat(reflectOwnKeys(t)); },
    getOwnPropertyDescriptor(t, k) {
      if (typeof k === "string" && /^(0|[1-9]\d*)$/.test(k)) {
        const rule = ruleListRules(t)[Number(k)];
        return rule ? { value: rule, writable: false, enumerable: true, configurable: true } : undefined;
      }
      return reflectGetOwnPropertyDescriptor(t, k);
    },
  });
  if (!isWorker) global.__mrt.madeOnce.cssRuleListHandler = [() => cssRuleListHandler, () => {}];
  class CSSRuleList {
    constructor(token, owner) {
      brand(this, CSSRuleList);
      if (token !== internal) illegal();
      this._owner = owner;
      // (the page holds the proxy, so it is registered too)
      return brand(new Proxy(this, cssRuleListHandler));
    }
    get length() { return ruleListRules(this).length; }
    item(index) { return ruleListRules(this)[unsignedLong(index)] || null; }
    [Symbol.iterator]() { return ruleListRules(this)[Symbol.iterator](); }
  }
  // a MediaList for reading: its text (Stylo's serialization, or the attribute's for an owner)
  // (task cdad1: an interface, its text its own property, so a checkpoint saves it; it was a plain
  // object with new functions per read)
  const mediaItems = text => (text ? text.split(/\s*,\s*/) : []);
  class MediaList {
    constructor(token, text) {
      brand(this, MediaList);
      if (token !== internal) illegal();
      this._text = text;
    }
    get mediaText() { return this._text; }
    get length() { return mediaItems(this._text).length; }
    item(index) { return mediaItems(this._text)[unsignedLong(index)] ?? null; }
    toString() { return this._text; }
  }
  defineOwn(MediaList.prototype, Symbol.toStringTag, { value: "MediaList", configurable: true });
  define(global, "MediaList", MediaList);
  const mediaList = text => new MediaList(internal, text);
  // css::Rule's subclasses, made from the runtime's JSON for a rule (mrt_style::cssom's rule_json)
  const ruleClasses = {};
  const makeRule = (data, sheet, parent) => new (ruleClasses[data.i] || CSSRule)(internal, data, sheet, parent);
  class CSSRule {
    constructor(token, data, sheet, parent) {
      brand(this, CSSRule);
      if (token !== internal) illegal();
      this._d = data;
      this._sheet = sheet;
      this._parent = parent || null;
    }
    get cssText() { return this._d.c; }
    // (Gecko's setter does nothing)
    set cssText(v) {}
    get type() { return this._d.t; }
    get parentStyleSheet() { return this._sheet; }
    get parentRule() { return this._parent; }
  }
  const RULE_TYPES = { STYLE_RULE: 1, CHARSET_RULE: 2, IMPORT_RULE: 3, MEDIA_RULE: 4, FONT_FACE_RULE: 5, PAGE_RULE: 6,
    NAMESPACE_RULE: 10, KEYFRAMES_RULE: 7, KEYFRAME_RULE: 8, COUNTER_STYLE_RULE: 11, SUPPORTS_RULE: 12, FONT_FEATURE_VALUES_RULE: 14 };
  for (const [k, v] of objectEntries(RULE_TYPES)) {
    for (const o of [CSSRule, CSSRule.prototype]) defineOwn(o, k, { value: v, enumerable: true });
  }
  // the child rules of a grouping rule or of @keyframes, made once
  const childRules = rule => rule._kids || (rule._kids = (rule._d.r || []).map(d => makeRule(d, rule._sheet, rule)));
  class CSSGroupingRule extends CSSRule {
    get cssRules() { return this._list || (this._list = new CSSRuleList(internal, this)); }
    insertRule(rule, index = 0) { stub("CSSGroupingRule.insertRule"); return unsignedLong(index); }
    deleteRule(index) { stub("CSSGroupingRule.deleteRule"); }
  }
  class CSSConditionRule extends CSSGroupingRule {
    get conditionText() { return this._d.x !== undefined ? this._d.x : this._d.m || ""; }
  }
  const updateRuleData = (rule, data) => {
    rule._d = data;
    if (rule._kids) rule._kids.forEach((child, i) => updateRuleData(child, data.r[i]));
  };
  function ruleDeclaration(rule) {
    const call = (kind, name = "", value = "", important = false) => {
      if (name.includes("\0")) return "";
      const sheet = rule._sheet, target = sheet._live(), path = [];
      for (let r = rule; r; r = r._parent) {
        const siblings = r._parent ? childRules(r._parent) : sheet._ruleObjects();
        path.unshift(siblings.indexOf(r));
      }
      const result = cssomCall(CSSOM.declaration, target, "path=" + path.join(",") + "&name=" + encodeURIComponent(name.toWellFormed()) + "&value=" + encodeURIComponent(value.toWellFormed()), kind + (important ? 16 : 0));
      if ([2, 3, 7].includes(kind)) {
        const data = jsonParse(__mrtCssom(CSSOM.rules, target));
        sheet._ruleObjects().forEach((r, i) => updateRuleData(r, data[i]));
        noteSheetEdit(sheet._owner, sheet);
      }
      return result;
    };
    return global.__mrt.makeDeclaration({
      parentRule: rule,
      get: name => call(0, name), priority: name => call(1, name),
      set(name, value, priority) {
        if (value === "") { call(3, name); return; }
        if (priority !== "" && priority.toLowerCase() !== "important") return;
        call(2, name, value, priority !== "");
      },
      remove: name => call(3, name), text: () => call(4),
      length: () => Number(call(5)), item: index => call(6, "", String(index)),
      setText: text => call(7, "", text),
    });
  }
  // (task cdad1) a persistent checkpoint's loader makes a rule's declaration again for its rule
  if (!isWorker) global.__mrt.ruleDeclaration = rule => ruleDeclaration(rule);
  class CSSStyleRule extends CSSGroupingRule {
    get style() { return this._style || (this._style = ruleDeclaration(this)); }
    set style(text) { reflectSet(this.style, "cssText", text); }
    get selectorText() { return this._d.s; }
    set selectorText(v) { stub("CSSStyleRule.selectorText"); }
  }
  class CSSMediaRule extends CSSConditionRule { get media() { return mediaList(this._d.m); } }
  class CSSSupportsRule extends CSSConditionRule {}
  class CSSContainerRule extends CSSConditionRule {}
  class CSSMozDocumentRule extends CSSConditionRule {}
  class CSSLayerBlockRule extends CSSGroupingRule { get name() { return this._d.n; } }
  class CSSScopeRule extends CSSGroupingRule {}
  class CSSStartingStyleRule extends CSSGroupingRule {}
  class CSSPageRule extends CSSGroupingRule {}
  class CSSImportRule extends CSSRule {
    get href() { return this._d.h; }
    get media() { return mediaList(""); }
    // (never loaded: @import is not built)
    get styleSheet() { return null; }
  }
  class CSSNamespaceRule extends CSSRule {
    get namespaceURI() { return this._d.u; }
    get prefix() { return this._d.p; }
  }
  class CSSKeyframesRule extends CSSRule {
    get name() { return this._d.n; }
    get cssRules() { return this._list || (this._list = new CSSRuleList(internal, this)); }
    get length() { return childRules(this).length; }
  }
  class CSSKeyframeRule extends CSSRule { get keyText() { return this._d.k; } }
  class CSSFontFaceRule extends CSSRule {}
  class CSSCounterStyleRule extends CSSRule {}
  class CSSFontFeatureValuesRule extends CSSRule {}
  class CSSFontPaletteValuesRule extends CSSRule {}
  class CSSPropertyRule extends CSSRule {}
  class CSSLayerStatementRule extends CSSRule {}
  class CSSPositionTryRule extends CSSRule {}
  class CSSNestedDeclarations extends CSSRule {}
  class CSSMarginRule extends CSSRule {}
  for (const C of [CSSRule, CSSGroupingRule, CSSConditionRule, CSSStyleRule, CSSMediaRule, CSSSupportsRule, CSSContainerRule,
    CSSMozDocumentRule, CSSLayerBlockRule, CSSScopeRule, CSSStartingStyleRule, CSSPageRule, CSSImportRule, CSSNamespaceRule,
    CSSKeyframesRule, CSSKeyframeRule, CSSFontFaceRule, CSSCounterStyleRule, CSSFontFeatureValuesRule, CSSFontPaletteValuesRule,
    CSSPropertyRule, CSSLayerStatementRule, CSSPositionTryRule, CSSNestedDeclarations, CSSMarginRule]) {
    ruleClasses[C.name] = C;
    // (Window-only interfaces, as CSSRule's subclasses are in Gecko)
    if (C !== CSSRule && !isWorker) define(global, C.name, C);
  }
  if (!isWorker) define(global, "CSSRuleList", CSSRuleList);
  // A sheet's `_target` is what __mrtCssom takes: its owner element, or a constructed sheet's id.
  // A sheet whose owner got a new sheet since (its text changed, it left the document) keeps its
  // rules in a constructed sheet of its own, as Gecko's old StyleSheet keeps its inner; it no
  // longer styles anything.
  const ownerToken = Symbol("owner");
  // An <?xml-stylesheet?> PI's pseudo-attribute `name` (nsContentUtils::GetPseudoAttributeValue, as
  // mrt-dom's pi_pseudo_attribute, which the style system reads the media with): its data must be
  // name="value" pairs up to it; its value's character references and predefined entities replaced.
  // null when missing, or when the data stops being pairs or the value is not well-formed first.
  const piPseudoAttribute = (data, name) => {
    const space = c => c === " " || c === "\t" || c === "\n" || c === "\r";
    const entities = { __proto__: null, lt: "<", gt: ">", amp: "&", quot: '"', apos: "'" };
    let i = 0;
    const n = data.length;
    for (;;) {
      while (i < n && space(data[i])) i++;
      if (i === n) return null;
      let j = i;
      while (j < n && !space(data[j]) && data[j] !== "=") j++;
      if (j === i) return null;
      const attrName = data.slice(i, j);
      i = j;
      while (i < n && space(data[i])) i++;
      if (data[i] !== "=") return null;
      i++;
      while (i < n && space(data[i])) i++;
      const q = data[i];
      if (q !== '"' && q !== "'") return null;
      const end = data.indexOf(q, i + 1);
      if (end < 0) return null;
      const value = data.slice(i + 1, end);
      i = end + 1;
      if (attrName !== name) continue;
      let out = "";
      for (let k = 0; k < value.length;) {
        const c = value[k];
        if (c === "<") return null;
        if (c !== "&") { out += c; k++; continue; }
        // (MOZ_XMLTranslateEntity)
        const semi = value.indexOf(";", k + 1);
        if (semi < 0) return null;
        const ref = value.slice(k + 1, semi);
        const m = /^#(?:x([0-9a-fA-F]+)|([0-9]+))$/.exec(ref);
        if (m) {
          const code = m[1] !== undefined ? parseInt(m[1], 16) : parseInt(m[2], 10);
          // (expat's checkCharRefNumber: only characters XML allows)
          if (!(code <= 0x10ffff) || (code < 0x20 && code !== 9 && code !== 10 && code !== 13) ||
              (code >= 0xd800 && code <= 0xdfff) || code === 0xfffe || code === 0xffff) return null;
          out += String.fromCodePoint(code);
        } else if (ref in entities) out += entities[ref];
        else return null;
        k = semi + 1;
      }
      return out;
    }
  };
  // A sheet owner's title or media: an element's attribute, a PI's pseudo-attribute.
  const ownerAttribute = (o, name) => (nodeTypeOf(o) === 7 ? piPseudoAttribute(o.data, name) : o.getAttribute(name));
  // The sheet URL of an <?xml-stylesheet?> PI, its href pseudo-attribute against the document's
  // base URL (XMLStylesheetProcessingInstruction::GetStyleSheetInfo); null when it has none.
  const piSheetURL = pi => {
    const href = piPseudoAttribute(pi.data, "href");
    if (href === null) return null;
    try { return new URL(href, pi.ownerDocument.baseURI || pageURL.href).href; } catch (e) { return null; }
  };
  class StyleSheet {
    constructor(token) { brand(this, StyleSheet); if (token !== internal) illegal(); }
    get type() { return "text/css"; }
    get href() {
      const o = this.ownerNode;
      if (o && nodeTypeOf(o) === 7) return piSheetURL(o);
      return o && o.localName === "link" ? o.href || null : null;
    }
    get ownerNode() { this._live(); return this._owner; }
    get parentStyleSheet() { return null; }
    get title() { const o = this.ownerNode; return (o && ownerAttribute(o, "title")) || null; }
    get media() {
      const o = this.ownerNode;
      return mediaList(this._constructed ? this._mediaText : (o && ownerAttribute(o, "media")) || "");
    }
    get disabled() { return __mrtCssom(CSSOM.disabled, this._live()) === "1"; }
    set disabled(v) { __mrtCssom(CSSOM.setDisabled, this._live(), undefined, v ? 1 : 0); }
  }
  class CSSStyleSheet extends StyleSheet {
    // new CSSStyleSheet(options): a constructed sheet, its rules in the DOM (Gecko's StyleSheet
    // with a constructor document), styling the documents and shadow roots that adopt it;
    // bridge.js makes the sheets of <style> and <link> elements with the owner token
    constructor(options = {}, owner = undefined, generation = 0) {
      super(internal);
      if (options === ownerToken) {
        this._owner = owner;
        this._generation = generation;
        this._constructed = false;
        this._target = owner;
      } else {
        options = options || {};
        this._owner = null;
        this._constructed = true;
        this._mediaText = options.media !== undefined ? String(options.media && options.media.mediaText !== undefined ? options.media.mediaText : options.media) : "";
        this._id = Number(__mrtCssom(CSSOM.create, 0, this._mediaText, options.disabled ? 1 : 0));
        this._target = this._id;
        this._rules = [];
      }
    }
    // the target, moved to a constructed sheet of its own once the owner's sheet was made again
    _live() {
      if (this._owner && Number(__mrtCssom(CSSOM.generation, this._owner)) !== this._generation) {
        const rules = this._ruleObjects();
        const id = Number(__mrtCssom(CSSOM.create, 0, "", 0));
        __mrtCssom(CSSOM.replace, id, rules.map(r => r.cssText).join("\n"), 0);
        this._owner = null;
        this._target = id;
      }
      return this._target;
    }
    _ruleObjects() {
      if (!this._rules) this._rules = jsonParse(__mrtCssom(CSSOM.rules, this._target)).map(d => makeRule(d, this, null));
      return this._rules;
    }
    get cssRules() { this._live(); return this._list || (this._list = new CSSRuleList(internal, this)); }
    get rules() { return this.cssRules; }
    get ownerRule() { return null; }
    insertRule(rule, index = 0) {
      requireArgs(1, arguments.length, "CSSStyleSheet.insertRule");
      const target = this._live();
      const rules = this._ruleObjects();
      index = unsignedLong(index);
      const data = jsonParse(cssomCall(CSSOM.insert, target, String(rule), index));
      rules.splice(index, 0, makeRule(data, this, null));
      noteSheetEdit(this._owner, this);
      return index;
    }
    // StyleSheet::DeleteRuleInternal checks the index itself
    deleteRule(index) {
      requireArgs(1, arguments.length, "CSSStyleSheet.deleteRule");
      const target = this._live();
      const rules = this._ruleObjects();
      index = unsignedLong(index);
      if (index >= rules.length) {
        throw new DOMException(`CSSStyleSheet.deleteRule: Cannot delete rule at index ${index} because the number of rules is only ${rules.length}`, "IndexSizeError");
      }
      cssomCall(CSSOM.remove, target, undefined, index);
      rules.splice(index, 1);
      noteSheetEdit(this._owner, this);
    }
    // StyleSheet::AddRule: "selector { style }" at the end by default; returns -1
    addRule(selector = "undefined", style = "undefined", index) {
      const rules = this._ruleObjects();
      this.insertRule(`${selector} { ${style} }`, index === undefined ? rules.length : index);
      return -1;
    }
    removeRule(index = 0) { this.deleteRule(index); }
    // StyleSheet::ReplaceSync: only a constructed sheet; @import rules are dropped
    replaceSync(text) {
      if (!this._constructed) throw new DOMException("CSSStyleSheet.replaceSync: Can only be called on constructed style sheets", "NotAllowedError");
      __mrtCssom(CSSOM.replace, this._id, String(text), 0);
      // (the rule objects are made when cssRules is first read)
      this._rules = null;
      noteSheetEdit(null, this);
    }
    replace(text) {
      if (!this._constructed) return promiseReject(new DOMException("CSSStyleSheet.replace: Can only be called on constructed style sheets", "NotAllowedError"));
      return promiseResolve().then(() => { this.replaceSync(text); return this; });
    }
  }
  // adoptedStyleSheets (DocumentOrShadowRoot): an observable array, so that assigning it and
  // changing it in place (push, splice) both reach the DOM; only constructed sheets are allowed.
  // The proxy's handler has no prototype: a trap it lacks is never looked up on Object.prototype,
  // where a page could read the handler and the backing list (Gecko's is a native proxy; GAPS B289).
  // Every list's proxy has the one handler below, made with the bridge, which finds the list's node
  // through adoptedOwners (task 23270: a checkpoint saves the proxy with the handler as a path,
  // %made.adoptedHandler%, its backing array and the sheets as records, and the three tables by
  // their rules; the adopted ids themselves are in the arena).
  const adopted = share("adopted", () => new WeakMap());
  const adoptedLists = share("adoptedLists", () => new WeakMap());
  const adoptedOwners = share("adoptedOwners", () => new WeakMap());
  const adoptedSync = backing => __mrtSheet(2, adoptedOwners.get(backing), backing.map(sh => sh._id));
  // (ObservableArray's conversion of the value to a CSSStyleSheet, then the set-an-indexed-value
  // algorithm's own check)
  const adoptedCheck = v => {
    if (v === null || (typeof v !== "object" && typeof v !== "function")) {
      throw new TypeError("ObservableArray SetIndexedValue: Element in ObservableArray backing list is not an object.");
    }
    if (!(v instanceof CSSStyleSheet)) {
      throw new TypeError("ObservableArray SetIndexedValue: Element in ObservableArray backing list does not implement interface CSSStyleSheet.");
    }
    if (!v._constructed) {
      throw new DOMException("Each adopted style sheet must be created through the Constructable StyleSheets API", "NotAllowedError");
    }
  };
  const adoptedHandler = objectFreeze({
    __proto__: null,
    set(t, k, v) {
      if (typeof k === "string" && /^\d+$/.test(k)) adoptedCheck(v);
      t[k] = v;
      adoptedSync(t);
      return true;
    },
    deleteProperty(t, k) { delete t[k]; adoptedSync(t); return true; },
  });
  if (!isWorker) global.__mrt.madeOnce.adoptedHandler = [() => adoptedHandler, () => {}];
  const adoptedOf = node => {
    let proxy = adopted.get(node);
    if (proxy) return proxy;
    const backing = [];
    adoptedOwners.set(backing, node);
    adoptedLists.set(node, backing);
    adopted.set(node, proxy = new Proxy(backing, adoptedHandler));
    return proxy;
  };
  if (!isWorker) for (const proto of [Document.prototype, ShadowRoot.prototype]) {
    getter(proto, "adoptedStyleSheets", function () { return adoptedOf(this); }, function (list) {
      const sheets = [...list];
      for (const sh of sheets) {
        if (!(sh instanceof CSSStyleSheet) || !sh._constructed) {
          throw new DOMException("Each adopted style sheet must be created through the Constructable StyleSheets API", "NotAllowedError");
        }
      }
      adoptedOf(this);
      const backing = adoptedLists.get(this);
      backing.length = 0;
      backing.push(...sheets);
      adoptedSync(backing);
    });
  }
  define(global, "CSSStyleSheet", CSSStyleSheet);
  if (!isWorker) define(global, "StyleSheet", StyleSheet);
  define(global, "CSSRule", CSSRule);
  const sheets = share("sheets", () => new WeakMap());
  // the links whose sheet loaded (loadLinkSheet): a link has a sheet only then, as in Gecko a failed
  // load or an alternate link without a title leaves `sheet` null
  const loadedLinks = share("loadedLinks", () => new WeakSet());
  const isSheetOwner = el => el.tagName === "STYLE" || (el.tagName === "LINK" && loadedLinks.has(el));
  // Inert documents also own sheets, e.g. CSS parsed in createHTMLDocument.
  const inDocument = n => { const doc = n.ownerDocument; for (; n; n = n.parentNode) if (n === doc) return true; return false; };
  // (a new object each time the element got a new sheet: CSSOM.generation)
  const ownerSheet = owner => {
    if (!inDocument(owner)) return null;
    const generation = Number(__mrtCssom(CSSOM.generation, owner));
    let sheet = sheets.get(owner);
    if (!sheet || sheet._generation !== generation) sheets.set(owner, sheet = new CSSStyleSheet(ownerToken, owner, generation));
    return sheet;
  };
  // (native stand-ins over the piece "html-misc")
  if (!isWorker) forOwners("sheet", proto => {
    if (!Object.prototype.hasOwnProperty.call(proto, "sheet")) lazyMember(proto, "sheet", "getter", 0, LAZY_MISC);
  });
  // ProcessingInstruction includes LinkStyle (CSSOM): an <?xml-stylesheet?> PI's sheet once it
  // loaded, else null (XMLStylesheetProcessingInstruction; a PI of another target has none)
  // (its receiver check is guardInterface's, at the end of this file)
  if (!isWorker) getter(ProcessingInstruction.prototype, "sheet", function () { return loadedLinks.has(this) ? ownerSheet(this) : null; });
  // A stylesheet <link> loads its sheet and fires load or error at the link (Loader::LoadStyleLink,
  // SheetLoadData::PrepareLoadEventIfNeeded). The sheet is fetched through the bridge and its text
  // goes to the runtime's linked-sheet cache, outside the arena (__mrtLinkSheet; SPEC decision 13);
  // the style system takes it at the link's tree position. Which links load is
  // HTMLLinkElement::GetStyleSheetInfo; a failure is SheetLoadData::VerifySheetReadyToParse.
  // YouTube's ytd-player waits for its player-css link's load before it adopts the player.
  const linkLoadsSheet = el => {
    if (nodeTypeOf(el) === 7) return piLoadsSheet(el);
    const rel = (el.getAttribute("rel") || "").toLowerCase().split(/[\t\n\f\r ]+/);
    if (!rel.includes("stylesheet")) return false;
    const type = (el.getAttribute("type") || "").split(";")[0].trim().toLowerCase();
    if (type !== "" && type !== "text/css") return false;
    if (el.hasAttribute("disabled")) return false;
    if (rel.includes("alternate") && !el.getAttribute("title")) return false;
    return !!el.getAttribute("href");
  };
  // XMLStylesheetProcessingInstruction::GetStyleSheetInfo: an xml-stylesheet PI in the document's
  // prolog (nsContentUtils::InProlog: a child of the document before its root element) with an
  // href, a title if it is an alternate, and no type or text/css
  const piLoadsSheet = pi => {
    if (pi.target !== "xml-stylesheet") return false;
    const doc = pi.parentNode;
    if (!doc || nodeTypeOf(doc) !== 9) return false;
    const root = doc.documentElement;
    if (root) {
      let n = pi.nextSibling;
      while (n && n !== root) n = n.nextSibling;
      if (!n) return false;
    }
    const data = pi.data;
    if (piPseudoAttribute(data, "href") === null) return false;
    if (piPseudoAttribute(data, "alternate") === "yes" && !piPseudoAttribute(data, "title")) return false;
    const type = (piPseudoAttribute(data, "type") || "").split(";")[0].trim().toLowerCase();
    return type === "" || type === "text/css";
  };
  const sheetLoadFailed = (url, r) => {
    if (!r || r.status < 200 || r.status > 299) return true;
    const ct = new Headers(r.headers).get("content-type");
    const contentType = ct === null ? "" : ct.split(";")[0].trim().toLowerCase();
    if (contentType === "text/css" || contentType === "application/x-unknown-content-type" || contentType === "") return false;
    // quirks mode accepts any type from the document's own origin, with a warning
    let sameOrigin = false;
    try { sameOrigin = new URL(url).origin === pageURL.origin; } catch (e) {}
    return !(sameOrigin && document.compatMode === "BackCompat");
  };
  // The request for the link's sheet: {url, request}, request null when the URL does not parse.
  const linkSheetRequest = el => {
    let url;
    // (a PI's sheet loads without CORS and with the document's referrer policy: CORS_NONE)
    const pi = nodeTypeOf(el) === 7;
    if (pi) url = piSheetURL(el);
    else try { url = new URL(el.getAttribute("href"), fallbackBase()).href; } catch (e) { url = null; }
    if (url === null) return { url, request: null };
    if (pi) return { url, request: { url, script: true, dest: "style", referrerPolicy: "" } };
    // without CORS, as browsers load stylesheets (Loader::LoadSheet: no-cors unless the link has a
    // crossorigin attribute): from the chrome side, as script sources (the `script` fetch); with
    // crossorigin, through the page's fetch in CORS mode
    const cors = el.hasAttribute("crossorigin");
    const credentials = cors && (el.getAttribute("crossorigin") || "").toLowerCase() === "use-credentials" ? "include" : "same-origin";
    return { url, request: cors ? { url, method: "GET", headers: [["accept", "text/css,*/*;q=0.1"]], body: null, mode: "cors", credentials,
      referrerPolicy: el.getAttribute("referrerpolicy") || "" }
      : { url, script: true, dest: "style", referrerPolicy: el.getAttribute("referrerpolicy") || "" } };
  };
  // The link's sheet: fetched, then kept or removed; the event type its load ends with.
  // (`parsed`: a link the parser inserted, whose fetch the preload scan may have started)
  const fetchLinkSheet = (el, parsed = false) => {
    const { url, request } = linkSheetRequest(el);
    let r = null;
    if (request !== null) {
      r = parsed ? takeParsedPrefetch(request) : undefined;
      if (r === undefined) try { r = bridge("fetch", request); } catch (e) { r = null; }
    }
    return { url, r };
  };
  const applyLinkSheet = (el, { url, r }) => {
    const failed = url === null || sheetLoadFailed(url, r);
    if (failed) { __mrtLinkSheet(el, null); loadedLinks.delete(el); }
    else { __mrtLinkSheet(el, r.url || url, r.body || ""); loadedLinks.add(el); }
    return failed ? "error" : "load";
  };
  const loadLinkSheet = el => applyLinkSheet(el, fetchLinkSheet(el, true));
  // A <link rel=preload> fetches its resource and fires load or error at the link when the fetch ends
  // (HTMLLinkElement::BindToTree, PreloadService::PreloadLinkElement, PreloaderBase::NotifyStop).
  // Pages wait for that event: React holds back a commit that needs a new stylesheet until the
  // sheet's preload link fires load or error, so without it a Next.js navigation never commits
  // (yahoo.com's article links, task be4f6).
  // Only the destinations Gecko preloads, with matching media and an acceptable type
  // (net::CheckPreloadAttrs); a missing or unknown `as` is ignored, with no fetch and no event.
  // Style and script fail on a non-2xx answer (their loaders' checks), an image when the image loader
  // fails, font and fetch only on a network error (FetchPreloader).
  // Only links inserted by script: the parser's preload links get no fetch and no event (GAPS).
  const PRELOAD_TYPES = {
    style: t => t === "text/css",
    script: t => /^(?:text|application)\/(?:x-)?(?:java|ecma)script$|^text\/(?:javascript1\.[0-5]|jscript|livescript)$/.test(t),
    image: t => t.startsWith("image/"),
    font: t => t.startsWith("font/") || /^application\/(?:x-)?font-/.test(t),
    fetch: () => true,
  };
  const preloadDestination = el => {
    const rel = (el.getAttribute("rel") || "").toLowerCase().split(/[\t\n\f\r ]+/);
    if (!rel.includes("preload") || !el.getAttribute("href")) return null;
    const as = (el.getAttribute("as") || "").toLowerCase();
    if (!Object.prototype.hasOwnProperty.call(PRELOAD_TYPES, as)) return null;
    const media = el.getAttribute("media");
    if (media && media.trim() !== "" && !matchMedia(media).matches) return null;
    const type = (el.getAttribute("type") || "").trim().toLowerCase();
    return type === "" || PRELOAD_TYPES[as](type) ? as : null;
  };
  // The answer to the preload's request and whether it failed: {r, failed}; r.pending when Firefox
  // would still be loading it
  const fetchPreload = (el, as, url) => {
    const crossOrigin = el.getAttribute("crossorigin");
    const referrerPolicy = el.getAttribute("referrerpolicy") || "";
    const credentials = (crossOrigin || "").toLowerCase() === "use-credentials" ? "include" : "same-origin";
    let r = null;
    try {
      if (as === "image") {
        r = bridge("image", { url, crossOrigin, referrerPolicy });
        // (a later <img> of the same URL gets it from the cache, as Firefox's preload serves it)
        if (r && r.ok) imageCache.set(url, { width: r.width | 0, height: r.height | 0 });
        return { r, failed: !(r && r.ok) };
      }
      // a font is always fetched with CORS (FontPreloader); the others only with crossorigin
      if (as === "font" || crossOrigin !== null) {
        r = bridge("fetch", { url, method: "GET", headers: [], body: null, mode: "cors", credentials, referrerPolicy });
      } else if (as === "fetch") {
        r = bridge("fetch", { url, method: "GET", headers: [], body: null, mode: "no-cors", credentials: "include", referrerPolicy });
      } else {
        r = bridge("fetch", { url, method: "GET", headers: [], body: null, script: true, dest: as, referrerPolicy });
      }
    } catch (e) { return { r: null, failed: true }; }
    if (!r) return { r, failed: true };
    if (as === "style" || as === "script") return { r, failed: r.status < 200 || r.status > 299 };
    return { r, failed: false };
  };
  const startPreload = el => {
    const as = preloadDestination(el);
    if (as === null) return;
    let url;
    try { url = new URL(el.getAttribute("href"), fallbackBase()).href; } catch (e) { return; }
    const unblock = blockOnload("preload " + url);
    const { r, failed } = fetchPreload(el, as, url);
    if (r && r.pending) { unblock(); return; }
    // (a link removed meanwhile gets no event: UnbindFromTree cancels its preload)
    afterNetwork(r, () => {
      try { if (el.isConnected) el.dispatchEvent(trustEvent(new Event(failed ? "error" : "load"))); } finally { unblock(); }
    });
  };
  // inserted by script: the load and its event in a task of its own
  global.__mrt.insertedLink = el => {
    if (nodeTypeOf(el) !== 7) startPreload(el);
    if (!linkLoadsSheet(el)) return;
    const unblock = blockOnload("sheet " + (nodeTypeOf(el) === 7 ? piSheetURL(el) : el.getAttribute("href")));
    const finish = f => { try { el.dispatchEvent(trustEvent(new Event(applyLinkSheet(el, f)))); } finally { unblock(); } };
    // With live jobs (the HTTP viewer), the fetch starts now and the sheet applies and its event
    // fires in the task that sees its answer: a script that inserts many links (SvelteKit's route
    // change on Yahoo Finance inserts about 40) waits for none of them, and they load together, as
    // css::Loader's loads do (task 79471).
    if (env.fetchAsync) {
      const { url, request } = linkSheetRequest(el);
      let job = null;
      if (request !== null) try { job = bridge("fetch", { ...request, call: "start" }); } catch (e) { job = null; }
      if (job && job.job) {
        receiveResponse(job).then(r => finish({ url, r }), () => finish({ url, r: null }));
        return;
      }
    }
    // fetched now; the sheet applies and its event fires when the answer arrives (SPEC decision 20)
    const f = fetchLinkSheet(el);
    afterNetwork(f.r, () => finish(f));
  };
  // The document's own stylesheet links load in tree order with its scripts: a stylesheet blocks
  // the scripts after it until it loads (ScriptLoader's ReadyToExecuteParserBlockingScripts, the
  // document's pending sheets), and its load or error event, a task queued when the sheet
  // completes, runs before such a script. Here no task runs while the document is parsed (the
  // parser does not yield between its stops at scripts), so a link's sheet is loaded when the parser
  // inserts it, and its event fired just before the first script that follows it;
  // those after the last script, before DOMContentLoaded (__mrt.domContentLoaded). The bridge's
  // fetches complete at once.
  // A sheet whose media does not match blocks no script (SheetLoadData::ShouldDefer): its event comes
  // after the document is parsed, here between DOMContentLoaded and load (__mrt.domContentLoaded).
  let parsedLinkEvents = [], deferredLinkEvents = [];
  // the deferred scripts the parser reached, in tree order (__mrt.parserScript)
  let parserDeferred = [];
  const deferredScript = el => (isModule(el) ? !el.hasAttribute("async")
    : el.hasAttribute("defer") && el.hasAttribute("src") && !el.hasAttribute("async"));
  // The fetches of the scripts and stylesheets the document's source asks for, started together
  // before it is parsed, as Firefox's speculative parser starts them (realsite.rs's preload scan,
  // preload_scan.rs, B415): request JSON -> its job ids, oldest first. The parser takes an element's
  // answer when it reaches the element (fetchScriptSource, fetchLinkSheet), when the element's request
  // is the one started; otherwise it fetches as before. Fetched only when the parser got there, one
  // after another, Discord's 597 took 21 s. Only with live jobs (env.fetchAsync, the HTTP viewer).
  const parsedPrefetches = new Map();
  const attributeReader = attrs => ({
    getAttribute: n => (bridgeOwn(attrs, n) ? attrs[n] : null),
    hasAttribute: n => bridgeOwn(attrs, n),
  });
  global.__mrt.prefetchParsed = list => {
    if (!env.fetchAsync) return;
    for (const { tag, attrs } of list) {
      const el = attributeReader(attrs);
      let request = null;
      if (tag === "script") {
        // a classic script Firefox runs (runScriptElementNow's checks)
        const type = (el.getAttribute("type") || "").trim().toLowerCase();
        if (type === "module" || !CLASSIC.has(type) || el.hasAttribute("nomodule")) continue;
        let name;
        try { name = resolve(el.getAttribute("src"), fallbackBase()); } catch (e) { continue; }
        request = scriptRequest(el, name);
      } else {
        if (!linkLoadsSheet(el)) continue;
        request = linkSheetRequest(el).request;
      }
      if (request === null) continue;
      let job = null;
      try { job = bridge("fetch", { ...request, call: "start" }); } catch (e) { job = null; }
      if (!(job && job.job)) continue;
      const key = JSON.stringify(request), ids = parsedPrefetches.get(key);
      if (ids) ids.push(job.job);
      else parsedPrefetches.set(key, [job.job]);
    }
  };
  // The prefetched answer for `request`; undefined when there is none or its job failed.
  const takeParsedPrefetch = request => {
    if (parsedPrefetches.size === 0) return undefined;
    const key = JSON.stringify(request), ids = parsedPrefetches.get(key);
    if (!ids) return undefined;
    const id = ids.shift();
    if (ids.length === 0) parsedPrefetches.delete(key);
    return waitForJob(id);
  };
  // once the document is parsed and its deferred scripts ran: the loads no element took (a scan's
  // mistake) are cancelled
  const cancelParsedPrefetches = () => {
    for (const ids of parsedPrefetches.values()) for (const id of ids) try { bridge("fetch", { call: "cancel", id }); } catch (e) {}
    parsedPrefetches.clear();
  };
  const loadParsedLink = el => {
    if (!linkLoadsSheet(el)) return;
    const media = ownerAttribute(el, "media");
    const defer = media !== null && media.trim() !== "" && !matchMedia(media).matches;
    (defer ? deferredLinkEvents : parsedLinkEvents).push([el, loadLinkSheet(el)]);
  };
  const fireParsedLinkEvents = () => {
    const events = parsedLinkEvents;
    parsedLinkEvents = [];
    for (const [el, type] of events) el.dispatchEvent(trustEvent(new Event(type)));
  };
  // Membership is live, but repeated length/index reads in one unchanged document must not
  // rescan its tree. Host's generation also changes when a linked sheet finishes loading,
  // not only on DOM mutations (__mrtLinkSheet -> Host::changed).
  const sheetListMembers = new WeakMap();
  const sheetListGet = sheetListMembers.get.bind(sheetListMembers), sheetListSet = sheetListMembers.set.bind(sheetListMembers);
  if (!isWorker) getter(Document.prototype, "styleSheets", function () {
    const generation = __mrtRefresh(1), previous = sheetListGet(this);
    if (previous && previous.generation === generation) return previous.items;
    const list = [];
    // (the prolog's <?xml-stylesheet?> PIs first: they come before every element)
    for (const pi of this.childNodes) {
      const sheet = nodeTypeOf(pi) === 7 && pi.sheet;
      if (sheet) list.push(sheet);
    }
    for (const el of this.querySelectorAll("style, link")) {
      const sheet = isSheetOwner(el) && el.sheet;
      if (sheet) list.push(sheet);
    }
    list.item = i => list[i] || null;
    sheetListSet(this, {generation, items: list});
    return list;
  });
  // matches, webkitMatchesSelector, closest, getRootNode, attachShadow and shadowRoot are native
  // (glue/mrt_js.cpp)
  // ChildNode's before, after and replaceWith, and ParentNode's prepend, append, replaceChildren and
  // moveBefore are the C++ layer's (native_nodes.h), with the insertion steps
  if (!isWorker) {
    for (const iface of ["Element", "CharacterData", "DocumentType"]) for (const name of ["before", "after", "replaceWith"]) nativeNodeMember(iface, name);
    for (const iface of ["Element", "Document", "DocumentFragment"]) for (const name of ["prepend", "append", "replaceChildren", "moveBefore"]) nativeNodeMember(iface, name);
  }
  // [Unscopable] members (Web IDL #create-an-interface-prototype-object, step 8): each prototype's
  // @@unscopables, a null-prototype object naming them, in Gecko's member order
  if (!isWorker) for (const [proto, names] of [
    [Element.prototype, ["slot", "before", "after", "replaceWith", "remove", "prepend", "append", "replaceChildren"]],
    [CharacterData.prototype, ["before", "after", "replaceWith", "remove"]],
    [DocumentType.prototype, ["before", "after", "replaceWith", "remove"]],
    [Document.prototype, ["fullscreen", "prepend", "append", "replaceChildren"]],
    [DocumentFragment.prototype, ["prepend", "append", "replaceChildren"]],
  ]) {
    const unscopables = Object.create(null);
    for (const name of names) unscopables[name] = true;
    objectDefineProperty(proto, Symbol.unscopables, { value: unscopables, writable: false, enumerable: false, configurable: true });
  }
  // replaceChild is the C++ layer's (native_nodes.h), with the insertion steps
  if (!isWorker) nativeNodeMember("Node", "replaceChild");
  // isSameNode, isEqualNode and compareDocumentPosition are the C++ layer's (native_nodes.h)
  if (!isWorker) for (const name of ["isSameNode", "isEqualNode", "compareDocumentPosition"]) nativeNodeMember("Node", name);
  // Node.webidl's constants, each on the interface object and on Node.prototype, read-only and
  // non-configurable as WebIDL constants are (the prototype had none: BotGuard, B237, reads members
  // of elements by name)
  if (!isWorker) for (const [name, value] of objectEntries({ ELEMENT_NODE: 1, ATTRIBUTE_NODE: 2, TEXT_NODE: 3, CDATA_SECTION_NODE: 4,
    ENTITY_REFERENCE_NODE: 5, ENTITY_NODE: 6, PROCESSING_INSTRUCTION_NODE: 7, COMMENT_NODE: 8, DOCUMENT_NODE: 9,
    DOCUMENT_TYPE_NODE: 10, DOCUMENT_FRAGMENT_NODE: 11, NOTATION_NODE: 12, DOCUMENT_POSITION_DISCONNECTED: 1, DOCUMENT_POSITION_PRECEDING: 2,
    DOCUMENT_POSITION_FOLLOWING: 4, DOCUMENT_POSITION_CONTAINS: 8, DOCUMENT_POSITION_CONTAINED_BY: 16,
    DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC: 32 })) {
    for (const o of [Node, Node.prototype]) defineOwn(o, name, { value, writable: false, enumerable: true, configurable: false });
  }
  // lookupPrefix, lookupNamespaceURI and isDefaultNamespace are the C++ layer's (native_nodes.h)
  if (!isWorker) for (const name of ["lookupPrefix", "lookupNamespaceURI", "isDefaultNamespace"]) nativeNodeMember("Node", name);
  if (!isWorker) for (const m of ["setPointerCapture", "releasePointerCapture"]) {
    define(Element.prototype, m, function () {});
  }
  // nsGenericHTMLElement::Click: an untrusted PointerEvent click, not for a disabled form control
  // nor while the element's own click() is still dispatching. A checkbox's or radio's toggle and
  // a label's forwarding come with the dispatch (clickDispatch, below); after it, the runtime's
  // activation: a link followed, a submit button's form submitted (bridge.js activate, below).
  const handlingClick = new WeakSet();
  // (a click with no pointer behind it: Gecko's pointerId -1 and pointerType "")
  const newClick = () => typeof global.PointerEvent === "function"
    ? new global.PointerEvent("click", { bubbles: true, cancelable: true, composed: true, view: global, pointerId: -1, pointerType: "" })
    : new MouseEvent("click", { bubbles: true, cancelable: true, composed: true, view: global });
  // (HTMLElement's member, as in Gecko's HTMLElement.webidl: an SVG element has none)
  // (a native stand-in over the piece "html-misc", at the end of this file: native_html.h, task bd9f6)
  if (!isWorker) lazyMember(HTMLElement.prototype, "click", "method", 0, LAZY_MISC);
  if (!isWorker) define(Element.prototype, "getClientRects", function () { return makeList(DOMRectList, [this.getBoundingClientRect()]); });
  // The scrolling element's client area is the root scroll frame's scroll port and its scroll size
  // the scroll range plus the port (Gecko's Element::GetClientAreaRect and GetScrollSize). With no
  // classic scrollbars, as in the Firefox it is compared with, the port is the viewport. Amazon's
  // jQuery reads $(window).height() as documentElement.clientHeight || body.clientHeight: with the
  // root's border box (0 before its frame was tracked) it took the whole body and loaded the
  // footer's recommendations at once. Other elements: their frame's client area and scroll size
  // (__mrtClientScroll, the layout driver's ClientAreaAndScrollSize). YouTube's description expander
  // grows its snippet until scrollHeight exceeds offsetHeight under `overflow: hidden`.
  // Gecko: Document::IsScrollingElement
  const isScrollingElement = el => {
    const doc = el.ownerDocument;
    if (!doc || doc !== document) return false;
    if (doc.compatMode !== "BackCompat") return el === doc.documentElement;
    return el === doc.body;  // body's own overflow (IsPotentiallyScrollable) is not looked at
  };
  if (!isWorker) getter(Element.prototype, "clientWidth", function () { return isScrollingElement(this) ? layoutSize().width : __mrtClientScroll(this)[0]; });
  if (!isWorker) getter(Element.prototype, "clientHeight", function () { return isScrollingElement(this) ? layoutSize().height : __mrtClientScroll(this)[1]; });
  // The scrolling element's scroll size is the root scroll range's content, at least the port: the
  // root element's scroll size from layout (its margin box, its descendants' overflow and the boxes
  // positioned against the initial containing block, as Gecko's ScrollContainerFrame::GetScrolledRect).
  // Instagram's body is the viewport's height and its feed overflows it; its scrollTo() restoring the
  // feed position was clamped to the body's height (GAPS B215, task 9a0d7).
  const rootScrollSize = () => {
    const root = document.documentElement, v = viewportSize();
    if (!root) return [v.width, v.height];
    const size = __mrtClientScroll(root);
    return [mathMax(v.width, root.offsetWidth, size[2]), mathMax(v.height, root.offsetHeight, size[3])];
  };
  if (!isWorker) getter(Element.prototype, "scrollWidth", function () {
    return isScrollingElement(this) ? rootScrollSize()[0] : __mrtClientScroll(this)[2];
  });
  if (!isWorker) getter(Element.prototype, "scrollHeight", function () {
    return isScrollingElement(this) ? rootScrollSize()[1] : __mrtClientScroll(this)[3];
  });
  if (!isWorker) for (const p of ["clientTop", "clientLeft"]) getter(Element.prototype, p, () => 0, () => {});
  // The scrolling element scrolls the document (Element::GetScrollTop and SetScrollTop, Element::Scroll
  // reach the root scroll frame); an element scroll container scrolls by its own offset (elementScroll,
  // task 0bec4); other elements read 0 and do not move.
  if (!isWorker) {
    const toNumber = v => { const n = Number(v); return numberIsFinite(n) ? n : 0; };
    // (Element::ScrollTop flushes layout: here when the offset is not 0, which only then can move)
    const flushedOffset = (el, axis) => {
      if (isScrollingElement(el)) {
        if (rootScroll.x || rootScroll.y) syncScrollAdjustments(true);
        return rootScroll[axis];
      }
      const o = elementOffset(el);
      if (o.x || o.y) syncScrollAdjustments(true);
      return elementOffset(el)[axis];
    };
    getter(Element.prototype, "scrollTop", function () { return flushedOffset(this, "y"); },
      function (v) {
        if (isScrollingElement(this)) pageScrollTo(rootScroll.x, toNumber(v));
        else if (isScrollContainer(this)) scrollElement(this, elementOffset(this).x, toNumber(v));
      });
    getter(Element.prototype, "scrollLeft", function () { return flushedOffset(this, "x"); },
      function (v) {
        if (isScrollingElement(this)) pageScrollTo(toNumber(v), rootScroll.y);
        else if (isScrollContainer(this)) scrollElement(this, toNumber(v), elementOffset(this).y);
      });
    // (ScrollToOptions' behavior: the one-argument form's)
    function elementScrollArgs(el, args, what, by) {
      const [l, t] = scrollArgs(args, what), o = elementOffset(el);
      const behavior = args.length < 2 && args[0] !== null && typeof args[0] === "object" ? args[0].behavior : undefined;
      if (by) scrollElement(el, o.x + (l ?? 0), o.y + (t ?? 0), behavior);
      else scrollElement(el, l ?? o.x, t ?? o.y, behavior);
    }
    define(Element.prototype, "scroll", function scroll() {
      if (isScrollingElement(this)) scrollTo(arguments, "Element.scroll");
      else if (isScrollContainer(this)) elementScrollArgs(this, arguments, "Element.scroll", false);
    });
    define(Element.prototype, "scrollTo", function scrollTo_() {
      if (isScrollingElement(this)) scrollTo(arguments, "Element.scrollTo");
      else if (isScrollContainer(this)) elementScrollArgs(this, arguments, "Element.scrollTo", false);
    });
    define(Element.prototype, "scrollBy", function scrollBy_() {
      if (isScrollingElement(this)) scrollBy(arguments, "Element.scrollBy");
      else if (isScrollContainer(this)) elementScrollArgs(this, arguments, "Element.scrollBy", true);
    });
    // Element::ScrollIntoView: each scroll container the element is in, innermost first, then the root
    // scroll frame, moves so the border box is at the block's start (the default, and `true`), end
    // (`false`), center or nearest edge of its scroll port (an element's padding box), and likewise
    // inline (nearest by default) (PresShell::ScrollFrameIntoView). Its box in client coordinates is
    // read after a layout flush, so each container sees where the inner ones put it. Not done:
    // scroll-margin, scroll-padding (GAPS B155); an element of a frame's document does not scroll its
    // parent's.
    // (the next ancestor in the flat tree, as the frames are built)
    const flatParent = el => el.assignedSlot || el.parentElement || (el.parentNode?.nodeType === 11 ? el.parentNode.host : null);
    const scrollParent = el => {
      for (let p = flatParent(el); p; p = flatParent(p)) {
        if (p === p.ownerDocument.documentElement || p === p.ownerDocument.body) return null;
        if (isScrollContainer(p)) return p;
      }
      return null;
    };
    const align = (pos, start, size, port, how) => {
      const end = start + size;
      if (how === "start") return pos + start;
      if (how === "end") return pos + end - port;
      if (how === "center") return pos + start + size / 2 - port / 2;
      // nearest: as little as makes the box visible, its start first when it does not fit
      if ((start >= 0 && end <= port) || (start < 0 && end > port)) return pos;
      if (start < 0 !== size > port) return pos + start;
      return pos + end - port;
    };
    define(Element.prototype, "scrollIntoView", function scrollIntoView() {
      const arg = arguments[0];
      let block = "start", inline = "nearest", behavior;
      if (arg === false) block = "end";
      else if (arg !== null && typeof arg === "object") {
        if (arg.behavior !== undefined) behavior = String(arg.behavior);
        if (arg.block !== undefined) block = String(arg.block);
        if (arg.inline !== undefined) inline = String(arg.inline);
        for (const [k, v] of [["block", block], ["inline", inline]]) {
          if (!["start", "center", "end", "nearest"].includes(v)) {
            throw new TypeError(`Element.scrollIntoView: '${k}' member of ScrollIntoViewOptions '${v}' is not a valid value for enumeration ScrollLogicalPosition.`);
          }
        }
      }
      if (this.ownerDocument !== document || !this.isConnected || __mrtBorderBox(this) === null) return;
      // a container that scrolls smoothly is put at its destination for the outer ones to measure,
      // then back where it was before its animation starts (`smooth`: [container, x, y, to x, to y])
      const round = n => mathCeil(n - 0.5), smooth = [];
      for (let c = scrollParent(this); c; c = scrollParent(c)) {
        const r = this.getBoundingClientRect(), port = c.getBoundingClientRect(), style = c.ownerDocument.defaultView.getComputedStyle(c);
        const [cw, ch] = __mrtClientScroll(c), o = elementOffset(c);
        const left = r.left - port.left - (parseFloat(style.borderLeftWidth) || 0), top = r.top - port.top - (parseFloat(style.borderTopWidth) || 0);
        const x = align(o.x, left, r.width, cw, inline), y = align(o.y, top, r.height, ch, block);
        if (!smoothBehavior(c, behavior)) {
          elementScrollTo(c, x, y, round);
          continue;
        }
        const to = clampElementScroll(c, x, y, round);
        smooth.push([c, o.x, o.y, ...to]);
        setElementScroll(c, ...to);
      }
      const r = this.getBoundingClientRect(), v = viewportSize();
      pageScrollTo(align(rootScroll.x, r.left, r.width, v.width, inline), align(rootScroll.y, r.top, r.height, v.height, block), round);
      for (const [c, x, y, toX, toY] of smooth) {
        setElementScroll(c, x, y);
        elementSmoothScrollTo(c, toX, toY);
      }
    });
  }

  // document
  // Document.createEvent is the C++ layer's (native_events.h, task c395e), made in the document's
  // window; its name goes on Document.prototype here, where the prototype's key order has it
  if (!isWorker) nativeNodeMember("Document", "createEvent");
  // getElementsByName and the document's collections are the C++ layer's live lists (native_lists.h)
  if (!isWorker) nativeNodeMember("Document", "getElementsByName");
  if (!isWorker) for (const p of ["forms", "images", "links", "scripts", "embeds", "plugins"]) nativeNodeMember("Document", p);

  // NodeList and HTMLCollection are the C++ layer's (native_lists.h, task e9dce): registry
  // interfaces, named here, where the global's key order has them, and legacy platform objects whose
  // members are read when asked (B11): childNodes, children, getElementsBy*, the document's
  // collections and querySelectorAll's static lists are made there. The lists whose code is still
  // here (a form's elements, a select's options, labels, a table's rows and cells, radio lists, the
  // window's named elements, styleSheets) are native lists over a JS query: liveList below, the
  // adapter __mrtList (op 0). DOMRectList and StyleSheetList stay JS interfaces of their pieces.
  const listNative = global.__mrtList;
  delete global.__mrtList;
  const listLengths = new WeakMap();
  const weakMapCall = (name) => Function.prototype.call.bind(WeakMap.prototype[name]);
  const listLengthOf = weakMapCall("get"), listLengthSet = weakMapCall("set"), listLengthHas = weakMapCall("has");
  // (a native list's members as an array, undefined for anything else)
  const nativeItems = list => listNative(2, list);
  const listLength = (list, member, name) => {
    const items = nativeItems(list);
    if (items) return items.length;
    const n = listLengthOf(listLengths, list);
    if (n === undefined) throw new TypeError(`'${member}' called on an object that does not implement interface ${name}.`);
    return n;
  };
  // DOMRectList and StyleSheetList: objects of their interface, as bridge.js wrote NodeList's
  const listClass = (name, members = {}) => {
    const C = function () { throw new TypeError("Illegal constructor."); };
    defineOwn(C, "name", { value: name });
    const proto = C.prototype;
    for (const [key, desc] of objectEntries(objectGetOwnPropertyDescriptors({
      item(index) {
        const n = listLength(this, "item", name);
        if (arguments.length < 1) throw new TypeError(`${name}.item: At least 1 argument required, but only 0 passed`);
        const i = Number(index) >>> 0;
        return i < n ? this[i] : null;
      },
      get length() { return listLength(this, "length", name); },
      ...members,
    }))) defineOwn(proto, key, { ...desc, enumerable: true });
    defineOwn(proto, Symbol.iterator, { value: Array.prototype.values, writable: true, configurable: true });
    defineOwn(proto, Symbol.toStringTag, { value: name, configurable: true });
    define(global, name, C);
    return C;
  };
  const NodeList = global.__mrt.nativeInterface("NodeList");
  const HTMLCollection = global.__mrt.nativeInterface("HTMLCollection");
  const DOMRectList = listClass("DOMRectList");
  const makeList = (C, items) => {
    const list = objectCreate(C.prototype);
    for (let i = 0; i < items.length; i++) defineOwn(list, i, { value: items[i], writable: false, enumerable: true, configurable: true });
    listLengthSet(listLengths, list, items.length);
    return list;
  };
  // (the JS lists named WeakRef here, which put the engine's lazily resolved class on the global at
  // this place: kept so the global's key order stays the one the fixture pins, until stage 8)
  void WeakRef;
  const domGeneration = typeof __mrtRefresh === "function" ? __mrtRefresh : () => NaN; // (none in a worker)
  const listIndex = k => typeof k === "string" && String(Number(k) >>> 0) === k && Number(k) < 0xffffffff ? Number(k) : -1;
  const getAttr = isWorker ? null : Element.prototype.getAttribute, HTML_NS_URI = "http://www.w3.org/1999/xhtml";
  const nodeNamespace = isWorker ? null : (() => { for (let o = Element.prototype; o; o = objectGetPrototypeOf(o)) { const d = objectGetOwnPropertyDescriptor(o, "namespaceURI"); if (d) return d.get; } })();
  const isHTMLNamespace = el => (nodeNamespace ? reflectApply(nodeNamespace, el, []) : el.namespaceURI) === HTML_NS_URI;
  // (a query's result as an array)
  const itemsOf = a => {
    if (arrayIsArray(a)) return a;
    const items = nativeItems(a);
    if (items) return items;
    if (!listLengthHas(listLengths, a)) return [];
    const n = listLengthOf(listLengths, a), out = [];
    for (let i = 0; i < n; i++) out[i] = a[i];
    return out;
  };
  // A live list of interface C (NodeList, HTMLCollection or a JS subclass of one, StyleSheetList)
  // whose members `query` gives (an array or a list). `cached: false` for a list whose membership
  // depends on state outside the DOM (selectedOptions: script-set selectedness; styleSheets);
  // `named(items, key)` the named getter (undefined for none) and `names(items)` its names, an
  // HTMLCollection's by default; `indexedSetter(i, v)` HTMLOptionsCollection's; `same: [node, key]`
  // the node's one list for `key` ([SameObject]: the C++ layer keeps it while the page holds it or put
  // state on it, GAPS A24), found again when it is alive.
  const liveList = (C, query, { named = null, names = null, cached = true, indexedSetter = null, same = null } = {}) => {
    // (the C++ layer's list interfaces by name, with their own prototypes; StyleSheetList with its)
    const native = C === NodeList || C === HTMLCollection || LIST_INTERFACES.includes(C.name) && global[C.name] === C;
    return listNative(0, native ? C.name : -1, native ? null : C.prototype, query, named, names, indexedSetter, cached, same ? same[0] : null, same ? same[1] : "");
  };
  const LIST_INTERFACES = ["HTMLFormControlsCollection", "RadioNodeList", "HTMLOptionsCollection"];
  // node's list `key` when it has one alive ([SameObject])
  const sameList = (node, key) => listNative(3, node, key);
  // node's list `key`: the one alive, else `make()`'s, kept as node's ([SameObject], GAPS A24)
  const sameObject = (node, key, make) => sameList(node, key) || listNative(4, node, key, make());
  const StyleSheetList = listClass("StyleSheetList");
  // document.styleSheets uses Host's generation, which changes on stylesheet load completion
  // as well as tree edits. Both the native list and its membership query can reuse their result.
  if (!isWorker) {
    const d = objectGetOwnPropertyDescriptor(Document.prototype, "styleSheets") || objectGetOwnPropertyDescriptor(Node.prototype, "styleSheets");
    if (d && d.get) defineOwn(Document.prototype, "styleSheets", { configurable: true, enumerable: true, get() {
      const self = this;
      reflectApply(d.get, self, []); // (the receiver's check)
      return sameList(self, "styleSheets") || liveList(StyleSheetList, () => reflectApply(d.get, self, []), { same: [self, "styleSheets"] });
    } });
  }

  // document.anchors (the <a> elements with a name), HTMLFormElement.elements (Gecko's
  // HTMLFormControlsCollection: the listed elements the form owns, in tree order, without image
  // inputs) and the labelable elements' labels (nsGenericHTMLElement::Labels: the labels whose
  // control is the element; null on a hidden input), live and [SameObject] as the other lists (B11)
  if (!isWorker) {
    nativeNodeMember("Document", "anchors");
    // HTMLFormControlsCollection, RadioNodeList and HTMLOptionsCollection are the C++ layer's
    // (native_lists.h, task e9dce), their names put on the global where these were defined; which
    // elements they hold, and a form's named controls, are still the queries below
    const HTMLFormControlsCollection = global.__mrt.nativeInterface("HTMLFormControlsCollection");
    // RadioNodeList: a NodeList whose value is its checked radio button's (HTMLFormControlsCollection::
    // NamedGetter gives one when several controls have the name)
    const RadioNodeList = global.__mrt.nativeInterface("RadioNodeList");
    // the controls whose id or name is `name`
    const controlsNamed = (items, name) => {
      const found = [];
      for (let i = 0; i < items.length; i++) {
        const el = items[i];
        if (reflectApply(getAttr, el, ["id"]) === name || reflectApply(getAttr, el, ["name"]) === name) found[found.length] = el;
      }
      return found;
    };
    // HTMLFormControlsCollection::NamedGetter and NamedItem: the one control, or a live RadioNodeList
    // of them (the collection filtered by the name; one per name, as Gecko keeps them) when there
    // are several
    const formRadioLists = new WeakMap();
    // (task cdad1) each radio list's collection and name, which a persistent checkpoint saves it as;
    // its loader makes the list again through radioList
    const radioListOrigins = new WeakMap();
    const radioList = (list, name) => {
      const lists = listLengthOf(formRadioLists, list);
      if (!lists[name]) {
        lists[name] = liveList(RadioNodeList, () => controlsNamed(itemsOf(list), name));
        radioListOrigins.set(lists[name], [list, name]);
      }
      return lists[name];
    };
    // (a form's images of a name, a new list at each read: its form, name and true)
    const imageRadioList = (form, name) => {
      const l = liveList(RadioNodeList, () => nameTable(form).images.get(name) || []);
      radioListOrigins.set(l, [form, name, true]);
      return l;
    };
    global.__mrt.radioListOrigin = l => radioListOrigins.get(l) || null;
    global.__mrt.imageRadioList = (form, name) => {
      if (!(form instanceof HTMLFormElement) || typeof name !== "string" || name === "") throw new TypeError("checkpoint radio list");
      return imageRadioList(form, name);
    };
    global.__mrt.radioList = (list, name) => {
      if (!listLengthHas(formRadioLists, list) || typeof name !== "string" || name === "") throw new TypeError("checkpoint radio list");
      return radioList(list, name);
    };
    const formControlNamed = (list, items, name) => {
      if (typeof name !== "string" || name === "") return undefined;
      const found = controlsNamed(items, name);
      if (found.length < 2) return found[0];
      return radioList(list, name);
    };
    const LISTED = "button, fieldset, input, object, output, select, textarea";
    // (through Node's own members: a form's named properties shadow its built-ins)
    const nodeGetRootNode = Node.prototype.getRootNode, nodeContains = Node.prototype.contains, qsaAll = Element.prototype.querySelectorAll;
    const formControls = form => {
      const root = reflectApply(nodeGetRootNode, form, []);
      return arrayFrom(reflectApply(root === form ? qsaAll : root.querySelectorAll, root, [LISTED])).filter(c =>
        !(c.localName === "input" && (c.getAttribute("type") || "").toLowerCase() === "image") && formOwner(c) === form);
    };
    // (native stand-ins over the piece "forms-form" below: native_html.h, task bd9f6)
    lazyMember(HTMLFormElement.prototype, "elements", "getter", 0, LAZY_FORM);
    const formElements = objectGetOwnPropertyDescriptor(HTMLFormElement.prototype, "elements").get, setAttr = Element.prototype.setAttribute;
    // HTMLFormElement's reflected attributes (HTMLFormElement.h): method, enctype (and encoding, the
    // same attribute) and autocomplete are enumerated, their keyword in its table's case, else the
    // default; acceptCharset a plain string; length the number of controls
    const FP = HTMLFormElement.prototype;
    for (const [prop, attr, keywords] of [["method", "method", ["get", "post", "dialog"]],
      ["enctype", "enctype", ["application/x-www-form-urlencoded", "multipart/form-data", "text/plain"]],
      ["encoding", "enctype", ["application/x-www-form-urlencoded", "multipart/form-data", "text/plain"]],
      ["autocomplete", "autocomplete", ["on", "off"]]]) {
      if (Object.prototype.hasOwnProperty.call(FP, prop)) continue;
      nativeReflect(FP, prop, ["enum", attr, keywords.join(" "), keywords[0]]);
    }
    if (!Object.prototype.hasOwnProperty.call(FP, "acceptCharset")) nativeReflect(FP, "acceptCharset", ["string", "accept-charset"]);
    lazyMember(FP, "length", "getter", 0, LAZY_FORM);
    lazyPieces[LAZY_FORM] = () => {
      // @PIECE forms-form
      lazyDef("HTMLFormElement", "elements", function () {
        const form = this;
        if (!(form instanceof HTMLFormElement)) throw new TypeError("'get elements' called on an object that does not implement interface HTMLFormElement.");
        return sameObject(form, "elements", () => {
          const list = liveList(HTMLFormControlsCollection, () => formControls(form), { named: (items, name) => formControlNamed(list, items, name) });
          listLengthSet(formRadioLists, list, objectCreate(null));
          return list;
        });
      });
      lazyDef("HTMLFormElement", "length", function () { return reflectApply(formElements, this, []).length; });
      // @END forms-form
    };
    // The form's named getter (HTMLFormElement::NamedGetter, HTML #the-form-element's supported
    // property names): its controls whose id or name is the name, one or a RadioNodeList as
    // elements.namedItem gives; else its <img> descendants with that id or name; else the element
    // the name last gave (the past names map) while the form still owns it.
    const pastNames = new WeakMap();
    const isHTMLImg = el => el.localName === "img" && el.namespaceURI === "http://www.w3.org/1999/xhtml";
    const ownedBy = (el, form) => isHTMLImg(el) ? reflectApply(nodeContains, form, [el]) : formOwner(el) === form;
    // each name's controls and images, in tree order, kept while the DOM is unchanged (every
    // property read on a form looks its name up here)
    const nameTables = new WeakMap();
    const nameTable = form => {
      const generation = domGeneration(1);
      let table = nameTables.get(form);
      if (table && table.generation === generation) return table;
      table = { generation, controls: new Map(), images: new Map() };
      // (set first: a lookup on this form while the table is made finds it empty, not a loop)
      nameTables.set(form, table);
      const add = (map, n, el) => {
        if (!n) return;
        let list = map.get(n);
        if (!list) map.set(n, (list = []));
        if (!list.includes(el)) list.push(el);
      };
      for (const el of formControls(form)) { add(table.controls, el.getAttribute("id"), el); add(table.controls, el.getAttribute("name"), el); }
      for (const el of arrayFrom(reflectApply(qsaAll, form, ["img"]))) {
        if (isHTMLImg(el)) { add(table.images, el.getAttribute("id"), el); add(table.images, el.getAttribute("name"), el); }
      }
      return table;
    };
    const formNamed = (form, name) => {
      if (name === "") return undefined;
      const table = nameTable(form);
      let found = table.controls.has(name) ? reflectApply(formElements, form, []).namedItem(name) : null;
      if (found === null && table.images.has(name)) {
        const images = table.images.get(name);
        found = images.length === 1 ? images[0] : imageRadioList(form, name);
      }
      let past = pastNames.get(form);
      if (found !== null) {
        if (found instanceof Element) {
          if (!past) pastNames.set(form, (past = new Map()));
          past.set(name, found);
        }
        return found;
      }
      const el = past && past.get(name);
      if (el && ownedBy(el, form)) return el;
      if (el) past.delete(name);
      return undefined;
    };
    // The C++ layer's legacy platform object reflectors (mrt_js.cpp LegacyReflectorHandler) ask this
    // for a <select>'s options (its indexed getter and setter) and a <form>'s controls (indexed) and
    // names (named): op 0 the number of indices, 1 the item at an index (undefined when it has none),
    // 2 the indexed setter, 3 the names its own keys list, 4 the named item (undefined when none)
    const localNameOf = objectGetOwnPropertyDescriptor(Element.prototype, "localName").get;
    __mrtSetLegacyHook((op, el, key, value) => {
      const select = reflectApply(localNameOf, el, []) === "select";
      switch (op) {
        case 0: return select ? selectOptions(el).length : reflectApply(formElements, el, []).length;
        case 1: return select ? selectOptions(el)[key] : reflectApply(formElements, el, [])[key];
        case 2: setOptionAt(el, key, value, "HTMLSelectElement"); return undefined;
        // (a form lists no names among its own keys, as Gecko's HTMLFormElement::GetSupportedNames,
        // whatwg/html#1731)
        case 3: return [];
        case 4: return select ? undefined : formNamed(el, key);
      }
      return undefined;
    });
    delete global.__mrtSetLegacyHook;
    const LABELABLE = ["button", "input", "meter", "output", "progress", "select", "textarea"];
    // the control a label labels (HTMLLabelElement::GetLabeledElement): its for's element when it
    // is labelable, else its first labelable descendant
    const labeledControl = label => {
      const f = label.getAttribute("for");
      if (f !== null) {
        const root = label.getRootNode();
        const el = root.getElementById ? root.getElementById(f) : null;
        return el && LABELABLE.includes(el.localName) ? el : null;
      }
      return label.querySelector(LABELABLE.join(","));
    };
    for (const name of LABELABLE) {
      const C = global["HTML" + { button: "Button", input: "Input", meter: "Meter", output: "Output", progress: "Progress", select: "Select", textarea: "TextArea" }[name] + "Element"];
      if (!C || Object.prototype.hasOwnProperty.call(C.prototype, "labels")) continue;
      // (a native stand-in over the piece "forms-labels": native_html.h, task bd9f6)
      lazyMember(C.prototype, "labels", "getter", 0, LAZY_LABELS);
    }
    lazyPieces[LAZY_LABELS] = () => {
      // @PIECE forms-labels
      const labels = function () {
        if (this.localName === "input" && (this.getAttribute("type") || "").toLowerCase() === "hidden") return null;
        const control = this;
        return sameObject(control, "labels", () => liveList(NodeList, () => {
          const root = control.getRootNode();
          return root.querySelectorAll ? arrayFrom(root.querySelectorAll("label")).filter(l => labeledControl(l) === control) : [];
        }));
      };
      for (const iface of ["HTMLButtonElement", "HTMLInputElement", "HTMLMeterElement", "HTMLOutputElement", "HTMLProgressElement", "HTMLSelectElement",
        "HTMLTextAreaElement"]) lazyDef(iface, "labels", labels);
      // @END forms-labels
    };
  }

  // ---- document.all: Gecko's HTMLAllCollection, the C++ layer's (native_lists.h, task e9dce): one
  // per document, emulating undefined, callable; the interface's name and Document.prototype.all go
  // where the global's and the prototype's key orders have them ----
  if (!isWorker) {
    global.__mrt.nativeInterface("HTMLAllCollection");
    nativeNodeMember("Document", "all");
  }

  // ---- window.external: Gecko's External (dom/base/External.cpp), one per window ----
  // [LegacyNoInterfaceObject]: no global `External`, and the prototype's constructor is Object's.
  // Both methods do nothing (search engines come from OpenSearch links now). The sites only test
  // that it exists (X's isWebView and Castle, Amazon, Gmail, Google Docs; session 92).
  if (!isWorker) {
    // shared by the runtime's windows: a method takes any window's object, and the getter any window
    // (a frame's getter called on its parent gives the parent's object)
    const externals = share("externals", () => new WeakSet());
    const externalOf = share("externalOf", () => new WeakMap());
    const externalProto = {};
    for (const name of ["AddSearchProvider", "IsSearchProviderInstalled"]) {
      // a method's syntax: no `prototype`, not a constructor, as a binding's function
      const method = { [name]() {
        if (!externals.has(this)) throw new TypeError(`'${name}' called on an object that does not implement interface External.`);
      } }[name];
      defineOwn(externalProto, name, { value: method, writable: true, enumerable: true, configurable: true });
    }
    defineOwn(externalProto, Symbol.toStringTag, { value: "External", configurable: true });
    let external;
    externalOf.set(global, () => {
      if (!external) externals.add(external = objectCreate(externalProto));
      return external;
    });
    // [Replaceable]: an assignment makes an own data property
    defineOwn(global, "external", {
      get: objectGetOwnPropertyDescriptor({ get external() {
        // undefined or null is the global, as a [Global] interface's attribute takes it
        const of = externalOf.get(this ?? global);
        if (!of) throw new TypeError("'get external' called on an object that does not implement interface Window.");
        return of();
      } }, "external").get,
      set: objectGetOwnPropertyDescriptor({ set external(value) {
        defineOwn(global, "external", { value, writable: true, enumerable: true, configurable: true });
      } }, "external").set,
      enumerable: true,
      configurable: true,
    });
  }

  // ---- screenX, screenY and their aliases screenLeft, screenTop (Window.webidl) ----
  // nsGlobalWindowOuter::GetScreenXY: the top-level browser window's position in CSS px, so a frame
  // reads its top's. The bridge tab's, read once at start (env); a window moved later is not followed.
  if (!isWorker) {
    const screenWindows = share("screenWindows", () => new WeakSet());
    screenWindows.add(global);
    // undefined or null is the global, as a [Global] interface's attribute takes it
    const windowOf = (self, what) => {
      const w = self ?? global;
      if (!screenWindows.has(w)) throw new TypeError(`'${what}' called on an object that does not implement interface Window.`);
      return w;
    };
    for (const [name, key] of [["screenX", "screenX"], ["screenY", "screenY"], ["screenLeft", "screenX"], ["screenTop", "screenY"]]) {
      // [Replaceable]: an assignment makes an own data property on the window it is made on
      defineOwn(global, name, {
        get: objectGetOwnPropertyDescriptor({ get [name]() {
          windowOf(this, `get ${name}`);
          return env[key] ?? 0;
        } }, name).get,
        set: objectGetOwnPropertyDescriptor({ set [name](value) {
          defineOwn(windowOf(this, `set ${name}`), name, { value, writable: true, enumerable: true, configurable: true });
        } }, name).set,
        enumerable: true,
        configurable: true,
      });
    }
  }
  // ---- reportError (WindowOrWorkerGlobalScope.webidl) ----
  // The parts of the error report Gecko builds for the value (JS::ErrorReportBuilder, NoSideEffects):
  // an Error (a DOMException is one here) gives "name: message" and the place it was made; any other
  // value "uncaught exception: " and its string, every object "Object", at the caller's place, the
  // first frame after reportError's own in `stack` that is not the glue's.
  const GLUE_FILES = new Set(["prelude.js", "bridge.js"]);
  const reportedParts = (e, stack) => {
    if (Error.isError(e)) {
      const name = typeof e.name === "string" ? e.name : "Error";
      const message = typeof e.message === "string" ? e.message : "";
      const parts = { message: `${name}: ${message}`, filename: String(e.fileName ?? ""), lineno: e.lineNumber | 0, colno: e.columnNumber | 0 };
      // one the runtime's own script made (a DOMException, an API's TypeError) is Firefox's binding's,
      // which takes the page's place that called it: the first frame of its stack outside the glue (a
      // DOMException has no fileName of its own)
      if (GLUE_FILES.has(parts.filename) || !parts.filename) {
        for (const line of String(e.stack).split("\n")) {
          const at = /@(.*):(\d+):(\d+)$/.exec(line);
          if (at && !GLUE_FILES.has(at[1])) return { ...parts, filename: at[1], lineno: +at[2], colno: +at[3] };
        }
      }
      return parts;
    }
    const text = typeof e === "symbol" ? e.toString() : e !== null && (typeof e === "object" || typeof e === "function") ? "Object" : String(e);
    // (the first frame outside the glue: the runtime's receiver-check wrapper may stand between)
    let at = null;
    for (const line of String(stack).split("\n").slice(1)) {
      at = /@(.*):(\d+):(\d+)$/.exec(line);
      if (at && !GLUE_FILES.has(at[1])) break;
      at = null;
    }
    return { message: "uncaught exception: " + text, filename: at ? at[1] : "", lineno: at ? +at[2] : 0, colno: at ? +at[3] : 0 };
  };
  // nsGlobalWindowInner::ReportError: DispatchScriptErrorEvent fires a trusted ErrorEvent at the window
  // at once (a script runner, run while script is running), its onerror called with the parts; none
  // while one is handled (sHandlingScriptError); not cancelled, the report goes to the console. A
  // worker's goes through the worker's own report (its section below).
  if (!isWorker) {
    const reportWindows = share("reportWindows", () => new WeakSet());
    reportWindows.add(global);
    const handling = share("reportHandling", () => ({ now: false }));
    // `lead`: the runtime's console line for an uncaught exception ("uncaught exception in a
    // listener:" and the value), written instead of the error's message when not cancelled
    const reportOn = (win, e, parts, lead) => {
      let cancelled = false;
      if (!handling.now) {
        handling.now = true;
        try {
          const ev = new win.ErrorEvent("error", { bubbles: true, cancelable: true, ...parts, error: e });
          trustEvent(ev);
          events.recordOf(ev)._onErrorArgs = [parts.message, parts.filename, parts.lineno, parts.colno, e];
          cancelled = !win.dispatchEvent(ev);
        } finally {
          handling.now = false;
        }
      }
      if (cancelled) return;
      if (lead) report("uncaught", "error", [lead, e, e && e.stack]);
      else report("uncaught", "error", [parts.message + (Error.isError(e) ? "\n" + e.stack : "")]);
    };
    // An exception a callback of the page's threw that nobody caught (a listener's, a timer's, an
    // observer's, a script element's), reported at this window, the global of the callback's realm
    // (Web IDL "invoke a callback function" with "report", CallbackObject::CallSetup's
    // eReportExceptions; AutoEntryScript for a script): the trusted ErrorEvent, then unless cancelled
    // the console line led by `what`. prelude.js's reportException and the C++ layer's
    // ReportPendingException come here through __mrtReportException, in this window's realm. The
    // place of a thrown value that is not an Error is the one `at` gives (the C++ layer's, from the
    // exception's stack), or none.
    define(global.__mrt, "reportUncaught", (e, what, at) => {
      const parts = reportedParts(e, "");
      if (!Error.isError(e) && at) objectAssign(parts, { filename: String(at[0]), lineno: at[1] | 0, colno: at[2] | 0 });
      reportOn(global, e, parts, what);
    });
    // nsIScriptGlobalObject::HandleScriptError: an error the browser reports at this window, with no
    // error value (ResizeObserver's loop limit); `parts` may set the event's bubbles and cancelable
    define(global.__mrt, "reportScriptError", parts => reportOn(global, undefined, parts));
    defineOwn(global, "reportError", { value: { reportError(e) {
      const stack = new Error().stack;
      // undefined or null is the global, as a [Global] interface's operation takes it
      const win = this ?? global;
      if (!reportWindows.has(win)) throw new TypeError("'reportError' called on an object that does not implement interface Window.");
      if (arguments.length < 1) throw new TypeError("Window.reportError: At least 1 argument required, but only 0 passed");
      reportOn(win, e, reportedParts(e, stack));
    } }.reportError, writable: true, enumerable: true, configurable: true });
  }
  // ---- tables: HTMLTableElement, HTMLTableSectionElement, HTMLTableRowElement and HTMLTableCellElement
  // (dom/html/HTMLTable*Element.cpp), over the DOM; the collections are live and [SameObject] (B11) ----
  if (!isWorker) {
    const T = global.HTMLTableElement.prototype, S = global.HTMLTableSectionElement.prototype;
    const R = global.HTMLTableRowElement.prototype, C = global.HTMLTableCellElement.prototype;
    // native stand-ins (native_html.h, task bd9f6) over the piece "tables", made when a window first
    // calls one of these members
    const L = (proto, name, kind, length = 0) => lazyMember(proto, name, kind, length, LAZY_TABLES);
    for (const name of ["caption", "tHead", "tFoot"]) L(T, name, "accessor");
    for (const name of ["tBodies", "rows"]) L(T, name, "getter");
    for (const [name, length] of [["createCaption", 0], ["createTHead", 0], ["createTFoot", 0], ["deleteCaption", 0], ["deleteTHead", 0],
      ["deleteTFoot", 0], ["createTBody", 0], ["insertRow", 0], ["deleteRow", 1]]) L(T, name, "method", length);
    L(S, "rows", "getter");
    L(S, "insertRow", "method", 0);
    L(S, "deleteRow", "method", 1);
    for (const name of ["cells", "rowIndex", "sectionRowIndex"]) L(R, name, "getter");
    L(R, "insertCell", "method", 0);
    L(R, "deleteCell", "method", 1);
    L(C, "cellIndex", "getter");
    lazyPieces[LAZY_TABLES] = () => {
      // @PIECE tables
      const def = (iface, name, get, set) => {
        lazyImpls[iface + ".get " + name] = get;
        if (set) lazyImpls[iface + ".set " + name] = set;
      };
      const defM = (iface, name, f) => { lazyImpls[iface + "." + name] = f; };
      const isHTMLEl = (n, ...tags) => n && n.nodeType === 1 && n.namespaceURI === "http://www.w3.org/1999/xhtml" && tags.includes(n.localName);
      const childrenTagged = (el, ...tags) => arrayFrom(el.childNodes).filter(c => isHTMLEl(c, ...tags));
      const firstChildTagged = (el, tag) => childrenTagged(el, tag)[0] || null;
      const indexSizeError = () => new DOMException("Index or size is negative or greater than the allowed amount", "IndexSizeError");
      // TableRowsCollection: the rows of the thead children, then the table's own and its tbody
      // children's in tree order, then those of the tfoot children
      const tableRows = table => {
        const out = [], heads = [], feet = [];
        for (const c of table.childNodes) {
          if (isHTMLEl(c, "thead")) heads.push(...childrenTagged(c, "tr"));
          else if (isHTMLEl(c, "tfoot")) feet.push(...childrenTagged(c, "tr"));
          else if (isHTMLEl(c, "tbody")) out.push(...childrenTagged(c, "tr"));
          else if (isHTMLEl(c, "tr")) out.push(c);
        }
        return heads.concat(out, feet);
      };
      // the WebIDL type first (a TypeError), then the tag (HTMLTableElement::SetTHead and the others)
      const setSection = (table, tag, value, before) => {
        const type = tag === "caption" ? global.HTMLTableCaptionElement : global.HTMLTableSectionElement;
        if (value !== null && !(value instanceof type)) throw new TypeError(`Value being assigned is not an object of type ${type.name}.`);
        if (value !== null && !isHTMLEl(value, tag)) throw new DOMException("Hierarchy request error", "HierarchyRequestError");
        const old = firstChildTagged(table, tag);
        if (old) old.remove();
        if (value) table.insertBefore(value, before(table));
      };
      const firstNotCaptionOrColgroup = t => arrayFrom(t.childNodes).find(c => c.nodeType === 1 && !isHTMLEl(c, "caption", "colgroup")) || null;
      def("HTMLTableElement", "caption", function () { return firstChildTagged(this, "caption"); }, function (v) { setSection(this, "caption", v, t => t.firstChild); });
      def("HTMLTableElement", "tHead", function () { return firstChildTagged(this, "thead"); }, function (v) { setSection(this, "thead", v, firstNotCaptionOrColgroup); });
      def("HTMLTableElement", "tFoot", function () { return firstChildTagged(this, "tfoot"); }, function (v) { setSection(this, "tfoot", v, () => null); });
      // [SameObject] live collections (B11)
      const liveOf = (el, key, query) => sameObject(el, key, () => liveList(HTMLCollection, () => query(el)));
      def("HTMLTableElement", "tBodies", function () { return liveOf(this, "tBodies", t => childrenTagged(t, "tbody")); });
      def("HTMLTableElement", "rows", function () { return liveOf(this, "rows", tableRows); });
      const create = (tag, where) => function () {
        let el = firstChildTagged(this, tag);
        if (!el) { el = this.ownerDocument.createElement(tag); this.insertBefore(el, where(this)); }
        return el;
      };
      defM("HTMLTableElement", "createCaption", create("caption", t => t.firstChild));
      defM("HTMLTableElement", "createTHead", create("thead", firstNotCaptionOrColgroup));
      defM("HTMLTableElement", "createTFoot", create("tfoot", () => null));
      for (const [name, tag] of [["deleteCaption", "caption"], ["deleteTHead", "thead"], ["deleteTFoot", "tfoot"]]) {
        defM("HTMLTableElement", name, function () { const el = firstChildTagged(this, tag); if (el) el.remove(); });
      }
      // CreateTBody: after the last tbody child, or at the end
      defM("HTMLTableElement", "createTBody", function () {
        const el = this.ownerDocument.createElement("tbody");
        const bodies = childrenTagged(this, "tbody");
        this.insertBefore(el, bodies.length ? bodies[bodies.length - 1].nextSibling : null);
        return el;
      });
      defM("HTMLTableElement", "insertRow", function (index = -1) {
        index = Number(index) | 0;
        const rows = tableRows(this);
        if (index < -1 || index > rows.length) throw indexSizeError();
        const row = this.ownerDocument.createElement("tr");
        if (rows.length) {
          const ref = rows[index === -1 || index === rows.length ? rows.length - 1 : index];
          if (index === -1 || index === rows.length) ref.parentNode.appendChild(row);
          else ref.parentNode.insertBefore(row, ref);
        } else {
          let group = null;
          for (let c = this.lastChild; c; c = c.previousSibling) if (isHTMLEl(c, "tbody")) { group = c; break; }
          if (!group) { group = this.ownerDocument.createElement("tbody"); this.appendChild(group); }
          group.appendChild(row);
        }
        return row;
      });
      defM("HTMLTableElement", "deleteRow", function (index) {
        index = Number(index) | 0;
        const rows = tableRows(this);
        if (index === -1) { if (rows.length) rows[rows.length - 1].remove(); return; }
        if (index < -1 || index >= rows.length) throw indexSizeError();
        rows[index].remove();
      });
      def("HTMLTableSectionElement", "rows", function () { return liveOf(this, "rows", s => childrenTagged(s, "tr")); });
      defM("HTMLTableSectionElement", "insertRow", function (index = -1) {
        index = Number(index) | 0;
        const rows = childrenTagged(this, "tr");
        if (index < -1 || index > rows.length) throw indexSizeError();
        const row = this.ownerDocument.createElement("tr");
        this.insertBefore(row, index === -1 || index === rows.length ? null : rows[index]);
        return row;
      });
      defM("HTMLTableSectionElement", "deleteRow", function (index) {
        index = Number(index) | 0;
        const rows = childrenTagged(this, "tr");
        if (index === -1) { if (rows.length) rows[rows.length - 1].remove(); return; }
        if (index < -1 || index >= rows.length) throw indexSizeError();
        rows[index].remove();
      });
      def("HTMLTableRowElement", "cells", function () { return liveOf(this, "cells", r => childrenTagged(r, "td", "th")); });
      // rowIndex: the row's place in its table's rows; -1 outside a table (HTMLTableRowElement::RowIndex)
      def("HTMLTableRowElement", "rowIndex", function () {
        let p = this.parentNode;
        if (isHTMLEl(p, "thead", "tbody", "tfoot")) p = p.parentNode;
        return isHTMLEl(p, "table") ? tableRows(p).indexOf(this) : -1;
      });
      def("HTMLTableRowElement", "sectionRowIndex", function () {
        const p = this.parentNode;
        return isHTMLEl(p, "thead", "tbody", "tfoot", "table") ? childrenTagged(p, "tr").indexOf(this) : -1;
      });
      defM("HTMLTableRowElement", "insertCell", function (index = -1) {
        index = Number(index) | 0;
        const cells = childrenTagged(this, "td", "th");
        if (index < -1 || index > cells.length) throw indexSizeError();
        const cell = this.ownerDocument.createElement("td");
        this.insertBefore(cell, index === -1 || index === cells.length ? null : cells[index]);
        return cell;
      });
      defM("HTMLTableRowElement", "deleteCell", function (index) {
        index = Number(index) | 0;
        const cells = childrenTagged(this, "td", "th");
        if (index === -1) { if (cells.length) cells[cells.length - 1].remove(); return; }
        if (index < -1 || index >= cells.length) throw indexSizeError();
        cells[index].remove();
      });
      def("HTMLTableCellElement", "cellIndex", function () {
        return isHTMLEl(this.parentNode, "tr") ? childrenTagged(this.parentNode, "td", "th").indexOf(this) : -1;
      });

      // @END tables
    };
  }
  // ---- editing commands (Document::QueryCommandSupported and the others, dom/base/Document.cpp) ----
  //
  // The command table of EnsureInitializeInternalCommandDataHashtable, looked up without case;
  // contentReadOnly and insertBrOnReturn are off by their prefs, and justifynone, saveas and print are
  // Command::Undefined (not supported). Nothing is editable here (no editor, no selection):
  // queryCommandEnabled answers as Firefox does with nothing selected (selectAll only), execCommand does
  // nothing and answers false (GAPS B55).
  const EDIT_COMMANDS = new Set(["bold", "italic", "underline", "strikethrough", "subscript", "superscript", "cut", "copy", "paste",
    "delete", "forwarddelete", "selectall", "undo", "redo", "indent", "outdent", "backcolor", "hilitecolor", "forecolor", "fontname",
    "fontsize", "inserthorizontalrule", "createlink", "insertimage", "inserthtml", "inserttext", "justifyleft", "justifyright",
    "justifycenter", "justifyfull", "removeformat", "unlink", "insertorderedlist", "insertunorderedlist", "insertparagraph",
    "insertlinebreak", "formatblock", "stylewithcss", "usecss", "defaultparagraphseparator", "enableobjectresizing",
    "enableinlinetableediting", "enableabsolutepositionediting", "enablecompatiblejoinsplitdirection"]);
  const commandSupported = name => EDIT_COMMANDS.has(String(name).toLowerCase());
  if (!isWorker) define(Document.prototype, "queryCommandSupported", function (name) { return commandSupported(name); });
  if (!isWorker) define(Document.prototype, "queryCommandEnabled", function (name) {
    stub("Document.queryCommandEnabled");
    return String(name).toLowerCase() === "selectall";
  });
  if (!isWorker) define(Document.prototype, "queryCommandState", function () { stub("Document.queryCommandState"); return false; });
  if (!isWorker) define(Document.prototype, "queryCommandIndeterm", function () { return false; });
  if (!isWorker) define(Document.prototype, "queryCommandValue", function () { stub("Document.queryCommandValue"); return ""; });
  if (!isWorker) define(Document.prototype, "execCommand", function () { stub("Document.execCommand"); return false; });
  if (!isWorker) {
    const designModes = new WeakMap();
    getter(Document.prototype, "designMode", function () { return designModes.get(this) || "off"; },
      function (v) { const m = String(v).toLowerCase(); if (m === "on" || m === "off") designModes.set(this, m); });
  }
  // nsGenericHTMLElement::GetContentEditable, SetContentEditable and IsContentEditable (the
  // attribute's state, inherited from the nearest ancestor that sets it)
  const editableState = el => {
    if (!el.hasAttribute("contenteditable")) return "inherit";
    const v = el.getAttribute("contenteditable").toLowerCase();
    return v === "" || v === "true" ? "true" : v === "false" ? "false" : v === "plaintext-only" ? "plaintext-only" : "inherit";
  };
  // (native stand-ins over the piece "html-misc")
  if (!isWorker) {
    lazyMember(HTMLElement.prototype, "contentEditable", "accessor", 0, LAZY_MISC);
    lazyMember(HTMLElement.prototype, "isContentEditable", "getter", 0, LAZY_MISC);
  }

  if (!isWorker) lazyMember(Document.prototype, "title", "accessor", 0, LAZY_MISC);
  // the focused element: the bridge tab's, as the owner's input moves it (realsite --interactive,
  // inputEvents), or the one the page's focus() moved it to; once it has left the document, the body.
  // A focus() or blur() of the page's numbers itself (`seq`) and goes to the tab (mirrorFlush's
  // "focus" op); until the tab has it, its input does not take the focus back (fireInput).
  const focus = { element: null, seq: 0, sent: 0 };
  // (task 9f3f1) the focused element and its number, which a persistent checkpoint saves (capture.js)
  // and its loader puts back once the page's nodes exist; the tab is told again at the next flush
  if (!isWorker) {
    global.__mrt.focusState = () => [focus.element, focus.seq];
    global.__mrt.restoreFocus = (el, seq) => { focus.element = el; focus.seq = seq; focus.sent = -1; };
  }
  if (!isWorker) getter(Document.prototype, "activeElement", function () {
    const el = focus.element;
    return el && this === global.document && el.isConnected && el.ownerDocument === this ? el : this.body;
  });
  // Element::IsFocusableWithoutStyle and nsIFrame::IsFocusable, as far as the runtime has them: an
  // element with a frame and visible, with a tabindex, an editing host, a link, an enabled form
  // control, a frame element, a details' summary or a media element with controls. Not done:
  // the frame's -moz-user-focus, an <object>, an image map's areas need no frame (GAPS B153).
  // An element inside an <svg> has no box here (the runtime lays out only the outer <svg>): it has a
  // frame when the outer <svg> has one and neither it nor an SVG ancestor is display: none or in a
  // subtree SVG never renders directly (Gecko makes no frames there)
  const SVG_UNRENDERED = new Set(["defs", "symbol", "clipPath", "mask", "pattern", "marker", "linearGradient", "radialGradient", "filter"]);
  const hasFrame = el => {
    for (let e = el; ; e = e.parentElement) {
      if (!e.parentElement || e.parentElement.namespaceURI !== "http://www.w3.org/2000/svg") return __mrtBorderBox(e) !== null;
      if (SVG_UNRENDERED.has(e.localName) || e.ownerDocument.defaultView?.getComputedStyle(e).display === "none") return false;
    }
  };
  const isFocusable = el => {
    if (!el.isConnected || !hasFrame(el)) return false;
    if (el.ownerDocument.defaultView?.getComputedStyle(el).visibility !== "visible") return false;
    if (/^\s*[+-]?\d/.test(el.getAttribute("tabindex") ?? "")) return true;
    if (el.namespaceURI === "http://www.w3.org/2000/svg") return el.localName === "a" && (el.hasAttribute("href") || el.hasAttribute("xlink:href"));
    if (el.namespaceURI !== XHTML_NS) return false;
    if (el.isContentEditable && !(el.parentElement && el.parentElement.isContentEditable)) return true;
    // (not disabled, by itself or by a disabled fieldset outside its first legend)
    const enabled = () => {
      if (el.hasAttribute("disabled")) return false;
      const set = el.parentElement?.closest("fieldset[disabled]");
      return !set || !!set.querySelector(":scope > legend")?.contains(el);
    };
    switch (el.localName) {
      case "a": case "area": return el.hasAttribute("href");
      case "input": return (el.getAttribute("type") || "").toLowerCase() !== "hidden" && enabled();
      case "button": case "select": case "textarea": return enabled();
      case "iframe": case "frame": return true;
      case "summary": return el.parentElement?.localName === "details" && el.parentElement.querySelector(":scope > summary") === el;
      case "audio": case "video": return el.hasAttribute("controls");
    }
    return false;
  };
  // nsFocusManager::Blur then Focus: blur and focusout at the element losing the focus, then focus
  // and focusin at the one gaining it, each naming the other (relatedTarget), at once and trusted
  const fireFocus = (el, type, related) => {
    const bubbles = type === "focusin" || type === "focusout";
    el.dispatchEvent(trustEvent(new FocusEvent(type, { bubbles, composed: true, view: global, relatedTarget: related })));
  };
  const ownScrollIntoView = isWorker ? null : objectGetOwnPropertyDescriptor(Element.prototype, "scrollIntoView").value;
  const moveFocus = to => {
    const from = global.document.activeElement;
    const old = from && from !== global.document.body ? from : null;
    focus.element = to;
    focus.seq++;
    if (old) { fireFocus(old, "blur", to); fireFocus(old, "focusout", to); }
    if (to) { fireFocus(to, "focus", old); fireFocus(to, "focusin", old); }
  };
  // HTMLOrSVGElement focus(): a focusable element of the window's document takes the focus; unless
  // `preventScroll`, an axis on which no part of it is in the viewport scrolls to its center
  // (nsFocusManager::ScrollIntoView: ScrollAxis(Center, IfNotVisible), less the line size). blur()
  // of the focused element gives it back to the body. Not done: the window's own focus event at the
  // first focus(), visibility within element scroll containers; a frame's document keeps its own
  // focus, which the tab does not get (GAPS B153).
  // As Gecko's HTMLOrForeignElement mixin, they are own members of HTMLElement.prototype and
  // SVGElement.prototype (MathML elements are HTMLElements here, B281), not of Element.prototype
  // (task ff330: Outlook's Keyborg saves HTMLElement.prototype's own focus and calls it).
  // (native stand-ins over the piece "html-misc")
  if (!isWorker) for (const proto of [HTMLElement.prototype, SVGElement.prototype]) {
    lazyMember(proto, "focus", "method", 0, LAZY_MISC);
    lazyMember(proto, "blur", "method", 0, LAZY_MISC);
  }
  // Document::GetDefaultView: the window whose document this is; null for one that has no window
  // (DOMParser's, createHTMLDocument's, XHR's)
  if (!isWorker) getter(Document.prototype, "defaultView", function () { return this === global.document ? global : null; });
  // characterSet, charset and inputEncoding are native (the document's encoding, B282)
  // compatMode is native (GAPS D26); Gecko: Document::GetScrollingElement
  if (!isWorker) getter(Document.prototype, "scrollingElement", function () {
    return this.compatMode === "BackCompat" ? this.body : this.documentElement;
  });
  // document.fonts: a FontFaceSet (Gecko's layout/style/FontFaceSet.cpp), reduced: every font
  // loaded, no load events. [SameObject]: one per document, in fontSets (task cdad1; it was a new
  // plain object per read). Each set keeps its document (FontFaceSet::mDocument, fontSetDocuments): a
  // document's reflector is not kept alive by a WeakMap entry, so a page that holds the set keeps the
  // entry. The faces the page added are its own, in fontSetFaces (task 4881e: Outlook's boot adds
  // its icon fonts).
  // (The tables are at this file's top level, where a checkpoint's walk of the runtime's state finds
  // them: nothing it walks closes over the block below.)
  const fontSets = new WeakMap();
  const fontSetDocuments = new WeakMap();
  const fontSetFaces = new WeakMap();
  let fontSetMaking = false;
  // A FontFace's state, by face (Gecko's FontFaceImpl): status ("unloaded", "loading", "loaded",
  // "error"), source ("url" or "buffer"), its descriptors as Stylo serialized them (`desc`, by
  // descriptor name; none set after a failed construction), the reason `loaded` rejects with (a
  // DOMException's name and message, or null), `loaded` once the page asked for it and, while it is
  // pending, its resolving functions (`settle`).
  const fontFaceStates = new WeakMap();
  if (!isWorker) {
    // The constructor's descriptors, in the order Gecko's FontFaceImpl::SetDescriptors parses them:
    // the dictionary member, the @font-face descriptor, the member's default (FontFace.webidl).
    // (`variant` is read, then ignored, as Gecko does until it supports font-variant: bug 1055385)
    const FONT_FACE_DESCRIPTORS = [
      ["style", "font-style", "normal"], ["weight", "font-weight", "normal"], ["stretch", "font-stretch", "normal"],
      ["unicodeRange", "unicode-range", "U+0-10FFFF"], ["featureSettings", "font-feature-settings", "normal"],
      ["variationSettings", "font-variation-settings", "normal"], ["display", "font-display", "auto"],
      ["ascentOverride", "ascent-override", "normal"], ["descentOverride", "descent-override", "normal"],
      ["lineGapOverride", "line-gap-override", "normal"], ["sizeAdjust", "size-adjust", "100%"],
    ];
    // Stylo's parse and serialization of one descriptor (host.rs mrt_style_op 10), or null when it
    // does not parse. A family that is not a <family-name> is tried again as a quoted string, as
    // Gecko's FontFaceImpl::SetDescriptor does ("Font Awesome 5" and "a/b" are families).
    const parseFontDescriptor = (name, value) => {
      const text = __mrtStyle(10, "", name, value, false);
      if (text !== null || name !== "font-family") return text;
      return __mrtStyle(10, "", name, '"' + value.replace(/[\\"]/g, c => "\\" + c).replace(/\n/g, "\\a ") + '"', false);
    };
    // Font data as Gecko's font sanitizer (OTS) would take it, reduced to its header: an OpenType or
    // TrueType font, a collection, WOFF or WOFF2, long enough for that header. Gecko rejects more
    // (a damaged table), which a face here then reports loaded.
    const FONT_DATA_TAGS = [[0x00010000, 12], [0x4f54544f, 12], [0x74727565, 12], [0x74746366, 12], [0x774f4646, 44], [0x774f4632, 48]];
    const isFontData = bytes => {
      if (bytes.length < 4) return false;
      const tag = ((bytes[0] << 24) | (bytes[1] << 16) | (bytes[2] << 8) | bytes[3]) >>> 0;
      return FONT_DATA_TAGS.some(([t, length]) => t === tag && bytes.length >= length);
    };
    const fontDescriptorError = (name, value) => new DOMException(`Invalid font descriptor ${name}: ${value}`, "SyntaxError");
    // FontFaceImpl::SetStatus: never backwards; a face's `loaded` settles when it ends loaded or in
    // error (UpdateOwnerPromiseSync)
    const setFontFaceStatus = (face, st, status) => {
      if (FONT_STATUS_ORDER[status] <= FONT_STATUS_ORDER[st.status]) return;
      st.status = status;
      if (status === "error" && !st.rejection) {
        st.rejection = st.source === "buffer" ? ["SyntaxError", "Invalid source buffer"] : ["NetworkError", ""];
      }
      settleFontFaceLoaded(face, st);
    };
    const FONT_STATUS_ORDER = { unloaded: 0, loading: 1, loaded: 2, error: 3 };
    const settleFontFaceLoaded = (face, st) => {
      const settle = st.settle;
      if (!settle) return;
      if (st.status === "loaded") settle.resolve(face);
      else if (st.status === "error" && st.rejection) settle.reject(new DOMException(st.rejection[1], st.rejection[0]));
      else return;
      st.settle = null;
    };
    // FontFaceImpl::DoLoad: loading, then loaded. The runtime has no web fonts (its text uses the
    // system's), so nothing is fetched and every load succeeds, a step later as a page sees it.
    const loadFontFace = (face, st) => {
      setFontFaceStatus(face, st, "loading");
      promiseResolve().then(() => setFontFaceStatus(face, st, "loaded"));
    };
    // FontFace::EnsurePromise: `loaded` is made when the page first asks, settled as the face is
    // (a rejection kept until then, as mLoadedRejection, so nobody's promise rejects unhandled)
    const fontFaceLoaded = (face, st) => {
      if (!st.loaded) {
        let resolve, reject;
        st.loaded = new Promise((res, rej) => { resolve = res; reject = rej; });
        st.settle = { resolve, reject };
        settleFontFaceLoaded(face, st);
      }
      return st.loaded;
    };
    const fontFaceState = (face, member) => {
      const st = fontFaceStates.get(face);
      if (!st) throw new TypeError(`'${member}' called on an object that does not implement interface FontFace.`);
      return st;
    };
    // The CSS Font Loading module's FontFace (Gecko's layout/style/FontFace.cpp and FontFaceImpl.cpp,
    // task 4881e, B318's part a page's boot needs): the descriptors parsed and serialized by Stylo as
    // Gecko's are, a source that is a src descriptor (url() and local()) or font data. One that does
    // not parse makes the face's status "error" and `loaded` reject with a SyntaxError.
    class FontFace {
      constructor(family, source, descriptors = undefined) {
        if (arguments.length < 2) {
          throw new TypeError(`FontFace constructor: At least 2 arguments required, but only ${arguments.length} passed`);
        }
        family = String(family);
        const buffer = source instanceof ArrayBuffer || ArrayBuffer.isView(source);
        if (buffer) source = ArrayBuffer.isView(source) ? new Uint8Array(source.buffer, source.byteOffset, source.byteLength) : new Uint8Array(source);
        if (!buffer) source = String(source);
        if (descriptors !== undefined && descriptors !== null && typeof descriptors !== "object" && typeof descriptors !== "function") {
          throw new TypeError("FontFace constructor: Value can't be converted to a dictionary.");
        }
        // (a dictionary's members are read in name order: Web IDL)
        const given = {};
        for (const member of ["ascentOverride", "descentOverride", "display", "featureSettings", "lineGapOverride",
          "sizeAdjust", "stretch", "style", "unicodeRange", "variant", "variationSettings", "weight"]) {
          const v = descriptors == null ? undefined : descriptors[member];
          if (v !== undefined) given[member] = String(v);
        }
        const st = { status: "unloaded", source: buffer ? "buffer" : "url", desc: {}, rejection: null, loaded: null, settle: null };
        fontFaceStates.set(this, st);
        brand(this, FontFace);
        const desc = {};
        let failed = null;
        for (const [name, value] of [["font-family", family],
          ...FONT_FACE_DESCRIPTORS.map(([member, name, initial]) => [name, member in given ? given[member] : initial])]) {
          const text = parseFontDescriptor(name, value);
          if (text === null) { failed = [name, value]; break; }
          desc[name] = text;
        }
        if (failed) {
          // (none of the descriptors is set: FontFaceImpl::SetDescriptors)
          st.rejection = ["SyntaxError", fontDescriptorError(...failed).message];
          setFontFaceStatus(this, st, "error");
          return;
        }
        st.desc = desc;
        if (buffer) {
          // (Gecko reads the data at once: FontFaceImpl::InitializeSourceBuffer's DoLoad)
          setFontFaceStatus(this, st, "loading");
          setFontFaceStatus(this, st, isFontData(source) ? "loaded" : "error");
          return;
        }
        const src = parseFontDescriptor("src", source);
        if (src === null) {
          st.rejection = ["SyntaxError", "Invalid source url " + source];
          setFontFaceStatus(this, st, "error");
          return;
        }
        desc.src = src;
      }
      get status() { return fontFaceState(this, "status").status; }
      get loaded() { return fontFaceLoaded(this, fontFaceState(this, "loaded")); }
      load() {
        const st = fontFaceState(this, "load");
        // (a face made from data, or one already loading or done, is left as it is: FontFaceImpl::Load)
        if (st.source !== "buffer" && st.status === "unloaded") loadFontFace(this, st);
        return fontFaceLoaded(this, st);
      }
      get family() { return fontFaceState(this, "family").desc["font-family"] ?? ""; }
      set family(v) { setFontFaceDescriptor(this, "family", "font-family", v); }
      // font-variant is not supported (FontFaceImpl::GetVariant, SetVariant)
      get variant() { fontFaceState(this, "variant"); return "normal"; }
      set variant(v) { fontFaceState(this, "variant"); String(v); }
    }
    const setFontFaceDescriptor = (face, member, name, value) => {
      const st = fontFaceState(face, member);
      value = String(value);
      const text = parseFontDescriptor(name, value);
      if (text === null) throw new DOMException(`FontFace.${member} setter: ` + fontDescriptorError(name, value).message, "SyntaxError");
      st.desc[name] = text;
    };
    // the other descriptors' attributes, in FontFace.webidl's order after family; a missing one reads
    // as its default (FontFaceImpl::GetDesc)
    for (const [member, name] of FONT_FACE_DESCRIPTORS) {
      const fallback = member === "unicodeRange" ? "U+0-10FFFF" : member === "display" ? "auto" : "normal";
      objectDefineProperty(FontFace.prototype, member, {
        get: defineOwn(function () { return fontFaceState(this, member).desc[name] ?? fallback; }, "name", { value: "get " + member }),
        set: defineOwn(function (v) { setFontFaceDescriptor(this, member, name, v); }, "name", { value: "set " + member }),
        enumerable: true, configurable: true,
      });
    }
    defineOwn(FontFace.prototype, Symbol.toStringTag, { value: "FontFace", configurable: true });
    define(global, "FontFace", FontFace);
    const isFontFace = v => v !== null && typeof v === "object" && fontFaceStates.has(v);
    const facesOf = set => {
      let faces = fontSetFaces.get(set);
      if (faces === undefined) { faces = new Set(); fontSetFaces.set(set, faces); }
      return faces;
    };
    // (its members' receiver checks are guardInterface's: GUARDED_INTERFACES)
    class FontFaceSet extends global.EventTarget {
      constructor() {
        if (!fontSetMaking) throw new TypeError("Illegal constructor.");
        super();
        brand(this, FontFaceSet);
      }
      get ready() { return promiseResolve(this); }
      get status() { return "loaded"; }
      get size() { return facesOf(this).size; }
      check() { return true; }
      load() { return promiseResolve([]); }
      // setlike<FontFace>: the faces the page added, in the order added (FontFaceSet::Add, Delete,
      // Clear, Has). Gecko's add returns nothing (FontFaceSet.webidl), where the spec's returns the set.
      add(font) {
        if (!isFontFace(font)) throw new TypeError("FontFaceSet.add: Argument 1 does not implement interface FontFace.");
        facesOf(this).add(font);
      }
      has(font) {
        if (!isFontFace(font)) throw new TypeError("FontFaceSet.has: Argument 1 does not implement interface FontFace.");
        return facesOf(this).has(font);
      }
      delete(font) {
        if (!isFontFace(font)) throw new TypeError("FontFaceSet.delete: Argument 1 does not implement interface FontFace.");
        return facesOf(this).delete(font);
      }
      clear() { facesOf(this).clear(); }
      forEach(callback, thisArg = undefined) {
        if (typeof callback !== "function") throw new TypeError("FontFaceSet.forEach: Argument 1 is not callable.");
        for (const face of [...facesOf(this)]) reflectApply(callback, thisArg, [face, face, this]);
      }
      entries() { return facesOf(this).entries(); }
      values() { return facesOf(this).values(); }
    }
    // (keys and @@iterator are values, one function: Web IDL's setlike)
    defineOwn(FontFaceSet.prototype, "keys", { value: FontFaceSet.prototype.values, writable: true, configurable: true });
    defineOwn(FontFaceSet.prototype, Symbol.iterator, { value: FontFaceSet.prototype.values, writable: true, configurable: true });
    global.__mrt.defineEventHandlers(FontFaceSet.prototype, ["onloading", "onloadingdone", "onloadingerror"]);
    defineOwn(FontFaceSet.prototype, Symbol.toStringTag, { value: "FontFaceSet", configurable: true });
    define(global, "FontFaceSet", FontFaceSet);
    getter(Document.prototype, "fonts", function () {
      let set = fontSets.get(this);
      if (set === undefined) {
        fontSetMaking = true;
        try { set = new FontFaceSet(); } finally { fontSetMaking = false; }
        fontSets.set(this, set);
        fontSetDocuments.set(set, this);
      }
      return set;
    });
  }
  if (!isWorker) define(Document.prototype, "hasStorageAccess", () => promiseResolve(true));
  if (!isWorker) define(Document.prototype, "execCommand", () => false);
  // The document's Selection (Gecko's Selection.webidl): the bridge tab's, as the owner's input
  // left it (realsite --interactive: each event brings the tab's type, text, anchor and focus); with
  // no input, nothing selected ("None"). Its range is a live Range from the anchor to the focus,
  // and toString() is the tab's text. What the page does to it stays here: the tab's selection
  // does not follow (GAPS B152).
  // (native_selection.h, task 5bd41: a registry interface, named here where the class was; the
  // window's object made now)
  const newSelection = global.__mrtNewSelection;
  delete global.__mrtNewSelection;
  if (!isWorker) global.__mrt.nativeInterface("Selection");
  const selection = isWorker ? null : newSelection();
  if (!isWorker) define(Document.prototype, "getSelection", function getSelection() { return this === global.document ? selection : null; });
  if (!isWorker) define(global, "getSelection", function getSelection() { return selection; });

  // EventTarget can be constructed and extended, as in Firefox; the object is registered for the
  // receiver checks (a class extending EventTarget gets here through super())
  {
    const proto = EventTarget.prototype;
    const ET = function EventTarget() {
      if (!new.target) throw new TypeError("EventTarget constructor: 'new' is required");
      brand(this, ET);
    };
    ET.prototype = proto;
    define(proto, "constructor", ET);
    define(global, "EventTarget", ET);
    supersedeInterface(EventTarget, ET);
  }
  // The event records' adapters (prelude.js, over native_events.h)
  const events = global.__mrt.events;
  // The event interfaces are native (native_events.h, task c925a): their names go on the global
  // here, in this order (the global's key order); `eventInterfaces` keeps them by name for
  // createEvent and the runtime's own events (a page may delete the window's properties).
  const eventInterfaces = { __proto__: null, Event, CustomEvent };
  for (const name of ["UIEvent", "MouseEvent", "PointerEvent", "KeyboardEvent", "FocusEvent", "CompositionEvent", "MessageEvent", "CloseEvent",
    "ErrorEvent", "PopStateEvent", "StorageEvent", "ProgressEvent", "PageTransitionEvent", "HashChangeEvent", "AnimationEvent", "TransitionEvent",
    "WheelEvent", "DragEvent", "TouchEvent", "InputEvent", "SubmitEvent", "PromiseRejectionEvent", "TrackEvent", "AnimationPlaybackEvent",
    "ToggleEvent", "SecurityPolicyViolationEvent"]) {
    if (name === "TouchEvent" && !touchEnabled) continue;
    if (name === "DragEvent" && isWorker) continue;
    const C = eventInterfaces[name] = global.__mrt.nativeInterface(name);
    if (name === "TransitionEvent" || name === "AnimationEvent") global.__mrt.setAnimationEventPrototype(name, C.prototype);
  }
  // the other interfaces of createEvent's table (GAPS B140): TextEvent and BeforeUnloadEvent (no
  // constructor), DeviceOrientationEvent and DeviceMotionEvent (device.sensors.* are on in release)
  if (!isWorker) {
    for (const name of ["TextEvent", "BeforeUnloadEvent", "DeviceOrientationEvent", "DeviceMotionEvent"]) eventInterfaces[name] = global.__mrt.nativeInterface(name);
  }

  // window.postMessage and MessageChannel: delivered on a 0 ms timer (React's scheduler uses them)
  // window.postMessage is the C++ layer's __mrtPostMessage, which knows the calling window; here what
  // it then does (Window::PostMessageMoz): targetOrigin checked against this window when the message
  // is dispatched, the message cloned, a task of this window dispatching it with the caller's origin
  // and this window's view of the caller as its source
  if (!isWorker) define(global, "postMessage", global.__mrtPostMessage);
  // (`fromRuntime`: the caller is the runtime's own code, as when a listener is a bound postMessage:
  // the incumbent is then the listener's, the innermost of prelude.js's INCUMBENTS)
  const incumbents = share("incumbents", () => []);
  global.__mrt.postMessageFrom = (caller, message, options = "/", transfer = [], fromRuntime = false) => {
    if (fromRuntime && incumbents.length && incumbents[incumbents.length - 1]) caller = incumbents[incumbents.length - 1];
    let targetOrigin = typeof options === "string" ? options : (options && options.targetOrigin) || "/";
    const list = windowTransferList(options, transfer);
    const callerOrigin = caller.origin;
    if (targetOrigin === "/") targetOrigin = callerOrigin;
    else if (targetOrigin !== "*") {
      try { targetOrigin = new URL(targetOrigin).origin; } catch (e) { throw new DOMException("The string did not match the expected pattern.", "SyntaxError"); }
    }
    // the ports go with it to this window, on this thread
    const env = encodeMessage(message, list, "local");
    global.__mrt.queueTask(windowMessageTask(env, targetOrigin, callerOrigin, caller));
  };
  // The task that gives this window a message (`windowMessage`, the envelope) from `windowCaller`.
  // Its bindings are named so that a persistent checkpoint finds it and saves the task (task 355af),
  // and __mrt.windowMessageTask makes it again.
  const windowMessageTask = (windowMessage, targetOrigin, callerOrigin, windowCaller) => () => {
    if (targetOrigin === "*" || targetOrigin === global.origin) global.__mrt.receiveMessage(windowMessage, callerOrigin, windowCaller);
  };
  // (a message from a window of another origin of this runtime, task 64af4: its view's postMessage)
  global.__mrt.queueWindowMessage = (env, targetOrigin, callerOrigin, caller) =>
    global.__mrt.queueTask(windowMessageTask(env, targetOrigin, callerOrigin, caller));
  global.__mrt.windowMessageTask = (json, targetOrigin, callerOrigin, caller) => {
    const env = jsonParse(json);
    if (env === null || typeof env !== "object" || typeof targetOrigin !== "string" || typeof callerOrigin !== "string") {
      throw new TypeError("checkpoint window message");
    }
    return windowMessageTask(env, targetOrigin, callerOrigin, caller);
  };
  // window.postMessage's transfer list: (message, targetOrigin, transfer) or (message, {transfer})
  const windowTransferList = (options, transfer) =>
    typeof options === "string" ? transferList("Window.postMessage", transfer === undefined ? [] : transfer)
      : transferList("Window.postMessage", options && options.transfer !== undefined ? { transfer: options.transfer } : undefined);
  // ---- MessagePort and MessageChannel (GAPS B61, B82; Gecko's dom/messagechannel) ----
  //
  // A port has an id, unique in the process (the page's "p<N>", a worker's "<its tag>.<N>"), and the
  // id of its other end. Messages go by id: a port of this thread gets them in its queue; the other
  // end in another thread is reached through worker.rs, the page's thread being the hub: every port
  // that changes thread goes through it, so it knows where each one is (`portWhere`: a worker's id, or
  // "page"); a port it has not seen is still in the thread that made it, named by its id's prefix
  // (`workerOfTag`). As Gecko's port:
  // - it holds what comes to it until start() or setting onmessage (mMessageQueueEnabled), and then
  //   dispatches one message per task (PostMessageRunnable);
  // - a message is cloned when posted; the ports in its transfer list are sent with it
  //   (CloneAndDisentangle): the object is dead after that, and what it held goes with it, to a new
  //   port object made in the receiver's realm (TakeTransferredPortsAsSequence);
  // - close() ends both ends: nothing posted after it is delivered, what was queued still is.
  // A message for a port on its way to this thread (sent, not yet received) waits in `portPending`
  // until the port is made. Every window of the runtime is on the page's thread, so they share the
  // tables; each port's state keeps its own realm's functions. The frame driver routes ports that
  // cross runtime boundaries. Workers still take those messages through their runtime's page hub.
  const portStates = share("portStates", () => new WeakMap());
  const portRegistry = share("ports", () => new Map());
  const portPending = share("portPending", () => new Map());
  const portWhere = share("portWhere", () => new Map());
  const remotePorts = share("remotePorts", () => new Set());
  const workerOfTag = share("workerOfTag", () => new Map());
  // the page's: the worker port `id` is in, or undefined (it is here, or on its way here)
  const portWorker = id => {
    const where = portWhere.get(id);
    if (where !== undefined) return where === "page" ? undefined : where;
    const dot = id.indexOf(".");
    return dot < 0 ? undefined : workerOfTag.get(id.slice(0, dot));
  };
  // a worker's: the ids it sent out to the page; a message that comes for one goes back to the hub
  const portShippedOut = new Set();
  // a worker's way to the hub, set by the worker section (its `{port, m}` items)
  let portOut = null;
  // the page's way to a worker's thread (worker.rs's Post)
  const postToWorker = (workerId, item) => __mrtWorker(1, workerId, jsonStringify(item), clockNow());
  // (made here, so a persistent checkpoint's loader finds the property to set: task 5da5c)
  if (!Object.prototype.hasOwnProperty.call(shared, "nextPortId")) shared.nextPortId = 0;
  // (realsite's: when the load event ran, null before; defined here so a checkpoint's loader finds
  // it, task 64af4)
  if (!isWorker && !Object.prototype.hasOwnProperty.call(shared, "loadedAt")) shared.loadedAt = null;
  // (and the next worker's tag: task 355af)
  if (!Object.prototype.hasOwnProperty.call(shared, "nextWorkerTag")) shared.nextWorkerTag = 0;
  const portScope = env.portScope || "";
  let portPrefix = isWorker ? null : portScope + "p";
  const newPortId = () => {
    if (isWorker) return portPrefix + "." + (shared.nextPortId = (shared.nextPortId || 0) + 1);
    return portPrefix + (shared.nextPortId = (shared.nextPortId || 0) + 1);
  };
  const isPort = v => v !== null && typeof v === "object" && portStates.has(v);
  const livePort = id => { const st = portRegistry.get(id); return st && !st.shipped ? st : null; };
  // the ports an envelope ({d, t}) carries, also inside the messages those ports held
  const forEachCarriedPort = (env, fn) => {
    for (const rec of (env && env.t) || []) {
      fn(rec.id, rec.other);
      for (const held of rec.held) forEachCarriedPort(held, fn);
    }
  };

  const MessagePort = function MessagePort() { throw new TypeError("Illegal constructor."); };
  objectSetPrototypeOf(MessagePort.prototype, EventTarget.prototype);
  // a port object of this realm for state `portSt` (its id and its other end's), registered. (The
  // names portSt and madePort are the persistent checkpoint's: its rules name the bindings the port's
  // closures keep, task 5da5c.)
  const makePort = portSt => {
    const madePort = brand(objectCreate(MessagePort.prototype));
    objectAssign(portSt, { port: madePort, messages: portSt.messages || [], enabled: false, running: false, shipped: false, closed: false,
                        queueTask: fn => global.__mrt.queueTask(fn), queueAt: (fn, at) => global.__mrt.queueAt(fn, at),
                        deliver: msg => deliverPortMessage(madePort, msg) });
    portStates.set(madePort, portSt);
    portRegistry.set(portSt.id, portSt);
    remotePorts.delete(portSt.id);
    // what came for it before it was here
    const waiting = portPending.get(portSt.id);
    if (waiting) { portPending.delete(portSt.id); for (const msg of waiting) enqueuePort(portSt, msg); }
    portShippedOut.delete(portSt.id);
    if (!isWorker) portWhere.set(portSt.id, "page");
    return madePort;
  };
  // the ports of a received envelope, made in this realm
  const receivePorts = env => ((env && env.t) || []).map(rec => makePort({ id: rec.id, other: rec.other, messages: rec.held.slice() }));
  // MessagePort::Dispatch: one message a task, once enabled
  const dispatchPort = portSt => {
    if (!portSt.enabled || portSt.running || portSt.shipped || portSt.messages.length === 0) return;
    portSt.running = true;
    portSt.queueTask(() => {
      portSt.running = false;
      if (portSt.shipped || portSt.messages.length === 0) return;
      portSt.deliver(portSt.messages.shift());
      dispatchPort(portSt);
    });
  };
  // a message or a close ({c}) for a port of this thread; one for a port sent on meanwhile follows it
  const enqueuePort = (st, msg) => {
    if (st.shipped) { routePort(st.id, msg, true, clockNow()); return; }
    if (msg.c) { st.closed = true; return; }
    if (st.closed) return;
    st.messages.push(msg);
    dispatchPort(st);
  };
  // The task that puts a message from another thread (`portMessage`) in port `portSt`'s queue. Its
  // bindings are named so that a persistent checkpoint saves it (task 355af: portMessageTask).
  const portArrival = (portSt, portMessage) => () => enqueuePort(portSt, portMessage);
  // the page sends an envelope to a worker: the ports it carries are that worker's now, and what
  // waited here for them follows
  const portsToWorker = (workerId, env) => forEachCarriedPort(env, id => {
    portWhere.set(id, workerId);
    const waiting = portPending.get(id);
    if (waiting) { portPending.delete(id); for (const msg of waiting) postToWorker(workerId, { port: id, m: msg }); }
  });
  // a worker sends an envelope out: the same, through the hub
  const portsOut = env => forEachCarriedPort(env, id => {
    portShippedOut.add(id);
    const waiting = portPending.get(id);
    if (waiting) { portPending.delete(id); for (const msg of waiting) portOut(id, msg); }
  });
  // the page receives an envelope (from a worker, or from a window or port of its own): its ports
  // are on their way here
  const portsArrived = env => forEachCarriedPort(env, id => portWhere.set(id, "page"));
  const portsSentToRuntime = env => forEachCarriedPort(env, id => {
    remotePorts.add(id);
    portWhere.set(id, "page");
    const waiting = portPending.get(id);
    if (waiting) {
      portPending.delete(id);
      for (const msg of waiting) routePort(id, msg, false, clockNow());
    }
  });
  const portsFromRuntime = env => forEachCarriedPort(env, (id, other) => {
    remotePorts.delete(id);
    remotePorts.add(other);
    portWhere.set(id, "page");
  });
  // A message for a port of this runtime from its other end in another runtime (the driver's
  // framePort, as it handed it over): its bindings are named so that a persistent checkpoint saves
  // the task (task 64af4: framePortTask).
  const framePortArrival = framePort => () => {
    portsFromRuntime(framePort.message);
    routePort(framePort.id, framePort.message, false, framePort.time, true);
  };
  // A message for port `id` from this thread (`incoming`: one that came here from another thread,
  // at `at`): to the port if it is here, else to the worker that has it (the page) or to the hub (a
  // worker); one for a port on its way here waits for it.
  function routePort(id, msg, incoming, at, fromRuntime = false) {
    const st = livePort(id);
    if (st) {
      if (incoming) st.queueAt(portArrival(st, msg), at);
      else enqueuePort(st, msg);
      return;
    }
    if (!isWorker) {
      const workerId = portWorker(id);
      if (workerId !== undefined) {
        portsToWorker(workerId, msg);
        postToWorker(workerId, { port: id, m: msg });
        return;
      }
      if (!fromRuntime && remotePorts.has(id)) {
        bridge("framePort", { id, message: msg, time: at ?? clockNow() });
        portsSentToRuntime(msg);
        return;
      }
    } else if (!incoming) {
      portsOut(msg);
      portOut(id, msg);
      return;
    } else if (portShippedOut.has(id)) {
      // back to the hub in a task of its own: what a worker hands over while it takes a message
      // (worker.rs's Post) waits for its next task
      global.__mrt.queueAt(() => { portsOut(msg); portOut(id, msg); }, at);
      return;
    }
    if (!isWorker) portsArrived(msg);
    let waiting = portPending.get(id);
    if (!waiting) portPending.set(id, (waiting = []));
    waiting.push(msg);
  }
  // where a message to port `id` goes from here: "local" (this thread), "out" (a worker's, to the
  // hub) or the id of the worker that has it (the page's)
  const portDestination = id => {
    if (livePort(id)) return "local";
    if (isWorker) return "out";
    const workerId = portWorker(id);
    return workerId === undefined ? "local" : workerId;
  };
  const portState = (port, member) => {
    const st = isPort(port) ? portStates.get(port) : undefined;
    if (!st) throw new TypeError(`'${member}' called on an object that does not implement interface MessagePort.`);
    return st;
  };

  // (message, transfer) or (message, {transfer}): the transfer list (GAPS B82). Its ArrayBuffers are
  // detached once the message is encoded (their bytes go in it), its ports sent with it; a duplicate
  // fails first, then anything else that cannot be transferred.
  // Intrinsic brand checks work across window realms and cannot be forged with toStringTag.
  const bufferByteLength = objectGetOwnPropertyDescriptor(ArrayBuffer.prototype, "byteLength").get;
  const transferBuffer = ArrayBuffer.prototype.transfer;
  const isTransferBuffer = value => {
    try { bufferByteLength.call(value); return true; } catch (_) { return false; }
  };
  const transferList = (what, arg) => {
    if (arg === undefined || arg === null) return [];
    if (typeof arg !== "object" && typeof arg !== "function") throw new TypeError(`${what}: Argument 2 is not valid for any of the 2-argument overloads.`);
    const list = typeof arg[Symbol.iterator] === "function" ? arg : arg.transfer;
    if (list === undefined) return [];
    if (typeof list !== "object" || typeof list[Symbol.iterator] !== "function") throw new TypeError(`${what}: Argument 2 can't be converted to a sequence.`);
    const items = arrayFrom(list);
    for (let i = 0; i < items.length; i++) {
      if (items.indexOf(items[i]) !== i) throw new DOMException("duplicate transferable for structured clone", "DataCloneError");
      if (!isTransferBuffer(items[i]) && !isPort(items[i])) throw new DOMException("The object could not be cloned.", "DataCloneError");
    }
    return items;
  };
  // The structured clone of a message with its transfer list (StructuredCloneHolder::Write): an
  // envelope {d, t}, `d` clone_codec.js's encoding, `t` a record per port sent ({id, other, held}).
  // `to` is where it goes (portDestination). A port sent or closed before cannot be (CanBeCloned);
  // one in the message and not in the list cannot be cloned. Gecko names the object it cannot clone
  // (JS_WriteStructuredClone's "X object could not be cloned.").
  const encodeMessage = (message, transfer, to) => {
    const ports = transfer.filter(isPort);
    for (const port of ports) {
      const st = portStates.get(port);
      if (st.shipped || st.closed) throw new DOMException("invalid transferable array for structured clone", "DataCloneError");
    }
    let failed;
    let data;
    const options = objectAssign({}, cloneOptions, { onFail: v => { failed = v; }, transferIndex: v => ports.indexOf(v) });
    try { data = CODEC.encode(message, options); } catch (e) {
      if (e !== CLONE_FAIL) throw e;
      // a symbol is not an object (JSMSG_SC_UNSUPPORTED_TYPE)
      if (typeof failed === "symbol") throw new DOMException("unsupported type for structured data", "DataCloneError");
      // its interface's name (a node's prototype has no toStringTag of its own here)
      const ctor = failed !== null && typeof failed === "object" && objectGetPrototypeOf(failed) && objectGetPrototypeOf(failed).constructor;
      const name = typeof failed === "function" ? "Function" : typeof ctor === "function" && ctor.name ? ctor.name : Object.prototype.toString.call(failed).slice(8, -1);
      throw new DOMException(`${name} object could not be cloned.`, "DataCloneError");
    }
    for (const buffer of transfer) if (isTransferBuffer(buffer)) transferBuffer.call(buffer);
    const env = { d: data, t: ports.map(port => {
      const st = portStates.get(port);
      st.shipped = true;
      return { id: st.id, other: st.other, held: st.messages.splice(0) };
    }) };
    if (to === "out") portsOut(env);
    else if (to !== "local") portsToWorker(to, env);
    return env;
  };
  // an envelope's value and ports, made in this realm; throws when it cannot be decoded
  const decodeEnvelope = env => {
    const ports = receivePorts(env);
    return { value: CODEC.decode(env.d, global, ports), ports: objectFreeze(ports) };
  };
  // a message from the other side, dispatched at `target` (MessageEventRunnable::DispatchDOMEvent,
  // PostMessageRunnable::DispatchMessage): a messageerror when it cannot be decoded
  const dispatchMessage = (target, env) => {
    let m;
    try { m = decodeEnvelope(env); } catch (e) {
      target.dispatchEvent(trustEvent(new MessageEvent("messageerror")));
      return;
    }
    target.dispatchEvent(trustEvent(new MessageEvent("message", { data: m.value, ports: m.ports })));
  };
  const deliverPortMessage = (port, msg) => dispatchMessage(port, msg);

  for (const [key, desc] of objectEntries(objectGetOwnPropertyDescriptors({
    // MessagePort::PostMessage: the port itself may not be in the list; cloned now, then dropped if
    // this port is no longer entangled
    postMessage(message) {
      const st = portState(this, "postMessage");
      if (arguments.length < 1) throw new TypeError("MessagePort.postMessage: At least 1 argument required, but only 0 passed");
      const transfer = transferList("MessagePort.postMessage", arguments[1]);
      if (transfer.includes(this)) throw new DOMException("The object could not be cloned.", "DataCloneError");
      const env = encodeMessage(message, transfer, st.shipped || st.closed ? "local" : portDestination(st.other));
      if (st.shipped || st.closed) return;
      routePort(st.other, env, false);
    },
    start() {
      const st = portState(this, "start");
      if (st.enabled) return;
      st.enabled = true;
      dispatchPort(st);
    },
    close() {
      const st = portState(this, "close");
      if (st.shipped || st.closed) return;
      st.closed = true;
      routePort(st.other, { c: 1 }, false);
    },
  }))) defineOwn(MessagePort.prototype, key, { ...desc, enumerable: true });
  global.__mrt.defineEventHandlers(MessagePort.prototype, ["onmessage", "onmessageerror"]);
  {
    // MessagePort::SetOnmessage: setting onmessage starts the port
    const desc = objectGetOwnPropertyDescriptor(MessagePort.prototype, "onmessage");
    defineOwn(MessagePort.prototype, "onmessage", { ...desc, set(v) { desc.set.call(this, v); MessagePort.prototype.start.call(this); } });
  }
  // a pair of ports of this realm, entangled
  const portPair = () => {
    const a = newPortId(), b = newPortId();
    return [makePort({ id: a, other: b }), makePort({ id: b, other: a })];
  };
  const channelPorts = new WeakMap();
  const MessageChannel = function MessageChannel() {
    if (!new.target) throw new TypeError("MessageChannel constructor: 'new' is required");
    channelPorts.set(this, portPair());
  };
  for (const [i, name] of [[0, "port1"], [1, "port2"]]) {
    defineOwn(MessageChannel.prototype, name, {
      get() {
        const ports = this !== null && typeof this === "object" ? channelPorts.get(this) : undefined;
        if (!ports) throw new TypeError(`'get ${name}' called on an object that does not implement interface MessageChannel.`);
        return ports[i];
      },
      configurable: true, enumerable: true,
    });
  }
  // A persistent checkpoint's ports and channels (task 5da5c, src/checkpoint): for the writer, a
  // port's state ([id, its other end's id, its queued messages as JSON, enabled, a delivery task
  // queued, shipped, closed, the state object]; null for anything that is no port), the live ports, a channel's two
  // ports (null for anything that is no channel of this window's), and why the ports cannot be saved
  // (a message waiting for a port on its way, a port of another runtime or of a worker; null when
  // none); for the loader, a port made again with its state (one that was shipped is dead and not
  // registered), its delivery resumed, and a channel's ports. Run no page code.
  // (task 355af) the Worker hooks of a persistent checkpoint, which the workers piece sets when it is
  // made: a Worker's state, and a Worker made again (bridge.js's workers piece, attachWorker)
  // (an object: the piece is a function of its own, given the top level's names)
  const workerHooks = { state: null, make: null, itemTask: null, sharedState: null, makeShared: null, attachShared: null, nestedList: null,
    restoreNested: null };
  objectAssign(global.__mrt, {
    workerState: v => (workerHooks.state ? workerHooks.state(v) : null),
    makeWorker: (id, terminated, portTag) => workerHooks.make(id, terminated, portTag),
    workerItemTask: (w, json) => workerHooks.itemTask(w, json),
    nestedWorkers: () => (workerHooks.nestedList ? workerHooks.nestedList() : []),
    restoreNested: (tag, id, parent, ended) => workerHooks.restoreNested(tag, id, parent, ended),
    sharedWorkerState: v => (workerHooks.sharedState ? workerHooks.sharedState(v) : null),
    makeSharedWorker: () => workerHooks.makeShared(),
    attachSharedWorker: (v, port, key, id, type, credentials, portTag) => workerHooks.attachShared(v, port, key, id, type, credentials, portTag),
  });
  objectAssign(global.__mrt, {
    portState(v) {
      const st = isPort(v) ? portStates.get(v) : undefined;
      return st ? [st.id, st.other, jsonStringify(st.messages), st.enabled, st.running, st.shipped, st.closed, st] : null;
    },
    livePorts: () => arrayFrom(portRegistry.values(), st => st.port),
    channelState: v => (v !== null && typeof v === "object" && channelPorts.get(v)) || null,
    portsBusy() {
      if (portPending.size) return "message for a port on its way";
      // (task 355af) a port in a worker is saved, with where it is: portRoutes
      for (const where of portWhere.values()) if (where !== "page" && !shared.workers.has(where)) return "port of a worker that ended";
      return null;
    },
    // (task 355af) where the ports are, as the page's hub knows (portWhere: [id, "page" or a worker's
    // id]), and the ports a worker sent out to the hub (portShippedOut); for the loader, each set again
    portRoutes: () => arrayFrom(portWhere.entries()),
    // (task 64af4) the ports whose other end is in another runtime, by id; for the loader, each set
    // again, and a message for such a port the driver handed over, made again
    remotePortIds: () => arrayFrom(remotePorts),
    setRemotePort: id => { remotePorts.add(String(id)); },
    framePortTask(json) {
      const m = jsonParse(json);
      if (m === null || typeof m !== "object" || typeof m.id !== "string" || m.message === null || typeof m.message !== "object") {
        throw new TypeError("checkpoint port message");
      }
      return framePortArrival(m);
    },
    portsShippedOut: () => arrayFrom(portShippedOut),
    setPortRoute(id, where) {
      if (typeof id !== "string" || (where !== "page" && !(typeof where === "number" && where >= 0))) throw new TypeError("checkpoint port route");
      portWhere.set(id, where);
    },
    portMessageTask(v, json) {
      const st = isPort(v) ? portStates.get(v) : undefined;
      const msg = jsonParse(json);
      if (!st || msg === null || typeof msg !== "object") throw new TypeError("checkpoint port message");
      return portArrival(st, msg);
    },
    setPortShippedOut(id) {
      if (typeof id !== "string" || !isWorker) throw new TypeError("checkpoint port route");
      portShippedOut.add(id);
    },
    makePort(id, other, messages, enabled, shipped, closed) {
      if (typeof id !== "string" || typeof other !== "string" || (!shipped && portRegistry.has(id))) throw new TypeError("checkpoint port");
      const queued = jsonParse(messages);
      if (!arrayIsArray(queued)) throw new TypeError("checkpoint port");
      if (shipped) {
        // (its id now names the port it went to, which is saved apart)
        const madePort = brand(objectCreate(MessagePort.prototype));
        portStates.set(madePort, { id, other, port: madePort, messages: [], enabled, running: false, shipped: true, closed,
          queueTask: fn => global.__mrt.queueTask(fn), queueAt: (fn, at) => global.__mrt.queueAt(fn, at),
          deliver: msg => deliverPortMessage(madePort, msg) });
        return madePort;
      }
      const port = makePort({ id, other, messages: queued });
      const st = portStates.get(port);
      st.closed = closed;
      st.enabled = enabled;
      return port;
    },
    // (after the saved timers are queued again: a started port with messages queued had its delivery
    // task queued, which is queued again now)
    resumePort(v) {
      const st = isPort(v) ? portStates.get(v) : undefined;
      if (st) dispatchPort(st);
    },
    makeChannel(channel, port1, port2) {
      if (channel === null || typeof channel !== "object" || channelPorts.has(channel) || !isPort(port1) || !isPort(port2)) {
        throw new TypeError("checkpoint channel");
      }
      channelPorts.set(channel, [port1, port2]);
    },
  });
  defineOwn(MessagePort.prototype, Symbol.toStringTag, { value: "MessagePort", configurable: true });
  defineOwn(MessageChannel.prototype, Symbol.toStringTag, { value: "MessageChannel", configurable: true });
  define(global, "MessagePort", MessagePort);
  define(global, "MessageChannel", MessageChannel);
  // BroadcastChannel: no messages cross windows yet, but it is an EventTarget, as Gecko's
  // BroadcastChannel.webidl has it, so EventTarget's receiver checks accept its listeners (B336:
  // Facebook's QPL logger listens on one and its page stopped building when that threw)
  class BroadcastChannel extends EventTarget { constructor(name) { super(); brand(this, BroadcastChannel); this.name = name; } postMessage() {} close() {} }
  define(global, "BroadcastChannel", BroadcastChannel);

  // media queries against the layout viewport (layoutSize), a light theme, a mouse
  function evalMedia(q) {
    const { width, height } = layoutSize();
    q = String(q).toLowerCase().trim();
    if (!q || q === "all" || q === "screen") return true;
    return q.split(",").some(part => part.trim().split(/\s+and\s+/).every(t => {
      t = t.trim().replace(/^only\s+/, "");
      if (t === "screen" || t === "all") return true;
      if (t === "print") return false;
      let not = false;
      if (t.startsWith("not ")) { not = true; t = t.slice(4).trim(); }
      const m = /^\(\s*([a-z-]+)\s*(?::\s*([^)]+))?\)$/.exec(t);
      if (!m) return not;
      const [, f, v = ""] = m;
      const px = s => { const n = parseFloat(s); return /em$/.test(s) ? n * 16 : n; };
      let r;
      switch (f) {
        case "min-width": r = width >= px(v); break;
        case "max-width": r = width <= px(v); break;
        case "min-height": r = height >= px(v); break;
        case "max-height": r = height <= px(v); break;
        // portrait when the height is at least the width (Gecko's nsMediaFeatures GetOrientation)
        case "orientation": r = v.trim() === (height >= width ? "portrait" : "landscape"); break;
        case "prefers-color-scheme": r = v.trim() === "light"; break;
        case "prefers-reduced-motion": r = v.trim() === "no-preference"; break;
        case "hover": r = v.trim() === "hover"; break;
        case "any-hover": r = v.trim() === "hover"; break;
        case "pointer": case "any-pointer": r = v.trim() === "fine"; break;
        case "min-resolution": case "-webkit-min-device-pixel-ratio": case "min--moz-device-pixel-ratio": r = parseFloat(v) <= 1; break;
        case "display-mode": r = v.trim() === "browser"; break;
        // the page's scripts run (Gecko_MediaFeatures_Scripting), as in Stylo's (vendor/stylo)
        case "scripting": r = v === "" || v.trim() === "enabled"; break;
        default: r = false;
      }
      return not ? !r : r;
    }));
  }
  // MediaQueryList (Gecko's layout/style/MediaQueryList.cpp), reduced: an EventTarget whose
  // `matches` evaluates its query at each read, as Gecko's after a flush; no change event is fired.
  // addListener and removeListener are the "change" listener's (MediaQueryList::AddListener). Its
  // query is in mediaQueryStates, which a checkpoint saves (task cdad1; it was a plain object with
  // new functions per call).
  const mediaQueryStates = new WeakMap();
  const mediaQueryOf = (o, member) => {
    const st = o !== null && typeof o === "object" ? mediaQueryStates.get(o) : undefined;
    if (!st) throw new TypeError(`'${member}' called on an object that does not implement interface MediaQueryList.`);
    return st;
  };
  let mediaQueryMaking = false;
  const eventTargetProto = global.EventTarget.prototype;
  class MediaQueryList extends global.EventTarget {
    constructor() {
      if (!mediaQueryMaking) throw new TypeError("Illegal constructor.");
      super();
      brand(this, MediaQueryList);
    }
    get media() { return mediaQueryOf(this, "get media").media; }
    get matches() { return evalMedia(mediaQueryOf(this, "get matches").media); }
    addListener(callback) {
      mediaQueryOf(this, "addListener");
      if (callback !== null && callback !== undefined) reflectApply(eventTargetProto.addEventListener, this, ["change", callback]);
    }
    removeListener(callback) {
      mediaQueryOf(this, "removeListener");
      if (callback !== null && callback !== undefined) reflectApply(eventTargetProto.removeEventListener, this, ["change", callback]);
    }
  }
  global.__mrt.defineEventHandlers(MediaQueryList.prototype, ["onchange"]);
  defineOwn(MediaQueryList.prototype, Symbol.toStringTag, { value: "MediaQueryList", configurable: true });
  define(global, "MediaQueryList", MediaQueryList);
  define(global, "matchMedia", { matchMedia(q) {
    if (arguments.length < 1) throw new TypeError("Window.matchMedia: At least 1 argument required, but only 0 passed");
    mediaQueryMaking = true;
    let mql;
    try { mql = new MediaQueryList(); } finally { mediaQueryMaking = false; }
    mediaQueryStates.set(mql, { media: String(q) });
    return mql;
  } }.matchMedia);
  // ---- form constraint validation (dom/html/ConstraintValidation.cpp), reduced ----
  //
  // A custom error (setCustomValidity) and `required` with an empty value; the type, pattern,
  // length, range and step checks are not made (GAPS B27). willValidate and valueMissing are the
  // arena's (mrt-dom forms.rs, which :valid and :invalid match from), worked out from the attributes,
  // the tree and the state bits this file writes with setFormState whenever it changes a control's
  // value, checkedness, custom error or option selectedness (FORM_*, as in forms.rs).
  const FORM_VALUE_DIRTY = 1, FORM_VALUE_EMPTY = 2, FORM_CHECKED_SET = 4, FORM_CHECKED = 8, FORM_CUSTOM_ERROR = 16,
    FORM_SELECTED_SET = 32, FORM_SELECTED = 64, FORM_SELECT_NONE = 128, FORM_DEFAULT_PICK = 256, FORM_INDETERMINATE = 512;
  const formStateOf = global.__mrtFormState, setFormState = global.__mrtSetFormState;
  // a dirty value: set, and whether it is empty
  const setDirtyValue = (el, v) => setFormState(el, FORM_VALUE_DIRTY | FORM_VALUE_EMPTY, FORM_VALUE_DIRTY | (v === "" ? FORM_VALUE_EMPTY : 0));
  // ValidityState is the C++ layer's (native_html.h, task bd9f6): over the form state above; its name
  // goes on the global here, where the global's key order has it, and __mrtValidity(el) makes one
  const nativeValidity = global.__mrtValidity;
  if (!isWorker) {
    delete global.__mrtValidity;
    global.__mrt.nativeInterface("ValidityState");
  }
  const customValidity = share("customValidity", () => new WeakMap());
  const typeOf = el => (el.getAttribute("type") || "").toLowerCase();
  // each resettable control's reset algorithm (HTML #concept-form-reset-control; Gecko's Reset() of
  // HTMLInputElement, HTMLTextAreaElement and HTMLSelectElement), by local name, filled in where
  // the control's state is kept: its dirty value and checkedness dropped, so its value, checkedness
  // and selectedness are its defaults again
  const controlResets = { __proto__: null };
  // IsBarredFromConstraintValidation and willValidate (Dom::will_validate)
  const willValidate = el => (formStateOf(el) & (1 << 16)) !== 0;
  // IsValueMissing (Dom::value_missing)
  const valueMissing = el => (formStateOf(el) & (1 << 17)) !== 0;
  // HTMLTextAreaElement's value (Gecko's TextControlState): its default value is its text; its value
  // is the default value until script sets one (the dirty flag), line breaks normalized to LF
  if (!isWorker) {
    // (native stand-ins over the piece "forms-textarea": native_html.h, task bd9f6)
    const LZ = (proto, name, kind, length = 0) => lazyMember(proto, name, kind, length, LAZY_TEXTAREA);
    const textareaValues = new WeakMap();
    const normalizeLines = v => v.replace(/\r\n?/g, "\n");
    LZ(HTMLTextAreaElement.prototype, "defaultValue", "accessor");
    LZ(HTMLTextAreaElement.prototype, "value", "accessor");
    LZ(HTMLTextAreaElement.prototype, "textLength", "getter");
    lazyPieces[LAZY_TEXTAREA] = () => {
      // @PIECE forms-textarea
      const def = lazyDef, defM = lazyDefM;
      def("HTMLTextAreaElement", "defaultValue", function () { return this.textContent; }, ceReactions(function (v) { this.textContent = v === null ? "" : String(v); }));
      def("HTMLTextAreaElement", "value", function () {
            return textareaValues.has(this) ? textareaValues.get(this) : normalizeLines(this.textContent);
          }, function (v) {
            const old = this.value;
            textareaValues.set(this, normalizeLines(v === null ? "" : String(v)));
            setDirtyValue(this, textareaValues.get(this));
            textValueSet(this, old);
          });
      def("HTMLTextAreaElement", "textLength", function () { return this.value.length; });
      // @END forms-textarea
    };
    controlResets.textarea = el => {
      const old = el.value;
      textareaValues.delete(el);
      setFormState(el, FORM_VALUE_DIRTY | FORM_VALUE_EMPTY, 0);
      textValueSet(el, old);
    };
  }
  // A text control's selection (B214: Instagram's search box calls select() as it opens, and the
  // TypeError took the whole search bar away): Gecko's TextControlState with its selection cached,
  // as for a control with no editor yet. The start and end are capped at the value's length, a start
  // after the end becomes the end, and a direction other than "backward" is "forward". A change
  // queues a select event and, once until it fires, a selectionchange event at the control, both
  // bubbling. Setting a different value puts the caret at its end. The selection stays in the
  // runtime: the tab's copy does not show it and the owner's caret does not come back (GAPS B152).
  const textSelections = new WeakMap(), selectionChangePending = new WeakSet();
  const INPUT_TYPES = new Set(["hidden", "text", "search", "tel", "url", "email", "password", "date", "month", "week", "time",
    "datetime-local", "number", "range", "color", "checkbox", "radio", "file", "submit", "image", "reset", "button"]);
  const inputType = el => (INPUT_TYPES.has(typeOf(el)) ? typeOf(el) : "text");
  // HTMLInputElement::SupportsTextSelection; select() works on the wider IsSingleLineTextControl
  const SELECTION_TYPES = new Set(["text", "search", "url", "tel", "password"]);
  const SINGLE_LINE_TYPES = new Set([...SELECTION_TYPES, "email", "number", "month", "week"]);
  const hasTextSelection = el => el.localName === "textarea" || SELECTION_TYPES.has(inputType(el));
  // (an email or number input has a selection too, which select() makes, but does not show it)
  const keepsTextSelection = el => el.localName === "textarea" || SINGLE_LINE_TYPES.has(inputType(el));
  const textSelection = el => {
    const length = el.value.length, s = textSelections.get(el) || { start: 0, end: 0, backward: false };
    return { start: mathMin(s.start, length), end: mathMin(s.end, length), backward: s.backward };
  };
  const fireTextSelectionEvent = (el, type) =>
    el.dispatchEvent(trustEvent(new Event(type, { bubbles: true })));
  // (task 3c5e4: a maker whose scope capture.js savedTask knows, kind "selectionchange")
  const selectionChangeTask = selectionTaskElement => () => {
    selectionChangePending.delete(selectionTaskElement);
    fireTextSelectionEvent(selectionTaskElement, "selectionchange");
  };
  const queueSelectionChange = el => {
    if (selectionChangePending.has(el)) return;
    selectionChangePending.add(el);
    global.__mrt.queueTask(selectionChangeTask(el));
  };
  const setTextSelection = (el, start, end, direction) => {
    const length = el.value.length;
    end = mathMin(end, length);
    start = mathMin(start, end);
    const old = textSelection(el), backward = direction === "backward";
    if (old.start === start && old.end === end && old.backward === backward) return;
    textSelections.set(el, { start, end, backward });
    global.__mrt.queueTask(eventTask(el, "select", { bubbles: true }, "Event"));
    queueSelectionChange(el);
  };
  // the value setter's (ValueSetterOption::MoveCursorToEndIfValueChanged): a caret that moves
  // queues a selectionchange, not a select
  function textValueSet(el, old) {
    const value = el.value;
    if (value === old || !keepsTextSelection(el)) return;
    const s = textSelection(el);
    textSelections.set(el, { start: value.length, end: value.length, backward: false });
    if (s.start !== value.length || s.end !== value.length || s.backward) queueSelectionChange(el);
  }
  // WebIDL unsigned long
  const toUint32 = v => Number(v) >>> 0;
  const invalidState = () => new DOMException("An attempt was made to use an object that is not, or is no longer, usable", "InvalidStateError");
  // (native stand-ins over the piece "forms-selection": native_html.h, task bd9f6)
  if (!isWorker) for (const proto of [HTMLInputElement.prototype, HTMLTextAreaElement.prototype]) {
    const LZ = (proto, name, kind, length = 0) => lazyMember(proto, name, kind, length, LAZY_SELECTION);
    LZ(proto, "selectionStart", "accessor");
    LZ(proto, "selectionEnd", "accessor");
    LZ(proto, "selectionDirection", "accessor");
    LZ(proto, "setSelectionRange", "method", 3);
    // HTMLInputElement::Select and HTMLTextAreaElement::Select: a focusable control takes the focus
    // without scrolling, then all its text is selected (an input that is not a single-line text
    // control does nothing)
    LZ(proto, "select", "method", 0);
  }
  if (!isWorker) lazyPieces[LAZY_SELECTION] = () => {
    // @PIECE forms-selection
    const def = lazyDef, defM = lazyDefM;
    for (const iface of ["HTMLInputElement", "HTMLTextAreaElement"]) {
      def(iface, "selectionStart", function () { return hasTextSelection(this) ? textSelection(this).start : null; }, function (v) {
            if (!hasTextSelection(this)) throw invalidState();
            const s = textSelection(this), start = v === null ? 0 : toUint32(v);
            setTextSelection(this, start, mathMax(start, s.end), s.backward ? "backward" : "forward");
          });
      def(iface, "selectionEnd", function () { return hasTextSelection(this) ? textSelection(this).end : null; }, function (v) {
            if (!hasTextSelection(this)) throw invalidState();
            const s = textSelection(this);
            setTextSelection(this, s.start, v === null ? 0 : toUint32(v), s.backward ? "backward" : "forward");
          });
      def(iface, "selectionDirection", function () {
            if (!hasTextSelection(this)) return null;
            return textSelection(this).backward ? "backward" : "forward";
          }, function (v) {
            if (!hasTextSelection(this)) throw invalidState();
            const s = textSelection(this);
            setTextSelection(this, s.start, s.end, String(v));
          });
      defM(iface, "setSelectionRange", function setSelectionRange(start, end, direction) {
            if (!hasTextSelection(this)) throw invalidState();
            setTextSelection(this, toUint32(start), toUint32(end), direction === undefined ? "forward" : String(direction));
          });
      defM(iface, "select", function select() {
            if (!keepsTextSelection(this)) return;
            this.focus({ preventScroll: true });
            setTextSelection(this, 0, this.value.length, "forward");
          });
    }
    // @END forms-selection
  };
  // HTMLInputElement's value and checkedness (Gecko's HTMLInputElement: GetValueMode, the dirty
  // value and mCheckedChanged): a text-like input keeps the value set by script or typed by the
  // owner (realsite --interactive), else its value attribute; checkbox and radio return the
  // attribute or "on", and set the attribute, as the default-value types do. Checked is the
  // attribute until set; checking a radio unchecks the others of its group (its name, in the same
  // form and tree). The sanitization is Gecko's for the text types: line breaks dropped, and for url
  // and email the ends trimmed too.
  if (!isWorker) {
    // (native stand-ins over the piece "forms-input": native_html.h, task bd9f6)
    const LZ = (proto, name, kind, length = 0) => lazyMember(proto, name, kind, length, LAZY_INPUT);
    const inputValues = new WeakMap(), inputChecked = new WeakMap();
    const DEFAULT_MODE = new Set(["hidden", "submit", "image", "reset", "button"]);
    // the value-mode types whose sanitization is not the text types' (not done here; an unknown
    // type is text)
    const OTHER_SANITIZED = new Set(["number", "range", "color", "date", "time", "datetime-local", "month", "week"]);
    const valueMode = el => {
      const t = typeOf(el);
      return t === "checkbox" || t === "radio" ? "default/on" : DEFAULT_MODE.has(t) ? "default" : t === "file" ? "filename" : "value";
    };
    const sanitize = (el, v) => {
      const t = typeOf(el);
      if (!OTHER_SANITIZED.has(t)) v = v.replace(/[\r\n]/g, "");
      return t === "url" || t === "email" ? v.replace(/^[\t\n\f\r ]+|[\t\n\f\r ]+$/g, "") : v;
    };
    LZ(HTMLInputElement.prototype, "defaultValue", "accessor");
    LZ(HTMLInputElement.prototype, "value", "accessor");
    // the indeterminate IDL attribute (HTMLInputElement::SetIndeterminate), kept in the arena alone
    LZ(HTMLInputElement.prototype, "indeterminate", "accessor");
    LZ(HTMLInputElement.prototype, "defaultChecked", "accessor");
    const setChecked = (el, v) => { inputChecked.set(el, v); setFormState(el, FORM_CHECKED_SET | FORM_CHECKED, FORM_CHECKED_SET | (v ? FORM_CHECKED : 0)); };
    controlResets.input = el => {
      const old = el.value;
      inputValues.delete(el);
      inputChecked.delete(el);
      setFormState(el, FORM_VALUE_DIRTY | FORM_VALUE_EMPTY | FORM_CHECKED_SET | FORM_CHECKED, 0);
      textValueSet(el, old);
    };
    LZ(HTMLInputElement.prototype, "checked", "accessor");
    lazyPieces[LAZY_INPUT] = () => {
      // @PIECE forms-input
      const def = lazyDef, defM = lazyDefM;
      def("HTMLInputElement", "defaultValue", function () { return this.getAttribute("value") ?? ""; }, function (v) { this.setAttribute("value", String(v)); });
      def("HTMLInputElement", "value", function () {
            const mode = valueMode(this);
            if (mode === "value") return inputValues.has(this) ? inputValues.get(this) : sanitize(this, this.getAttribute("value") ?? "");
            if (mode === "default/on") return this.getAttribute("value") ?? "on";
            return mode === "filename" ? "" : this.getAttribute("value") ?? "";
          }, function (v) {
            v = v === null ? "" : String(v);
            const mode = valueMode(this);
            if (mode === "value") { const old = this.value; inputValues.set(this, sanitize(this, v)); setDirtyValue(this, inputValues.get(this)); textValueSet(this, old); }
            else if (mode === "filename") { if (v !== "") throw new DOMException("An attempt was made to use an object that is not, or is no longer, usable", "InvalidStateError"); }
            else this.setAttribute("value", v);
          });
      def("HTMLInputElement", "indeterminate", function () { return (formStateOf(this) & FORM_INDETERMINATE) !== 0; }, function (v) { setFormState(this, FORM_INDETERMINATE, v ? FORM_INDETERMINATE : 0); });
      def("HTMLInputElement", "defaultChecked", function () { return this.hasAttribute("checked"); }, function (v) { if (v) this.setAttribute("checked", ""); else this.removeAttribute("checked"); });
      def("HTMLInputElement", "checked", function () {
            return inputChecked.has(this) ? inputChecked.get(this) : this.hasAttribute("checked");
          }, function (v) {
            setChecked(this, !!v);
            const name = this.getAttribute("name");
            if (!v || typeOf(this) !== "radio" || !name) return;
            const form = this.closest("form"), root = this.getRootNode();
            for (const other of root.querySelectorAll("input")) {
              if (other !== this && typeOf(other) === "radio" && other.getAttribute("name") === name && other.closest("form") === form) setChecked(other, false);
            }
          });
      // @END forms-input
    };
  }
  // HTMLSelectElement and HTMLOptionElement (Gecko's HTMLSelectElement, HTMLOptionElement and
  // HTMLOptionsCollection; B211, React's select updates read select.options). A select's options
  // are the option descendants whose nearest ancestor select it is (IsValidOption: no hr, option or
  // datalist between, at most one optgroup). An option's selectedness is its selected attribute
  // until script sets it (mSelectedChanged); a single select shows the last selected option, or,
  // at display size 1, the first enabled one, unless script chose none (selectedIndex -1, a value
  // no option has). The selectedness is worked out on each read, not kept as Gecko keeps it on each
  // insertion: the option picked by default is remembered at a read or an add() and kept while it
  // is still an enabled option, but an option inserted after script chose none stays unselected.
  // options and selectedOptions are live [SameObject] collections (B11).
  const isHTMLTag = (n, tag) => n.nodeType === 1 && n.namespaceURI === "http://www.w3.org/1999/xhtml" && n.localName === tag;
  const isOptionListBoundary = n => ["select", "hr", "option", "datalist"].some(t => isHTMLTag(n, t));
  const nearestSelect = option => {
    let seenOptgroup = false;
    for (let n = option.parentNode; n && n.nodeType === 1; n = n.parentNode) {
      if (isHTMLTag(n, "select")) return n;
      if (isOptionListBoundary(n)) return null;
      if (isHTMLTag(n, "optgroup")) { if (seenOptgroup) return null; seenOptgroup = true; }
    }
    return null;
  };
  let setOptionAt = null;  // (the indexed setter, below)
  const selectOptions = select => arrayFrom(Element.prototype.querySelectorAll.call(select, "option"))
    .filter(o => isHTMLTag(o, "option") && nearestSelect(o) === select);
  // IsOptionDisabled: its own disabled attribute, or that of the optgroup it is in
  const optionDisabled = option => {
    if (option.hasAttribute("disabled")) return true;
    for (let n = option.parentNode; n && n.nodeType === 1; n = n.parentNode) {
      if (isOptionListBoundary(n)) return false;
      if (isHTMLTag(n, "optgroup")) return n.hasAttribute("disabled");
    }
    return false;
  };
  const optionSelectedSet = share("optionSelectedSet", () => new WeakMap());
  const selectNone = share("selectNone", () => new WeakSet());
  const defaultPicks = share("selectDefaultPicks", () => new WeakMap());
  const rawSelected = o => (optionSelectedSet.has(o) ? optionSelectedSet.get(o) : o.hasAttribute("selected"));
  // (each also written to the arena's form state)
  const setRawSelected = (o, v) => { optionSelectedSet.set(o, v); setFormState(o, FORM_SELECTED_SET | FORM_SELECTED, FORM_SELECTED_SET | (v ? FORM_SELECTED : 0)); };
  const setSelectNone = (select, none) => {
    if (none) selectNone.add(select); else selectNone.delete(select);
    setFormState(select, FORM_SELECT_NONE, none ? FORM_SELECT_NONE : 0);
  };
  controlResets.select = select => {
    for (const o of selectOptions(select)) { optionSelectedSet.delete(o); setFormState(o, FORM_SELECTED_SET | FORM_SELECTED, 0); }
    setSelectNone(select, false);
    const pick = defaultPicks.get(select);
    if (pick) { setFormState(pick, FORM_DEFAULT_PICK, 0); defaultPicks.delete(select); }
  };
  const setDefaultPick = (select, option) => {
    const old = defaultPicks.get(select);
    if (old === option) return;
    if (old) setFormState(old, FORM_DEFAULT_PICK, 0);
    defaultPicks.set(select, option);
    setFormState(option, FORM_DEFAULT_PICK, FORM_DEFAULT_PICK);
  };
  const displaySize = select => {
    const size = parseInt(select.getAttribute("size"), 10);
    return size > 0 ? size : select.hasAttribute("multiple") ? 4 : 1;
  };
  // each option's selectedness, in the order of the select's options
  const selectedness = (select, options = selectOptions(select)) => {
    const raw = options.map(rawSelected);
    if (select.hasAttribute("multiple")) return raw;
    const last = raw.lastIndexOf(true);
    const out = raw.map((_, i) => i === last);
    if (last < 0 && displaySize(select) === 1 && !selectNone.has(select)) {
      const kept = options.indexOf(defaultPicks.get(select));
      const pick = kept >= 0 && !optionDisabled(options[kept]) ? kept : options.findIndex(o => !optionDisabled(o));
      if (pick >= 0) { out[pick] = true; setDefaultPick(select, options[pick]); }
    }
    return out;
  };
  // SetSelectedIndexInternal: every option unselected, then the one at index selected; an index
  // out of range leaves none
  const setSelectedIndex = (select, index) => {
    const options = selectOptions(select);
    for (const o of options) setRawSelected(o, false);
    if (index >= 0 && index < options.length) { setRawSelected(options[index], true); setSelectNone(select, false); }
    else setSelectNone(select, true);
  };
  if (!isWorker) {
    // (native stand-ins over the piece "forms-options": native_html.h, task bd9f6)
    const LZ = (proto, name, kind, length = 0) => lazyMember(proto, name, kind, length, LAZY_OPTIONS);
    // GetText: the text of its text descendants, not those in scripts, with white space stripped
    // and collapsed
    const optionText = option => {
      const parts = [];
      const walk = n => {
        for (let c = n.firstChild; c; c = c.nextSibling) {
          if (c.nodeType === 3) parts.push(c.data);
          else if (c.nodeType === 1 && c.localName !== "script") walk(c);
        }
      };
      walk(option);
      return parts.join("").replace(/[\t\n\f\r ]+/g, " ").replace(/^ | $/g, "");
    };
    const O = HTMLOptionElement.prototype;
    LZ(O, "text", "accessor");
    LZ(O, "value", "accessor");
    LZ(O, "label", "accessor");
    LZ(O, "defaultSelected", "accessor");
    LZ(O, "selected", "accessor");
    LZ(O, "index", "getter");
    LZ(O, "form", "getter");

    // HTMLOptionsCollection: the select's options, with selectedIndex, add and remove
    // (the C++ layer's: native_lists.h; its members forward to the select)
    const HTMLOptionsCollection = global.__mrt.nativeInterface("HTMLOptionsCollection");

    const S = HTMLSelectElement.prototype;
    const removeNode = Element.prototype.remove;
    // HTMLOptionsCollection::IndexedSetter, also the select's (HTMLSelectElement::IndexedSetter):
    // null removes the option at `index`; an option past the end is appended after as many new
    // empty options as fill the gap; one at an index replaces the option there
    setOptionAt = ceReactions((select, index, option, iface) => {
      // (HTMLOptionElement?: undefined converts to null)
      if (option === null || option === undefined) {
        reflectApply(S.remove, select, [index]);
        return;
      }
      if (!(option instanceof HTMLOptionElement)) throw new TypeError(`${iface} setter: Value being assigned does not implement interface HTMLOptionElement.`);
      const options = selectOptions(select), n = index - options.length;
      if (n > 0) {
        const fragment = select.ownerDocument.createDocumentFragment();
        for (let i = 0; i < n; i++) fragment.appendChild(select.ownerDocument.createElement("option"));
        select.appendChild(fragment);
      }
      if (n >= 0) select.appendChild(option);
      else if (options[index] !== option) options[index].parentNode.replaceChild(option, options[index]);
    });
    // (the piece below reads it through this, not through the let binding)
    const optionAt = setOptionAt;
    LZ(S, "options", "getter");
    LZ(S, "length", "accessor");
    LZ(S, "form", "getter");
    LZ(S, "type", "getter");
    LZ(S, "selectedIndex", "accessor");
    LZ(S, "value", "accessor");
    // (live over the selectedness too, which script sets outside the DOM: read each time)
    LZ(S, "selectedOptions", "getter");
    LZ(S, "item", "method", 1);
    LZ(S, "namedItem", "method", 1);
    // Add: before is an element (inserted before it, which must be in the select) or an index
    LZ(S, "add", "method", 0);
    // remove() is ChildNode's; remove(index) removes that option
    LZ(S, "remove", "method", 0);
    const qsaElement = Element.prototype.querySelectorAll;
    LZ(HTMLDataListElement.prototype, "options", "getter");
    // the legacy factory function Option (HTMLOptionElement::Option); its selectedness is the
    // `selected` argument, kept here as if script had set it
    // (a native constructor over the piece html-misc's make function: native_html.h, task bd9f6)
    define(global, "Option", legacyFactoryNative("Option", HTMLOptionElement.prototype, LAZY_MISC));
    lazyPieces[LAZY_OPTIONS] = () => {
      // @PIECE forms-options
      const def = lazyDef, defM = lazyDefM;
      def("HTMLOptionElement", "text", function () { return optionText(this); }, function (v) { this.textContent = String(v); });
      def("HTMLOptionElement", "value", function () { return this.getAttribute("value") ?? optionText(this); }, function (v) { this.setAttribute("value", String(v)); });
      def("HTMLOptionElement", "label", function () { return this.getAttribute("label") ?? optionText(this); }, function (v) { this.setAttribute("label", String(v)); });
      def("HTMLOptionElement", "defaultSelected", function () { return this.hasAttribute("selected"); }, function (v) { if (v) this.setAttribute("selected", ""); else this.removeAttribute("selected"); });
      def("HTMLOptionElement", "selected", function () {
            const select = nearestSelect(this);
            if (!select) return rawSelected(this);
            const options = selectOptions(select);
            return selectedness(select, options)[options.indexOf(this)];
          }, function (v) {
            v = !!v;
            const select = nearestSelect(this);
            if (select && v && !select.hasAttribute("multiple")) for (const o of selectOptions(select)) setRawSelected(o, false);
            setRawSelected(this, v);
            if (select) setSelectNone(select, false);
          });
      def("HTMLOptionElement", "index", function () {
            const select = nearestSelect(this);
            return select ? mathMax(0, selectOptions(select).indexOf(this)) : 0;
          });
      def("HTMLOptionElement", "form", function () { const select = nearestSelect(this); return select ? formOwner(select) : null; });
      def("HTMLSelectElement", "options", function () {
            const select = this;
            if (!(select instanceof HTMLSelectElement)) throw new TypeError("'get options' called on an object that does not implement interface HTMLSelectElement.");
            // (kept for the select, whose members its own forward to: native_lists.h)
            return liveList(HTMLOptionsCollection, () => selectOptions(select),
              { indexedSetter: (i, v) => optionAt(select, i, v, "HTMLOptionsCollection"), same: [select, "options"] });
          });
      def("HTMLSelectElement", "length", function () { return selectOptions(this).length; }, ceReactions(function (v) {
            const length = Number(v) >>> 0, options = selectOptions(this);
            if (length < options.length) { for (const o of options.slice(length)) o.remove(); return; }
            if (length > 100000) return;
            for (let i = options.length; i < length; i++) this.appendChild(this.ownerDocument.createElement("option"));
          }));
      def("HTMLSelectElement", "form", function () { return formOwner(this); });
      def("HTMLSelectElement", "type", function () { return this.hasAttribute("multiple") ? "select-multiple" : "select-one"; });
      def("HTMLSelectElement", "selectedIndex", function () { return selectedness(this).indexOf(true); }, function (v) { setSelectedIndex(this, Number(v) | 0); });
      def("HTMLSelectElement", "value", function () {
            const options = selectOptions(this), i = selectedness(this, options).indexOf(true);
            return i < 0 ? "" : options[i].value;
          }, function (v) {
            v = v === null ? "" : String(v);
            setSelectedIndex(this, selectOptions(this).findIndex(o => o.value === v));
          });
      def("HTMLSelectElement", "selectedOptions", function () {
            const select = this;
            if (!(select instanceof HTMLSelectElement)) throw new TypeError("'get selectedOptions' called on an object that does not implement interface HTMLSelectElement.");
            return sameObject(select, "selectedOptions", () => liveList(HTMLCollection, () => {
              const options = selectOptions(select), selected = selectedness(select, options);
              return options.filter((_, i) => selected[i]);
            }, { cached: false }));
          });
      defM("HTMLSelectElement", "item", function (index) { return selectOptions(this)[Number(index) >>> 0] ?? null; });
      defM("HTMLSelectElement", "namedItem", function (name) {
            name = String(name);
            return selectOptions(this).find(o => o.id === name || o.getAttribute("name") === name) || null;
          });
      defM("HTMLSelectElement", "add", ceReactions(function (element, before = null) {
            if (!(element instanceof HTMLOptionElement || element instanceof HTMLOptGroupElement)) {
              throw new TypeError("HTMLSelectElement.add: Argument 1 could not be converted to any of: HTMLOptionElement, HTMLOptGroupElement.");
            }
            if (typeof before === "number" || (before !== null && !(before instanceof HTMLElement))) before = this.item(Number(before) | 0);
            selectedness(this);
            if (!before) { this.appendChild(element); return; }
            const parent = before.parentNode;
            if (!parent || !(parent === this || this.contains(parent))) throw new DOMException("Node was not found", "NotFoundError");
            parent.insertBefore(element, before);
          }));
      defM("HTMLSelectElement", "remove", ceReactions(function (index) {
            if (arguments.length === 0) return removeNode.call(this);
            index = Number(index) | 0;
            const option = index < 0 ? null : this.item(index);
            if (option) option.remove();
          }));
      def("HTMLDataListElement", "options", function () {
            const list = this;
            if (!(list instanceof HTMLDataListElement)) throw new TypeError("'get options' called on an object that does not implement interface HTMLDataListElement.");
            return sameObject(list, "options", () => liveList(HTMLCollection, () => reflectApply(qsaElement, list, ["option"])));
          });
      // @END forms-options
    };
  }
  // (native stand-ins over the piece "forms-validation": native_html.h, task bd9f6; validity is a
  // native ValidityState, __mrtValidity)
  const VALIDATION_IFACES = ["HTMLInputElement", "HTMLSelectElement", "HTMLTextAreaElement", "HTMLButtonElement", "HTMLFieldSetElement",
    "HTMLOutputElement", "HTMLObjectElement"];
  if (!isWorker) for (const name of VALIDATION_IFACES) {
    const proto = global[name].prototype;
    const LZ = (name, kind, length = 0) => lazyMember(proto, name, kind, length, LAZY_VALIDATION);
    LZ("setCustomValidity", "method", 1);
    LZ("validity", "getter");
    LZ("willValidate", "getter");
    LZ("validationMessage", "getter");
    LZ("checkValidity", "method", 0);
    LZ("reportValidity", "method", 0);
  }
  if (!isWorker) lazyPieces[LAZY_VALIDATION] = () => {
    // @PIECE forms-validation
    const check = function () {
      if (!willValidate(this) || nativeValidity(this).valid) return true;
      this.dispatchEvent(trustEvent(new Event("invalid", { cancelable: true })));
      return false;
    };
    for (const iface of VALIDATION_IFACES) {
      lazyDefM(iface, "setCustomValidity", function (message) {
        customValidity.set(this, String(message));
        setFormState(this, FORM_CUSTOM_ERROR, String(message) !== "" ? FORM_CUSTOM_ERROR : 0);
      });
      lazyDef(iface, "validity", function () { return nativeValidity(this); });
      lazyDef(iface, "willValidate", function () { return willValidate(this); });
      lazyDef(iface, "validationMessage", function () {
        if (!willValidate(this)) return "";
        if (customValidity.get(this)) return customValidity.get(this);
        return valueMissing(this) ? "Please fill out this field." : "";
      });
      lazyDefM(iface, "checkValidity", check);
      lazyDefM(iface, "reportValidity", check);
    }
    // @END forms-validation
  };

  // ---- text tracks: the cue classes and tracks as data (dom/media/webvtt); nothing plays ----

  const cueToken = Symbol("cue");
  class TextTrackCue extends EventTarget {
    constructor(token, startTime, endTime) {
      super();
      brand(this, TextTrackCue);
      if (token !== cueToken) throw new TypeError("Illegal constructor.");
      objectAssign(this, { id: "", track: null, startTime: Number(startTime), endTime: Number(endTime), pauseOnExit: false, onenter: null, onexit: null });
    }
  }
  class VTTCue extends TextTrackCue {
    constructor(startTime, endTime, text) {
      super(cueToken, startTime, endTime);
      objectAssign(this, { region: null, vertical: "", snapToLines: true, line: "auto", lineAlign: "start", position: "auto",
        positionAlign: "auto", size: 100, align: "center", text: String(text) });
    }
    getCueAsHTML() { const f = document.createDocumentFragment(); f.appendChild(document.createTextNode(this.text)); return f; }
  }
  // TextTrack, TextTrackList and TextTrackCueList (dom/media/webvtt TextTrack.cpp, TextTrackList.cpp,
  // TextTrackCueList.cpp): a media element's textTracks, the tracks addTextTrack makes and their
  // cues, kept here as data (task 753cc: X's player walks textTracks for its id3 metadata track). No
  // cue becomes active and the tab shows none; <track> elements make no track (GAPS B35).
  const trackToken = Symbol("track");
  class TextTrackCueList {
    constructor(token) { brand(this, TextTrackCueList); if (token !== trackToken) throw new TypeError("Illegal constructor."); this._cues = []; }
    get length() { return this._cues.length; }
    getCueById(id) { return id === "" ? null : this._cues.find(c => c.id === String(id)) || null; }
    _sync() { for (let i = 0; i <= this._cues.length; i++) { if (i < this._cues.length) this[i] = this._cues[i]; else delete this[i]; } }
    [Symbol.iterator]() { return this._cues[Symbol.iterator](); }
  }
  const TEXT_TRACK_KINDS = ["subtitles", "captions", "descriptions", "chapters", "metadata"];
  class TextTrack extends EventTarget {
    constructor(token, kind, label, language) {
      super();
      brand(this, TextTrack);
      if (token !== trackToken) throw new TypeError("Illegal constructor.");
      this._kind = kind; this._label = label; this._language = language; this._mode = "disabled";
      this._cues = new TextTrackCueList(trackToken); this._active = new TextTrackCueList(trackToken);
      this.oncuechange = null;
    }
    get kind() { return this._kind; }
    get label() { return this._label; }
    get language() { return this._language; }
    get id() { return ""; }
    get inBandMetadataTrackDispatchType() { return ""; }
    get mode() { return this._mode; }
    set mode(v) { v = String(v); if (["disabled", "hidden", "showing"].includes(v)) this._mode = v; }
    // (null while the track is disabled, as Gecko's GetCues)
    get cues() { return this._mode === "disabled" ? null : this._cues; }
    get activeCues() { return this._mode === "disabled" ? null : this._active; }
    addCue(cue) {
      if (!(cue instanceof TextTrackCue)) throw new TypeError("TextTrack.addCue: Argument 1 does not implement interface TextTrackCue.");
      if (cue.track && cue.track !== this) cue.track.removeCue(cue);
      if (!this._cues._cues.includes(cue)) {
        // in start time order, then end time order (descending), then the order added
        const list = this._cues._cues;
        let i = list.length;
        while (i > 0 && (list[i - 1].startTime > cue.startTime || (list[i - 1].startTime === cue.startTime && list[i - 1].endTime < cue.endTime))) i--;
        list.splice(i, 0, cue);
        this._cues._sync();
      }
      cue.track = this;
    }
    removeCue(cue) {
      const list = this._cues._cues, i = list.indexOf(cue);
      if (i < 0) throw new DOMException("The object can not be found here.", "NotFoundError");
      list.splice(i, 1);
      this._cues._sync();
      cue.track = null;
    }
  }
  class TextTrackList extends EventTarget {
    constructor(token) {
      super();
      brand(this, TextTrackList);
      if (token !== trackToken) throw new TypeError("Illegal constructor.");
      this._tracks = [];
      this.onchange = this.onaddtrack = this.onremovetrack = null;
    }
    get length() { return this._tracks.length; }
    getTrackById(id) { return id === "" ? null : this._tracks.find(t => t.id === String(id)) || null; }
    // AddTextTrack: the track, then addtrack (a TrackEvent) as a task
    _add(track) {
      this[this._tracks.length] = track;
      this._tracks.push(track);
      global.__mrt.queueTask(eventTask(this, "addtrack", { track }, "TrackEvent"));
    }
    [Symbol.iterator]() { return this._tracks[Symbol.iterator](); }
  }
  for (const c of [TextTrackCue, VTTCue, TextTrack, TextTrackList, TextTrackCueList]) define(global, c.name, c);
  if (typeof HTMLMediaElement !== "undefined") {
    // (native stand-ins over the piece "media": native_html.h, task bd9f6)
    lazyMember(HTMLMediaElement.prototype, "textTracks", "getter", 0, LAZY_MEDIA);
    lazyMember(HTMLMediaElement.prototype, "addTextTrack", "method", 1, LAZY_MEDIA);
  }

  // elementFromPoint and elementsFromPoint (DocumentOrShadowRoot.webidl): the bindings' checks, then
  // __mrtNodesFromPoint (Host::nodes_from_point: QueryNodesFromPoint over the layout's hit test,
  // PresShellFrames::NodesFromPoint). The coordinates are WebIDL floats.
  if (!isWorker) for (const [proto, iface] of [[Document.prototype, "Document"], [ShadowRoot.prototype, "ShadowRoot"]]) {
    const Iface = iface === "Document" ? Document : ShadowRoot;
    const args = (self, method, a) => {
      if (!(self instanceof Iface)) throw new TypeError(`'${method}' called on an object that does not implement interface ${iface}.`);
      if (a.length < 2) throw new TypeError(`${iface}.${method}: At least 2 arguments required, but only ${a.length} passed`);
      return [0, 1].map(i => {
        const n = +a[i];
        if (!numberIsFinite(n)) throw new TypeError(`${iface}.${method}: Argument ${i + 1} is not a finite floating-point value.`);
        return mathFround(n);
      });
    };
    define(proto, "elementFromPoint", function elementFromPoint(x, y) {
      const [fx, fy] = args(this, "elementFromPoint", arguments);
      return __mrtNodesFromPoint(this, fx, fy, false)[0] || null;
    });
    define(proto, "elementsFromPoint", function elementsFromPoint(x, y) {
      const [fx, fy] = args(this, "elementsFromPoint", arguments);
      return __mrtNodesFromPoint(this, fx, fy, true);
    });
  }

  // MutationObserver is native since session 46 (glue/mrt_js.cpp, nsDOMMutationObserver)

  // ---- ranges and traversal (DOM #ranges, #traversal; DESIGN "Ranges and traversal") ----
  //
  // AbstractRange, StaticRange, Range, NodeFilter, TreeWalker, NodeIterator and Document's
  // createRange, createNodeIterator and createTreeWalker are the C++ layer's (native_ranges.h,
  // native_traversal.h, task 5bd41): their names go on the global here, where its key order has
  // them, made on first read; so are XPathEvaluator, XPathExpression, XPathResult and Document's
  // XPathEvaluatorMixin (native_xpath.h), and XSLTProcessor (native_xslt.h), whose engine's host
  // stays JS (below).
  if (!isWorker) {
    // (lazy group 1: all ten put as data properties when one is named or made, as the one lazyGlobals
    // group the JS glue made of them put them)
    for (const name of ["AbstractRange", "StaticRange", "Range", "NodeFilter", "TreeWalker", "NodeIterator", "XPathResult", "XPathExpression",
                        "XPathEvaluator", "XSLTProcessor"]) lazyInterfaceName(name, 1);
    for (const name of ["createRange", "createNodeIterator", "createTreeWalker"]) nativeNodeMember("Document", name);
    // The XSLT engine's host, the part of XSLTProcessor that stays JS: a piece made on a window's
    // first compile, reached by native_xslt.h through __mrt.xsltHost.
    const xsltHostBox = { __proto__: null, host: null };
    const makeXsltHost = () => {
    // @PIECE xslt-host
    const IntlCollator = Intl.Collator, collatorCompare = objectGetOwnPropertyDescriptor(IntlCollator.prototype, "compare").get;
    const NativeRegExp = RegExp, regExpTest = RegExp.prototype.test, stringMatch = String.prototype.match;
    const stringReplace = String.prototype.replace;
    const collators = new Map();  // locale -> Intl.Collator's compare, base sensitivity
    // The engine's calls back (mrt_xslt::Hooks): xsl:import and xsl:include's synchronous load
    // (nsSyncLoadService: a failed load or a document that is not XML fails the compile), EXSLT's
    // regular expressions as txEXSLTRegExFunctions.sys.mjs runs them, URIUtils::resolveHref's
    // resolution, xsl:sort's collation; and a compile's two URIs (TX_CompileStylesheet: the
    // stylesheet node's base URI, Node.baseURI, the page's URL; its document's URI without the
    // fragment). `error`: the message XPConnect kept with the last EXSLT exception.
    const xsltHost = {
      error: null,
      uris(doc) {
        const url = documentURL(doc), hash = url.indexOf("#");
        return [currentPageURL().href, hash < 0 ? url : url.slice(0, hash)];
      },
      load(uri) {
        const x = new XMLHttpRequest();
        x.open("GET", uri, false);
        x.send();
        const doc = x.responseXML;
        if (doc === null || x.status < 200 || x.status >= 300) throw new Error("XSLT load failed");
        return doc;
      },
      regexp(op, str, regex, flags, replace) {
        let re;
        try {
          re = new NativeRegExp(regex, flags);
        } catch (e) {
          // XPConnect's report of the module's exception, which becomes the Exception's message
          const where = [["match", 7], ["replace", 22], ["test", 28]][op];
          const report = `[JavaScript Error: "${e && e.message}" {file: "moz-src:///dom/xslt/xslt/txEXSLTRegExFunctions.sys.mjs" line: ${where[1]}}]`;
          xsltHost.error = `${report}'${report}' when calling method: [txIEXSLTFunctions::${where[0]}]`;
          throw e;
        }
        if (op === 0) {
          const matches = reflectApply(stringMatch, str, [re]);
          const out = [];
          if (matches != null) for (let i = 0; i < matches.length; ++i) out.push(matches[i] ? matches[i] : "");
          return out;
        }
        if (op === 1) return reflectApply(stringReplace, str, [re, replace]);
        return reflectApply(regExpTest, re, [str]);
      },
      resolve(href, base) {
        try { return new URL(href, base).href; } catch (e) { return null; }
      },
      collate(op, locale, a, b) {
        let compare = collators.get(locale);
        if (compare === undefined) {
          try { compare = reflectApply(collatorCompare, new IntlCollator(locale, { sensitivity: "base" }), []); } catch (e) { compare = null; }
          collators.set(locale, compare);
        }
        if (op === 0) return compare === null ? 0 : 1;
        return compare === null ? 0 : compare(a, b);
      },
    };
    xsltHostBox.host = xsltHost;
    // @END xslt-host
    };
    global.__mrt.xsltHost = () => { if (xsltHostBox.host === null) makeXsltHost(); return xsltHostBox.host; };
    // (Document's XPathEvaluatorMixin, native_xpath.h: where the JS stand-ins were)
    for (const name of ["createExpression", "createNSResolver", "evaluate"]) nativeNodeMember("Document", name);
  }

  // ---- TextMetrics and <canvas> (CanvasRenderingContext2D.webidl, HTMLCanvasElement.webidl) ----
  //
  // TextMetrics (CanvasRenderingContext2D.webidl), its members in Gecko's order, all of them on in
  // release Firefox: measureText's answer is the stub's guess (a 6 px advance a character, 8 px up and
  // 2 down; 0 for the rest). Google Maps draws with WebGL only when TextMetrics has the
  // actualBoundingBox members (task 23bb)
  const TextMetrics = { TextMetrics: function () { throw new TypeError("Illegal constructor."); } }.TextMetrics;
  const textMetrics = new WeakMap();
  for (const m of ["width", "actualBoundingBoxLeft", "actualBoundingBoxRight", "fontBoundingBoxAscent", "fontBoundingBoxDescent",
                   "actualBoundingBoxAscent", "actualBoundingBoxDescent", "emHeightAscent", "emHeightDescent", "hangingBaseline",
                   "alphabeticBaseline", "ideographicBaseline"]) {
    getter(TextMetrics.prototype, m, function () {
      const d = textMetrics.get(this);
      if (!d) throw new TypeError(`'get ${m}' called on an object that does not implement interface TextMetrics.`);
      return d[m] || 0;
    });
  }
  defineOwn(TextMetrics.prototype, Symbol.toStringTag, { value: "TextMetrics", configurable: true });
  define(global, "TextMetrics", TextMetrics);
  const makeTextMetrics = values => { const o = objectCreate(TextMetrics.prototype); textMetrics.set(o, values); return o; };
  // <canvas>: a 2D context drawn by the HTTP viewer (canvas2d.js, B242), and WebGL forwarded to the
  // bridge tab (webgl.js, task 23bb)
  const contexts = share("contexts", () => new WeakMap());
  // @CANVAS2D@
  // @WEBGL@
  // A canvas has one context, of the type first asked for: the same one again for that type, null
  // for another (CanvasRenderingContextHelper::GetOrCreateContext); WebGL's are forwarded (webgl.js)
  if (!isWorker) {
    // (native stand-ins over the piece "canvas": native_html.h, task bd9f6)
    const LZ = (proto, name, kind, length = 0) => lazyMember(proto, name, kind, length, LAZY_CANVAS);
    LZ(HTMLCanvasElement.prototype, "getContext", "method", 1);
    // width and height: unsigned long, 300 by 150 when absent or invalid (HTMLCanvasElement.webidl)
    for (const name of ["width", "height"]) LZ(HTMLCanvasElement.prototype, name, "accessor");
    LZ(HTMLCanvasElement.prototype, "toDataURL", "method", 0);
    LZ(HTMLCanvasElement.prototype, "toBlob", "method", 1);
    lazyPieces[LAZY_CANVAS] = () => {
      // @PIECE canvas
      const def = lazyDef, defM = lazyDefM;
      defM("HTMLCanvasElement", "getContext", function (type) {
          const attrs = arguments[1];
          if (arguments.length < 1) throw new TypeError("HTMLCanvasElement.getContext: At least 1 argument required, but only 0 passed");
          type = String(type);
          const gl = type === "webgl" || type === "experimental-webgl" || type === "webgl2";
          if (type !== "2d" && !gl) { stub("HTMLCanvasElement.getContext(other)"); return null; }
          let ctx = contexts.get(this);
          if (ctx) {
            const kind = global.__mrt.webglKind(ctx);
            return (type === "2d" ? kind === 0 : kind === (type === "webgl2" ? 2 : 1)) ? ctx : null;
          }
          if (gl) {
            ctx = global.__mrt.webglContext(this, type, attrs);
            if (ctx) contexts.set(this, ctx);
            return ctx;
          }
          contexts.set(this, ctx = makeContext2D(this));
          return ctx;
        });
      for (const [name, fallback] of [["width", 300], ["height", 150]]) {
          def("HTMLCanvasElement", name, function () {
            const m = /^[\t\n\f\r ]*\+?(\d+)/.exec(this.getAttribute(name) || "");
            const v = m ? Number(m[1]) : NaN;
            return numberIsFinite(v) && v <= 0x7fffffff ? v : fallback;
          }, function (v) {
            const n = Number(v) >>> 0;
            this.setAttribute(name, String(n > 0x7fffffff ? fallback : n));
            // (setting either clears a 2d canvas and resets its context, even to the same size)
            global.__mrt.canvas2dResized(this);
          });
        }
      defM("HTMLCanvasElement", "toDataURL", function (...args) {
          const ctx = contexts.get(this);
          return ctx && global.__mrt.webglKind(ctx) ? global.__mrt.webglDataURL(ctx, args) : "data:,";
        });
      defM("HTMLCanvasElement", "toBlob", function (cb) { global.__mrt.queueTask(callTask(cb, [null])); });
      // @END canvas
    };
  }

  // ---- DOMRectReadOnly, DOMRect (Gecko's dom/base/DOMRect.cpp) ----
  //
  // What a ResizeObserverEntry's contentRect is. The edges are the min and max of the origin and the
  // far side (a negative size gives the edges the other way round); NaN in either gives NaN.
  // getBoundingClientRect still gives a plain object (Box in mrt_js.cpp).
  const rectStates = share("domRects", () => new WeakMap());
  const rectOf = (self, iface, member) => {
    const st = self !== null && typeof self === "object" ? rectStates.get(self) : undefined;
    if (!st || (iface === "DOMRect" && !st.mutable)) throw new TypeError(`'${member}' called on an object that does not implement interface ${iface}.`);
    return st;
  };
  const nanSafe = (pick, a, b) => (numberIsNaN(a) || numberIsNaN(b) ? NaN : pick(a, b));
  const makeRect = (proto, mutable, x, y, width, height) => {
    const r = objectCreate(proto);
    rectStates.set(r, { mutable, x: +x, y: +y, width: +width, height: +height });
    return r;
  };
  // the constructor's and fromRect's unrestricted doubles (DOMRectInit's members read in order)
  const rectArgs = args => [0, 1, 2, 3].map(i => (args[i] === undefined ? 0 : Number(args[i])));
  const rectInit = (o, name) => {
    if (o !== undefined && o !== null && typeof o !== "object" && typeof o !== "function") throw new TypeError(`${name}.fromRect: Argument 1 can't be converted to a dictionary.`);
    const v = k => (o === undefined || o === null || o[k] === undefined ? 0 : Number(o[k]));
    const height = v("height"), width = v("width"), x = v("x"), y = v("y");
    return [x, y, width, height];
  };
  const DOMRectReadOnly = function DOMRectReadOnly() {
    if (new.target === undefined) throw new TypeError("DOMRectReadOnly constructor: 'new' is required");
    const proto = new.target.prototype;
    return makeRect(proto !== null && typeof proto === "object" ? proto : DOMRectReadOnly.prototype, new.target !== DOMRectReadOnly, ...rectArgs(arguments));
  };
  const DOMRect = function DOMRect() {
    if (new.target === undefined) throw new TypeError("DOMRect constructor: 'new' is required");
    const proto = new.target.prototype;
    return makeRect(proto !== null && typeof proto === "object" ? proto : DOMRect.prototype, true, ...rectArgs(arguments));
  };
  objectSetPrototypeOf(DOMRect, DOMRectReadOnly);
  DOMRectReadOnly.prototype = {};
  DOMRect.prototype = objectCreate(DOMRectReadOnly.prototype);
  {
    const ro = DOMRectReadOnly.prototype, rw = DOMRect.prototype;
    defineOwn(DOMRectReadOnly, "fromRect", { value: { fromRect(other) { return makeRect(DOMRectReadOnly.prototype, false, ...rectInit(other, "DOMRectReadOnly")); } }.fromRect, writable: true, enumerable: true, configurable: true });
    defineOwn(DOMRect, "fromRect", { value: { fromRect(other) { return makeRect(DOMRect.prototype, true, ...rectInit(other, "DOMRect")); } }.fromRect, writable: true, enumerable: true, configurable: true });
    // the operations, then the attributes, as Gecko's bindings define them
    defineOwn(ro, "toJSON", { value: { toJSON() {
      rectOf(this, "DOMRectReadOnly", "toJSON");
      const out = {};
      for (const k of ["x", "y", "width", "height", "top", "right", "bottom", "left"]) out[k] = this[k];
      return out;
    } }.toJSON, writable: true, enumerable: true, configurable: true });
    const edges = {
      x: st => st.x, y: st => st.y, width: st => st.width, height: st => st.height,
      top: st => nanSafe(mathMin, st.y, st.y + st.height), right: st => nanSafe(mathMax, st.x, st.x + st.width),
      bottom: st => nanSafe(mathMax, st.y, st.y + st.height), left: st => nanSafe(mathMin, st.x, st.x + st.width),
    };
    for (const [k, read] of objectEntries(edges)) {
      const get = objectGetOwnPropertyDescriptor({ get [k]() { return read(rectOf(this, "DOMRectReadOnly", `get ${k}`)); } }, k).get;
      defineOwn(ro, k, { get, enumerable: true, configurable: true });
    }
    for (const k of ["x", "y", "width", "height"]) {
      const d = objectGetOwnPropertyDescriptor({
        get [k]() { return rectOf(this, "DOMRect", `get ${k}`)[k]; },
        set [k](v) { rectOf(this, "DOMRect", `set ${k}`)[k] = Number(v); },
      }, k);
      defineOwn(rw, k, { get: d.get, set: d.set, enumerable: true, configurable: true });
    }
    for (const [C, name] of [[DOMRectReadOnly, "DOMRectReadOnly"], [DOMRect, "DOMRect"]]) {
      defineOwn(C.prototype, "constructor", { value: C, writable: true, enumerable: false, configurable: true });
      defineOwn(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
      defineOwn(C, "prototype", { writable: false, enumerable: false, configurable: false });
    }
  }
  define(global, "DOMRectReadOnly", DOMRectReadOnly);
  define(global, "DOMRect", DOMRect);

  // ---- DOMPointReadOnly, DOMPoint, DOMQuad (Gecko's dom/base/DOMPoint.cpp, DOMQuad.cpp; GAPS B289) ----
  //
  // A point is four unrestricted doubles; a quad holds four DOMPoints, its [SameObject] p1 to p4,
  // which a change to a point moves. toJSON is Web IDL's [Default] one: a new object of the
  // function's realm with the attributes' values, so a quad's toJSON gives its own points. Not done:
  // DOMMatrix, and with it DOMPointReadOnly's matrixTransform (GAPS B320).
  // a piece (task 4c904), made when the page first names one of the three interfaces
  lazyGlobals(["DOMPointReadOnly", "DOMPoint", "DOMQuad"], () => {
  // @PIECE dompoint
  const pointStates = share("domPoints", () => new WeakMap());
  const quadStates = share("domQuads", () => new WeakMap());
  const pointOf = (self, iface, member) => {
    const st = self !== null && typeof self === "object" ? pointStates.get(self) : undefined;
    if (!st || (iface === "DOMPoint" && !st.mutable)) throw new TypeError(`'${member}' called on an object that does not implement interface ${iface}.`);
    return st;
  };
  const quadOf = (self, member) => {
    const st = self !== null && typeof self === "object" ? quadStates.get(self) : undefined;
    if (!st) throw new TypeError(`'${member}' called on an object that does not implement interface DOMQuad.`);
    return st;
  };
  const makePoint = (proto, mutable, x, y, z, w) => {
    const p = objectCreate(proto);
    pointStates.set(p, { mutable, x: +x, y: +y, z: +z, w: +w });
    return p;
  };
  // a DOMPointInit dictionary (its members read in their sorted order: w, x, y, z)
  const pointInit = (o, label) => {
    if (o !== undefined && o !== null && typeof o !== "object" && typeof o !== "function") throw new TypeError(`${label} can't be converted to a dictionary.`);
    const v = (k, d) => (o === undefined || o === null || o[k] === undefined ? d : Number(o[k]));
    const w = v("w", 1), x = v("x", 0), y = v("y", 0), z = v("z", 0);
    return [x, y, z, w];
  };
  // (the constructors' optional arguments, read from `args`: Web IDL gives each a length of 0)
  const pointArgs = args => [0, 1, 2, 3].map(i => (args[i] === undefined ? (i === 3 ? 1 : 0) : Number(args[i])));
  const DOMPointReadOnly = function DOMPointReadOnly(...args) {
    if (new.target === undefined) throw new TypeError("DOMPointReadOnly constructor: 'new' is required");
    const proto = new.target.prototype;
    return makePoint(proto !== null && typeof proto === "object" ? proto : DOMPointReadOnly.prototype, new.target !== DOMPointReadOnly, ...pointArgs(args));
  };
  const DOMPoint = function DOMPoint(...args) {
    if (new.target === undefined) throw new TypeError("DOMPoint constructor: 'new' is required");
    const proto = new.target.prototype;
    return makePoint(proto !== null && typeof proto === "object" ? proto : DOMPoint.prototype, true, ...pointArgs(args));
  };
  objectSetPrototypeOf(DOMPoint, DOMPointReadOnly);
  DOMPointReadOnly.prototype = {};
  DOMPoint.prototype = objectCreate(DOMPointReadOnly.prototype);
  const quadPoint = (o, label) => makePoint(DOMPoint.prototype, true, ...pointInit(o, label));
  const makeQuad = (proto, points) => {
    const q = objectCreate(proto);
    quadStates.set(q, { points });
    return q;
  };
  const DOMQuad = function DOMQuad(...args) {
    if (new.target === undefined) throw new TypeError("DOMQuad constructor: 'new' is required");
    const proto = new.target.prototype;
    const points = [0, 1, 2, 3].map(i => quadPoint(args[i], `DOMQuad constructor: Argument ${i + 1}`));
    return makeQuad(proto !== null && typeof proto === "object" ? proto : DOMQuad.prototype, points);
  };
  {
    const ro = DOMPointReadOnly.prototype, rw = DOMPoint.prototype, qp = DOMQuad.prototype;
    const method = (o, name, f) => defineOwn(o, name, { value: { [name]: f }[name], writable: true, enumerable: true, configurable: true });
    method(DOMPointReadOnly, "fromPoint", function (other) { return makePoint(DOMPointReadOnly.prototype, false, ...pointInit(other, "DOMPointReadOnly.fromPoint: Argument 1")); });
    method(DOMPoint, "fromPoint", function (other) { return makePoint(DOMPoint.prototype, true, ...pointInit(other, "DOMPoint.fromPoint: Argument 1")); });
    method(ro, "toJSON", function () {
      const st = pointOf(this, "DOMPointReadOnly", "toJSON");
      return { x: st.x, y: st.y, z: st.z, w: st.w };
    });
    for (const k of ["x", "y", "z", "w"]) {
      const get = objectGetOwnPropertyDescriptor({ get [k]() { return pointOf(this, "DOMPointReadOnly", `get ${k}`)[k]; } }, k).get;
      defineOwn(ro, k, { get, enumerable: true, configurable: true });
      const d = objectGetOwnPropertyDescriptor({
        get [k]() { return pointOf(this, "DOMPoint", `get ${k}`)[k]; },
        set [k](v) { pointOf(this, "DOMPoint", `set ${k}`)[k] = Number(v); },
      }, k);
      defineOwn(rw, k, { get: d.get, set: d.set, enumerable: true, configurable: true });
    }
    method(DOMQuad, "fromRect", function (other) {
      const [x, y, width, height] = rectInit(other, "DOMQuad");
      return makeQuad(DOMQuad.prototype, [[x, y], [x + width, y], [x + width, y + height], [x, y + height]].map(([px, py]) => makePoint(DOMPoint.prototype, true, px, py, 0, 1)));
    });
    method(DOMQuad, "fromQuad", function (other) {
      if (other !== undefined && other !== null && typeof other !== "object" && typeof other !== "function") throw new TypeError("DOMQuad.fromQuad: Argument 1 can't be converted to a dictionary.");
      const v = k => (other === undefined || other === null ? undefined : other[k]);
      const p1 = v("p1"), p2 = v("p2"), p3 = v("p3"), p4 = v("p4");
      return makeQuad(DOMQuad.prototype, [p1, p2, p3, p4].map((p, i) => quadPoint(p, `DOMQuad.fromQuad: 'p${i + 1}' member of DOMQuadInit`)));
    });
    // DOMQuad::GetBounds: the points' least and greatest x and y
    method(qp, "getBounds", function () {
      const points = quadOf(this, "getBounds").points.map(p => pointStates.get(p));
      const xs = points.map(p => p.x), ys = points.map(p => p.y);
      const left = mathMin(...xs), top = mathMin(...ys);
      // (a DOMRectReadOnly, as Gecko's GetBounds gives)
      return makeRect(DOMRectReadOnly.prototype, false, left, top, mathMax(...xs) - left, mathMax(...ys) - top);
    });
    method(qp, "toJSON", function () {
      const [p1, p2, p3, p4] = quadOf(this, "toJSON").points;
      return { p1, p2, p3, p4 };
    });
    for (let i = 0; i < 4; i++) {
      const k = `p${i + 1}`;
      const get = objectGetOwnPropertyDescriptor({ get [k]() { return quadOf(this, `get ${k}`).points[i]; } }, k).get;
      defineOwn(qp, k, { get, enumerable: true, configurable: true });
    }
    for (const [C, name] of [[DOMPointReadOnly, "DOMPointReadOnly"], [DOMPoint, "DOMPoint"], [DOMQuad, "DOMQuad"]]) {
      defineOwn(C.prototype, "constructor", { value: C, writable: true, enumerable: false, configurable: true });
      defineOwn(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
      defineOwn(C, "prototype", { writable: false, enumerable: false, configurable: false });
    }
  }
  define(global, "DOMPointReadOnly", DOMPointReadOnly);
  define(global, "DOMPoint", DOMPoint);
  define(global, "DOMQuad", DOMQuad);
  // @END dompoint
  });

  // ---- ResizeObserver (Gecko's dom/base/ResizeObserver.cpp) ----
  //
  // An observer keeps its observations in order (mObservationList), each with its target, its box and
  // the size last reported (-1 x -1 at first, so the first look always reports). The document keeps
  // its observers from their first observe() until none is left (Document::AddResizeObserver); the
  // refresh tick (prelude.js) runs notify(), Gecko's
  // Document::DetermineProximityToViewportAndNotifyResizeObservers: gather the observations whose size
  // changed and whose target is deeper than the depth reached, call each observer with its entries,
  // and go round again from the shallowest target reported, until nothing changed; an observation
  // left out by the depth makes the loop-limit error at the window and another tick. observe()
  // schedules a tick (ScheduleResizeObserversNotification); so does any change of the DOM while
  // observers are registered (Gecko's refresh driver runs its layout phase after one).
  // Sizes come from __mrtResizeBoxes (PresShellFrames::ResizeObserverBoxes): per element, [has a
  // frame, border-box, content-box and device-pixel content-box sizes (inline, block), contentRect].
  // Not done: content-visibility (layout ignores it, GAPS B77); SVG elements' bounding boxes (no SVG
  // layout, C10); an exception in the callback goes to the console (GAPS B31).
  if (!isWorker) {
    // (task 80601) what the piece gives a persistent checkpoint's loader: `restore`, which registers
    // observers with this window's document again
    const resizeObserverHooks = { __proto__: null, restore: null };
    // a piece (task 4c904), made when the page first names one of the three interfaces
    const makeResizeObservers = lazyGlobals(["ResizeObserverEntry", "ResizeObserverSize", "ResizeObserver"], () => {
    // @PIECE resizeobserver
    const BOXES = ["content-box", "border-box", "device-pixel-content-box"];
    const BOX_OFFSET = { "border-box": 1, "content-box": 3, "device-pixel-content-box": 5 };
    const BOX_LENGTH = 11;
    const resizeObservers = share("resizeObservers", () => ({ docs: [], scheduled: false, generation: -1 }));
    const resizeObserverStates = share("resizeObserverStates", () => new WeakMap());
    // this window's document's observers (Document::mResizeObservers), registered with the tick once
    const resizeDocObservers = [];
    const resizeDocEntry = { win: global, observers: resizeDocObservers, notify: () => notifyResizeObservers() };
    const addResizeObserver = observer => {
      if (!resizeObservers.docs.includes(resizeDocEntry)) resizeObservers.docs.push(resizeDocEntry);
      resizeDocObservers.push(observer);
    };
    const removeResizeObserver = observer => {
      const i = resizeDocObservers.indexOf(observer);
      if (i >= 0) resizeDocObservers.splice(i, 1);
    };
    // A persistent checkpoint's observers (task 80601, src/checkpoint/restore.js): those the document
    // had, in its order, registered again before any page code runs (their states are put in
    // resizeObserverStates by the loader's tables step)
    resizeObserverHooks.restore = observers => { for (const observer of observers) addResizeObserver(observer); };
    const scheduleNotification = () => { resizeObservers.scheduled = true; };
    // GetNodeDepth: the flattened tree's depth (a shadow root is skipped: a slotted node's parent is its
    // slot, a shadow tree's top nodes' parent is the host; a host's child in no slot has none)
    const LINK_HOST = 5, LINK_SHADOW_ROOT = 6, LINK_ASSIGNED_SLOT = 8;
    const flattenedTreeParent = n => {
      const p = n.parentNode;
      if (p === null) return null;
      if (p.nodeType === 11) return __mrtLink(p, LINK_HOST) || p;
      if (p.nodeType === 1 && __mrtLink(p, LINK_SHADOW_ROOT)) return __mrtLink(n, LINK_ASSIGNED_SLOT);
      return p;
    };
    const nodeDepth = n => {
      let depth = 1;
      while ((n = flattenedTreeParent(n))) depth++;
      return depth;
    };
    const sizeOf = (boxes, i, box) => {
      const at = i * BOX_LENGTH + BOX_OFFSET[box];
      return [boxes[at], boxes[at + 1]];
    };
    const observerOf = (self, member) => {
      const st = self !== null && typeof self === "object" ? resizeObserverStates.get(self) : undefined;
      if (!st) throw new TypeError(`'${member}' called on an object that does not implement interface ResizeObserver.`);
      return st;
    };
    const isElement = v => v instanceof Element;

    // ResizeObserverSize and ResizeObserverEntry: no constructor; their members on the prototypes
    const resizeSizeStates = new WeakMap(), resizeEntryStates = new WeakMap();
    const makeInterface = (name, members, states) => {
      const C = { [name]: function () { throw new TypeError("Illegal constructor."); } }[name];
      // the attributes, then the constructor, as Gecko's bindings define them
      delete C.prototype.constructor;
      for (const k of members) {
        const get = objectGetOwnPropertyDescriptor({ get [k]() {
          const st = this !== null && typeof this === "object" ? states.get(this) : undefined;
          if (!st) throw new TypeError(`'get ${k}' called on an object that does not implement interface ${name}.`);
          return st[k];
        } }, k).get;
        defineOwn(C.prototype, k, { get, enumerable: true, configurable: true });
      }
      defineOwn(C.prototype, "constructor", { value: C, writable: true, enumerable: false, configurable: true });
      defineOwn(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
      defineOwn(C, "prototype", { writable: false, enumerable: false, configurable: false });
      define(global, name, C);
      return C;
    };
    const ResizeObserverEntry = makeInterface("ResizeObserverEntry", ["target", "contentRect", "borderBoxSize", "contentBoxSize", "devicePixelContentBoxSize"], resizeEntryStates);
    const ResizeObserverSize = makeInterface("ResizeObserverSize", ["inlineSize", "blockSize"], resizeSizeStates);
    // [Frozen, Cached] sequences: one frozen array per entry and box
    const sizeList = ([inlineSize, blockSize]) => {
      const s = objectCreate(ResizeObserverSize.prototype);
      resizeSizeStates.set(s, { inlineSize, blockSize });
      return objectFreeze([s]);
    };
    // ResizeObserverEntry's constructor: the three sizes and the contentRect at the padding's origin
    const makeEntry = (target, boxes, i) => {
      const e = objectCreate(ResizeObserverEntry.prototype);
      const at = i * BOX_LENGTH;
      resizeEntryStates.set(e, {
        target, contentRect: makeRect(DOMRectReadOnly.prototype, false, boxes[at + 7], boxes[at + 8], boxes[at + 9], boxes[at + 10]),
        borderBoxSize: sizeList(sizeOf(boxes, i, "border-box")), contentBoxSize: sizeList(sizeOf(boxes, i, "content-box")),
        devicePixelContentBoxSize: sizeList(sizeOf(boxes, i, "device-pixel-content-box")),
      });
      return e;
    };

    const ResizeObserver = function ResizeObserver(callback) {
      if (new.target === undefined) throw new TypeError("ResizeObserver constructor: 'new' is required");
      if (arguments.length < 1) throw new TypeError("ResizeObserver constructor: At least 1 argument required, but only 0 passed");
      if (callback === null || (typeof callback !== "object" && typeof callback !== "function")) throw new TypeError("ResizeObserver constructor: Argument 1 is not an object.");
      if (typeof callback !== "function") throw new TypeError("ResizeObserver constructor: Argument 1 is not callable.");
      const proto = new.target.prototype;
      const self = objectCreate(proto !== null && typeof proto === "object" ? proto : ResizeObserver.prototype);
      // observations: { target, box, last: [inline, block] }; active: those gathered; skipped: whether
      // the depth left one out
      resizeObserverStates.set(self, { callback, observations: [], active: [], skipped: false });
      return self;
    };
    ResizeObserver.prototype = {};
    {
      const proto = ResizeObserver.prototype;
      const methods = {
        observe(target) {
          const st = observerOf(this, "observe");
          if (arguments.length < 1) throw new TypeError("ResizeObserver.observe: At least 1 argument required, but only 0 passed");
          if (!isElement(target)) throw new TypeError("ResizeObserver.observe: Argument 1 does not implement interface Element.");
          const options = arguments[1];
          if (options !== undefined && options !== null && typeof options !== "object" && typeof options !== "function") {
            throw new TypeError("ResizeObserver.observe: Argument 2 can't be converted to a dictionary.");
          }
          let box = "content-box";
          if (options !== undefined && options !== null && options.box !== undefined) {
            box = String(options.box);
            if (!BOXES.includes(box)) throw new TypeError(`ResizeObserver.observe: '${box}' (value of 'box' member of ResizeObserverOptions) is not a valid value for enumeration ResizeObserverBoxOptions.`);
          }
          if (st.observations.length === 0) addResizeObserver(this);
          const i = st.observations.findIndex(o => o.target === target);
          if (i >= 0) {
            // the same box: kept as it is, with its last reported size
            if (st.observations[i].box === box) return;
            st.observations.splice(i, 1);
          }
          st.observations.push({ target, box, last: [-1, -1] });
          scheduleNotification();
        },
        unobserve(target) {
          const st = observerOf(this, "unobserve");
          if (arguments.length < 1) throw new TypeError("ResizeObserver.unobserve: At least 1 argument required, but only 0 passed");
          if (!isElement(target)) throw new TypeError("ResizeObserver.unobserve: Argument 1 does not implement interface Element.");
          const i = st.observations.findIndex(o => o.target === target);
          if (i < 0) return;
          st.observations.splice(i, 1);
          if (st.observations.length === 0) removeResizeObserver(this);
        },
        disconnect() {
          const st = observerOf(this, "disconnect");
          const registered = st.observations.length > 0;
          st.observations = [];
          st.active = [];
          if (registered) removeResizeObserver(this);
        },
      };
      for (const name of ["observe", "unobserve", "disconnect"]) defineOwn(proto, name, { value: methods[name], writable: true, enumerable: true, configurable: true });
      defineOwn(proto, "constructor", { value: ResizeObserver, writable: true, enumerable: false, configurable: true });
      defineOwn(proto, Symbol.toStringTag, { value: "ResizeObserver", configurable: true });
      defineOwn(ResizeObserver, "prototype", { writable: false, enumerable: false, configurable: false });
    }
    define(global, "ResizeObserver", ResizeObserver);

    // Document::GatherAllActiveResizeObservations: each observer's observations whose size is not the
    // last reported, deeper than `depth` (the others skipped); one layout read for all of them
    const gather = depth => {
      const all = [];
      for (const observer of resizeDocObservers) {
        const st = resizeObserverStates.get(observer);
        st.active = [];
        st.skipped = false;
        for (const o of st.observations) all.push([st, o]);
      }
      const boxes = __mrtResizeBoxes(all.map(([, o]) => o.target), true);
      let any = false;
      all.forEach(([st, o], i) => {
        const [inline, block] = sizeOf(boxes, i, o.box);
        if (inline === o.last[0] && block === o.last[1]) return;
        if (nodeDepth(o.target) > depth) {
          st.active.push(o);
          any = true;
        } else {
          st.skipped = true;
        }
      });
      return any;
    };
    // Document::BroadcastAllActiveResizeObservations: each observer with active observations gets
    // its entries, their sizes read from the frames as they are, without a flush (what an earlier
    // callback changed shows only if something flushed since); the last reported size is the observed
    // box's. Returns the shallowest depth reported.
    const broadcast = () => {
      let shallowest = Infinity;
      for (const observer of resizeDocObservers.slice()) {
        const st = resizeObserverStates.get(observer);
        if (st.active.length === 0) continue;
        const active = st.active;
        const boxes = __mrtResizeBoxes(active.map(o => o.target), false);
        const entries = active.map((o, i) => {
          o.last = sizeOf(boxes, i, o.box);
          shallowest = mathMin(shallowest, nodeDepth(o.target));
          return makeEntry(o.target, boxes, i);
        });
        st.active = [];
        st.skipped = false;
        global.__mrt.enterCallback();
        try { st.callback.call(observer, entries, observer); }
        catch (e) { __mrtReportException(st.callback, e, "uncaught exception in a ResizeObserver:"); }
        global.__mrt.leaveCallback();
      }
      return shallowest;
    };
    function notifyResizeObservers() {
      let depth = 0;
      while (gather(depth)) depth = broadcast();
      if (resizeDocObservers.some(o => resizeObserverStates.get(o).skipped)) {
        global.__mrt.reportScriptError({ message: "ResizeObserver loop completed with undelivered notifications.", filename: "", lineno: 0, colno: 0, bubbles: false, cancelable: false });
        scheduleNotification();
      }
    }
    // @END resizeobserver
    });
    global.__mrt.restoreResizeObservers = observers => {
      makeResizeObservers();
      resizeObserverHooks.restore(observers);
    };
  }

  // ---- IntersectionObserver (Gecko's dom/base/DOMIntersectionObserver.cpp) ----
  //
  // An observer keeps its targets in the order observe() was called, each with the threshold index
  // last seen (-2 at first, so the first update always queues an entry). The document keeps its
  // observers in order from their first observe() until their last target goes (Connect,
  // Disconnect). The refresh tick (prelude.js) runs update(), Gecko's Document::UpdateIntersections:
  // each observer's Update queues an entry for each target whose threshold index changed, then a
  // task calls each observer with its queued entries (NotifyIntersectionObservers). observe() asks
  // for a tick (EnsureIntersectionObservationsUpdateHappens); so does a change of the DOM while
  // observers are registered (the refresh driver's layout phase implies the update).
  // The geometry comes from __mrtIntersections (Host::intersections): per target, in app units,
  // [computed, rootBounds, the target's rectangle, intersects, the intersection rectangle].
  // A scroll of the document (rootScroll) moves the targets: the canvas frame is placed at minus it,
  // and the next tick updates. Not done: element scroll containers (GAPS B155);
  // a frame of another origin runs in its own runtime, so its implicit root is its own viewport;
  // content-visibility (GAPS B77); an exception in the callback goes to the console (GAPS B31).
  if (!isWorker) {
    const intersectionObservers = share("intersectionObservers", () => ({ docs: [], scheduled: false, generation: -1 }));
    const intersectionObserverStates = share("intersectionObserverStates", () => new WeakMap());
    const UNINITIALIZED = -2;
    // this window's document's observers (Document::mIntersectionObservers), registered with the tick
    const intersectionDocObservers = [];
    const intersectionDocEntry = { win: global, observers: intersectionDocObservers, update: () => updateIntersections() };
    const scheduleUpdate = () => { intersectionObservers.scheduled = true; };
    // Element and Document of any window of the runtime (a frame's elements too): the native
    // nodeType getter's brand check
    const nodeTypeGetter = objectGetOwnPropertyDescriptor(Node.prototype, "nodeType").get;
    const nodeTypeOf = v => {
      if (v === null || typeof v !== "object") return 0;
      try { return nodeTypeGetter.call(v); } catch (e) { return 0; }
    };
    const isElement = v => nodeTypeOf(v) === 1;
    const isDocument = v => nodeTypeOf(v) === 9;

    // Servo_IntersectionObserverMargin_Parse: one to four px lengths or percentages (a bare number,
    // even 0, is refused); kept as Servo keeps them (f32 lengths, percentages as fractions)
    const MARGIN_TOKEN = /^([+-]?(?:\d+(?:\.\d+)?|\.\d+)(?:[eE][+-]?\d+)?)(px|%)$/i;
    const parseMargin = text => {
      const parts = text.replace(/\/\*[\s\S]*?\*\//g, " ").split(/[ \t\n\r\f]+/).filter(Boolean);
      if (parts.length === 0) return [[0, false], [0, false], [0, false], [0, false]];
      if (parts.length > 4) return null;
      const values = [];
      for (const p of parts) {
        const m = MARGIN_TOKEN.exec(p);
        if (!m) return null;
        const percent = m[2] === "%";
        values.push([percent ? mathFround(mathFround(Number(m[1]) / 100) * 100) : mathFround(Number(m[1])), percent]);
      }
      const [t, r = t, b = t, l = r] = values;
      return [t, r, b, l];
    };
    // Servo_IntersectionObserverMargin_ToString: all four sides, numbers as cssparser writes an f32
    // (an integer as one, otherwise six significant digits)
    const serializeNumber = v => (numberIsInteger(v) ? String(v) : String(Number(v.toPrecision(6))));
    const serializeMargin = m => m.map(([v, percent]) => serializeNumber(v) + (percent ? "%" : "px")).join(" ");
    // the restricted doubles of the threshold member, and their range
    const finite = (v, what) => {
      const n = Number(v);
      if (!numberIsFinite(n)) throw new TypeError(`IntersectionObserver constructor: ${what} is not a finite floating-point value.`);
      return n;
    };

    const observerOf = (self, member) => {
      const st = self !== null && typeof self === "object" ? intersectionObserverStates.get(self) : undefined;
      if (!st) throw new TypeError(`'${member}' called on an object that does not implement interface IntersectionObserver.`);
      return st;
    };

    // IntersectionObserverEntry: no constructor; [Constant] members on the prototype
    const intersectionEntryStates = new WeakMap();
    const ENTRY_MEMBERS = ["time", "rootBounds", "boundingClientRect", "intersectionRect", "isIntersecting", "intersectionRatio", "target"];
    const IntersectionObserverEntry = function IntersectionObserverEntry() { throw new TypeError("Illegal constructor."); };
    {
      const proto = IntersectionObserverEntry.prototype;
      delete proto.constructor;
      for (const k of ENTRY_MEMBERS) {
        const get = objectGetOwnPropertyDescriptor({ get [k]() {
          const st = this !== null && typeof this === "object" ? intersectionEntryStates.get(this) : undefined;
          if (!st) throw new TypeError(`'get ${k}' called on an object that does not implement interface IntersectionObserverEntry.`);
          return st[k];
        } }, k).get;
        defineOwn(proto, k, { get, enumerable: true, configurable: true });
      }
      defineOwn(proto, "constructor", { value: IntersectionObserverEntry, writable: true, enumerable: false, configurable: true });
      defineOwn(proto, Symbol.toStringTag, { value: "IntersectionObserverEntry", configurable: true });
      defineOwn(IntersectionObserverEntry, "prototype", { writable: false, enumerable: false, configurable: false });
    }
    define(global, "IntersectionObserverEntry", IntersectionObserverEntry);
    // DOMRect::SetLayoutRect: app units to CSS px in 1/65536 px steps (the far edges rounded too)
    const layoutRect = (a, at) => {
      const px = v => mathRound(v * (65536 / 60)) / 65536;
      const x = px(a[at]), y = px(a[at + 1]);
      return makeRect(DOMRect.prototype, true, x, y, px(a[at] + a[at + 2]) - x, px(a[at + 1] + a[at + 3]) - y);
    };

    const IntersectionObserver = function IntersectionObserver(callback) {
      if (new.target === undefined) throw new TypeError("IntersectionObserver constructor: 'new' is required");
      if (arguments.length < 1) throw new TypeError("IntersectionObserver constructor: At least 1 argument required, but only 0 passed");
      if (callback === null || (typeof callback !== "object" && typeof callback !== "function")) throw new TypeError("IntersectionObserver constructor: Argument 1 is not an object.");
      if (typeof callback !== "function") throw new TypeError("IntersectionObserver constructor: Argument 1 is not callable.");
      // IntersectionObserverInit, its members read in order
      const options = arguments[1];
      if (options !== undefined && options !== null && typeof options !== "object" && typeof options !== "function") {
        throw new TypeError("IntersectionObserver constructor: Argument 2 can't be converted to a dictionary.");
      }
      const member = k => (options === undefined || options === null ? undefined : options[k]);
      let root = member("root");
      if (root === undefined || root === null) root = null;
      else if (!isElement(root) && !isDocument(root)) {
        throw new TypeError("IntersectionObserver constructor: 'root' member of IntersectionObserverInit could not be converted to any of: Element, Document.");
      }
      const rootMarginText = member("rootMargin") === undefined ? "0px" : String(member("rootMargin"));
      const scrollMarginText = member("scrollMargin") === undefined ? "0px" : String(member("scrollMargin"));
      const threshold = member("threshold");
      let thresholds;
      const iterator = threshold !== null && (typeof threshold === "object" || typeof threshold === "function") ? threshold[Symbol.iterator] : undefined;
      if (iterator !== undefined && iterator !== null) {
        thresholds = [];
        for (const v of threshold) thresholds.push(finite(v, "Element of sequence<double> branch of (double or sequence<double>)"));
      } else {
        thresholds = [threshold === undefined ? 0 : finite(threshold, "Double branch of (double or sequence<double>)")];
      }
      const rootMargin = parseMargin(rootMarginText);
      if (!rootMargin) throw new DOMException("IntersectionObserver constructor: rootMargin must be specified in pixels or percent.", "SyntaxError");
      const scrollMargin = parseMargin(scrollMarginText);
      if (!scrollMargin) throw new DOMException("IntersectionObserver constructor: scrollMargin must be specified in pixels or percent.", "SyntaxError");
      if (thresholds.some(t => t < 0 || t > 1)) throw new RangeError("IntersectionObserver constructor: Threshold values must all be in the range [0, 1].");
      thresholds.sort((a, b) => a - b);
      if (thresholds.length === 0) thresholds.push(0);
      const proto = new.target.prototype;
      const self = objectCreate(proto !== null && typeof proto === "object" ? proto : IntersectionObserver.prototype);
      // targets: { target, index } in observe() order; queued: the entries not yet delivered
      intersectionObserverStates.set(self, { callback, root, rootMargin, scrollMargin, thresholds, thresholdsArray: null, targets: [], queued: [], connected: false });
      return self;
    };
    IntersectionObserver.prototype = {};
    {
      const proto = IntersectionObserver.prototype;
      // Connect and Disconnect: the document's list
      const connect = (self, st) => {
        if (st.connected) return;
        st.connected = true;
        if (!intersectionObservers.docs.includes(intersectionDocEntry)) intersectionObservers.docs.push(intersectionDocEntry);
        intersectionDocObservers.push(self);
      };
      const disconnect = (self, st) => {
        if (!st.connected) return;
        st.connected = false;
        st.targets = [];
        const i = intersectionDocObservers.indexOf(self);
        if (i >= 0) intersectionDocObservers.splice(i, 1);
      };
      const methods = {
        observe(target) {
          const st = observerOf(this, "observe");
          if (arguments.length < 1) throw new TypeError("IntersectionObserver.observe: At least 1 argument required, but only 0 passed");
          if (target === null || typeof target !== "object") throw new TypeError("IntersectionObserver.observe: Argument 1 is not an object.");
          if (!isElement(target)) throw new TypeError("IntersectionObserver.observe: Argument 1 does not implement interface Element.");
          if (st.targets.some(t => t.target === target)) return;
          st.targets.push({ target, index: UNINITIALIZED });
          connect(this, st);
          scheduleUpdate();
        },
        unobserve(target) {
          const st = observerOf(this, "unobserve");
          if (arguments.length < 1) throw new TypeError("IntersectionObserver.unobserve: At least 1 argument required, but only 0 passed");
          if (target === null || typeof target !== "object") throw new TypeError("IntersectionObserver.unobserve: Argument 1 is not an object.");
          if (!isElement(target)) throw new TypeError("IntersectionObserver.unobserve: Argument 1 does not implement interface Element.");
          const i = st.targets.findIndex(t => t.target === target);
          if (i < 0) return;
          st.targets.splice(i, 1);
          if (st.targets.length === 0) disconnect(this, st);
        },
        disconnect() {
          disconnect(this, observerOf(this, "disconnect"));
        },
        takeRecords() {
          const st = observerOf(this, "takeRecords");
          const records = st.queued;
          st.queued = [];
          return records;
        },
      };
      for (const name of ["observe", "unobserve", "disconnect", "takeRecords"]) defineOwn(proto, name, { value: methods[name], writable: true, enumerable: true, configurable: true });
      // the operations, then the attributes, as Gecko's bindings define them here
      const attributes = {
        root: st => st.root,
        rootMargin: st => serializeMargin(st.rootMargin),
        scrollMargin: st => serializeMargin(st.scrollMargin),
        // [Cached]: the same array each time
        thresholds: st => st.thresholdsArray || (st.thresholdsArray = st.thresholds.slice()),
      };
      for (const [k, read] of objectEntries(attributes)) {
        const get = objectGetOwnPropertyDescriptor({ get [k]() { return read(observerOf(this, `get ${k}`)); } }, k).get;
        defineOwn(proto, k, { get, enumerable: true, configurable: true });
      }
      defineOwn(proto, "constructor", { value: IntersectionObserver, writable: true, enumerable: false, configurable: true });
      defineOwn(proto, Symbol.toStringTag, { value: "IntersectionObserver", configurable: true });
      defineOwn(IntersectionObserver, "prototype", { writable: false, enumerable: false, configurable: false });
    }
    define(global, "IntersectionObserver", IntersectionObserver);

    // DOMIntersectionObserver::Update: each target's threshold index from its intersection ratio
    // (areas in app units); an entry queued when the index changed, its isIntersecting the index > 0
    const updateObserver = (st, time) => {
      if (st.targets.length === 0) return;
      const margins = [...st.rootMargin.flatMap(([v, p]) => [v, p ? 1 : 0]), ...st.scrollMargin.flatMap(([v, p]) => [v, p ? 1 : 0])];
      const g = __mrtIntersections(document, st.root, margins, st.targets.map(t => t.target));
      st.targets.forEach((t, i) => {
        const at = i * 14;
        const intersects = g[at + 9] === 1;
        const targetArea = g[at + 7] * g[at + 8];
        const intersectionArea = intersects ? g[at + 12] * g[at + 13] : 0;
        const ratio = targetArea > 0 ? mathMin(intersectionArea / targetArea, 1) : intersects ? 1 : 0;
        let index = -1;
        if (intersects) {
          index = st.thresholds.findIndex(v => v > ratio);
          if (index < 0) index = st.thresholds.length;
          // below every threshold but intersecting counts as not intersecting (w3c/IntersectionObserver#432)
          if (index === 0) index = -1;
        }
        if (index === t.index) return;
        t.index = index;
        const entry = objectCreate(IntersectionObserverEntry.prototype);
        intersectionEntryStates.set(entry, {
          time, rootBounds: layoutRect(g, at + 1), boundingClientRect: layoutRect(g, at + 5),
          intersectionRect: intersects ? layoutRect(g, at + 10) : makeRect(DOMRect.prototype, true, 0, 0, 0, 0),
          isIntersecting: index > 0, intersectionRatio: ratio, target: t.target,
        });
        st.queued.push(entry);
      });
    };
    // Document::UpdateIntersections, then NotifyIntersectionObservers as a task of its own: each
    // observer of the list as it is then, called with the entries queued (none: not called)
    // (a persistent checkpoint saves a pending delivery as a timer of kind "intersections" and queues
    // this function again: task 80601)
    function intersectionDelivery() {
      for (const observer of intersectionDocObservers.slice()) {
        const st = intersectionObserverStates.get(observer);
        if (st.queued.length === 0) continue;
        const entries = st.queued;
        st.queued = [];
        global.__mrt.enterCallback();
        try { st.callback.call(observer, entries, observer); }
        catch (e) { __mrtReportException(st.callback, e, "uncaught exception in an IntersectionObserver:"); }
        global.__mrt.leaveCallback();
      }
    }
    function updateIntersections() {
      const time = performance.now();
      for (const observer of intersectionDocObservers) updateObserver(intersectionObserverStates.get(observer), time);
      global.__mrt.queueTask(intersectionDelivery);
    }
    // A persistent checkpoint's observers (task 80601, src/checkpoint/restore.js): those the document
    // had, in its order, registered again before any page code runs (their states, `connected` among
    // them, are put in intersectionObserverStates by the loader's tables step); and the delivery task.
    global.__mrt.restoreIntersectionObservers = observers => {
      for (const observer of observers) {
        if (!intersectionObservers.docs.includes(intersectionDocEntry)) intersectionObservers.docs.push(intersectionDocEntry);
        intersectionDocObservers.push(observer);
      }
    };
    global.__mrt.intersectionDelivery = intersectionDelivery;
  }

  // The rest of Firefox's console (the C++ layer has log, info, warn and error): the printing ones
  // print as log, the others do nothing
  for (const name of ["debug", "trace", "dir", "dirxml", "table"]) {
    if (!console[name]) console[name] = console.log;
  }
  for (const name of ["assert", "clear", "count", "countReset", "group", "groupCollapsed", "groupEnd", "time", "timeEnd",
                      "timeLog", "timeStamp", "profile", "profileEnd"]) {
    if (!console[name]) console[name] = () => {};
  }

  // HTMLMediaElement (<video> and <audio>; a read on another object, such as a subclass's
  // prototype, gets undefined and a write makes an own property): nothing is decoded. play() is refused as Firefox refuses it with autoplay blocked
  // (media.autoplay.default = 5 in the harnesses); the state reads say "nothing loaded, paused".
  const isMedia = el => el.tagName === "VIDEO" || el.tagName === "AUDIO";
  // Backend answers, asked once per media type: [MediaSource.isTypeSupported, canPlayType].
  // Firefox uses its platform codecs; standalone has no playback transport and supports no types.
  const mediaTypes = new Map();
  const mediaTypeAnswer = type => {
    type = String(type);
    let a = mediaTypes.get(type);
    if (!a) {
      try { a = bridge("mediaType", { type }); } catch (e) { a = [false, ""]; }
      // HTTP answers include a backend epoch and availability. Do not cache
      // detached negatives; viewer lifecycle also invalidates attached entries.
      if (a[3] !== false) mediaTypes.set(type, a);
    }
    return a;
  };
  // HTMLMediaElement::AbortExistingLoads, at the start of a load (load(), a new src) of an element
  // whose networkState is not EMPTY (a MediaSource attached, or a src): at 0, paused, not seeking,
  // not ended, HAVE_NOTHING, as the tab's element is then (task 0bec4: YouTube's next short, a new
  // MediaSource in the same <video>, read the last short's position and played from there). A load
  // of an element with no source (YouTube's load() before it attaches one) leaves it as it is.
  // `hadSource`: the element had a source before this load (its networkState was not EMPTY).
  function abortExistingLoad(el, hadSource) {
    if (!el._mediaSource && !el._mediaBlob && !hadSource) return;
    mediaLink.abortWaiting(el);
    el._currentTime = 0; el._mediaAt = clockNow();
    el._paused = true; el._seeking = false; el._ended = false; el._readyState = 0;
  }
  // With the bridge tab as the page's screen (realsite --interactive), a media element plays in the
  // tab instead (SPEC decision 26): see "Media in the bridge tab" by the mirror, below.
  // (native stand-ins over the piece "media"; play rejects its promise for another `this`)
  if (!isWorker) for (const [name, kind, length] of [["play", "promise", 0], ["pause", "method", 0], ["load", "method", 0], ["canPlayType", "method", 1]]) {
    lazyMember(HTMLMediaElement.prototype, name, kind, length, LAZY_MEDIA);
  }
  // MediaError (dom/html/MediaError.cpp): what a media element's `error` is; nothing loads here, so
  // none is ever made, but its constants are read by players
  class MediaError {
    constructor() { brand(this, MediaError); throw new TypeError("Illegal constructor."); }
    get code() { return this._code; }
    get message() { return this._message || ""; }
  }
  objectEntries({ MEDIA_ERR_ABORTED: 1, MEDIA_ERR_NETWORK: 2, MEDIA_ERR_DECODE: 3, MEDIA_ERR_SRC_NOT_SUPPORTED: 4 }).forEach(([k, v]) => {
    defineOwn(MediaError, k, { value: v, enumerable: true });
    defineOwn(MediaError.prototype, k, { value: v, enumerable: true });
  });
  define(global, "MediaError", MediaError);

  // ---- Media Source Extensions (dom/media/mediasource), SPEC decisions 11 and 26 ----
  //
  // MediaSource, SourceBuffer and SourceBufferList as Gecko's, with its checks and events, but no
  // demuxer: appended bytes are counted and dropped, as a segment can be fetched again; `buffered`
  // stays empty. What a page can observe without parsing is kept: readyState, duration, updating.
  // The media element reaches HAVE_METADATA once every SourceBuffer has had its first append, which
  // MSE requires to be an initialization segment. Interactive mode forwards real decoding;
  // HTTP mode additionally retains a bounded reconstruction cache in mediaLink below.
  // Events are tasks (QueueAsyncSimpleEvent).
  const domError = name => new DOMException(name === "InvalidStateError" ? "An attempt was made to use an object that is not, or is no longer, usable"
    : name === "NotFoundError" ? "The object can not be found here." : "Operation is not supported", name);
  const queueEvent = (target, type) => global.__mrt.queueTask(eventTask(target, type, null, "Event"));
  // The tasks that end a SourceBuffer's append or remove when no media link has it (StopUpdating); an
  // append's does nothing once an abort or a newer append replaced its token. (task 9f3f1: makers
  // whose scopes capture.js savedTask knows, kinds sourceBufferAppend and sourceBufferRemove)
  const sourceBufferAppendTask = (appendTaskBuffer, appendTaskToken) => () => {
    if (appendTaskBuffer._appending !== appendTaskToken) return;
    appendTaskBuffer._appending = null;
    appendTaskBuffer._appends++;
    appendTaskBuffer._updating = false;
    queueEvent(appendTaskBuffer, "update");
    queueEvent(appendTaskBuffer, "updateend");
    appendTaskBuffer._ms._initializationSegmentReceived();
  };
  const sourceBufferRemoveTask = removeTaskBuffer => () => {
    removeTaskBuffer._updating = false;
    queueEvent(removeTaskBuffer, "update");
    queueEvent(removeTaskBuffer, "updateend");
  };
  class TimeRanges {
    constructor(ranges = []) { brand(this, TimeRanges); this._ranges = ranges; }
    get length() { return this._ranges.length; }
    start(i) { if (i >= this._ranges.length) throw new DOMException(`TimeRanges.start: Index is out of range`, "IndexSizeError"); return this._ranges[i][0]; }
    end(i) { if (i >= this._ranges.length) throw new DOMException(`TimeRanges.end: Index is out of range`, "IndexSizeError"); return this._ranges[i][1]; }
  }
  define(global, "TimeRanges", TimeRanges);
  class SourceBufferList extends EventTarget {
    constructor() { super(); brand(this, SourceBufferList); this._list = []; }
    get length() { return this._list.length; }
    _append(sb) { this[this._list.length] = sb; this._list.push(sb); queueEvent(this, "addsourcebuffer"); }
    _remove(sb) {
      const i = this._list.indexOf(sb);
      if (i < 0) return;
      this._list.splice(i, 1);
      for (let j = 0; j <= this._list.length; j++) { if (j < this._list.length) this[j] = this._list[j]; else delete this[j]; }
      queueEvent(this, "removesourcebuffer");
    }
    [Symbol.iterator]() { return this._list[Symbol.iterator](); }
  }
  class SourceBuffer extends EventTarget {
    constructor(mediaSource, type) {
      super();
      brand(this, SourceBuffer);
      this._ms = mediaSource; this._type = type; this._updating = false; this._appends = 0;
      this._mode = "segments"; this._timestampOffset = 0; this._appendWindowStart = 0; this._appendWindowEnd = Infinity;
    }
    get updating() { return this._updating; }
    get buffered() { if (!this._ms) throw domError("InvalidStateError"); return new TimeRanges(this._ranges || []); }
    get mode() { return this._mode; }
    set mode(v) {
      if (!this._ms || this._updating) throw domError("InvalidStateError");
      if (this._ms._readyState === "ended") this._ms._setReadyState("open");
      this._mode = v;
      mediaLink.msOp(this._ms, { o: "sbset", sb: mediaLink.id(this), name: "mode", value: mediaNum(this._mode) });
    }
    get timestampOffset() { return this._timestampOffset; }
    set timestampOffset(v) {
      if (!this._ms || this._updating) throw domError("InvalidStateError");
      if (this._ms._readyState === "ended") this._ms._setReadyState("open");
      this._timestampOffset = +v;
      mediaLink.msOp(this._ms, { o: "sbset", sb: mediaLink.id(this), name: "timestampOffset", value: mediaNum(this._timestampOffset) });
    }
    get appendWindowStart() { return this._appendWindowStart; }
    set appendWindowStart(v) {
      if (!this._ms || this._updating) throw domError("InvalidStateError");
      if (!(v >= 0) || v >= this._appendWindowEnd) throw new TypeError("Invalid appendWindowStart value");
      this._appendWindowStart = +v;
      mediaLink.msOp(this._ms, { o: "sbset", sb: mediaLink.id(this), name: "appendWindowStart", value: mediaNum(this._appendWindowStart) });
    }
    get appendWindowEnd() { return this._appendWindowEnd; }
    set appendWindowEnd(v) {
      if (!this._ms || this._updating) throw domError("InvalidStateError");
      if (numberIsNaN(+v) || v <= this._appendWindowStart) throw new TypeError("Invalid appendWindowEnd value");
      this._appendWindowEnd = +v;
      mediaLink.msOp(this._ms, { o: "sbset", sb: mediaLink.id(this), name: "appendWindowEnd", value: mediaNum(this._appendWindowEnd) });
    }
    // PrepareAppend, then the append completes in a later task (StartUpdating, StopUpdating); the
    // data is not demuxed here. With the bridge tab as the screen, bytes go to its SourceBuffer
    // (HTTP mode also retains bounded encoded commands for reconnect)
    // and the append completes when the tab's does (_tabDone)
    appendBuffer(data) {
      if (!this._ms || this._updating) throw domError("InvalidStateError");
      if (this._ms._element && this._ms._element._error) throw domError("InvalidStateError");
      // Gecko refuses only an append larger than the buffer's eviction threshold (PrepareAppend,
      // TrackBuffersManager::EvictData: media.mediasource.eviction_threshold, 150 MB for a video
      // buffer, 20 MB for an audio one); the viewer gets a larger one in pieces (mediaLink.flush)
      if (env.httpViewer && (data?.byteLength || 0) > (/^\s*audio\//i.test(this._type) ? 20 : 150) * 1024 * 1024) throw domError("QuotaExceededError");
      if (this._ms._readyState === "ended") this._ms._setReadyState("open");
      this._updating = true;
      queueEvent(this, "updatestart");
      if (mediaLink.on() && this._ms._element) {
        const bytes = ArrayBuffer.isView(data) ? new Uint8Array(data.buffer, data.byteOffset, data.byteLength) : new Uint8Array(data);
        this._n = (this._n || 0) + 1;
        this._op = "append";
        mediaLink.stats.bytes += bytes.length;
        // in pieces of at most MEDIA_PIECE bytes, appended in turn (a byte stream may be cut
        // anywhere); the append ends with its last piece's (B220, task f378d: Instagram's reel
        // segments of 4.1 to 7.6 MiB were refused on every retry, and the reel never started)
        const last = mathMax(0, mathCeil(bytes.length / MEDIA_PIECE) - 1);
        for (let part = 0; part <= last; part++) {
          const op = { o: "append", sb: mediaLink.id(this), n: this._n, b64: toBase64(bytes.subarray(part * MEDIA_PIECE, (part + 1) * MEDIA_PIECE)) };
          if (last) objectAssign(op, { part, more: part < last });
          mediaLink.msOp(this._ms, op);
        }
        return;
      }
      global.__mrt.queueTask(sourceBufferAppendTask(this, this._appending = {}));
    }
    abort() {
      if (!this._ms || this._ms._readyState !== "open") throw domError("InvalidStateError");
      this._abortBufferAppend();
      this._appendWindowStart = 0;
      this._appendWindowEnd = Infinity;
    }
    _abortBufferAppend() {
      if (!this._updating) return;
      if (this._n) mediaLink.msOp(this._ms, { o: "abort", sb: mediaLink.id(this), n:this._n });
      this._appending = null;
      this._updating = false;
      queueEvent(this, "abort");
      queueEvent(this, "updateend");
    }
    remove(start, end) {
      if (!this._ms || this._updating) throw domError("InvalidStateError");
      if (numberIsNaN(this._ms.duration)) throw new TypeError("Duration is NaN");
      if (start < 0 || start > this._ms.duration) throw new TypeError("Invalid start value");
      if (end <= start || numberIsNaN(+end)) throw new TypeError("Invalid end value");
      if (this._ms._readyState === "ended") this._ms._setReadyState("open");
      this._updating = true;
      queueEvent(this, "updatestart");
      if (mediaLink.on() && this._ms._element) {
        this._n = (this._n || 0) + 1;
        this._op = "remove";
        mediaLink.msOp(this._ms, { o: "remove", sb: mediaLink.id(this), n: this._n, start: mediaNum(+start), end: mediaNum(+end) });
        return;
      }
      global.__mrt.queueTask(sourceBufferRemoveTask(this));
    }
    // the tab's append or remove `n` ended (mediaEvents): the tab's ranges and the source's duration,
    // then update and updateend, or error and updateend; nothing for one aborted since
    _tabDone(m) {
      if (m.n !== this._n || !this._updating || (m.more && !m.error)) return;
      this._updating = false;
      this._ranges = m.buffered.map(r => r.map(mediaValue));
      if (this._ms && m.dur !== undefined) this._ms._duration = mediaValue(m.dur);
      if (m.error) { queueEvent(this, "error"); queueEvent(this, "updateend"); return; }
      if (this._op === "append") this._appends++;
      queueEvent(this, "update");
      queueEvent(this, "updateend");
    }
    changeType(type) {
      if (String(type) === "") throw new TypeError("Type must not be empty");
      if (!this._ms || this._updating) throw domError("InvalidStateError");
      if (!mediaTypeAnswer(type)[0]) throw new DOMException("Type not supported in MediaSource", "NotSupportedError");
      if (this._ms._readyState === "ended") this._ms._setReadyState("open");
      this._type = String(type);
      mediaLink.msOp(this._ms, { o: "changetype", sb: mediaLink.id(this), type: this._type });
    }
  }
  class MediaSource extends EventTarget {
    constructor() {
      super();
      brand(this, MediaSource);
      this._readyState = "closed"; this._duration = NaN; this._element = null;
      this._sourceBuffers = new SourceBufferList(); this._activeSourceBuffers = new SourceBufferList();
    }
    static isTypeSupported(type) { return String(type) !== "" && mediaTypeAnswer(type)[0]; }
    get readyState() { return this._readyState; }
    get sourceBuffers() { return this._sourceBuffers; }
    get activeSourceBuffers() { return this._activeSourceBuffers; }
    get duration() { return this._readyState === "closed" ? NaN : this._duration; }
    set duration(v) {
      v = +v;
      if (v < 0 || numberIsNaN(v)) throw new TypeError(`Invalid duration value ${v}`);
      if (this._readyState !== "open" || this._sourceBuffers._list.some(b => b._updating)) throw domError("InvalidStateError");
      // (in the tab, its element gets the durationchange, which comes back with it)
      if (mediaLink.on() && this._element) { this._duration = v; mediaLink.msOp(this, { o: "duration", value: mediaNum(v) }); return; }
      this._durationChange(v);
    }
    // DurationChange: the media element's duration change algorithm (no buffered frames here)
    _durationChange(v) {
      if (this._duration === v) return;
      this._duration = v;
      if (this._element) { this._element._duration = v; queueEvent(this._element, "durationchange"); }
    }
    addSourceBuffer(type) {
      type = String(type);
      if (type === "") throw new TypeError("Empty type");
      if (!mediaTypeAnswer(type)[0]) throw new DOMException("Type not supported in MediaSource", "NotSupportedError");
      if (this._readyState !== "open") throw domError("InvalidStateError");
      const sb = new SourceBuffer(this, type);
      this._sourceBuffers._append(sb);
      this._activeSourceBuffers._append(sb);
      mediaLink.msOp(this, { o: "addsb", sb: mediaLink.id(sb), type });
      return sb;
    }
    removeSourceBuffer(sb) {
      if (!this._sourceBuffers._list.includes(sb)) throw domError("NotFoundError");
      sb._abortBufferAppend();
      mediaLink.msOp(this, { o: "rmsb", sb: mediaLink.id(sb) });
      this._activeSourceBuffers._remove(sb);
      this._sourceBuffers._remove(sb);
      sb._ms = null;
    }
    endOfStream(error) {
      if (this._readyState !== "open" || this._sourceBuffers._list.some(b => b._updating)) throw domError("InvalidStateError");
      if (error !== undefined && error !== "network" && error !== "decode") {
        this._setReadyState("ended");
        throw new TypeError(`MediaSource.endOfStream: '${error}' (value of argument 1) is not a valid value for enumeration MediaSourceEndOfStreamError.`);
      }
      this._setReadyState("ended");
      mediaLink.msOp(this, { o: "eos", error });
    }
    setLiveSeekableRange(start, end) { if (this._readyState !== "open") throw domError("InvalidStateError"); if (start < 0 || start > end) throw new TypeError("Invalid start value"); }
    clearLiveSeekableRange() { if (this._readyState !== "open") throw domError("InvalidStateError"); }
    // SetReadyState: sourceopen, sourceended, sourceclose
    _setReadyState(state) {
      const old = this._readyState;
      this._readyState = state;
      if (state === "open" && (old === "closed" || old === "ended")) queueEvent(this, "sourceopen");
      else if (state === "ended" && old === "open") queueEvent(this, "sourceended");
      else if (state === "closed" && old !== "closed") queueEvent(this, "sourceclose");
    }
    // Attach (HTMLMediaElement's resource selection with a MediaSource URL)
    _attach(element) {
      if (this._readyState !== "closed") return false;
      this._element = element;
      // (with the bridge tab, the source opens when the tab's does, after its element's loadstart:
      // mediaEvents)
      if (mediaLink.on()) mediaLink.send(element, { o: "attach", ms: mediaLink.id(this) });
      else this._setReadyState("open");
      return true;
    }
    // `quiet`: the element's load() detaches it, and its `load` op tells the tab (mediaLoad)
    _detach(quiet) {
      if (!this._element) return;
      if (mediaLink.on() && !quiet) mediaLink.send(this._element, { o: "detach", ms:mediaLink.id(this) });
      this._element = null;
      this._duration = NaN;
      for (const sb of [...this._sourceBuffers._list]) { this._activeSourceBuffers._remove(sb); this._sourceBuffers._remove(sb); sb._ms = null; }
      this._setReadyState("closed");
    }
    // the element's HAVE_METADATA once every source buffer has its initialization segment
    _initializationSegmentReceived() {
      const el = this._element;
      if (mediaLink.on() || !el || this._metadata || !this._sourceBuffers._list.length || this._sourceBuffers._list.some(b => !b._appends)) return;
      this._metadata = true;
      el._readyState = 1;
      queueEvent(el, "loadedmetadata");
    }
  }
  define(global, "MediaSource", MediaSource);
  define(global, "SourceBuffer", SourceBuffer);
  define(global, "SourceBufferList", SourceBufferList);
  // MediaCapabilities (dom/media/mediacapabilities): decodingInfo checks the configuration as
  // Gecko's IsValidMediaDecodingConfiguration does and answers each track from the same backend
  // answers as isTypeSupported ("media-source") and canPlayType ("file"), as
  // CheckVideoDecodeSupport and CheckAudioDecodeSupport do. A supported track is smooth; a video
  // track is power efficient at 640 x 480 or less (kLowResolutionPixelCount; the backend's hardware
  // decoding is not asked, GAPS B375), an audio track always. No webrtc decoding, no encoding and
  // no key systems: those answer unsupported. hls.js (Dailymotion's player, task 10818) filters
  // its levels with decodingInfo and stopped at the manifest without it.
  if (!isWorker) {
    const MediaCapabilities = function MediaCapabilities() { throw new TypeError("Illegal constructor."); };
    const isMediaCapabilities = new WeakSet();
    const brandError = member => new TypeError(`'${member}' called on an object that does not implement interface MediaCapabilities.`);
    // a MIME type's [type/subtype, {parameter: value}], null when it does not parse (MIME Sniffing
    // #parse-a-mime-type, as MediaExtendedMIMEType's parser takes it)
    const parseMime = text => {
      const m = /^\s*([^\s\/;]+)\/([^\s;]+)\s*((?:;.*)?)$/.exec(String(text));
      if (!m) return null;
      const params = new Map();
      for (const part of m[3].split(";").slice(1)) {
        const eq = part.indexOf("=");
        if (eq < 0) continue;
        let v = part.slice(eq + 1).trim();
        if (v.length >= 2 && v[0] === '"' && v[v.length - 1] === '"') v = v.slice(1, -1);
        params.set(part.slice(0, eq).trim().toLowerCase(), v);
      }
      return { type: (m[1] + "/" + m[2]).toLowerCase(), major: m[1].toLowerCase(), params };
    };
    // MediaCapabilitiesValidation.cpp's kContainerTypes and kSingleWebRTCCodecTypes
    const CONTAINERS = new Set(["video/mkv", "video/mp4", "video/webm", "video/mpeg", "audio/ogg", "audio/mp4", "audio/webm", "audio/mpeg"]);
    const SINGLE_CODECS = new Set(["audio/g711-alaw", "audio/g711-mlaw", "audio/g722", "audio/opus", "audio/pcma", "audio/pcmu",
      "video/av1", "video/h264", "video/vp8", "video/vp9"]);
    const dictMember = (dict, name, iface) => {
      const v = dict[name];
      if (v === undefined) throw new TypeError(`MediaCapabilities.decodingInfo: Missing required '${name}' member of ${iface}.`);
      return v;
    };
    // CheckMIMETypeValidity, for a non-webrtc track of kind `major` ("audio" or "video")
    const validTrackType = (contentType, major) => {
      const mime = parseMime(contentType);
      if (!mime || mime.major !== major) return null;
      if (SINGLE_CODECS.has(mime.type) && mime.params.size) return null;
      if (CONTAINERS.has(mime.type)) {
        const codecs = mime.params.get("codecs");
        if (mime.params.size !== 1 || !codecs || codecs.includes(",")) return null;
      }
      return mime;
    };
    const unsupported = () => ({ supported: false, smooth: false, powerEfficient: false, keySystemAccess: null });
    // MediaCapabilities::DecodingInfo; its exceptions reject the promise
    const decodingInfo = (self, config) => {
      if (self === null || typeof self !== "object" || !isMediaCapabilities.has(self)) throw brandError("decodingInfo");
      if (config === undefined || config === null) config = {};
      if (typeof config !== "object" && typeof config !== "function") {
        throw new TypeError("MediaCapabilities.decodingInfo: Argument 1 can't be converted to a dictionary.");
      }
      // MediaDecodingConfiguration, members in WebIDL order (audio, video, then the derived keySystemConfiguration and type)
      const audio = config.audio, video = config.video;
      let audioConf = null, videoConf = null;
      if (audio !== undefined) {
        audioConf = { contentType: String(dictMember(audio, "contentType", "AudioConfiguration")) };
      }
      if (video !== undefined) {
        const bitrate = dictMember(video, "bitrate", "VideoConfiguration");
        const contentType = String(dictMember(video, "contentType", "VideoConfiguration"));
        const framerate = +dictMember(video, "framerate", "VideoConfiguration");
        const height = dictMember(video, "height", "VideoConfiguration") >>> 0;
        const width = dictMember(video, "width", "VideoConfiguration") >>> 0;
        videoConf = { bitrate, contentType, framerate, height, width };
      }
      const keySystem = config.keySystemConfiguration;
      const type = String(dictMember(config, "type", "MediaDecodingConfiguration"));
      if (type !== "file" && type !== "media-source" && type !== "webrtc") {
        throw new TypeError(`MediaCapabilities.decodingInfo: '${type}' (value of 'type' member of MediaDecodingConfiguration) is not a valid value for enumeration MediaDecodingType.`);
      }
      // IsValidMediaConfiguration: a track at least, each a valid one
      if (!audioConf && !videoConf) throw new TypeError("'audio' or 'video' member of argument of MediaCapabilities.decodingInfo");
      if (videoConf && (!numberIsFinite(videoConf.framerate) || !(videoConf.framerate > 0) || !videoConf.width || !videoConf.height)) {
        throw new TypeError("Invalid VideoConfiguration");
      }
      const audioMime = audioConf && (type === "webrtc" ? parseMime(audioConf.contentType) : validTrackType(audioConf.contentType, "audio"));
      if (audioConf && !audioMime) throw new TypeError("Invalid AudioConfiguration");
      const videoMime = videoConf && (type === "webrtc" ? parseMime(videoConf.contentType) : validTrackType(videoConf.contentType, "video"));
      if (videoConf && !videoMime) throw new TypeError("Invalid VideoConfiguration");
      if (keySystem !== undefined && keySystem !== null && type === "webrtc") throw new TypeError("Invalid keySystemConfiguration");
      // the runtime has no decoder of its own, no WebRTC and no EME
      if (type === "webrtc" || (keySystem !== undefined && keySystem !== null)) return unsupported();
      const trackSupported = contentType => (type === "media-source" ? mediaTypeAnswer(contentType)[0] : mediaTypeAnswer(contentType)[1] !== "");
      if ((videoConf && !trackSupported(videoConf.contentType)) || (audioConf && !trackSupported(audioConf.contentType))) return unsupported();
      // CreateVideoDecodingInfo; an audio track is power efficient
      const powerEfficient = !videoConf || videoConf.width * videoConf.height <= 640 * 480;
      return { supported: true, smooth: true, powerEfficient, keySystemAccess: null };
    };
    // the answer comes in a task of its own, as Gecko's comes back from its decoder task queue
    const settleLater = run => new Promise((resolve, reject) => {
      let result, error, threw = false;
      try { result = run(); } catch (e) { threw = true; error = e; }
      global.__mrt.queueTask(threw ? settleTask(reject, error) : settleTask(resolve, result));
    });
    const capabilityMembers = {
      decodingInfo(configuration) {
        if (arguments.length < 1) return promiseReject(new TypeError("MediaCapabilities.decodingInfo: At least 1 argument required, but only 0 passed"));
        return settleLater(() => decodingInfo(this, configuration));
      },
      // MediaCapabilities::EncodingInfo: no encoder ("record" is MediaRecorder's, "webrtc" a peer
      // connection's)
      encodingInfo(configuration) {
        if (arguments.length < 1) return promiseReject(new TypeError("MediaCapabilities.encodingInfo: At least 1 argument required, but only 0 passed"));
        const self = this;
        return settleLater(() => {
          if (self === null || typeof self !== "object" || !isMediaCapabilities.has(self)) throw brandError("encodingInfo");
          const type = String(dictMember(configuration === null || configuration === undefined ? {} : configuration, "type", "MediaEncodingConfiguration"));
          if (type !== "record" && type !== "webrtc") {
            throw new TypeError(`MediaCapabilities.encodingInfo: '${type}' (value of 'type' member of MediaEncodingConfiguration) is not a valid value for enumeration MediaEncodingType.`);
          }
          return { supported: false, smooth: false, powerEfficient: false };
        });
      },
    };
    for (const key of ["decodingInfo", "encodingInfo"]) {
      defineOwn(MediaCapabilities.prototype, key, { value: capabilityMembers[key], writable: true, configurable: true, enumerable: true });
    }
    defineOwn(MediaCapabilities.prototype, Symbol.toStringTag, { value: "MediaCapabilities", configurable: true });
    const mediaCapabilities = objectCreate(MediaCapabilities.prototype);
    isMediaCapabilities.add(mediaCapabilities);
    define(global, "MediaCapabilities", MediaCapabilities);
    getter(navigator, "mediaCapabilities", () => mediaCapabilities);
  }
  // URL.createObjectURL (URLMainThread and URLWorker; BlobURLProtocolHandler's blob:<origin>/<uuid>).
  // A MediaSource's URL stays in this window: a media element whose src is set to it attaches the
  // source. A Blob's goes in the process's table (__mrtBlobURL, a copy of its bytes), where fetch, XHR
  // and the workers' script loaders of every thread find it; a worker's is revoked when it ends.
  const objectURLs = new Map();
  define(URL, "createObjectURL", function createObjectURL(obj) {
    if (arguments.length < 1) throw new TypeError("URL.createObjectURL: At least 1 argument required, but only 0 passed");
    const impl = blobImplOf(obj);
    if (!impl && !(obj instanceof MediaSource)) throw new TypeError("URL.createObjectURL: Argument 1 could not be converted to any of: Blob, MediaSource.");
    const url = `blob:${global.origin}/${crypto.randomUUID()}`;
    if (impl) __mrtBlobURL(0, url, readBlobImpl(impl), impl.contentType, global.origin, blobURLOwner, clockNow());
    else objectURLs.set(url, obj);
    return url;
  });
  // URL::RevokeObjectURL: only the origin that made it can (RemoveDataEntry's Subsumes)
  define(URL, "revokeObjectURL", function revokeObjectURL(url) {
    if (arguments.length < 1) throw new TypeError("URL.revokeObjectURL: At least 1 argument required, but only 0 passed");
    url = String(url);
    if (!objectURLs.delete(url)) __mrtBlobURL(1, url, global.origin, clockNow());
  });
  // HTMLMediaElement::DoLoad, the runtime's side of a media element's load (a src attribute set by
  // any route, load(), a source inserted into an element without one): AbortExistingLoads (the
  // attached MediaSource detached, with its sourceclose; without the viewer's link, networkState
  // EMPTY again with emptied), then resource selection: the src attribute, else the first <source>
  // child with a src (Gecko goes on to the next one when a source fails; the tab's element does
  // that for its copy). A MediaSource URL attaches it: loadstart and sourceopen, NETWORK_LOADING as
  // in Firefox, or with the link the viewer's `attach` op, whose element opens it. A runtime Blob's
  // bytes are taken as the load starts, on the element whose attribute names it (Gecko's media
  // channel holds the BlobImpl from then: a revoke after does not stop it), for the HTTP viewer
  // (GAPS B172). Any other URL loads in the tab's copy of the element, from its copied attributes.
  // Facebook's Reels player sets its MediaSource with setAttribute("src") (B428, task 44b3a).
  //
  // `hadSource`: the element had a source before (abortExistingLoad). `loadOp`: load() called. Its `load` op goes to the tab's element before a new attach and names
  // the source it detaches (`detach`), so the tab's abort and emptied of that load carry the load's
  // sequence number and reach the page (a separate detach op before it made them stale).
  function mediaLoad(el, hadSource, loadOp) {
    const link = mediaLink.on();
    if (link) abortExistingLoad(el, hadSource);
    el._error = null;
    let detached = 0;
    if (el._mediaSource) {
      if (loadOp && link) detached = mediaLink.id(el._mediaSource);
      el._mediaSource._detach(loadOp && link);
      el._mediaSource = null; el._readyState = 0; el._duration = NaN;
    }
    if (loadOp && link) mediaLink.send(el, detached ? { o: "load", detach: detached } : { o: "load" });
    if (!link && el._networkState) { el._networkState = 0; queueEvent(el, "emptied"); }
    el._mediaBlob = null;
    let holder = el, url = el.getAttribute("src");
    if (url === null) {
      for (const child of arrayFrom(el.children)) {
        if (child.localName === "source" && child.hasAttribute("src")) { holder = child; url = child.getAttribute("src"); break; }
      }
    }
    el._mediaSelected = url !== null;
    if (url === null) return;
    const ms = objectURLs.get(url);
    if (holder !== el) holder._mediaBlob = null;
    if (env.httpViewer && !ms && isBlobURL(url)) {
      const entry = __mrtBlobURL(2, url, global.origin, true, clockNow());
      if (entry) holder._mediaBlob = { url, entry };
    }
    if (ms) {
      // (in the tab, the element's own loadstart comes back)
      if (!link) queueEvent(el, "loadstart");
      if (ms._attach(el)) {
        el._mediaSource = ms;
        if (!link) el._networkState = 2;
      }
    }
  }
  if (!isWorker) {
    // (AfterSetAttr runs DoLoad only when a value is set: a removed src waits for load())
    global.__mrt.mediaSrcChanged = el => { if (el.getAttribute("src") !== null) mediaLoad(el, !!el._mediaSelected); };
    // a media element the parser or innerHTML made with its source, or a <source> inserted into a
    // media element without one: the load, unless the element already has a source
    global.__mrt.mediaInserted = node => {
      const el = node.localName === "source" ? node.parentNode : node;
      if (!el || !isMedia(el) || el._mediaSelected || el._mediaSource) return;
      if (node === el ? el.hasAttribute("src") || arrayFrom(el.children).some(c => c.localName === "source") : !el.hasAttribute("src")) mediaLoad(el, false);
    };
  }
  // (with the bridge tab as the screen, the state is the tab's element's as of its last media event,
  // and what the page set since: mediaEvents; currentTime moves on from it while playing)
  const mediaState = { paused: true, ended: false, seeking: false, readyState: 0, networkState: 0, duration: NaN,
                       currentTime: 0, volume: 1, muted: false, playbackRate: 1, defaultPlaybackRate: 1, buffered: null,
                       seekable: null, played: null };
  const MEDIA_FORWARDED = new Set(["currentTime", "volume", "muted", "playbackRate", "defaultPlaybackRate"]);
  if (!isWorker) for (const name of objectKeys(mediaState)) lazyMember(HTMLMediaElement.prototype, name, "accessor", 0, LAZY_MEDIA);
  // the element's MediaError (one comes only from the tab) and a video's size (0 until the tab's
  // element has its metadata)
  if (!isWorker) {
    lazyMember(HTMLMediaElement.prototype, "error", "getter", 0, LAZY_MEDIA);
    if (global.HTMLVideoElement) for (const name of ["videoWidth", "videoHeight"]) lazyMember(global.HTMLVideoElement.prototype, name, "getter", 0, LAZY_MEDIA);
    lazyPieces[LAZY_MEDIA] = () => {
      // @PIECE media
      lazyDef("HTMLMediaElement", "textTracks", function () { return this._textTracks || (this._textTracks = new TextTrackList(trackToken)); });
      lazyDefM("HTMLMediaElement", "addTextTrack", function addTextTrack(kind, label = "", language = "") {
        if (arguments.length < 1) throw new TypeError("HTMLMediaElement.addTextTrack: At least 1 argument required, but only 0 passed");
        kind = String(kind);
        if (!TEXT_TRACK_KINDS.includes(kind)) throw new TypeError(`HTMLMediaElement.addTextTrack: '${kind}' (value of argument 1) is not a valid value for enumeration TextTrackKind.`);
        const track = new TextTrack(trackToken, kind, String(label), String(language));
        // (a track made by script starts hidden)
        track._mode = "hidden";
        this.textTracks._add(track);
        return track;
      });
      // With the bridge tab as the page's screen (realsite --interactive), a media element plays in the
      // tab instead (SPEC decision 26): see "Media in the bridge tab" by the mirror.
      const mediaMethods = {
        play() {
          if (isMedia(this) && mediaLink.on()) return mediaLink.play(this);
          stub("HTMLMediaElement.play");
          return promiseReject(new DOMException("The play method is not allowed by the user agent.", "NotAllowedError"));
        },
        pause() { if (isMedia(this) && mediaLink.on()) mediaLink.pause(this); },
        // (the tab's element runs its own load: the `load` op)
        load() {
          if (!isMedia(this)) return;
          mediaLoad(this, this._mediaSelected || !!this.getAttribute("src"), true);
        },
        canPlayType(type) { return mediaTypeAnswer(type)[1]; },
      };
      for (const [name, fn] of objectEntries(mediaMethods)) lazyDefM("HTMLMediaElement", name, fn);
      for (const [name, value] of objectEntries(mediaState)) {
        const state = {
          get: function () {
            if (!isMedia(this)) return undefined;
            if (name === "muted") return mediaLink.on() && "_muted" in this ? this._muted : this.hasAttribute("muted") || !!this._muted;
            if (name === "buffered" || name === "seekable" || name === "played") return new TimeRanges(this["_" + name] || []);
            if (name === "currentTime" && mediaLink.on()) return mediaLink.currentTime(this);
            return "_" + name in this ? this["_" + name] : value;
          },
          set: function (v) {
            if (isMedia(this) && mediaLink.on() && MEDIA_FORWARDED.has(name)) mediaLink.set(this, name, v);
            else if (isMedia(this)) this["_" + name] = v;
            else defineOwn(this, name, { value: v, writable: true, configurable: true, enumerable: true });
          },
        };
        lazyDef("HTMLMediaElement", name, state.get, state.set);
      }
      lazyDef("HTMLMediaElement", "error", function () { return isMedia(this) ? this._error || null : undefined; });
      for (const name of ["videoWidth", "videoHeight"]) {
        lazyDef("HTMLVideoElement", name, function () { return this.tagName === "VIDEO" ? this["_" + name] || 0 : undefined; });
      }
      // @END media
    };
  }
  class PerformanceObserver { constructor() { brand(this, PerformanceObserver); } observe() {} disconnect() {} takeRecords() { return []; } }
  PerformanceObserver.supportedEntryTypes = [];
  define(global, "PerformanceObserver", PerformanceObserver);
  // User Timing (Gecko's Performance::Mark, Measure, ClearMarks, ClearMeasures and the user entries
  // of GetEntries*): mark() and measure() return a PerformanceMark or PerformanceMeasure and keep it,
  // sorted by start time and without a limit, as Gecko's mUserEntries. Yahoo Finance's router reads
  // the returned mark's name and startTime; when mark() returned undefined, the read threw in a Svelte
  // update, which drops every other pending update, and a quote page's news list never appeared
  // (task 2b4ea, B362). Not done: PerformanceObserver gets no entries (supportedEntryTypes stays
  // empty), and there are no resource or navigation entries.
  // (task cdad1) the entries in the order they were made, sorted by start time when read: a stable
  // sort keeps InsertElementSorted's order, and a checkpoint saves the Set as a "list" table
  const userEntries = new Set();
  const entryStates = new WeakMap();
  const sortedUserEntries = () => arrayFrom(userEntries).sort((a, b) => entryStates.get(a).startTime - entryStates.get(b).startTime);
  const entryState = (e, member) => {
    const s = entryStates.get(e);
    if (s === undefined) throw new TypeError(`'${member}' called on an object that does not implement interface PerformanceEntry.`);
    return s;
  };
  const entryOf = (C, name, entryType, startTime, duration, detail) => {
    const e = objectCreate(C.prototype);
    entryStates.set(e, { name, entryType, startTime, duration, detail });
    return e;
  };
  // (InsertElementSorted: after the entries that start no later, as sortedUserEntries reads them)
  const insertUserEntry = e => { userEntries.add(e); };
  const cloneDetail = d => (d === undefined || d === null ? null : global.structuredClone(d));
  // (IsPerformanceTimingAttribute; toJSON is in it for bug 1047848)
  const TIMING_ATTRIBUTES = new Set(["navigationStart", "unloadEventStart", "unloadEventEnd", "redirectStart", "redirectEnd", "fetchStart",
    "domainLookupStart", "domainLookupEnd", "connectStart", "secureConnectionStart", "connectEnd", "requestStart", "responseStart",
    "responseEnd", "domLoading", "domInteractive", "domContentLoadedEventStart", "domContentLoadedEventEnd", "domComplete",
    "loadEventStart", "loadEventEnd"]);
  const timingOrigin = Date.now();
  const timing = { navigationStart: timingOrigin, responseStart: timingOrigin, domLoading: timingOrigin, domContentLoadedEventEnd: 0, loadEventEnd: 0 };
  // (ConvertMarkToTimestampWithString and ConvertNameToTimestamp)
  // (`member`: the operation, for the message, as Gecko's ErrorResult prefixes it)
  const markTime = (name, member = "Performance.measure") => {
    if (TIMING_ATTRIBUTES.has(name)) {
      if (isWorker) throw new TypeError(`${member}: Cannot get PerformanceTiming attribute values for non-Window global object. Given: ${name}`);
      if (name === "navigationStart") return 0;
      const t = timing[name] || 0;
      if (t === 0) throw new DOMException(`${member}: Given PerformanceTiming attribute, ${name}, isn't available yet`, "InvalidAccessError");
      return t - timingOrigin;
    }
    const sorted = sortedUserEntries();
    for (let i = sorted.length - 1; i >= 0; i--) {
      const s = entryStates.get(sorted[i]);
      if (s.name === name && s.entryType === "mark") return s.startTime;
    }
    throw new DOMException(`${member}: Given mark name, ${name}, is unknown`, "SyntaxError");
  };
  const stampOf = (attribute, v) => {
    if (typeof v === "string") return markTime(v);
    if (v < 0) throw new TypeError(`Performance.measure: Given attribute ${attribute} cannot be negative`);
    return v;
  };
  // (a (DOMString or DOMHighResTimeStamp) member: a number stays one, anything else is a string)
  const stringOrNumber = v => (typeof v === "number" ? v : String(v));
  class PerformanceEntry {
    constructor() { throw new TypeError("Illegal constructor."); }
    get name() { return entryState(this, "get name").name; }
    get entryType() { return entryState(this, "get entryType").entryType; }
    get startTime() { return entryState(this, "get startTime").startTime; }
    get duration() { return entryState(this, "get duration").duration; }
    toJSON() {
      const s = entryState(this, "toJSON");
      return { name: s.name, entryType: s.entryType, startTime: s.startTime, duration: s.duration };
    }
  }
  // (PerformanceMark::Constructor: what performance.mark() makes; a page may construct one, which is
  // not kept)
  const newMark = (C, name, options, member) => {
    name = String(name);
    if (!isWorker && TIMING_ATTRIBUTES.has(name)) throw new DOMException(`${member}: markName cannot be a performance timing attribute`, "SyntaxError");
    const startTime = options && options.startTime !== undefined ? +options.startTime : performance.now();
    if (!numberIsFinite(startTime)) throw new TypeError(`${member}: startTime is not a finite floating-point value.`);
    if (startTime < 0) throw new TypeError(`${member}: Expected startTime >= 0`);
    return entryOf(C, name, "mark", startTime, 0, cloneDetail(options ? options.detail : undefined));
  };
  class PerformanceMark extends PerformanceEntry {
    constructor(name, options) {
      if (arguments.length < 1) throw new TypeError("PerformanceMark constructor: At least 1 argument required, but only 0 passed");
      const e = newMark(new.target || PerformanceMark, name, options, "PerformanceMark constructor");
      return e;
    }
    get detail() { return entryState(this, "get detail").detail; }
  }
  class PerformanceMeasure extends PerformanceEntry {
    constructor() { throw new TypeError("Illegal constructor."); }
    get detail() { return entryState(this, "get detail").detail; }
  }
  for (const C of [PerformanceEntry, PerformanceMark, PerformanceMeasure]) define(global, C.name, C);
  const entriesBy = (name, type) => sortedUserEntries().filter(e => {
    const s = entryStates.get(e);
    return (name === undefined || s.name === name) && (type === undefined || s.entryType === type);
  });
  const clearUserEntries = (name, type) => {
    for (const e of arrayFrom(userEntries)) {
      const s = entryStates.get(e);
      if (s.entryType === type && (name === undefined || s.name === name)) userEntries.delete(e);
    }
  };
  objectAssign(performance, {
    timeOrigin: Date.now(),
    timing,
    // (a navigated document's type: 1 reload, 2 back or forward)
    navigation: { type: (!isFrameWindow && env.navigation && env.navigation.type) || 0, redirectCount: 0 },
    getEntries: () => sortedUserEntries(),
    getEntriesByType: type => (type === "mark" || type === "measure" ? entriesBy(undefined, type) : []),
    getEntriesByName: (name, type) => entriesBy(String(name), type === undefined ? undefined : String(type)),
    mark(name, options) {
      if (arguments.length < 1) throw new TypeError("Performance.mark: At least 1 argument required, but only 0 passed");
      const e = newMark(PerformanceMark, name, options === undefined || options === null ? undefined : options, "Performance.mark");
      insertUserEntry(e);
      return e;
    },
    // (Performance::Measure: the options' checks, then the end time, then the start time)
    measure(name, startOrOptions, endMark) {
      if (arguments.length < 1) throw new TypeError("Performance.measure: At least 1 argument required, but only 0 passed");
      name = String(name);
      const options = startOrOptions !== null && typeof startOrOptions === "object" ? startOrOptions : undefined;
      const startMark = startOrOptions !== undefined && options === undefined ? String(startOrOptions) : undefined;
      const has = k => options !== undefined && options[k] !== undefined;
      const start = has("start") ? stringOrNumber(options.start) : undefined;
      const end = has("end") ? stringOrNumber(options.end) : undefined;
      const duration = has("duration") ? +options.duration : undefined;
      const detail = options !== undefined ? options.detail : undefined;
      if (detail !== undefined || start !== undefined || end !== undefined || duration !== undefined) {
        if (endMark !== undefined) throw new TypeError("Performance.measure: Cannot provide separate endMark argument if PerformanceMeasureOptions argument is given");
        if (start === undefined && end === undefined) throw new TypeError("Performance.measure: PerformanceMeasureOptions must have start and/or end member");
        if (start !== undefined && duration !== undefined && end !== undefined) {
          throw new TypeError("Performance.measure: PerformanceMeasureOptions cannot have all of the following members: start, duration, and end");
        }
      }
      const endTime = endMark !== undefined ? markTime(String(endMark))
        : end !== undefined ? stampOf("end", end)
        : start !== undefined && duration !== undefined ? stampOf("start", start) + stampOf("duration", duration)
        : performance.now();
      const startTime = start !== undefined ? stampOf("start", start)
        : duration !== undefined && end !== undefined ? stampOf("end", end) - stampOf("duration", duration)
        : startMark !== undefined ? markTime(startMark)
        : 0;
      const e = entryOf(PerformanceMeasure, name, "measure", startTime, endTime - startTime, cloneDetail(detail));
      insertUserEntry(e);
      return e;
    },
    clearMarks(name) { clearUserEntries(name === undefined ? undefined : String(name), "mark"); },
    clearMeasures(name) { clearUserEntries(name === undefined ? undefined : String(name), "measure"); },
    clearResourceTimings() {}, setResourceTimingBufferSize() {}, toJSON() { return {}; },
  });
  // IdleDeadline counts down on the wall clock, including bridge waits (B225).
  // A timeout runs the same request with no idle budget, through the normal timer queue.
  const idleWallNow = Date.now;
  const idleDeadlines = share("idleDeadlines", () => new WeakMap());
  const idleDeadlineState = deadline => {
    const state = idleDeadlines.get(deadline);
    if (!state) throw new TypeError("Object does not implement interface IdleDeadline.");
    return state;
  };
  const IdleDeadline = function IdleDeadline() { throw new TypeError("Illegal constructor."); };
  const idleDeadlineMembers = {
    get didTimeout() { return idleDeadlineState(this).didTimeout; },
    timeRemaining() { return mathMax(0, idleDeadlineState(this).end - idleWallNow()); },
  };
  for (const [key, descriptor] of objectEntries(objectGetOwnPropertyDescriptors(idleDeadlineMembers))) {
    defineOwn(IdleDeadline.prototype, key, descriptor);
  }
  defineOwn(IdleDeadline.prototype, Symbol.toStringTag, { value: "IdleDeadline", configurable: true });
  define(global, "IdleDeadline", IdleDeadline);
  const idleRequests = new Map();
  let idleHandle = 0;
  let idlePeriodEnd = 0;
  const cancelIdleRequest = handle => {
    const request = idleRequests.get(handle);
    if (!request) return;
    idleRequests.delete(handle);
    global.__mrt.cancelTask(request.idle);
    global.__mrt.cancelTask(request.timeout);
  };
  // Idle request `idleRequest`'s two tasks: its idle task (given the idle period's budget) and its
  // timeout's, each running the page's `idleCallback` once with an IdleDeadline. (A persistent
  // checkpoint finds a pending request's tasks by this scope and makes them again: idleTasks, task
  // 80601.)
  const idleTasks = (idleRequest, idleCallback) => {
    const run = (budget, didTimeout) => {
      cancelIdleRequest(idleRequest);
      const deadline = brand(objectCreate(IdleDeadline.prototype));
      const end = idleWallNow() + budget;
      idleDeadlines.set(deadline, { end, didTimeout });
      if (!didTimeout) idlePeriodEnd = end;
      try { global.__mrt.callPage(idleCallback, undefined, [deadline]); }
      finally { idlePeriodEnd = 0; }
    };
    return [budget => run(budget, false), () => run(0, true)];
  };
  define(global, "requestIdleCallback", (callback, options = null) => {
    if (typeof callback !== "function") throw new TypeError("Window.requestIdleCallback: Argument 1 is not callable.");
    if (options != null && typeof options !== "object" && typeof options !== "function") {
      throw new TypeError("Window.requestIdleCallback: Argument 2 is not an object.");
    }
    const timeout = options?.timeout;
    const delay = timeout === undefined ? undefined : mathMin(timeout >>> 0, 2147483647);
    const handle = ++idleHandle;
    const [onIdle, onTimeout] = idleTasks(handle, callback);
    const idle = global.__mrt.queueIdleTask(onIdle, mathMax(0, idlePeriodEnd - idleWallNow()));
    const timer = delay === undefined ? undefined : global.__mrt.queueTimeout(onTimeout, delay, true);
    idleRequests.set(handle, { idle, timeout: timer });
    return handle;
  });
  define(global, "cancelIdleCallback", handle => cancelIdleRequest(handle >>> 0));
  // A persistent checkpoint's idle request (task 80601, src/checkpoint/restore.js): the task of
  // request `handle` that was timer `id` on the source, its timeout's when `timeout`, made again over
  // the page's `callback`, and the request registered under that timer (both tasks share the request,
  // so cancelIdleCallback and a run cancel both). Called before any page code runs; the loader puts
  // the task in the queue with restoreTimers.
  global.__mrt.idleTask = (handle, callback, id, timeout) => {
    if (!numberIsInteger(handle) || handle < 1 || handle > idleHandle || typeof callback !== "function" || !numberIsInteger(id)) {
      throw new TypeError("checkpoint idle request");
    }
    let request = idleRequests.get(handle);
    if (!request) idleRequests.set(handle, request = { idle: undefined, timeout: undefined, callback });
    if (request.callback !== callback || request[timeout ? "timeout" : "idle"] !== undefined) throw new TypeError("checkpoint idle request");
    request[timeout ? "timeout" : "idle"] = id;
    return idleTasks(handle, callback)[timeout ? 1 : 0];
  };

  // custom elements: window.customElements is native (glue/mrt_js.cpp, Gecko's CustomElementRegistry)

  // history: the History interface (History.webidl) over this document's session entries, as Gecko
  // keeps same-document ones: pushState adds an entry after the current one (dropping those that
  // followed it), replaceState changes the current one, and back/forward/go move to another on a
  // queued task that sets the URL and fires popstate with its state. A state is kept as a structured
  // clone. go(0) does nothing. A navigated document (DESIGN "Top-level navigation in the HTTP
  // viewer") starts with the tab's entries from the driver, those of other documents marked
  // `other`: going to one of them is a navigation that loads its URL again (navigateTo `traverse`).
  const historyState = { entries: null, index: 0, scrollRestoration: "auto" };
  const saveHistoryScroll = () => {
    historyEntries()[historyState.index].scroll = [rootScroll.x, rootScroll.y];
  };
  const historyEntries = () => {
    if (historyState.entries) return historyState.entries;
    const given = !isFrameWindow && env.navigation && env.navigation.history;
    if (!given) return (historyState.entries = [{ url: pageURL.href, state: null }]);
    historyState.index = given.index;
    return (historyState.entries = given.entries.map((url, i) => (i === given.index ? { url: pageURL.href, state: null } : { url, state: null, other: true })));
  };
  const cloneState = state => (state === undefined || state === null ? null : global.structuredClone(state));
  const setEntry = (entry, state, u) => {
    const clone = cloneState(state);
    const url = u != null ? new URL(resolve(u, pageURL.href)) : pageURL;
    // Gecko's nsDocShell::UpdateURLAndHistory refuses another origin's URL
    if (url.origin !== pageURL.origin) throw new DOMException(`Cannot use '${url.href}' as a URL from '${pageURL.href}'.`, "SecurityError");
    entry.state = clone;
    pageURL = url;
    entry.url = url.href;
  };
  // This window's History: what the interface's methods do when called on this window's `history`
  const historyImpl = {
    length() { return historyEntries().length; },
    scrollRestoration() { return historyState.scrollRestoration; },
    setScrollRestoration(v) { v = String(v); if (v === "auto" || v === "manual") historyState.scrollRestoration = v; },
    state() { return historyEntries()[historyState.index].state; },
    go(delta = 0) {
      delta = mathTrunc(Number(delta)) || 0;
      const to = historyState.index + delta;
      if (delta === 0 || to < 0 || to >= historyEntries().length) return;
      if (historyEntries()[to].other) { navigateTo(historyEntries()[to].url, { traverse: to }); return; }
      global.__mrt.queueTask(() => {
        const entries = historyEntries();
        if (to >= entries.length || entries[to].other) return;
        const from = entries[historyState.index];
        saveHistoryScroll();
        historyState.index = to;
        pageURL = new URL(entries[to].url);
        global.dispatchEvent(trustEvent(new PopStateEvent("popstate", { state: entries[to].state })));
        if (historyState.scrollRestoration === "auto") {
          if (entries[to].scroll) pageScrollTo(...entries[to].scroll);
          else scrollToFragment(pageURL);
        }
        const a = new URL(from.url), b = new URL(entries[to].url);
        a.hash = b.hash = "";
        if (a.href === b.href && from.url !== entries[to].url) {
          global.dispatchEvent(trustEvent(new HashChangeEvent("hashchange", { oldURL: from.url, newURL: entries[to].url })));
        }
      });
    },
    pushState(state, u) {
      const entries = historyEntries();
      const entry = { url: pageURL.href, state: null };
      setEntry(entry, state, u);
      saveHistoryScroll();
      entries.splice(historyState.index + 1, entries.length, entry);
      historyState.index = entries.length - 1;
    },
    replaceState(state, u) { setEntry(historyEntries()[historyState.index], state, u); },
  };
  // The interface's members act on the History they are called on, which may be another window's:
  // YouTube's history manager calls an about:blank frame's pushState on the page's `history` (GAPS
  // B203). Each window's History is found in a map all the runtime's windows share.
  const histories = share("histories", () => new WeakMap());
  const historyOf = (self, name) => {
    const impl = histories.get(self);
    if (!impl) throw new TypeError(`'${name}' called on an object that does not implement interface History.`);
    return impl;
  };
  const History = { History: function () { throw new TypeError("Illegal constructor."); } }.History;
  for (const [key, desc] of objectEntries(objectGetOwnPropertyDescriptors({
    get length() { return historyOf(this, "length").length(); },
    get scrollRestoration() { return historyOf(this, "scrollRestoration").scrollRestoration(); },
    set scrollRestoration(v) { historyOf(this, "scrollRestoration").setScrollRestoration(v); },
    get state() { return historyOf(this, "state").state(); },
    go(delta = 0) { historyOf(this, "go").go(delta); },
    back() { historyOf(this, "back").go(-1); },
    forward() { historyOf(this, "forward").go(1); },
    pushState(state, t, u) { historyOf(this, "pushState").pushState(state, u); },
    replaceState(state, t, u) { historyOf(this, "replaceState").replaceState(state, u); },
  }))) defineOwn(History.prototype, key, { ...desc, enumerable: true });
  defineOwn(History.prototype, Symbol.toStringTag, { value: "History", configurable: true });
  define(global, "History", History);
  const pageHistory = objectCreate(History.prototype);
  histories.set(pageHistory, historyImpl);
  const traverseHistory = History.prototype.go;
  define(global, "history", pageHistory);
  // This window's session history for a persistent checkpoint (src/checkpoint, task 0f663). The
  // writer reads the document's URL and the entries through historyState. The loader calls
  // restoreHistory before any page code runs, with the saved entries ([url, state, scroll, other])
  // whose states it has already made. A restored page's entries come from its image, so the
  // driver's env.navigation history for the restored document is not used. Throws on entries this
  // document could not have made: the current entry must be one of this document's, at `url`, and
  // each of its entries must be of its origin.
  global.__mrt.historyState = () => [pageURL.href, historyState];
  global.__mrt.restoreHistory = (url, index, scrollRestoration, entries) => {
    const current = new URL(url);
    if (!numberIsSafeInteger(index) || index < 0 || index >= entries.length || entries[index][3] || entries[index][0] !== current.href ||
        (scrollRestoration !== "auto" && scrollRestoration !== "manual")) {
      throw new TypeError("restoreHistory: bad entries");
    }
    const made = entries.map(([u, state, scroll, other]) => {
      if (!other && new URL(u).origin !== pageURL.origin) throw new TypeError("restoreHistory: entry of another origin");
      const entry = { url: u, state };
      if (scroll) entry.scroll = [scroll[0], scroll[1]];
      if (other) entry.other = true;
      return entry;
    });
    pageURL = current;
    historyState.entries = made;
    historyState.index = index;
    historyState.scrollRestoration = scrollRestoration;
  };

  // ---- navigation of the top-level document (DESIGN "Top-level navigation in the HTTP viewer", GAPS B151) ----
  //
  // A runtime's document cannot change, so a navigation to another document is the driver's: it
  // loads the destination into a new runtime and, once that one is ready, the viewer shows it and
  // this runtime unloads its document and ends (mini_realsites.py `navigate`). A URL that differs
  // from the document's only in its fragment stays in this document. As in Gecko a navigation starts
  // in a task after the script that asked for it, and a later one before that task replaces it. Only
  // the page's own window navigates, and to another document only in the HTTP viewer: a frame window
  // warns as before (GAPS B52).
  // (`input`: the owner's input is being dispatched, Gecko's transient user activation: a navigation
  // the page starts then is the user's, Sec-Fetch-User)
  // (`activatedAt`: when the owner's last activating input was dispatched, Gecko's transient user
  // activation, which a new window consumes: GAPS B188)
  const navigation = { pending: null, queued: false, input: 0, activatedAt: -Infinity };
  const navigable = !isWorker && !isFrameWindow;
  // The URL a document's <base href> and URLs resolve against when it has no <base>: its own URL,
  // except in a frame whose document is about:blank or about:srcdoc, which has none to resolve
  // against and takes its parent document's base URL (HTML's fallback base URL; Gecko's initial
  // about:blank inherits it, Document::GetFallbackBaseURI gives it to srcdoc; GAPS B383, B439).
  // Its parent's when this runtime has that window, else its own.
  function fallbackBase() {
    if (!isFrameWindow || pageURL.protocol !== "about:") return pageURL.href;
    try {
      const parent = global.parent;
      if (parent && parent !== global && parent.__mrt && typeof parent.__mrt.documentBase === "function") return parent.__mrt.documentBase();
    } catch (e) {}
    return pageURL.href;
  }
  // The document's base URL: its first <base href>, else its fallback base URL above
  // (Document::GetDocBaseURI). Kept while the DOM's generation and the fallback are unchanged: every
  // URL attribute and link part read resolves against it, and finding no <base> walks the whole tree.
  let documentBaseKept = null;
  function documentBase() {
    const generation = domGeneration(1), page = fallbackBase();
    if (documentBaseKept && documentBaseKept.generation === generation && documentBaseKept.page === page) return documentBaseKept.href;
    let href = page;
    const base = global.document && global.document.querySelector("base[href]");
    if (base) { try { href = new URL(resolve(base.getAttribute("href"), page)).href; } catch (e) {} }
    documentBaseKept = { generation, page, href };
    return href;
  }
  // A node's base URL (nsINode::GetBaseURI): the window's document's base URL for a node of that
  // document, else its document's URL (documentURL above: about:blank for createHTMLDocument's, the
  // page's URL for DOMParser's, as Firefox gives them; a <base> inside such a document is not looked at)
  const nodeBase = node => {
    const doc = node.nodeType === 9 ? node : node.ownerDocument;
    return !doc || doc === global.document ? documentBase() : documentURL(doc);
  };
  // (prelude.js resolves a frame's src against it)
  global.__mrt.documentBase = documentBase;
  // Trusted Types' pre-navigation check of a javascript: URL in the window that starts the navigation
  // (nsDocShell::PerformTrustedTypesPreNavigationCheck, sink "Location href"): the URL, its script
  // converted by the default policy where the document requires Trusted objects, or null when an
  // enforced policy refuses it (the violation is reported). Used by prelude.js for a frame's src.
  function javascriptURLChecked(href) {
    if (isWorker) return href;
    const tt = global.__mrt.trustedTypes;
    if (tt.requireState() === 0) return href;
    const encoded = href.slice("javascript:".length);
    let converted;
    try { converted = tt.compliant(encoded, "TrustedScript", "Location href", "Location href"); }
    catch (e) { return null; }
    try { return new URL("javascript:" + converted).href; } catch (e) { return null; }
  }
  global.__mrt.javascriptURLChecked = javascriptURLChecked;
  // HTML's "evaluate a javascript: URL" (nsJSThunk::EvaluateScript) in this window: the URL after
  // "javascript:", percent-decoded as UTF-8 bytes (a bad sequence is U+FFFD, not an error), run as
  // a classic script in this global and named by the URL. The result is a string primitive, the new
  // document's HTML, or null when the script gave anything else or threw (reported at this window).
  function evaluateJavascriptURL(href) {
    const encoded = href.slice("javascript:".length);
    const bytes = [];
    for (let i = 0; i < encoded.length; i++) {
      const c = encoded.charCodeAt(i);
      if (c === 0x25 && /^[0-9a-f]{2}$/i.test(encoded.slice(i + 1, i + 3))) { bytes.push(parseInt(encoded.slice(i + 1, i + 3), 16)); i += 2; }
      else if (c < 0x80) bytes.push(c);
      else for (const b of new TextEncoder().encode(encoded.slice(i, i + (c >= 0xd800 && c < 0xdc00 ? 2 : 1)))) bytes.push(b);
      if (c >= 0xd800 && c < 0xdc00) i++;
    }
    const code = new TextDecoder().decode(new Uint8Array(bytes));
    const value = __mrtClassicScript(code, href, 1, 0, undefined, undefined, "uncaught exception in a javascript: URL:", true);
    return typeof value === "string" ? value : null;
  }
  global.__mrt.evaluateJavascriptURL = evaluateJavascriptURL;
  // A navigation that is not made: the console says why, the input record keeps it, and the driver
  // shows it in the viewer (an op that only records)
  function refuseNavigation(url, why) {
    report("console", "warn", ["navigation not made:", url, "(" + why + ")"]);
    input.unhandled.push(why + " " + url);
    try { bridge("navigate", { url, refused: why }); } catch (e) {}
  }
  // navigate(): `opts` {replace, reload, traverse, method, body, contentType, target, noReferrer,
  // referrerPolicy, user, link} (link: from a hyperlink, whose bad URL is ignored, not thrown)
  function navigateTo(u, opts) {
    // (a frame's window makes a navigation within its document, and a GET of another document that
    // its frame element loads (B427); no reload, traversal or POST: GAPS B52)
    const refuse = () => { report("console", "warn", ["navigation is not supported:", u]); };
    if (!navigable && (isWorker || (opts.target && opts.target !== "_self"))) return refuse();
    let url;
    try { url = new URL(resolve(u, opts.base || documentBase())); }
    catch (e) {
      if (opts.link) return;
      throw new DOMException(`Location.href: '${u}' is not a valid URL.`, "SyntaxError");
    }
    if (!navigable && url.protocol !== "javascript:" && (opts.reload || opts.traverse !== undefined || (opts.method || "GET") !== "GET")) return refuse();
    const rawTarget = opts.target || "";
    const target = rawTarget.toLowerCase();
    const newWindow = target && target !== "_self" && target !== "_top" && target !== "_parent" && rawTarget !== contextNames.byWindow.get(global);
    // a frame's window navigating itself (not a reload) cancels its element's pending lazy
    // navigation (prelude.js's frameWindowNavigates)
    // (a parent this window cannot reach has no frameElement here, or throws: nothing to cancel)
    if (isFrameWindow && !newWindow && target !== "_top" && target !== "_parent" && !opts.reload) {
      try {
        const el = global.frameElement;
        const parentMrt = el && el.ownerDocument.defaultView && el.ownerDocument.defaultView.__mrt;
        if (parentMrt && parentMrt.frameWindowNavigates) parentMrt.frameWindowNavigates(el);
      } catch (e) {}
    }
    // a javascript: URL: its script runs in a task, in this window (DESIGN "javascript: URLs", B296)
    if (url.protocol === "javascript:") {
      if (newWindow) return refuseNavigation(url.href, "a new javascript: window is not supported");
      const href = javascriptURLChecked(url.href);
      if (href === null) return;
      navigation.pending = { javascript: href };
      if (!navigation.queued) { navigation.queued = true; global.__mrt.queueTask(startNavigation); }
      return;
    }
    // a new window (or one this window opened by that name): the driver's, in a runtime and browser
    // tab of its own (DESIGN "Top-level windows in the HTTP viewer", GAPS B188); the window's own
    // name is itself
    if (newWindow) {
      if (!env.httpViewer) return refuseNavigation(url.href, "new window " + target);
      openAuxiliary(url.href, rawTarget, opts);
      return;
    }
    const noFragment = h => h.replace(/#.*$/s, "");
    if (!opts.reload && opts.traverse === undefined && (opts.method || "GET") === "GET" && url.href.includes("#") &&
        noFragment(url.href) === noFragment(pageURL.href)) {
      navigation.pending = null;
      return navigateFragment(url, !!opts.replace || url.href === pageURL.href);
    }
    // another document in a frame's window: its frame element loads it, as a change of its src
    // would (B427: a form submitted in the frame, the frame's location set), in a task
    if (isFrameWindow) {
      navigation.pending = { frame: url.href };
      if (!navigation.queued) { navigation.queued = true; global.__mrt.queueTask(startNavigation); }
      return;
    }
    // another document: only the HTTP viewer's driver loads one; elsewhere (the bridge tab, a
    // measurement) the document stays, with no beforeunload, as before (GAPS B151)
    if (!env.httpViewer) {
      report("console", "warn", ["navigation is not supported:", url.href]);
      input.unhandled.push("navigation " + url.href);
      return;
    }
    navigation.pending = { url: url.href, replace: !!opts.replace, reload: !!opts.reload, traverse: opts.traverse,
      method: opts.method || "GET", body: opts.body, contentType: opts.contentType, noReferrer: !!opts.noReferrer,
      referrerPolicy: opts.referrerPolicy || "", user: !!opts.user || navigation.input > 0,
      ...(opts.referrer !== undefined ? { referrerOverride: opts.referrer } : {}) };
    if (!navigation.queued) { navigation.queued = true; global.__mrt.queueTask(startNavigation); }
  }
  // nsDocShell::ScrollToAnchor and nsContentUtils::GetTargetElement: try the literal fragment,
  // then UTF-8 percent-decoding, with an ID taking precedence over a legacy HTML named anchor.
  // Use the root-scroll transport shared with scrollIntoView, including reconnect snapshots.
  // The document's target element (HTML #the-indicated-part-of-the-document, which :target matches)
  // is set in every window, a frame's too; only the top window scrolls.
  function scrollToFragment(url) {
    if (isWorker) return false;
    if (!url.href.includes("#")) { __mrtSetTarget(document, null); return false; }
    const raw = url.href.slice(url.href.indexOf("#") + 1);
    let target = null;
    const decoded = raw.replace(/(?:%[0-9a-f]{2})+/gi, part =>
      new TextDecoder().decode(new Uint8Array(part.slice(1).split("%").map(v => parseInt(v, 16)))));
    if (raw) for (const name of raw === decoded ? [raw] : [raw, decoded]) {
      target = document.getElementById(name) || [...document.getElementsByTagName("a")].find(el =>
        el.namespaceURI === "http://www.w3.org/1999/xhtml" && el.getAttribute("name") === name) || null;
      if (target) break;
    }
    __mrtSetTarget(document, target);
    if (isFrameWindow) return false;
    if (!raw) { pageScrollTo(0, 0); return true; }
    for (const name of raw === decoded ? [raw] : [raw, decoded]) {
      if (target) {
        // Invoke our implementation directly, rather than a page's override of scrollIntoView.
        if (__mrtBorderBox(target) !== null) {
          const r = target.getBoundingClientRect(), v = viewportSize();
          let x = rootScroll.x;
          if (r.left < 0) x += r.left;
          else if (r.right > v.width) x += r.right - v.width;
          pageScrollTo(x, rootScroll.y + r.top, n => mathCeil(n - 0.5));
        }
        return true;
      }
      if (/^top$/i.test(name)) { pageScrollTo(0, 0); return true; }
    }
    return false;
  }
  let initialFragmentScrolled = false;
  function scrollInitialFragment() {
    if (!initialFragmentScrolled && rootScroll.seq === 0) initialFragmentScrolled = scrollToFragment(pageURL);
  }
  // The fragment navigation: history and URL update synchronously, followed by the target scroll
  // and, when the fragment changed, hashchange in a task. Repeated links still scroll.
  function navigateFragment(url, replace) {
    const entries = historyEntries(), old = pageURL.href;
    saveHistoryScroll();
    if (replace) entries[historyState.index] = { url: url.href, state: null };
    else {
      entries.splice(historyState.index + 1, entries.length, { url: url.href, state: null });
      historyState.index = entries.length - 1;
    }
    pageURL = url;
    scrollToFragment(url);
    if (old !== url.href) {
      global.__mrt.queueTask(eventTask(global, "hashchange", { oldURL: old, newURL: url.href }, "HashChangeEvent"));
    }
  }
  // The navigation's start: beforeunload, then the driver's load of the destination; on commit the
  // document unloads (pagehide, unload) and the driver ends this runtime
  function startNavigation() {
    navigation.queued = false;
    let nav = navigation.pending;
    navigation.pending = null;
    if (!nav) return;
    if (nav.javascript !== undefined) {
      const html = evaluateJavascriptURL(nav.javascript);
      if (html === null) return;
      // a frame of this runtime: its parent loads the string as the frame's new document
      if (isFrameWindow) {
        const el = global.frameElement;
        if (!el) return report("console", "warn", ["navigation is not supported:", nav.javascript]);
        const parentOrigin = el.ownerDocument.defaultView ? el.ownerDocument.defaultView.origin : "";
        global.parent.__mrt.loadFrame(el, html, document.URL, undefined, "", parentOrigin === global.origin);
        return;
      }
      if (!env.httpViewer) {
        report("console", "warn", ["navigation is not supported:", nav.javascript]);
        input.unhandled.push("navigation " + nav.javascript);
        return;
      }
      nav = { url: pageURL.href, replace: true, method: "GET", user: navigation.input > 0, document: html };
    }
    // (no "Leave page?" prompt: a canceled beforeunload stops the navigation, and the viewer says so)
    const before = trustEvent(events.create("BeforeUnloadEvent", "beforeunload", { cancelable: true }));
    global.dispatchEvent(before);
    if (before.defaultPrevented || (typeof before.returnValue === "string" && before.returnValue !== "")) {
      return refuseNavigation(nav.url ?? nav.frame, "beforeunload canceled");
    }
    // a frame's window: the frame element in its parent's window loads the URL, which blocks the
    // parent's load event until the frame's (nsFrameLoader's load of the frame's docshell). A parent
    // of another origin hides the element (frameElement is null): not loaded (GAPS B52).
    if (nav.frame !== undefined) {
      let el = null;
      try { el = __mrtWindows(3); } catch (e) {}
      const parentMrt = el && el.ownerDocument.defaultView && el.ownerDocument.defaultView.__mrt;
      // (about:blank is a new empty document of the parent's origin, as its src would make it;
      // HTTP(S) and data: URLs are fetched or opened as a src's; other schemes are not loaded)
      const blank = /^about:blank([?#]|$)/i.test(nav.frame);
      if (!parentMrt || !parentMrt.loadFrame || !(blank || /^(https?|data):/i.test(nav.frame)))
        return report("console", "warn", ["navigation is not supported:", nav.frame]);
      parentMrt.loadFrame(el, blank ? "" : null, nav.frame, parentMrt.blockOnload("frame " + nav.frame));
      return;
    }
    // the copy gets the document as it is now, before this runtime waits for the new one: the
    // page's last changes, and the undoing of the key that submitted (task 464ad)
    mirrorFlush(true);
    const entries = historyEntries();
    const items = __mrtSessionStorage(pageURL.origin, "names").map(k => [k, __mrtSessionStorage(pageURL.origin, "getItem", k)]);
    let reply;
    try {
      reply = bridge("navigate", { ...nav, origin: global.origin, referrer: nav.noReferrer ? "" : nav.referrerOverride ?? referrerURL(),
        metaReferrer: docMetaReferrer(), history: { entries: entries.map(e => e.url), index: historyState.index },
        sessionStorage: { origin: pageURL.origin, items } });
    } catch (e) {
      report("console", "warn", ["navigation failed:", nav.url, String(e.message).replace(/^navigate: /, "")]);
      return;
    }
    if (!reply || !reply.committed) return;
    // the old document's unloading (nsDocumentViewer::PageHide, then Unload); a listener's
    // exception is reported by dispatchEvent
    global.dispatchEvent(trustEvent(new PageTransitionEvent("pagehide", { persisted: false })));
    global.dispatchEvent(trustEvent(new Event("unload")));
    bridge("navigateDone", {});
  }
  // window.stop() cancels a navigation that has not started
  if (navigable) {
    const stop = global.stop;
    define(global, "stop", function () { navigation.pending = null; if (typeof stop === "function") return stop.call(this); });
  }
  // ---- hyperlinks and form submission (HTMLAnchorElement's and HTMLFormElement's activation) ----
  const isHTMLElement = n => n && n.nodeType === 1 && n.namespaceURI === "http://www.w3.org/1999/xhtml";
  const isLink = n => isHTMLElement(n) && (n.localName === "a" || n.localName === "area") && n.hasAttribute("href");
  const isSubmitButton = n => isHTMLElement(n) && ((n.localName === "button" && !["reset", "button"].includes(typeOf(n))) ||
    (n.localName === "input" && ["submit", "image"].includes(typeOf(n))));
  const isResetButton = n => isHTMLElement(n) && (n.localName === "button" || n.localName === "input") && typeOf(n) === "reset";
  // A control's form owner: its form attribute's element, else its nearest form ancestor (the
  // element's localName through Element's getter: a form's named properties shadow its own)
  const elementLocalName = isWorker ? null : objectGetOwnPropertyDescriptor(Element.prototype, "localName").get;
  function formOwner(el) {
    if (el.hasAttribute("form")) {
      const f = global.document.getElementById(el.getAttribute("form"));
      return f && reflectApply(elementLocalName, f, []) === "form" ? f : null;
    }
    return el.closest("form");
  }
  // The anchor's activation (HTMLAnchorElement::PostHandleEvent, nsContentUtils::TriggerLink)
  function followHyperlink(link, user, newWindow) {
    const href = link.getAttribute("href");
    if (link.hasAttribute("download")) return refuseNavigation(href, "download not supported");
    let target = link.getAttribute("target");
    if (target === null) {
      const base = global.document.querySelector("base[target]");
      target = base ? base.getAttribute("target") : "";
    }
    const rel = (link.getAttribute("rel") || "").toLowerCase().split(/[\t\n\f\r ]+/);
    // (a modified click opens the link from the browser's side, with no opener; target=_blank implies
    // noopener unless rel=opener, Gecko's dom.targetBlankNoOpener.enabled)
    navigateTo(href, { target: newWindow ? "_blank" : target, noReferrer: rel.includes("noreferrer"),
      noopener: newWindow || noOpener(target, rel), referrerPolicy: link.getAttribute("referrerpolicy") || "", user, link: true });
  }
  // Whether a link's or form's new window gets no opener: rel noopener or noreferrer, or a _blank
  // target without rel=opener (HTMLLinkElement's and HTMLFormElement's rel, Gecko's implicit noopener)
  function noOpener(target, rel) {
    return rel.includes("noopener") || rel.includes("noreferrer") || ((target || "").toLowerCase() === "_blank" && !rel.includes("opener"));
  }
  // Run the activation behavior a finished click leaves to the caller: follow its activation
  // target when that is a link, submit or reset the form owner when it is a submit or reset button.
  //
  // Called after the click was dispatched. A click that went through clickDispatch has its
  // activation target recorded there, from the path as it was at dispatch (null when the click was
  // canceled); any other click (the owner's input the tab replays, which made its own label clicks
  // and toggles) has it worked out here from the tree as it is now. `buttons`: submit and reset
  // buttons too (the HTTP viewer's frame has no forms; the bridge tab fires submit itself). A link
  // or a submission in a frame's window navigates that frame (B427).
  // (the clicks activate has run for: a page's dispatched click is activated by dispatchEvent, and
  // its caller's own activate, el.click()'s or the driver's, is then not a second one)
  const activatedClicks = new WeakSet();
  function activate(target, e, user, buttons) {
    if (isWorker || e.defaultPrevented || e.button !== 0 || activatedClicks.has(e)) return;
    activatedClicks.add(e);
    const el = clickOutcome.has(e) ? clickOutcome.get(e) : firefoxClickOutcome(clickPath(target, e), e);
    if (!el) return;
    if (isLink(el)) {
      followHyperlink(el, user, e.ctrlKey || e.shiftKey || e.metaKey);
      return;
    }
    if (!buttons || isDisabledControl(el)) return;
    const form = isSubmitButton(el) || isResetButton(el) ? formOwner(el) : null;
    if (!form) return;
    if (isResetButton(el)) resetForm(form);
    else submitForm(form, el, { request: true, user });
  }
  // Implicit submission (HTMLInputElement's Enter keypress, nsIFormControl::MaybeSubmitForm): the
  // form's default button is clicked, or with none and at most one field that blocks it, submitted.
  // `tabClicks` (the owner's Enter in the HTTP viewer, task 1309b): the copy's Firefox clicks the
  // default button itself and that click comes here as input (implicitEcho), so only the form
  // without one is submitted here
  const IMPLICIT_TYPES = new Set(["", "text", "search", "url", "tel", "email", "password", "date", "month", "week", "time", "datetime-local", "number"]);
  const isImplicitField = el => isHTMLElement(el) && el.localName === "input" && IMPLICIT_TYPES.has(typeOf(el));
  function implicitSubmit(el, e, user = true, tabClicks = false) {
    if (isWorker || e.defaultPrevented || e.key !== "Enter" || !isImplicitField(el)) return;
    const form = formOwner(el);
    if (!form) return;
    const controls = arrayFrom(global.document.querySelectorAll("input, button")).filter(c => formOwner(c) === form);
    const button = controls.find(isSubmitButton);
    if (button) {
      if (tabClicks || button.hasAttribute("disabled")) return;
      const click = trustEvent(new MouseEvent("click", { bubbles: true, cancelable: true, composed: true, view: global }));
      button.dispatchEvent(click);
      activate(button, click, user, true);
    } else if (controls.filter(c => c.localName === "input" && IMPLICIT_TYPES.has(typeOf(c))).length <= 1) {
      submitForm(form, null, { request: true, user });
    }
  }
  // A form control that is disabled (Gecko's IsDisabled): its disabled attribute, or a disabled
  // fieldset it is in, outside that fieldset's first legend
  function isDisabledControl(el) {
    if (!["button", "input", "select", "textarea", "optgroup", "option", "fieldset"].includes(el.localName)) return false;
    if (el.hasAttribute("disabled")) return true;
    const set = el.parentElement && el.parentElement.closest("fieldset[disabled]");
    if (!set) return false;
    const legend = set.querySelector(":scope > legend");
    return !(legend && legend.contains(el));
  }
  // ---- a click's activation target and its activation behavior (DOM #concept-event-dispatch; GAPS B251, B290, B294) ----
  // A left-button MouseEvent (or PointerEvent) click dispatched at a node, by element.click(),
  // dispatchEvent or a driver helper, has one activation target, picked before dispatch as DOM's
  // dispatch picks it: the target if it has activation behavior, else the first ancestor on the
  // click's path that has (for a bubbling click). Only that element's behavior runs, so nothing
  // above a nested activation target is activated: not a link around a button, not the outer
  // form of a nested form's submit button, not a checkbox around a label.
  // - The elements with activation behavior are HTML's: <input> and <button> of any type (not a
  //   disabled one for a trusted click: Gecko's IsDisabledForEvents lets untrusted events
  //   through), <a> and <area> with href (Gecko's and Blink's links; HTML's text gives one without
  //   href a behavior that does nothing), <label> and <summary>.
  // - A checkbox or radio target is toggled before dispatch (legacy-pre-activation behavior: a
  //   checkbox loses indeterminate and flips, a radio is checked and its group's checked one
  //   unchecked); a canceled click restores it (legacy-canceled-activation behavior).
  // - After an uncanceled dispatch: a toggled, connected box fires a trusted input (composed) then
  //   change; a label clicks its control; a <details>' summary toggles it (all below). A link is
  //   followed and a submit or reset button's form owner submitted or reset by the caller
  //   (activate, above).
  // A label clicks its control only without a modifier key, when the click did not start at
  // interactive content inside the label, and for an enabled control (HTML's "do nothing" for
  // interactive descendants; Gecko's HTMLLabelElement::PostHandleEvent). The control is focused
  // and gets a new click, as trusted as the first; no label forwards that one again, so a label
  // whose control has no activation behavior (a <meter>) ends there. A summary toggles its details
  // likewise only when the click did not start at interactive content inside it (Gecko's and
  // Blink's check; HTML's text has none).
  // Firefox picks the target differently (the first <input> or <button>, then each label and link
  // marking the click on the way up), so a label's click there also activates a submit button or
  // checkbox around the label, and a button inside a label inside a link follows the link; WPT
  // Event-dispatch-single-activation-behavior tests the text's model, which is built here.
  // The owner's own clicks, replayed from the tab (fireInput), are left alone: the tab has made the
  // toggle, the label's click and the box's input and change, and sends them; the link or form the
  // tab canceled is Firefox's choice (firefoxClickOutcome, below).
  const replayedInput = new WeakSet(), labelForwarded = new WeakSet();
  const isBox = el => isHTMLElement(el) && el.localName === "input" && (typeOf(el) === "checkbox" || typeOf(el) === "radio");
  const INTERACTIVE = new Set(["button", "details", "embed", "iframe", "label", "select", "textarea"]);
  // Gecko's IsInteractiveHTMLContent (HTML's interactive content)
  const isInteractive = el => isHTMLElement(el) && (INTERACTIVE.has(el.localName) ||
    (el.localName === "a" && el.hasAttribute("href")) || (el.localName === "input" && typeOf(el) !== "hidden") ||
    ((el.localName === "audio" || el.localName === "video") && el.hasAttribute("controls")) ||
    ((el.localName === "img" || el.localName === "object") && el.hasAttribute("usemap")));
  const LABELABLE_CONTROLS = "button,input,meter,output,progress,select,textarea";
  // HTMLLabelElement::GetLabeledElementInternal: its for's labelable element, else its first
  // labelable descendant
  function labelControl(label) {
    const f = label.getAttribute("for");
    if (f === null) return label.querySelector(LABELABLE_CONTROLS);
    const root = label.getRootNode();
    const el = root.getElementById ? root.getElementById(f) : null;
    return el && isHTMLElement(el) && el.matches(LABELABLE_CONTROLS) ? el : null;
  }
  // (any node but a document: a click at a text node inside a checkbox activates the checkbox)
  const clickActivates = (target, e) => !isWorker && e instanceof MouseEvent && e.type === "click" && e.button === 0 &&
    !replayedInput.has(e) && target.nodeType > 0 && target.nodeType !== 9;
  // the box's legacy-pre-activation; returns what undoes it, or null when it did not toggle
  function preActivate(box) {
    const checked = domCall(DOM_OWN.inputChecked, box);
    if (typeOf(box) === "checkbox") {
      const indeterminate = box.indeterminate === true;
      if (indeterminate) box.indeterminate = false;
      domCall(DOM_OWN.setInputChecked, box, !checked);
      return () => { if (indeterminate) box.indeterminate = true; domCall(DOM_OWN.setInputChecked, box, checked); };
    }
    if (checked) return null;
    const name = box.getAttribute("name"), form = box.closest("form");
    const was = name ? arrayFrom(box.getRootNode().querySelectorAll("input")).find(o => o !== box && typeOf(o) === "radio" &&
      o.getAttribute("name") === name && o.closest("form") === form && domCall(DOM_OWN.inputChecked, o)) : null;
    domCall(DOM_OWN.setInputChecked, box, true);
    return () => { if (was) domCall(DOM_OWN.setInputChecked, was, true); else domCall(DOM_OWN.setInputChecked, box, false); };
  }
  // The click's path as Gecko builds its chain before dispatch: the target, then (for a bubbling
  // click) its ancestors, across shadow roots to their hosts when the click is composed.
  function clickPath(target, e) {
    const path = [];
    for (let n = target; n && n.nodeType > 0 && n.nodeType !== 9; n = n.parentNode || (e.composed ? n.host : null) || null) {
      path.push(n);
      if (!e.bubbles) break;
    }
    return path;
  }
  // whether `el` has activation behavior for a click (trusted or not) that reaches it
  function hasActivationBehavior(el, trusted) {
    if (!isHTMLElement(el)) return false;
    switch (el.localName) {
      case "input": case "button": return !(trusted && isDisabledControl(el));
      case "a": case "area": return el.hasAttribute("href");
      case "label": case "summary": return true;
    }
    return false;
  }
  // the click's activation target on `path`, or null
  const activationTarget = (path, trusted) => path.find(el => hasActivationBehavior(el, trusted)) || null;
  // What Firefox activates for the owner's own click, replayed from the tab (the default actions
  // the tab canceled): Gecko's PostHandleEvent chain, not the text's single target, since the owner
  // clicked in Firefox and expects its outcome, which differs where a form-less <button> or a
  // <label> sits inside a link (Firefox follows the link). In bubbling order: a checkbox, a radio,
  // or a submit, image or reset control with a form owner marks the click handled; so does a
  // label (the tab made its click); an unmarked <a href> or <area href> is the link to follow.
  // Returns that link, else the first <input> or <button> (the submit or reset to run), or null.
  function firefoxClickOutcome(path, e) {
    const trusted = e.isTrusted === true, modified = e.shiftKey || e.ctrlKey || e.altKey || e.metaKey;
    let marked = false, first = null;
    for (let i = 0; i < path.length; i++) {
      const el = path[i];
      if (!isHTMLElement(el)) continue;
      if (el.localName === "input" || el.localName === "button") {
        if (trusted && isDisabledControl(el)) continue;
        if (!first) first = el;
        const type = typeOf(el), kind = el.localName === "button" ? (type === "reset" || type === "button" ? type : "submit") : type;
        if (kind === "checkbox" || kind === "radio" || ((kind === "submit" || kind === "reset" || kind === "image") && formOwner(el))) marked = true;
      } else if (el.localName === "label") {
        const control = marked || modified || path.slice(0, i).some(isInteractive) ? null : labelControl(el);
        if (control && !isDisabledControl(control)) marked = true;
      } else if (isLink(el) && !marked) return el;
    }
    return first;
  }
  // whether the click started at interactive content inside `el` (`el`'s index on `path`)
  const startsInInteractive = (path, el) => path.slice(0, path.indexOf(el)).some(isInteractive);
  // A label's activation behavior: click its control (see above)
  function activateLabel(label, path, event) {
    if (labelForwarded.has(event) || event.shiftKey || event.ctrlKey || event.altKey || event.metaKey) return;
    if (startsInInteractive(path, label)) return;
    const control = labelControl(label);
    if (!control || isDisabledControl(control)) return;
    labelForwarded.add(event);
    if (!(event.detail > 1)) ownFocus.call(control);
    const click = newClick();
    if (event.isTrusted === true) trustEvent(click);
    labelForwarded.add(click);
    clickDispatch.call(control, click);
    activate(control, click, false, true);
  }
  // A summary's activation behavior: toggle its details when it is their first summary child (the
  // details' summary), then queue the details' toggle event
  function activateSummary(summary, path) {
    const details = summary.parentElement;
    if (!details || !isHTMLElement(details) || details.localName !== "details") return;
    if (arrayFrom(details.children).find(c => isHTMLElement(c) && c.localName === "summary") !== summary) return;
    if (startsInInteractive(path, summary)) return;
    const wasOpen = details.hasAttribute("open");
    if (wasOpen) details.removeAttribute("open");
    else details.setAttribute("open", "");
    queueDetailsToggle(details, wasOpen ? "open" : "closed", wasOpen ? "closed" : "open");
  }
  // HTML's "queue a details toggle event task": a ToggleEvent toggle, one per task, a pending one
  // replaced and its old state kept (the details toggle task tracker). Only the summary's toggle
  // queues it: script setting the open attribute fires nothing (GAPS B341).
  const detailsToggles = new WeakMap();
  function queueDetailsToggle(details, oldState, newState) {
    const pending = detailsToggles.get(details);
    if (pending) { oldState = pending.oldState; pending.dropped = true; }
    const task = { oldState, dropped: false };
    detailsToggles.set(details, task);
    global.__mrt.queueTask(detailsToggleTask(details, task, newState));
  }
  // (task 3c5e4: a maker whose scope capture.js savedTask knows, kind "toggle"; the tracker entry is
  // the old state, kept when a newer toggle replaces this one)
  const detailsToggleTask = (toggleTaskDetails, toggleTaskTracker, toggleTaskNewState) => () => {
    if (toggleTaskTracker.dropped) return;
    detailsToggles.delete(toggleTaskDetails);
    ownDispatch.call(toggleTaskDetails, trustEvent(new eventInterfaces.ToggleEvent("toggle",
      { oldState: toggleTaskTracker.oldState, newState: toggleTaskNewState })));
  };
  // what a click dispatched through clickDispatch left for activate: its activation target, or null
  // when it has none or the click was canceled
  const clickOutcome = new WeakMap();
  const ownDispatch = isWorker ? null : EventTarget.prototype.dispatchEvent;
  const ownFocus = isWorker ? null : Element.prototype.focus;
  function clickDispatch(event) {
    const target = this == null ? global : this;
    if (!(event instanceof Event) || !clickActivates(target, event)) return ownDispatch.call(target, event);
    // (whether this dispatch will be trusted: a page redispatching a trusted event makes it untrusted)
    const path = clickPath(target, event), activation = activationTarget(path, events.trustedDispatch(event));
    const box = activation && isBox(activation) ? activation : null;
    const undo = box ? preActivate(box) : null;
    const result = ownDispatch.call(target, event);
    const canceled = event.defaultPrevented;
    clickOutcome.set(event, canceled ? null : activation);
    if (box) {
      if (canceled) { if (undo) undo(); }
      else if (undo && box.isConnected) {
        ownDispatch.call(box, trustEvent(new Event("input", { bubbles: true, composed: true })));
        ownDispatch.call(box, trustEvent(new Event("change", { bubbles: true })));
      }
    } else if (activation && !canceled) {
      if (activation.localName === "label") activateLabel(activation, path, event);
      else if (activation.localName === "summary") activateSummary(activation, path);
    }
    return result;
  }
  // A click the page dispatched (untrusted) is activated after its dispatch, as Gecko's PostHandleEvent
  // follows a link or submits a form for it (WPT Event-dispatch-click); trusted ones are activated by
  // the code that fired them.
  if (!isWorker) define(EventTarget.prototype, "dispatchEvent", { dispatchEvent(event) {
    const result = clickDispatch.call(this, event);
    if (clickOutcome.has(event) && event.isTrusted !== true) activate(this == null ? global : this, event, false, true);
    return result;
  } }.dispatchEvent);
  // The form's entry list (constructing the entry list; Gecko's HTMLFormElement::ConstructEntryList):
  // in tree order, each enabled control with a name, a checkbox or radio only when checked, the
  // submitter alone of the buttons, an image button as name.x and name.y (0, 0), a file input as an
  // empty file (no files are picked here)
  function entryList(form, submitter) {
    const out = [];
    for (const c of global.document.querySelectorAll("input, select, textarea, button")) {
      if (formOwner(c) !== form || c.closest("datalist")) continue;
      if (c.hasAttribute("disabled") || (c.closest("fieldset[disabled]") && !c.closest("legend"))) continue;
      const t = typeOf(c), name = c.getAttribute("name");
      const button = c.localName === "button" || (c.localName === "input" && ["submit", "image", "reset", "button"].includes(t));
      if (button && c !== submitter) continue;
      if (c.localName === "input" && t === "image") {
        const prefix = name ? name + "." : "";
        out.push([prefix + "x", "0"], [prefix + "y", "0"]);
        continue;
      }
      if (!name) continue;
      if (c.localName === "input" && (t === "checkbox" || t === "radio") && !c.checked) continue;
      if (c.localName === "select") {
        for (const o of c.querySelectorAll("option")) if (o.selected && !o.hasAttribute("disabled")) out.push([name, o.value]);
      } else if (c.localName === "input" && t === "file") out.push([name, { file: "" }]);
      else out.push([name, String(c.value).replace(/\r\n?|\n/g, "\r\n")]);
    }
    return out;
  }
  // The form's controls that do not satisfy their constraints (HTMLFormElement::CheckValidFormSubmission:
  // a custom error or a missing value; GAPS B27: the other checks are not made); `invalid` fires at
  // each, and the first stops the submission
  function invalidControls(form) {
    const bad = [];
    for (const c of global.document.querySelectorAll("input, select, textarea, button")) {
      if (formOwner(c) !== form || !willValidate(c)) continue;
      if (customValidity.get(c) || valueMissing(c)) bad.push(c);
    }
    for (const c of bad) c.dispatchEvent(trustEvent(new Event("invalid", { cancelable: true })));
    return bad;
  }
  // Form submission (HTMLFormElement::SubmitSubmission): `request` is requestSubmit's path (validity,
  // then the submit event, trusted however the submission started: HTMLFormElement::MaybeSubmit),
  // else form.submit()'s or a submit event that was not canceled
  function submitForm(form, submitter, { request, user }) {
    // (a form in no document submits nothing and fires no submit event: MaybeSubmit's and DoSubmit's
    // GetComposedDoc check)
    if (!form.isConnected) return;
    const attr = (name, formName) => (submitter && submitter.hasAttribute(formName) ? submitter.getAttribute(formName) : form.getAttribute(name));
    if (request) {
      const novalidate = form.hasAttribute("novalidate") || (submitter && submitter.hasAttribute("formnovalidate"));
      if (!novalidate && invalidControls(form).length) return;
      if (!form.dispatchEvent(trustEvent(new SubmitEvent("submit", { bubbles: true, cancelable: true, submitter })))) return;
    }
    // (a frame's window submits too: navigateTo has its frame element load the result, B427)
    if (isWorker) return;
    const action = attr("action", "formaction") || pageURL.href;
    const method = (attr("method", "formmethod") || "get").toLowerCase();
    let enctype = (attr("enctype", "formenctype") || "").toLowerCase();
    if (!["multipart/form-data", "text/plain"].includes(enctype)) enctype = "application/x-www-form-urlencoded";
    let target = attr("target", "formtarget");
    if (target === null) {
      const base = global.document.querySelector("base[target]");
      target = base ? base.getAttribute("target") : "";
    }
    let url;
    try { url = new URL(resolve(action, documentBase())); } catch (e) { return; }
    if (method === "dialog") return refuseNavigation(url.href, "form method dialog not supported");
    const rel = (form.getAttribute("rel") || "").toLowerCase().split(/[\t\n\f\r ]+/);
    const common = { target, user, noReferrer: rel.includes("noreferrer"), noopener: noOpener(target, rel) };
    // (a javascript: action runs its script, with no entries: HTML's "navigate to the action URL")
    if (url.protocol === "javascript:") return navigateTo(url.href, common);
    if (url.protocol !== "http:" && url.protocol !== "https:") return refuseNavigation(url.href, "form action scheme " + url.protocol);
    const entries = entryList(form, submitter);
    if (method !== "post") {
      const query = entries.map(([k, v]) => formEncode(k) + "=" + formEncode(typeof v === "string" ? v : "")).join("&");
      return navigateTo(url.href.replace(/[?#].*$/s, "") + "?" + query + url.hash, common);
    }
    let body, contentType = enctype;
    if (enctype === "multipart/form-data") {
      const boundary = "----geckoformboundary" + arrayFrom({ length: 16 }, () => mathFloor(mathRandom() * 16).toString(16)).join("");
      const quote = v => v.replace(/"/g, "%22").replace(/\r/g, "%0D").replace(/\n/g, "%0A");
      body = entries.map(([k, v]) => `--${boundary}\r\nContent-Disposition: form-data; name="${quote(k)}"` +
        (typeof v === "string" ? `\r\n\r\n${v}\r\n` : `; filename="${quote(v.file)}"\r\nContent-Type: application/octet-stream\r\n\r\n\r\n`)).join("") + `--${boundary}--\r\n`;
      contentType += "; boundary=" + boundary;
    } else if (enctype === "text/plain") body = entries.map(([k, v]) => `${k}=${typeof v === "string" ? v : ""}\r\n`).join("");
    else body = entries.map(([k, v]) => formEncode(k) + "=" + formEncode(typeof v === "string" ? v : "")).join("&");
    navigateTo(url.href, objectAssign(common, { method: "POST", body, contentType }));
  }
  // Resetting a form (HTML #concept-form-reset; Gecko's HTMLFormElement::Reset and DoReset): a
  // trusted, bubbling, cancelable reset event at the form, then, unless it was canceled, each
  // control it owns reset; not again while its reset event is dispatching (locked for reset)
  const resettingForms = new WeakSet();
  function resetForm(form) {
    if (resettingForms.has(form)) return;
    resettingForms.add(form);
    try {
      if (ownDispatch.call(form, trustEvent(new Event("reset", { bubbles: true, cancelable: true })))) resetFormControls(form);
    } finally { resettingForms.delete(form); }
  }
  // (also for a reset event the owner's input made in the tab that the page did not cancel)
  function resetFormControls(form) {
    for (const c of form.getRootNode().querySelectorAll("input, select, textarea")) {
      if (isHTMLElement(c) && formOwner(c) === form) controlResets[reflectApply(elementLocalName, c, [])](c);
    }
  }
  if (!isWorker) {
    // (native stand-ins over the piece "forms-submit": native_html.h, task bd9f6)
    const LZ = (proto, name, kind, length = 0) => lazyMember(proto, name, kind, length, LAZY_SUBMIT);
    LZ(HTMLFormElement.prototype, "reset", "method", 0);
    LZ(HTMLFormElement.prototype, "submit", "method", 0);
    LZ(HTMLFormElement.prototype, "requestSubmit", "method", 1);
    lazyPieces[LAZY_SUBMIT] = () => {
      // @PIECE forms-submit
      const def = lazyDef, defM = lazyDefM;
      defM("HTMLFormElement", "reset", function reset() { resetForm(this); });
      defM("HTMLFormElement", "submit", function submit() { submitForm(this, null, { request: false, user: false }); });
      defM("HTMLFormElement", "requestSubmit", function requestSubmit(submitter) {
            if (submitter !== undefined && submitter !== null) {
              if (!isSubmitButton(submitter)) throw new TypeError("HTMLFormElement.requestSubmit: The submitter is not a submit button.");
              if (formOwner(submitter) !== this) throw new DOMException("The submitter is not owned by this form.", "NotFoundError");
            }
            submitForm(this, submitter || null, { request: true, user: false });
          });
      // @END forms-submit
    };
  }

  // ---- Web Crypto, forwarded to Firefox (SPEC decision 21; DESIGN "Web Crypto: keys kept in the runtime") ----
  //
  // Every SubtleCrypto operation is done by the bridge tab's real SubtleCrypto (bench/crypto_bridge.js,
  // sandbox "crypto"), so Firefox normalizes the algorithms, checks the keys and raises its own errors.
  // Kept here, as Gecko's bindings and CryptoKey: the arguments' WebIDL conversions, each key's type,
  // extractable, algorithm and usages, and its material, so that dropping the bridge loses no key:
  // the data the page imported, or, for a key Firefox made (generateKey, deriveKey, unwrapKey), the
  // export the bridge tab made of it, made extractable there for this. Exporting or wrapping a key the
  // page made non-extractable is refused here, with Gecko's checks in Gecko's order. A request names
  // the keys it uses by id; one the bridge tab does not have is imported again from its material.
  // Not built: a CryptoKey through the structured clone (postMessage, IndexedDB: DataCloneError, GAPS
  // B68), and the private copies of non-extractable keys read from IndexedDB, written at hibernate.
  const keyStates = new WeakMap();
  const Crypto = { Crypto: function () { throw new TypeError("Illegal constructor."); } }.Crypto;
  for (const [key, desc] of objectEntries(objectGetOwnPropertyDescriptors({
    getRandomValues(a) { for (let i = 0; i < a.length; i++) a[i] = mathFloor(mathRandom() * 2 ** (a.BYTES_PER_ELEMENT * 8)); return a; },
    // a version 4 UUID with the RFC 4122 variant (nsID::GenerateUUID): "4" at 14, one of 8, 9, a, b at 19
    randomUUID() { const h = "0123456789abcdef"; let s = ""; for (let i = 0; i < 36; i++) s += [8, 13, 18, 23].includes(i) ? "-" : i === 14 ? "4" : i === 19 ? h[8 + (mathRandom() * 4 | 0)] : h[mathRandom() * 16 | 0]; return s; },
    // [SecureContext, SameObject]
    get subtle() { makeSubtle(); return cryptoBox.subtle; },
  }))) {
    if (key === "subtle" && !global.isSecureContext) continue;
    defineOwn(Crypto.prototype, key, { ...desc, enumerable: true });
  }
  defineOwn(Crypto.prototype, Symbol.toStringTag, { value: "Crypto", configurable: true });
  define(global, "Crypto", Crypto);
  // SubtleCrypto and CryptoKey are [SecureContext]. They, the window's subtle and the conversions
  // their operations need are made on first use (task c395e): the maker is the piece "subtle-crypto";
  // crypto.subtle makes them too.
  const cryptoBox = { __proto__: null, subtle: null };
  const makeSubtle = !global.isSecureContext ? () => {} : lazyGlobals(["SubtleCrypto", "CryptoKey"], () => {
    // @PIECE subtle-crypto
    let cryptoToken = null;
    const newKeyId = () => {
      // ids unique to this runtime: the bridge tab's sandbox may serve several
      if (cryptoToken === null) cryptoToken = share("cryptoToken", () => bridge("crypto", { call: "token" }));
      const n = shared.cryptoNextKey = (shared.cryptoNextKey || 0) + 1;
      return `${cryptoToken}-${n}`;
    };
    const SubtleCrypto = { SubtleCrypto: function () { throw new TypeError("Illegal constructor."); } }.SubtleCrypto;
    const CryptoKey = { CryptoKey: function () { throw new TypeError("Illegal constructor."); } }.CryptoKey;
    const keyState = (k, member) => {
      const st = keyStates.get(k);
      if (!st) throw new TypeError(`'${member}' called on an object that does not implement interface CryptoKey.`);
      return st;
    };
    for (const [key, desc] of objectEntries(objectGetOwnPropertyDescriptors({
      get type() { return keyState(this, "get type").type; },
      get extractable() { return keyState(this, "get extractable").extractable; },
      // [Cached]: the same object every time; usages also [Frozen]
      get algorithm() { return keyState(this, "get algorithm").algorithm; },
      get usages() { return keyState(this, "get usages").usages; },
    }))) defineOwn(CryptoKey.prototype, key, { ...desc, enumerable: true });
    defineOwn(CryptoKey.prototype, Symbol.toStringTag, { value: "CryptoKey", configurable: true });

    // A value for the bridge (crypto_bridge.js has the other half). An object crosses as the members a
    // dictionary of SubtleCrypto.webidl may read, in order; `ids` collects the keys it refers to.
    const DICT_MEMBERS = ["additionalData", "alg", "counter", "crv", "d", "dp", "dq", "e", "ext", "generator", "hash", "info",
      "iterations", "iv", "k", "key_ops", "kty", "label", "length", "modulusLength", "n", "name", "namedCurve", "oth", "p",
      "prime", "public", "publicExponent", "q", "qi", "r", "salt", "saltLength", "t", "tagLength", "use", "x", "y"];
    const isBufferSource = v => v instanceof ArrayBuffer || ArrayBuffer.isView(v);
    const encodeBytes = v => {
      const u8 = v instanceof ArrayBuffer ? new Uint8Array(v) : new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
      return { $b: toBase64(u8), $t: v instanceof ArrayBuffer ? "ArrayBuffer" : Object.prototype.toString.call(v).slice(8, -1) };
    };
    function encodeCryptoValue(v, ids) {
      if (v === undefined) return { $u: 1 };
      if (typeof v === "symbol") throw new TypeError("can't convert symbol to string");
      if (typeof v === "bigint") return String(v);
      if (v === null || (typeof v !== "object" && typeof v !== "function")) return v;
      if (keyStates.has(v)) { const st = keyStates.get(v); ids.push(st); return { $k: st.id }; }
      if (isBufferSource(v)) return encodeBytes(v);
      if (arrayIsArray(v)) return arrayFrom(v, x => encodeCryptoValue(x, ids));
      const members = [];
      for (const name of DICT_MEMBERS) {
        const x = v[name];
        if (x !== undefined) members.push([name, encodeCryptoValue(x, ids)]);
      }
      return { $o: members };
    }
    function decodeCryptoValue(v, extractable) {
      if (v === null || typeof v !== "object") return v;
      if (arrayIsArray(v)) return v.map(x => decodeCryptoValue(x, extractable));
      if ("$u" in v) return undefined;
      if ("$b" in v) {
        const u8 = fromBase64(v.$b);
        if (v.$t === "ArrayBuffer") return u8.buffer;
        if (v.$t === "DataView") return new DataView(u8.buffer);
        return new global[v.$t](u8.buffer, 0, u8.byteLength / global[v.$t].BYTES_PER_ELEMENT);
      }
      if ("$key" in v) return makeCryptoKey(v.$key, extractable);
      const o = {};
      for (const [k, x] of v.$o) o[k] = decodeCryptoValue(x, extractable);
      return o;
    }
    // a CryptoKey for a key Firefox holds; `extractable(type)` is what the page asked for (undefined:
    // Firefox's own answer, for an imported key)
    function makeCryptoKey(d, extractable) {
      const k = objectCreate(CryptoKey.prototype);
      const own = extractable && extractable(d.type);
      keyStates.set(k, { id: d.id, type: d.type, extractable: own === undefined ? d.extractable : own,
                         algorithm: decodeCryptoValue(d.algorithm), usages: objectFreeze(d.usages.slice()), material: d.material });
      brand(k, CryptoKey);
      return k;
    }

    global.__mrt.checkpointKeyState = key => {
      requireCheckpointServices();
      const state = keyStates.get(key);
      if (!state || !state.material) return null;
      if (!state.checkpointHandle) {
        const saved = {
          material: { ...state.material, extractable: state.extractable },
          type: state.type,
          extractable: state.extractable,
          usages: state.usages,
        };
        const reply = bridge("checkpointKeys", {call: "keep", materials: [saved]});
        if (typeof reply?.handles?.[0] !== "string") throw new Error("checkpoint key store unavailable");
        state.checkpointHandle = reply.handles[0];
      }
      return [state.checkpointHandle, state.type, state.extractable, state.algorithm, state.usages];
    };
    global.__mrt.restoreCheckpointKey = (key, handle, type, extractable, algorithm, usages) => {
      requireCheckpointServices();
      const reply = bridge("checkpointKeys", {call: "take", handles: [handle]});
      const saved = reply?.materials?.[0];
      if (!saved?.material) throw new Error("checkpoint key missing");
      if (saved.type !== type || saved.extractable !== extractable || !arrayIsArray(usages) ||
          saved.usages.length !== usages.length || saved.usages.some((usage, i) => usage !== usages[i])) {
        throw new Error("checkpoint key policy mismatch");
      }
      keyStates.set(key, {id: newKeyId(), type, extractable, algorithm, usages,
                         material: saved.material, checkpointHandle: handle});
    };

    // One operation by the bridge tab: its reply, sending the material of the keys it lacks (`keys`:
    // the states of the keys the request uses)
    function cryptoBridge(call, args, keys, newIds) {
      const req = { call, args, keys: keys.map(st => st.id), newIds };
      let r = bridge("crypto", req);
      if (r && r.missing) {
        // counted in the report: keys imported again from their material
        calls["crypto-reimport"] = (calls["crypto-reimport"] || 0) + r.missing.length;
        req.materials = {};
        for (const st of keys) if (r.missing.includes(st.id)) req.materials[st.id] = st.material;
        r = bridge("crypto", req);
      }
      return r;
    }

    // WebIDL's conversions, as Gecko's generated binding for a Promise-returning method does them: a
    // failure rejects the promise
    const SUBTLE_BRAND = new WeakSet();
    const argError = (method, msg) => new TypeError(`SubtleCrypto.${method}: ${msg}`);
    const toKey = (method, i, v) => {
      if (!keyStates.has(v)) throw argError(method, `Argument ${i} does not implement interface CryptoKey.`);
      return v;
    };
    const toBufferSource = (method, i, v) => {
      if (!isBufferSource(v)) throw argError(method, `Argument ${i} could not be converted to any of: ArrayBufferView, ArrayBuffer.`);
      return v;
    };
    const toUsages = (method, i, v) => {
      if (v === null || (typeof v !== "object" && typeof v !== "function") || typeof v[Symbol.iterator] !== "function")
        throw argError(method, `Argument ${i} can't be converted to a sequence.`);
      return arrayFrom(v, String);
    };
    const toAlgorithm = v => (v !== null && (typeof v === "object" || typeof v === "function") ? v : String(v));
    const toUnsignedLong = v => { const n = Number(v); return numberIsFinite(n) ? ((mathTrunc(n) % 2 ** 32) + 2 ** 32) % 2 ** 32 : 0; };
    // Gecko's FailureTask: rejected at once, with the error's default message
    const MESSAGES = {
      SyntaxError: "An invalid or illegal string was specified",
      InvalidAccessError: "A parameter or an operation is not supported by the underlying object",
    };
    const failure = name => ({ early: true, reject: { name, message: MESSAGES[name] } });
    const KEY_FORMATS = ["raw", "spki", "pkcs8", "jwk"];

    // `convert(args, keys)` gives the request's arguments (`args`, or `encoded` already encoded), or a
    // local failure (`fail`); how many keys it may make (`newKeys`), the page's extractable for each by
    // its type (`extractable`) and an imported key's material (`material`). The operation runs at the call,
    // as Gecko starts its task there, and settles as Firefox's promise did: at once if Firefox settled it
    // at the call (a FailureTask, a binding error, a symmetric key's import), else as a task (the result
    // of the crypto thread)
    function subtleMethod(name, required, convert) {
      const f = {
        [name](...args) {
          return new Promise((resolve, reject) => {
            const settle = r => {
              const run = () => {
                if (r.reject) reject(r.reject.name === "TypeError" ? new TypeError(r.reject.message) : new DOMException(r.reject.message, r.reject.name));
                else resolve(r.value);
              };
              if (r.early) run(); else global.__mrt.queueAt(run, clockNow());
            };
            try {
              if (!SUBTLE_BRAND.has(this)) throw new TypeError(`'${name}' called on an object that does not implement interface SubtleCrypto.`);
              if (args.length < required)
                throw argError(name, `At least ${required} argument${required > 1 ? "s" : ""} required, but only ${args.length} passed`);
              const keys = [];
              const c = convert(args, keys);
              if (c.fail) return settle(c.fail);
              const encoded = c.encoded || c.args.map(a => encodeCryptoValue(a, keys));
              const newIds = arrayFrom({ length: c.newKeys || 0 }, newKeyId);
              const r = cryptoBridge(name, encoded, keys, newIds);
              if (r.reject) return settle(r);
              const value = decodeCryptoValue(r.result, c.extractable);
              // an imported key's material is what the page imported (Firefox's export for a key it made)
              if (c.material && keyStates.has(value)) keyStates.get(value).material = c.material;
              settle({ early: !!r.early, value });
            } catch (e) {
              settle({ early: true, reject: { name: e.name === "TypeError" ? "TypeError" : e.name, message: e.message } });
            }
          });
        },
      }[name];
      defineOwn(f, "length", { value: required });
      return f;
    }
    const subtleProto = {
      encrypt: subtleMethod("encrypt", 3, a => ({ args: [toAlgorithm(a[0]), toKey("encrypt", 2, a[1]), toBufferSource("encrypt", 3, a[2])] })),
      decrypt: subtleMethod("decrypt", 3, a => ({ args: [toAlgorithm(a[0]), toKey("decrypt", 2, a[1]), toBufferSource("decrypt", 3, a[2])] })),
      sign: subtleMethod("sign", 3, a => ({ args: [toAlgorithm(a[0]), toKey("sign", 2, a[1]), toBufferSource("sign", 3, a[2])] })),
      verify: subtleMethod("verify", 4, a => ({ args: [toAlgorithm(a[0]), toKey("verify", 2, a[1]), toBufferSource("verify", 3, a[2]), toBufferSource("verify", 4, a[3])] })),
      digest: subtleMethod("digest", 2, a => ({ args: [toAlgorithm(a[0]), toBufferSource("digest", 2, a[1])] })),
      generateKey: subtleMethod("generateKey", 3, a => {
        const extractable = !!a[1];
        // a key pair's public key is always extractable (GenerateAsymmetricKeyTask)
        return { args: [toAlgorithm(a[0]), extractable, toUsages("generateKey", 3, a[2])], newKeys: 2,
                 extractable: type => (type === "public" ? true : extractable) };
      }),
      deriveKey: subtleMethod("deriveKey", 5, a => {
        const extractable = !!a[3];
        return { args: [toAlgorithm(a[0]), toKey("deriveKey", 2, a[1]), toAlgorithm(a[2]), extractable, toUsages("deriveKey", 5, a[4])],
                 newKeys: 1, extractable: () => extractable };
      }),
      deriveBits: subtleMethod("deriveBits", 2, a => ({
        args: [toAlgorithm(a[0]), toKey("deriveBits", 2, a[1]), a[2] === undefined || a[2] === null ? null : toUnsignedLong(a[2])],
      })),
      importKey: subtleMethod("importKey", 5, (a, keys) => {
        const format = String(a[0]);
        if (a[1] === null || (typeof a[1] !== "object" && typeof a[1] !== "function")) throw argError("importKey", "Argument 2 is not an object.");
        const keyData = a[1], algorithm = toAlgorithm(a[2]), extractable = !!a[3], usages = toUsages("importKey", 5, a[4]);
        // the runtime keeps what the page imported (DESIGN: keys the runtime can hold the material of)
        const data = encodeCryptoValue(keyData, keys), alg = encodeCryptoValue(algorithm, keys);
        return { encoded: [format, data, alg, extractable, usages], newKeys: 1, material: { format, data, algorithm: alg, extractable, usages } };
      }),
      exportKey: subtleMethod("exportKey", 2, a => {
        const format = String(a[0]), key = toKey("exportKey", 2, a[1]);
        // CreateExportKeyTask: the format, then the key's extractable, before anything Firefox checks
        if (!KEY_FORMATS.includes(format)) return { fail: failure("SyntaxError") };
        if (!keyStates.get(key).extractable) return { fail: failure("InvalidAccessError") };
        return { args: [format, key] };
      }),
      wrapKey: subtleMethod("wrapKey", 4, a => {
        const format = String(a[0]), key = toKey("wrapKey", 2, a[1]), wrappingKey = toKey("wrapKey", 3, a[2]), alg = toAlgorithm(a[3]);
        // CreateWrapKeyTask: the format, the wrapping key's usage, then the key's extractable
        if (!KEY_FORMATS.includes(format)) return { fail: failure("SyntaxError") };
        if (!keyStates.get(wrappingKey).usages.includes("wrapKey")) return { fail: failure("InvalidAccessError") };
        if (!keyStates.get(key).extractable) return { fail: failure("InvalidAccessError") };
        return { args: [format, key, wrappingKey, alg] };
      }),
      unwrapKey: subtleMethod("unwrapKey", 7, a => {
        const extractable = !!a[5];
        return { args: [String(a[0]), toBufferSource("unwrapKey", 2, a[1]), toKey("unwrapKey", 3, a[2]), toAlgorithm(a[3]), toAlgorithm(a[4]),
                        extractable, toUsages("unwrapKey", 7, a[6])], newKeys: 1, extractable: () => extractable };
      }),
    };
    for (const [key, value] of objectEntries(subtleProto))
      defineOwn(SubtleCrypto.prototype, key, { value, writable: true, enumerable: true, configurable: true });
    defineOwn(SubtleCrypto.prototype, Symbol.toStringTag, { value: "SubtleCrypto", configurable: true });
    const subtle = objectCreate(SubtleCrypto.prototype);
    SUBTLE_BRAND.add(subtle);

    define(global, "SubtleCrypto", SubtleCrypto);
    define(global, "CryptoKey", CryptoKey);
    guardInterface(CryptoKey.prototype, "CryptoKey");
    cryptoBox.subtle = subtle;
    // @END subtle-crypto
  });
  // (task cdad1: what a checkpoint saves as a path, prelude.js's __mrt.madeOnce)
  if (!isWorker) global.__mrt.madeOnce["crypto.subtle"] = [() => cryptoBox.subtle, () => { makeSubtle(); }];
  define(global, "crypto", brand(objectCreate(Crypto.prototype)));
  // for the crypto bridge case: the bridge tab forgets every key, as when the bridge is dropped
  global.__mrt.forgetBridgeKeys = () => bridge("crypto", { call: "forget" });
  // the structured clone, through the codec postMessage and IndexedDB use
  // with StructuredSerializeOptions' transfer: its ports become new ports of this realm
  define(global, "structuredClone", function structuredClone(v, options) {
    const list = options === undefined || options === null ? [] : transferList("structuredClone", { transfer: options.transfer });
    return decodeEnvelope(encodeMessage(v, list, "local")).value;
  });
  // ---- AbortSignal, AbortController (Gecko's dom/abort) ----
  //
  // Native (mrt_js.cpp's native_abort.h, task c925a): their names are put on the global here, where
  // the global's key order has them. The scheduler's TaskSignal and TaskController and Web Locks below
  // use the signals through the C++ layer's natives (abortNative).
  const abortNative = global.__mrt.abort;
  const AbortSignal = global.__mrt.nativeInterface("AbortSignal");
  global.__mrt.nativeInterface("AbortController");
  const isAbortSignal = abortNative.isSignal;
  // AbortFollower::Follow: `fn` runs when the signal aborts, unless the returned function (Unfollow)
  // ran first; nothing follows an aborted signal
  const followAbort = (signal, fn) => {
    const id = abortNative.follow(signal, fn);
    return () => abortNative.unfollow(signal, id);
  };

  // ---- Prioritized task scheduling: scheduler, TaskController, TaskSignal (Gecko's dom/webscheduling) ----
  //
  // As WebTaskScheduler: postTask and yield put a task in a queue, one per priority and one per
  // TaskSignal whose priority it follows, and dispatch a runnable to the event loop at the priority's
  // EventQueuePriority (prelude.js's queuePriorityTask: user-blocking and a user-visible yield before
  // other tasks, background after them; in a worker all alike). A runnable does not run its own
  // task: it runs the next one of all the event loop's schedulers (GetNextTask), the highest
  // effective priority (a yield's continuation one above its priority's tasks), then the oldest.
  // A delay is a timer that dispatches the task when it fires. While a user-visible or user-blocking
  // task is queued, timeouts wait (prelude.js's webTasks). A task's callback runs with its scheduling
  // state set, which a yield inside it inherits (its signal and priority).
  // The interfaces and the global's scheduler are made on first use (task c395e): the group's maker
  // is the piece "scheduler"; each global's scheduler is made with its window's group, by whichever
  // window reads it first.
  {
    const schedulerBox = { __proto__: null, scheduler: null };
    // (task 80601) what the piece gives a persistent checkpoint's loader: `restore` (the queued tasks
    // made again), `delay` (a delayed task's timer callback) and `runNext` (a dispatched task's
    // runnable)
    const schedulerHooks = { __proto__: null, restore: null, delay: null, runNext: null };
    // TaskSignal's onprioritychange, as an event handler attribute is, made with the bridge: a
    // checkpoint's baseline then counts it (task cdad1: a TaskSignal's brand leads a save's walk of the
    // runtime's state to TaskSignal.prototype's accessors, which use it)
    const taskSignalHandlers = {};
    global.__mrt.defineEventHandlers(taskSignalHandlers, ["onprioritychange"]);
    const makeScheduler = lazyGlobals(["Scheduler", "TaskController", "TaskSignal", "TaskPriorityChangeEvent"], () => {
    // @PIECE scheduler
    const PRIORITIES = ["user-blocking", "user-visible", "background"];
    // TaskPriority's conversion, Gecko's binding message; `what` names the value
    const taskPriority = (v, what, method) => {
      const s = String(v);
      if (!PRIORITIES.includes(s)) throw new TypeError(`${method}: '${s}' (value of ${what}) is not a valid value for enumeration TaskPriority.`);
      return s;
    };
    // the event loop's tasks, scheduled or delayed (all the windows' schedulers share one, a worker
    // has its own), and the next task's enqueue order (gWebTaskEnqueueOrder)
    const loop = share("webTaskLoop", () => ({ tasks: new Set(), order: 0 }));
    // HasScheduledNormalOrHighPriorityWebTasks, for prelude.js's timeouts
    const webTasks = global.__mrt.webTasks;
    if (!objectGetOwnPropertyDescriptor(webTasks, "scheduled").get) {
      defineOwn(webTasks, "scheduled", { get() {
        for (const t of loop.tasks) if (t.scheduled && priorityOf(t) !== "background") return 1;
        return 0;
      } });
    }
    const signalData = share("taskSignalData", () => new WeakMap());
    const controllers = share("taskControllers", () => new WeakSet());
    const schedulerData = share("schedulerData", () => new WeakMap());
    // a task's priority: its queue's, a TaskSignal's priority when the queue follows one
    const priorityOf = t => typeof t.source === "string" ? t.source : signalData.get(t.source).priority;
    // WebTaskQueueHashKey::EffectivePriority
    const effective = t => ({ "background": 0, "user-visible": 2, "user-blocking": 4 })[priorityOf(t)] + (t.continuation ? 1 : 0);
    // WebTaskScheduler::GetEventQueuePriority, on prelude.js's scale (2 MediumHigh, 1 Normal, 0 Low)
    const eventQueuePriority = (priority, continuation) => isWorker ? 1
      : priority === "user-blocking" ? 2 : priority === "background" ? 0 : continuation ? 2 : 1;
    // GetNextTask: the scheduled task of highest effective priority, then the oldest
    const runNextTask = () => {
      let next = null;
      for (const t of loop.tasks) {
        if (!t.scheduled) continue;
        if (!next || effective(t) > effective(next) || (effective(t) === effective(next) && t.order < next.order)) next = t;
      }
      if (next) next.run();
    };
    const dispatch = t => {
      t.scheduled = true;
      global.__mrt.queuePriorityTask(runNextTask, eventQueuePriority(priorityOf(t), t.continuation));
    };

    // ---- TaskSignal : AbortSignal ----
    const TaskSignal = function TaskSignal() { throw new TypeError("Illegal constructor."); };
    objectSetPrototypeOf(TaskSignal, AbortSignal);
    objectSetPrototypeOf(TaskSignal.prototype, AbortSignal.prototype);
    defineOwn(TaskSignal, "prototype", { writable: false, enumerable: false, configurable: false });
    const makeTaskSignal = (priority, dependent = false) => {
      const s = brand(abortNative.create(TaskSignal.prototype));
      signalData.set(s, { priority, priorityChanging: false, dependent, source: null, dependents: [] });
      return s;
    };
    const taskSignalOf = (self, member) => {
      const d = self !== null && typeof self === "object" ? signalData.get(self) : undefined;
      if (!d) throw new TypeError(`'${member}' called on an object that does not implement interface TaskSignal.`);
      return d;
    };
    // TaskSignal::Any: a dependent signal, aborted with the first of its sources; its priority fixed,
    // or following a source TaskSignal's (that one's own source when it is dependent itself)
    defineOwn(TaskSignal, "any", { value: { any(signals) {
      if (arguments.length < 1) throw new TypeError("TaskSignal.any: At least 1 argument required, but only 0 passed");
      const list = abortNative.sequence(signals, "TaskSignal.any");
      const init = arguments[1];
      if (init !== undefined && init !== null && typeof init !== "object" && typeof init !== "function") throw new TypeError("TaskSignal.any: Argument 2 can't be converted to a dictionary.");
      let p = init === undefined || init === null ? undefined : init.priority;
      if (p === undefined) p = "user-visible";
      const sourceSignal = p !== null && typeof p === "object" && signalData.has(p) ? p : null;
      const priority = sourceSignal ? null : taskPriority(p, "TaskPriority branch of (TaskPriority or TaskSignal)", "TaskSignal.any");
      // TaskSignal::Any: AbortSignal::Any making a TaskSignal
      const result = abortNative.any(list, () => makeTaskSignal(priority, true));
      const d = signalData.get(result);
      if (sourceSignal) {
        let source = sourceSignal, sd = signalData.get(source);
        d.priority = sd.priority;
        // HasFixedPriority: dependent with no source
        if (!(sd.dependent && !sd.source)) {
          if (sd.dependent) { source = sd.source; sd = signalData.get(source); }
          d.source = source;
          sd.dependents.push(result);
        }
      }
      return result;
    } }.any, writable: true, enumerable: true, configurable: true });
    defineOwn(TaskSignal.prototype, "priority", {
      get: objectGetOwnPropertyDescriptor({ get priority() { return taskSignalOf(this, "get priority").priority; } }, "priority").get,
      enumerable: true, configurable: true,
    });
    {
      const inner = objectGetOwnPropertyDescriptor(taskSignalHandlers, "onprioritychange");
      const accessors = {
        get onprioritychange() { taskSignalOf(this, "get onprioritychange"); return inner.get.call(this); },
        set onprioritychange(value) { taskSignalOf(this, "set onprioritychange"); inner.set.call(this, value); },
      };
      const d = objectGetOwnPropertyDescriptor(accessors, "onprioritychange");
      defineOwn(TaskSignal.prototype, "onprioritychange", { get: d.get, set: d.set, enumerable: true, configurable: true });
    }
    defineOwn(TaskSignal.prototype, Symbol.toStringTag, { value: "TaskSignal", configurable: true });

    // ---- TaskPriorityChangeEvent : Event ----
    const changeEvents = share("taskPriorityChangeEvents", () => new WeakMap());
    const TaskPriorityChangeEvent = function TaskPriorityChangeEvent(type, init) {
      if (new.target === undefined) throw new TypeError("TaskPriorityChangeEvent constructor: 'new' is required");
      if (arguments.length < 2) throw new TypeError(`TaskPriorityChangeEvent constructor: At least 2 arguments required, but only ${arguments.length} passed`);
      if (init === null || (typeof init !== "object" && typeof init !== "function")) {
        if (init !== undefined && init !== null) throw new TypeError("TaskPriorityChangeEvent constructor: Argument 2 can't be converted to a dictionary.");
      }
      const e = reflectConstruct(Event, [type, init ?? undefined], new.target);
      const p = init === undefined || init === null ? undefined : init.previousPriority;
      if (p === undefined) throw new TypeError("TaskPriorityChangeEvent constructor: Missing required 'previousPriority' member of TaskPriorityChangeEventInit.");
      changeEvents.set(e, taskPriority(p, "'previousPriority' member of TaskPriorityChangeEventInit", "TaskPriorityChangeEvent constructor"));
      return e;
    };
    objectSetPrototypeOf(TaskPriorityChangeEvent, Event);
    objectSetPrototypeOf(TaskPriorityChangeEvent.prototype, Event.prototype);
    defineOwn(TaskPriorityChangeEvent, "prototype", { writable: false, enumerable: false, configurable: false });
    defineOwn(TaskPriorityChangeEvent.prototype, "previousPriority", {
      get: objectGetOwnPropertyDescriptor({ get previousPriority() {
        if (this === null || typeof this !== "object" || !changeEvents.has(this)) throw new TypeError("'get previousPriority' called on an object that does not implement interface TaskPriorityChangeEvent.");
        return changeEvents.get(this);
      } }, "previousPriority").get,
      enumerable: true, configurable: true,
    });
    defineOwn(TaskPriorityChangeEvent.prototype, Symbol.toStringTag, { value: "TaskPriorityChangeEvent", configurable: true });

    // ---- TaskController : AbortController ----
    // WebTaskController::SignalPriorityChange: NotAllowedError while the signal's priority is changing;
    // the queues following it move (their tasks are picked by the new priority), a trusted
    // `prioritychange`, then the dependent signals
    const signalPriorityChange = (signal, priority) => {
      const d = signalData.get(signal);
      if (d.priorityChanging) throw new DOMException("TaskController.setPriority: Signal's priority changing is true", "NotAllowedError");
      if (d.priority === priority) return;
      d.priorityChanging = true;
      try {
        const previousPriority = d.priority;
        d.priority = priority;
        const e = new TaskPriorityChangeEvent("prioritychange", { previousPriority });
        trustEvent(e);
        signal.dispatchEvent(e);
        for (const dependent of d.dependents.slice()) signalPriorityChange(dependent, priority);
      } finally {
        d.priorityChanging = false;
      }
    };
    const TaskController = function TaskController() {
      if (new.target === undefined) throw new TypeError("TaskController constructor: 'new' is required");
      const init = arguments[0];
      if (init !== undefined && init !== null && typeof init !== "object" && typeof init !== "function") throw new TypeError("TaskController constructor: Argument 1 can't be converted to a dictionary.");
      const p = init === undefined || init === null ? undefined : init.priority;
      const priority = p === undefined ? "user-visible" : taskPriority(p, "'priority' member of TaskControllerInit", "TaskController constructor");
      const proto = new.target.prototype;
      const self = abortNative.controller(proto !== null && typeof proto === "object" ? proto : TaskController.prototype, makeTaskSignal(priority));
      controllers.add(self);
      return self;
    };
    objectSetPrototypeOf(TaskController, AbortController);
    objectSetPrototypeOf(TaskController.prototype, AbortController.prototype);
    defineOwn(TaskController, "prototype", { writable: false, enumerable: false, configurable: false });
    defineOwn(TaskController.prototype, "setPriority", { value: { setPriority(priority) {
      if (this === null || typeof this !== "object" || !controllers.has(this)) throw new TypeError("'setPriority' called on an object that does not implement interface TaskController.");
      if (arguments.length < 1) throw new TypeError("TaskController.setPriority: At least 1 argument required, but only 0 passed");
      signalPriorityChange(abortNative.signalOf(this), taskPriority(priority, "argument 1", "TaskController.setPriority"));
    } }.setPriority, writable: true, enumerable: true, configurable: true });
    defineOwn(TaskController.prototype, Symbol.toStringTag, { value: "TaskController", configurable: true });

    // ---- Scheduler ----
    const Scheduler = function Scheduler() { throw new TypeError("Illegal constructor."); };
    defineOwn(Scheduler, "prototype", { writable: false, enumerable: false, configurable: false });
    // the scheduler's state: the scheduling state of the task running (yield's inheritance)
    const schedulerOf = (self, member) => {
      const d = self !== null && typeof self === "object" ? schedulerData.get(self) : undefined;
      if (!d) throw new TypeError(`'${member}' called on an object that does not implement interface Scheduler.`);
      return d;
    };
    const rejectWithReason = (signal, reject) => { reject(abortNative.reason(signal)); };
    // CreateTask: queued in the loop, following its abort source; `callback` absent for a yield.
    // (`promise`, the task's promise, and `abort`, its abort algorithm, are kept for a persistent
    // checkpoint, task 80601)
    const createTask = (sched, webTaskSignal, source, continuation, webTaskCallback, webTaskState, webTaskResolve, webTaskReject, webTaskPromise) => {
      const webTask = { order: ++loop.order, source, continuation, scheduled: false, settled: false, promise: webTaskPromise, abort: null };
      webTask.run = () => {
        loop.tasks.delete(webTask);
        if (webTask.settled) return;
        if (!webTaskCallback) { webTask.settled = true; webTaskResolve(undefined); return; }
        const outer = sched.state;
        sched.state = webTaskState;
        let value, threw = false;
        global.__mrt.enterCallback();
        try {
          value = webTaskCallback.call(undefined);
        } catch (e) {
          threw = true;
          value = e;
        }
        // The callback's microtask checkpoint, then the promise settled (WebTask::Run). The state is
        // put back first: Gecko runs each promise job with the scheduling state of when it was
        // queued (HostMakeJobCallback), which the runtime does not keep (GAPS B118), so a job the
        // page queued before this task must not inherit the task's.
        sched.state = outer;
        global.__mrt.leaveCallback();
        if (!webTask.settled) {
          webTask.settled = true;
          (threw ? webTaskReject : webTaskResolve)(value);
        }
      };
      loop.tasks.add(webTask);
      if (webTaskSignal) {
        // WebTask::RunAbortAlgorithm: a no-op once the promise is settled
        webTask.abort = () => {
          if (webTask.settled) return;
          webTask.settled = true;
          loop.tasks.delete(webTask);
          rejectWithReason(webTaskSignal, webTaskReject);
        };
        followAbort(webTaskSignal, webTask.abort);
      }
      return webTask;
    };
    // a delayed task's timer: dispatched when it fires, unless settled meanwhile (a persistent
    // checkpoint finds the task by this scope: task 80601)
    const delayedDispatch = delayedTask => () => { if (!delayedTask.settled) dispatch(delayedTask); };
    const ulonglong = (v, what) => {
      const n = Number(v);
      if (!numberIsFinite(n)) throw new TypeError(`Scheduler.postTask: ${what} is not a finite value, so is out of range for unsigned long long.`);
      const i = mathTrunc(n);
      if (i < 0 || i > Number.MAX_SAFE_INTEGER) throw new TypeError(`Scheduler.postTask: ${what} is out of range for unsigned long long.`);
      return i;
    };
    defineOwn(Scheduler.prototype, "postTask", { value: { postTask(callback) {
      // a Promise-returning operation: every failure, the brand check's too, is a rejection
      let sched, delay = 0, priority, signal;
      try {
        sched = schedulerOf(this, "postTask");
        if (arguments.length < 1) throw new TypeError("Scheduler.postTask: At least 1 argument required, but only 0 passed");
        if (typeof callback !== "function") throw new TypeError(`Scheduler.postTask: Argument 1 is ${callback !== null && typeof callback === "object" ? "not callable" : "not an object"}.`);
        const options = arguments[1];
        if (options !== undefined && options !== null) {
          if (typeof options !== "object" && typeof options !== "function") throw new TypeError("Scheduler.postTask: Argument 2 can't be converted to a dictionary.");
          // SchedulerPostTaskOptions' members in name order
          const d = options.delay;
          if (d !== undefined) delay = ulonglong(d, "'delay' member of SchedulerPostTaskOptions");
          const p = options.priority;
          if (p !== undefined) priority = taskPriority(p, "'priority' member of SchedulerPostTaskOptions", "Scheduler.postTask");
          const s = options.signal;
          if (s !== undefined) {
            if (s === null || (typeof s !== "object" && typeof s !== "function")) throw new TypeError("Scheduler.postTask: 'signal' member of SchedulerPostTaskOptions is not an object.");
            if (!isAbortSignal(s)) throw new TypeError("Scheduler.postTask: 'signal' member of SchedulerPostTaskOptions does not implement interface AbortSignal.");
            signal = s;
          }
        }
      } catch (e) {
        return promiseReject(e);
      }
      let taskResolve, taskReject;
      const promise = new Promise((onResolve, onReject) => { taskResolve = onResolve; taskReject = onReject; });
      // an aborted signal: rejected with its reason
      if (signal && abortNative.aborted(signal)) { rejectWithReason(signal, taskReject); return promise; }
      // the priority source: the option, else a TaskSignal's, else user-visible
      const source = priority !== undefined ? priority : signal && signalData.has(signal) ? signal : "user-visible";
      const state = { abortSource: signal || null, prioritySource: source };
      const t = createTask(sched, signal || null, source, false, callback, state, taskResolve, taskReject, promise);
      if (delay > 0) global.__mrt.queuePriorityTask(delayedDispatch(t), 1, delay);
      else dispatch(t);
      return promise;
    } }.postTask, writable: true, enumerable: true, configurable: true });
    defineOwn(Scheduler.prototype, "yield", { value: { yield() {
      let sched;
      try { sched = schedulerOf(this, "yield"); } catch (e) { return promiseReject(e); }
      return new Promise((resolve, reject) => {
        // the running task's scheduling state: its abort source and priority source
        const inherited = sched.state;
        const abortSource = inherited ? inherited.abortSource : null;
        if (abortSource && abortSource.aborted) { rejectWithReason(abortSource, reject); return; }
        const source = inherited ? inherited.prioritySource : "user-visible";
        dispatch(createTask(sched, abortSource, source, true, null, null, resolve, reject));
      });
    } }.yield, writable: true, enumerable: true, configurable: true });
    defineOwn(Scheduler.prototype, Symbol.toStringTag, { value: "Scheduler", configurable: true });

    define(global, "Scheduler", Scheduler);
    define(global, "TaskController", TaskController);
    define(global, "TaskSignal", TaskSignal);
    define(global, "TaskPriorityChangeEvent", TaskPriorityChangeEvent);
    // the global's scheduler
    schedulerBox.scheduler = objectCreate(Scheduler.prototype);
    schedulerData.set(schedulerBox.scheduler, { state: null });
    // A persistent checkpoint's postTask tasks (task 80601, src/checkpoint/restore.js), made again
    // before any page code runs: each [order, priority, scheduled, callback, signal] in the loop's
    // order, under this window's scheduler, following its signal (an AbortSignal, or null) again;
    // `order` is the loop's next enqueue order then; (task 750b8) a sixth item, a promise the page
    // sees with its resolve and reject, given to the task. A dispatched task's runnables and a delayed
    // task's timer are put back with the timers (runNext, delay). Returns the tasks made.
    schedulerHooks.restore = (tasks, order) => {
      const sched = schedulerData.get(schedulerBox.scheduler);
      // (task cdad1: `priority` may be the task's TaskSignal, whose priority it follows; the signal's
      // state is put back after this, with the runtime's tables)
      // (task 750b8: `seen`, a promise the page sees, which the restore made, and its resolve and
      // reject functions; null for one the task makes)
      const made = tasks.map(([taskOrder, priority, scheduled, callback, signal, seen = null]) => {
        if (!numberIsInteger(taskOrder) || taskOrder < 1 || !(PRIORITIES.includes(priority) || (priority === signal && signal !== null)) ||
            typeof scheduled !== "boolean" || typeof callback !== "function" || (signal !== null && !isAbortSignal(signal)) ||
            (seen !== null && !(seen[0] instanceof Promise && typeof seen[1] === "function" && typeof seen[2] === "function"))) {
          throw new TypeError("checkpoint postTask task");
        }
        let taskResolve, taskReject, promise;
        if (seen !== null) [promise, taskResolve, taskReject] = seen;
        else promise = new Promise((onResolve, onReject) => { taskResolve = onResolve; taskReject = onReject; });
        const t = createTask(sched, signal, priority, false, callback, { abortSource: signal, prioritySource: priority }, taskResolve, taskReject, promise);
        t.order = taskOrder;
        t.scheduled = scheduled;
        return t;
      });
      if (!numberIsInteger(order) || made.some(t => t.order > order)) throw new TypeError("checkpoint postTask tasks");
      loop.order = mathMax(loop.order, order);
      return made;
    };
    schedulerHooks.delay = delayedDispatch;
    schedulerHooks.runNext = runNextTask;
    // @END scheduler
    });
    if (!isWorker) {
      global.__mrt.restoreWebTasks = (tasks, order) => { makeScheduler(); return schedulerHooks.restore(tasks, order); };
      global.__mrt.webTaskDelay = t => { makeScheduler(); return schedulerHooks.delay(t); };
      global.__mrt.webTaskRunner = () => { makeScheduler(); return schedulerHooks.runNext; };
    }

    // the global's scheduler: [Replaceable, SameObject], an own accessor of a window, on
    // WorkerGlobalScope.prototype in a worker. The shared table gives each global's maker of it.
    const schedulerGlobals = share("schedulerGlobals", () => new WeakMap());
    schedulerGlobals.set(global, () => { makeScheduler(); return schedulerBox.scheduler; });
    if (!isWorker) global.__mrt.madeOnce.scheduler = [() => schedulerBox.scheduler, () => { makeScheduler(); }];
    const scope = isWorker ? "WorkerGlobalScope" : "Window";
    // undefined or null is the global, as a [Global] interface's attribute takes it
    const globalOf = (self, what) => {
      const g = self ?? global;
      if (!schedulerGlobals.has(g)) throw new TypeError(`'${what}' called on an object that does not implement interface ${scope}.`);
      return g;
    };
    defineOwn(isWorker ? global.WorkerGlobalScope.prototype : global, "scheduler", {
      get: objectGetOwnPropertyDescriptor({ get scheduler() { return schedulerGlobals.get(globalOf(this, "get scheduler"))(); } }, "scheduler").get,
      set: objectGetOwnPropertyDescriptor({ set scheduler(value) {
        defineOwn(globalOf(this, "set scheduler"), "scheduler", { value, writable: true, enumerable: true, configurable: true });
      } }, "scheduler").set,
      enumerable: true,
      configurable: true,
    });
  }

  // ---- Web Locks (Gecko's dom/locks) ----
  //
  // Gecko keeps an origin's locks in the parent process (LockManagerParent: the held locks and a queue
  // per name, shared by every window and worker of the principal), and each global reaches them
  // through an actor: a request, a release and an abort go there, a grant, a steal's abort and a
  // query's snapshot come back, each a message, so a callback runs in a task after the request. Here
  // the table is the runtime's (one origin and partition a runtime, SPEC decision 19), kept by the
  // page's thread as for ports (the hub): a window's messages reach it in a microtask, a worker's go
  // out with its task's items ({locks}) and its answers come back as worker messages. A worker that
  // ends drops its locks and requests (LockManagerParent::ActorDestroy).
  // (the hub is made once, by the first window that loads: a piece, so other windows do not instantiate it)
  const lockHubBox = { __proto__: null, hub: null };
  const lockHub = share("lockHub", () => {
    // @PIECE lock-hub
    const lockOrigins = new Map();  // origin -> {held: [request], queues: Map name -> [request]}
    const managed = origin => {
      if (!lockOrigins.has(origin)) lockOrigins.set(origin, { held: [], queues: new Map() });
      return lockOrigins.get(origin);
    };
    // request: {id, name, mode, client: {id, deliver(msg, at)}}
    const grantable = (m, r) => !m.held.some(h => h.name === r.name && (r.mode === "exclusive" || h.mode === "exclusive"));
    const processQueue = (m, queue, at) => {
      while (queue.length && grantable(m, queue[0])) {
        const first = queue.shift();
        m.held.push(first);
        first.client.deliver({ grant: first.id, mode: first.mode, available: true }, at);
      }
    };
    const removeIfEmpty = (m, name) => { const q = m.queues.get(name); if (q && !q.length) m.queues.delete(name); };
    const info = r => ({ clientId: r.client.id, mode: r.mode, name: r.name });
    lockHubBox.hub = {
      // LockManagerParent::RecvPLockRequestConstructor, RecvQuery, LockRequestParent::Recv__delete__
      handle(msg, client, at) {
        const m = managed(msg.origin);
        if (msg.op === "request") {
          const r = { id: msg.id, name: msg.name, mode: msg.mode, client };
          if (!m.queues.has(r.name)) m.queues.set(r.name, []);
          const queue = m.queues.get(r.name);
          if (msg.steal) {
            m.held = m.held.filter(h => {
              if (h.name !== r.name) return true;
              h.client.deliver({ aborted: h.id }, at);
              return false;
            });
            queue.unshift(r);
          } else if (msg.ifAvailable && (queue.length || !grantable(m, r))) {
            r.client.deliver({ grant: r.id, mode: r.mode, available: false }, at);
            return;
          } else {
            queue.push(r);
          }
          processQueue(m, queue, at);
        } else if (msg.op === "release" || msg.op === "abort") {
          const mine = r => r.id === msg.id && r.client.id === client.id;
          const held = m.held.find(mine);
          m.held = m.held.filter(r => !mine(r));
          const name = held ? held.name : msg.name;
          const queue = m.queues.get(name);
          if (queue) {
            if (msg.op === "abort") { const i = queue.findIndex(mine); if (i >= 0) queue.splice(i, 1); }
            processQueue(m, queue, at);
            removeIfEmpty(m, name);
          }
        } else if (msg.op === "query") {
          const pending = [];
          for (const queue of m.queues.values()) for (const r of queue) pending.push(info(r));
          client.deliver({ snapshot: msg.id, held: m.held.map(info), pending }, at);
        }
      },
      // LockManagerParent::ActorDestroy: a client gone, its locks and requests with it
      dropClient(clientId, at) {
        for (const m of lockOrigins.values()) {
          const names = new Set();
          m.held = m.held.filter(r => (r.client.id === clientId ? (names.add(r.name), false) : true));
          for (const [name, queue] of m.queues) {
            const kept = queue.filter(r => r.client.id !== clientId);
            if (kept.length !== queue.length) { m.queues.set(name, kept); names.add(name); }
          }
          for (const name of names) {
            const queue = m.queues.get(name);
            if (queue) { processQueue(m, queue, at); removeIfEmpty(m, name); }
          }
        }
      },
    };
    // @END lock-hub
    return lockHubBox.hub;
  });
  // this global's side: its client id (Gecko's ClientInfo id), and its link to the hub: how its
  // messages reach the hub (a worker's sender is set in its section below) and what answers it
  // (`fromHub`, set by the piece "locks": a global that never made its LockManager has nothing to answer)
  let lockClientId = null;
  const lockClient = () => lockClientId || (lockClientId = crypto.randomUUID());
  const lockLink = { __proto__: null, toHub: null, fromHub: null, manager: null, takeQuery: null };
  const locksFromHub = msg => { if (lockLink.fromHub !== null) lockLink.fromHub(msg); };
  // (task 30f05) a query's answer settles its promise in a task of its own, a settle task, which a
  // persistent checkpoint saves; the query's entry is taken out of the table when it is queued
  const lockDelivery = (m, at) => {
    const resolve = "snapshot" in m && lockLink.takeQuery !== null ? lockLink.takeQuery(m.snapshot) : undefined;
    global.__mrt.queueAt(resolve ? settleTask(resolve, { held: m.held, pending: m.pending }) : () => locksFromHub(m), at);
  };
  lockLink.toHub = msg => {
    const client = { id: lockClient(), deliver: lockDelivery };
    promiseResolve().then(() => lockHub.handle(msg, client, clockNow()));
  };
  const locksToHub = msg => lockLink.toHub(msg);
  // Lock, LockManager and the global's LockManager, made on first use (task c395e): the maker is the
  // piece "locks"; navigator.locks makes them too. [SecureContext]: neither interface nor
  // navigator.locks elsewhere.
  const makeLocks = !global.isSecureContext ? () => {} : lazyGlobals(["Lock", "LockManager"], () => {
    // @PIECE locks
    const lockRequests = new Map();
    const lockQueries = new Map();
    let lockNextId = 1;
    // LockRequestChild::RecvResolve, Recv__delete__, and a query's answer
    lockLink.takeQuery = id => {
      const resolve = lockQueries.get(id);
      lockQueries.delete(id);
      return resolve;
    };
    lockLink.fromHub = msg => {
      if ("snapshot" in msg) {
        const resolve = lockQueries.get(msg.snapshot);
        lockQueries.delete(msg.snapshot);
        if (resolve) resolve({ held: msg.held, pending: msg.pending });
        return;
      }
      if ("aborted" in msg) {
        const req = lockRequests.get(msg.aborted);
        if (!req) return;
        lockRequests.delete(msg.aborted);
        req.dead = true;
        req.reject(new DOMException("The lock request is aborted", "AbortError"));
        return;
      }
      const req = lockRequests.get(msg.grant);
      if (!req) return;
      req.unfollow();
      let settle;
      if (msg.available) {
        // the lock's waiting promise: when it settles the lock is released and the request's promise
        // takes its value (Lock::ResolvedCallback, RejectedCallback)
        const lock = objectCreate(Lock.prototype);
        lockData.set(lock, { name: req.name, mode: msg.mode });
        let resolveW, rejectW;
        const waiting = new Promise((res, rej) => { resolveW = res; rejectW = rej; });
        const release = () => {
          lockRequests.delete(req.id);
          if (!req.dead) locksToHub({ op: "release", id: req.id, name: req.name, origin: global.origin });
        };
        waiting.then(v => { release(); req.resolve(v); }, e => { release(); req.reject(e); });
        settle = [resolveW, rejectW];
        runLockCallback(req.callback, lock, settle);
      } else {
        // ifAvailable and not available: no lock, the request's promise settled by the callback
        lockRequests.delete(req.id);
        runLockCallback(req.callback, null, [req.resolve, req.reject]);
      }
    };
    // RunCallbackAndSettlePromise
    const runLockCallback = (callback, lock, [resolve, reject]) => {
      let result;
      try { result = global.__mrt.callPage(callback, undefined, [lock]); } catch (e) { reject(e); return; }
      resolve(result);
    };
    const lockData = new WeakMap();
    const illegalLockClass = name => ({ [name]: function () { throw new TypeError("Illegal constructor."); } })[name];
    const Lock = illegalLockClass("Lock");
    for (const member of ["name", "mode"]) {
      defineOwn(Lock.prototype, member, {
        get() {
          const d = this !== null && typeof this === "object" ? lockData.get(this) : undefined;
          if (!d) throw new TypeError(`'get ${member}' called on an object that does not implement interface Lock.`);
          return d[member];
        },
        configurable: true, enumerable: true,
      });
    }
    defineOwn(Lock.prototype, Symbol.toStringTag, { value: "Lock", configurable: true });
    const LockManager = illegalLockClass("LockManager");
    // a principal Gecko makes no lock manager actor for (an opaque origin): its methods throw
    const lockManagerWorks = () => global.origin !== "null";
    const lockError = (method, message, name) => new DOMException(`LockManager.${method}: ${message}`, name);
    // LockManager::Request, with the WebIDL overloads' argument conversion
    const lockRequest = function (args) {
      const fail = e => promiseReject(e);
      const n = args.length;
      if (n < 2) return fail(new TypeError(`LockManager.request: ${n} is not a valid argument count for any overload.`));
      let name, options = {}, callback;
      try {
        name = String(args[0]);
        if (n >= 3) {
          const o = args[1];
          if (o !== undefined && o !== null && typeof o !== "object" && typeof o !== "function") throw new TypeError("LockManager.request: Argument 2 can't be converted to a dictionary.");
          if (o !== undefined && o !== null) {
            // LockOptions' members, in WebIDL's (alphabetical) order
            const ifAvailable = o.ifAvailable, mode = o.mode, signal = o.signal, steal = o.steal;
            options.ifAvailable = !!ifAvailable;
            if (mode !== undefined) {
              const m = String(mode);
              if (m !== "shared" && m !== "exclusive") throw new TypeError(`LockManager.request: '${m}' (value of 'mode' member of LockOptions) is not a valid value for enumeration LockMode.`);
              options.mode = m;
            }
            if (signal !== undefined) {
              if (!isAbortSignal(signal)) throw new TypeError("LockManager.request: 'signal' member of LockOptions does not implement interface AbortSignal.");
              options.signal = signal;
            }
            options.steal = !!steal;
          }
        }
        callback = args[n >= 3 ? 2 : 1];
        const which = n >= 3 ? 3 : 2;
        if (callback === null || (typeof callback !== "object" && typeof callback !== "function")) throw new TypeError(`LockManager.request: Argument ${which} is not an object.`);
        if (typeof callback !== "function") throw new TypeError(`LockManager.request: Argument ${which} is not callable.`);
      } catch (e) {
        return fail(e);
      }
      const mode = options.mode || "exclusive";
      if (!lockManagerWorks()) return fail(lockError("request", "Web Locks API is not enabled for this kind of document", "NotSupportedError"));
      // ValidateRequestArguments
      if (name.length > 0 && name[0] === "-") return fail(lockError("request", "Names starting with `-` are reserved", "NotSupportedError"));
      if (options.steal) {
        if (options.ifAvailable) return fail(lockError("request", "`steal` and `ifAvailable` cannot be used together", "NotSupportedError"));
        if (mode !== "exclusive") return fail(lockError("request", "`steal` is only supported for exclusive lock requests", "NotSupportedError"));
      }
      if (options.signal) {
        if (options.steal) return fail(lockError("request", "`steal` and `signal` cannot be used together", "NotSupportedError"));
        if (options.ifAvailable) return fail(lockError("request", "`ifAvailable` and `signal` cannot be used together", "NotSupportedError"));
        if (abortNative.aborted(options.signal)) return fail(abortNative.reason(options.signal));
      }
      const id = lockNextId++;
      return new Promise((resolve, reject) => {
        const req = { id, name, callback, resolve, reject, dead: false, unfollow: () => {} };
        // LockRequestChild::RunAbortAlgorithm: a pending request aborted by its signal
        if (options.signal) {
          const signal = options.signal;
          req.unfollow = followAbort(signal, () => {
            lockRequests.delete(id);
            req.dead = true;
            reject(abortNative.reason(signal));
            locksToHub({ op: "abort", id, name, origin: global.origin });
          });
        }
        lockRequests.set(id, req);
        locksToHub({ op: "request", id, name, mode, ifAvailable: !!options.ifAvailable, steal: !!options.steal, origin: global.origin });
      });
    };
    for (const [key, desc] of objectEntries(objectGetOwnPropertyDescriptors({
      request(name, callback) { return lockRequest(arguments); },
      query() {
        if (!lockManagerWorks()) return promiseReject(lockError("query", "Web Locks API is not enabled for this kind of document", "NotSupportedError"));
        const id = lockNextId++;
        return new Promise(resolve => {
          lockQueries.set(id, resolve);
          locksToHub({ op: "query", id, origin: global.origin });
        });
      },
    }))) defineOwn(LockManager.prototype, key, { ...desc, enumerable: true });
    defineOwn(LockManager.prototype, Symbol.toStringTag, { value: "LockManager", configurable: true });
    lockLink.manager = brand(objectCreate(LockManager.prototype));
    define(global, "Lock", Lock);
    define(global, "LockManager", LockManager);
    // @END locks
  }, ["LockManager"]);
  if (global.isSecureContext && !isWorker) getter(navigator, "locks", () => { makeLocks(); return lockLink.manager; });
  if (!isWorker) global.__mrt.madeOnce["navigator.locks"] = [() => lockLink.manager, () => { makeLocks(); }];
  // ---- navigator.permissions (Gecko's dom/permission) and navigator.storage (dom/quota's StorageManager) ----
  //
  // What a permission's state is and what the origin's storage holds are Firefox's (its permission
  // manager, its quota manager, which holds the IndexedDB the runtime forwards), so the bridge asks
  // Firefox for them (the `permissions` request). The runtime does what Gecko does in the content
  // process before that: the WebIDL conversion of the descriptor (PermissionDescriptor's and, for
  // midi, MidiPermissionDescriptor's Init, so `name` is read twice there, then `sysex`), the brand
  // checks and argument errors, and the PermissionStatus object. An answer resolves after the time
  // Firefox took for it, as Gecko resolves after its round trip to the parent process.
  // Not built: `change` events (PermissionObserver; a permission does not change while a page is
  // measured), getDirectory (the origin private file system, GAPS B96).
  const illegalPermClass = name => ({ [name]: function () { throw new TypeError("Illegal constructor."); } })[name];
  const brandError = (member, iface) => new TypeError(`'${member}' called on an object that does not implement interface ${iface}.`);
  // a bridge answer, settled after Firefox's time for it. The bridge tab's clock counts whole
  // milliseconds, and most answers take under one; Gecko's answer comes back through several
  // MozPromise hops, after a 0 ms timeout the page set after the call, so at least 1 ms here.
  // The answer's task calls its call site's settler (permissionSettlers, by the site's name) with
  // the answer and what the page gave the call (a promise's resolving functions, its callbacks): a
  // persistent checkpoint saves the task as those (task 30f05) and makes it again through savedTask.
  const permissionSettlers = { __proto__: null };
  const permissionAnswerTask = (permissionSite, permissionAnswer, permissionArgs) => function deliverPermissionAnswer() {
    permissionSettlers[permissionSite](permissionAnswer, permissionArgs[0], permissionArgs[1], permissionArgs[2]);
  };
  const permissionsBridge = (args, site, pageArgs) => {
    let answer;
    try { answer = bridge("permissions", args); } catch (e) { answer = { error: { name: "UnknownError", message: String(e.message) } }; }
    global.__mrt.queueAt(permissionAnswerTask(site, answer, pageArgs), clockNow() + mathMax(answer.ms || 0, 1));
  };
  const permissionError = e => (e.name === "TypeError" ? new TypeError(e.message) : new DOMException(e.message, e.name));

  const permissionStatusData = new WeakMap();
  const PermissionStatus = illegalPermClass("PermissionStatus");
  objectSetPrototypeOf(PermissionStatus, EventTarget);
  objectSetPrototypeOf(PermissionStatus.prototype, EventTarget.prototype);
  for (const member of ["name", "state"]) {
    defineOwn(PermissionStatus.prototype, member, {
      get() {
        const d = this !== null && typeof this === "object" ? permissionStatusData.get(this) : undefined;
        if (!d) throw new TypeError(`'get ${member}' called on an object that does not implement interface PermissionStatus.`);
        return d[member];
      },
      configurable: true, enumerable: true,
    });
  }
  global.__mrt.defineEventHandlers(PermissionStatus.prototype, ["onchange"]);
  defineOwn(PermissionStatus.prototype, Symbol.toStringTag, { value: "PermissionStatus", configurable: true });

  const Permissions = illegalPermClass("Permissions");
  const isPermissions = new WeakSet();
  // Permissions::Query: the conversion's errors reject at once; the status resolves after Firefox's answer
  const permissionsQuery = function (self, args) {
    if (self === null || typeof self !== "object" || !isPermissions.has(self)) return promiseReject(brandError("query", "Permissions"));
    if (args.length < 1) return promiseReject(new TypeError("Permissions.query: At least 1 argument required, but only 0 passed"));
    const desc = args[0];
    if (desc === null || (typeof desc !== "object" && typeof desc !== "function")) return promiseReject(new TypeError("Permissions.query: Argument 1 is not an object."));
    let name, sysex;
    try {
      // PermissionDescriptor::Init: its one member, required
      const readName = () => {
        const v = desc.name;
        if (v === undefined) throw new TypeError("Missing required 'name' member of PermissionDescriptor.");
        return String(v);
      };
      name = readName();
      // MidiPermissionDescriptor::Init reads the descriptor again: the parent's member, then its own
      if (name === "midi") {
        name = readName();
        sysex = !!desc.sysex;
      }
    } catch (e) {
      return promiseReject(e);
    }
    return new Promise((resolve, reject) => {
      permissionsBridge({ call: "query", desc: name === "midi" ? { name, sysex } : { name } }, "query", [resolve, reject]);
    });
  };
  permissionSettlers.query = (answer, resolve, reject) => {
    if (answer.error) { reject(permissionError(answer.error)); return; }
    const status = brand(objectCreate(PermissionStatus.prototype));
    permissionStatusData.set(status, { name: answer.value.name, state: answer.value.state });
    resolve(status);
  };
  defineOwn(Permissions.prototype, "query", {
    value: { query(permission) { return permissionsQuery(this, arguments); } }.query, writable: true, configurable: true, enumerable: true,
  });
  defineOwn(Permissions.prototype, Symbol.toStringTag, { value: "Permissions", configurable: true });
  const permissions = objectCreate(Permissions.prototype);
  isPermissions.add(permissions);
  define(global, "Permissions", Permissions);
  define(global, "PermissionStatus", PermissionStatus);
  if (!isWorker) getter(navigator, "permissions", () => permissions);
  if (!isWorker) global.__mrt.madeOnce["navigator.permissions"] = [() => permissions, () => {}];

  // ---- navigator.geolocation (Gecko's dom/geolocation; task 09c9) ----
  //
  // Google Maps shows its "Show Your Location" button when navigator.geolocation exists. A request
  // (Geolocation::GetCurrentPosition, WatchPosition) is denied in an insecure context, as a task
  // (RequestDelayedTask Deny); else the bridge tab makes the same request (RequestIfPermitted: the
  // permission, a prompt, the location provider) and its answer comes back after Firefox's time: an
  // error's code, a position, or nothing while Firefox waits (a prompt nobody answers). The bridge's
  // Firefox under Marionette denies at once. A watch gets that first answer only; options' timeout
  // and maximumAge are Firefox's request's.
  if (!isWorker) {
    const Geolocation = illegalPermClass("Geolocation");
    const GeolocationPositionError = illegalPermClass("GeolocationPositionError");
    const GeolocationPosition = illegalPermClass("GeolocationPosition");
    const GeolocationCoordinates = illegalPermClass("GeolocationCoordinates");
    const GEO_CODES = { PERMISSION_DENIED: 1, POSITION_UNAVAILABLE: 2, TIMEOUT: 3 };
    const GEO_MESSAGES = { 1: "User denied geolocation prompt", 2: "Unknown error acquiring position", 3: "Position acquisition timed out" };
    for (const [k, v] of objectEntries(GEO_CODES)) {
      defineOwn(GeolocationPositionError, k, { value: v, enumerable: true });
      defineOwn(GeolocationPositionError.prototype, k, { value: v, enumerable: true });
    }
    // each object's data, read by its interface's getters (brand-checked)
    const geoData = new WeakMap();
    const geoGetters = (C, members, read) => {
      for (const member of members) {
        defineOwn(C.prototype, member, {
          get() {
            const d = geoData.get(this);
            if (!d || d.iface !== C) throw new TypeError(`'get ${member}' called on an object that does not implement interface ${C.name}.`);
            return read(d, member);
          },
          configurable: true, enumerable: true,
        });
      }
    };
    geoGetters(GeolocationPositionError, ["code", "message"], (d, m) => (m === "code" ? d.code : GEO_MESSAGES[d.code]));
    geoGetters(GeolocationPosition, ["coords", "timestamp"], (d, m) => d[m]);
    geoGetters(GeolocationCoordinates, ["latitude", "longitude", "altitude", "accuracy", "altitudeAccuracy", "heading", "speed"], (d, m) => d.values[m] ?? null);
    for (const C of [Geolocation, GeolocationPositionError, GeolocationPosition, GeolocationCoordinates]) {
      defineOwn(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
      define(global, C.name, C);
    }
    const make = (C, data) => {
      const o = objectCreate(C.prototype);
      geoData.set(o, objectAssign({ iface: C }, data));
      return o;
    };
    const geolocation = make(Geolocation, {});
    let lastWatchId = 1;
    // a watch whose first answer has not come yet, by its id: {id, live}, live false once clearWatch
    // cleared it; the entry goes when its answer's task runs (task 30f05: the restored task puts it back)
    const geoWatches = new Map();
    // the PositionCallback and PositionErrorCallback conversions, then the request
    const geoRequest = (member, args, watchId) => {
      if (args.length < 1) throw new TypeError(`Geolocation.${member}: At least 1 argument required, but only 0 passed`);
      const onSuccess = args[0], onError = args[1];
      if (typeof onSuccess !== "function") throw new TypeError(`Geolocation.${member}: Argument 1 is not callable.`);
      if (onError !== undefined && onError !== null && typeof onError !== "function")
        throw new TypeError(`Geolocation.${member}: Argument 2 is not ${typeof onError === "object" ? "callable" : "an object"}.`);
      const watch = watchId ? { id: watchId, live: true } : null;
      if (watch) geoWatches.set(watchId, watch);
      if (!global.isSecureContext) {
        global.__mrt.queueTask(permissionAnswerTask("geolocation", { value: { code: GEO_CODES.PERMISSION_DENIED } }, [onSuccess, onError, watch]));
        return;
      }
      permissionsBridge({ call: "geolocation" }, "geolocation", [onSuccess, onError, watch]);
    };
    // a request's answer: a position or an error's code, unless its watch was cleared meanwhile
    permissionSettlers.geolocation = (r, onSuccess, onError, watch) => {
      if (watch) {
        if (geoWatches.get(watch.id) === watch) geoWatches.delete(watch.id);
        if (!watch.live) return;
      }
      const value = r.error ? { code: GEO_CODES.POSITION_UNAVAILABLE } : r.pending ? null : r.value;
      if (value === null) return;
      if (value.position) {
        const p = value.position;
        global.__mrt.callPage(onSuccess, undefined, [make(GeolocationPosition, { timestamp: p.timestamp, coords: make(GeolocationCoordinates, { values: p.coords }) })]);
      } else if (typeof onError === "function") global.__mrt.callPage(onError, undefined, [make(GeolocationPositionError, { code: value.code })]);
    };
    // (task 30f05) a restored answer's watch, put back while its task waits
    global.__mrt.restoreGeoWatch = watch => { geoWatches.set(watch.id, watch); };
    const geoMembers = {
      getCurrentPosition(successCallback, errorCallback = null, options = {}) {
        if (geoData.get(this) !== geoData.get(geolocation)) throw brandError("getCurrentPosition", "Geolocation");
        geoRequest("getCurrentPosition", arguments, 0);
      },
      watchPosition(successCallback, errorCallback = null, options = {}) {
        if (geoData.get(this) !== geoData.get(geolocation)) throw brandError("watchPosition", "Geolocation");
        const watchId = lastWatchId;
        geoRequest("watchPosition", arguments, watchId);
        lastWatchId++;
        return watchId;
      },
      clearWatch(watchId) {
        if (geoData.get(this) !== geoData.get(geolocation)) throw brandError("clearWatch", "Geolocation");
        if (arguments.length < 1) throw new TypeError("Geolocation.clearWatch: At least 1 argument required, but only 0 passed");
        const id = Number(watchId) | 0;
        const watch = geoWatches.get(id);
        if (watch) { watch.live = false; geoWatches.delete(id); }
      },
    };
    for (const [name, fn] of objectEntries(geoMembers)) {
      defineOwn(Geolocation.prototype, name, { value: fn, writable: true, configurable: true, enumerable: true });
    }
    getter(navigator, "geolocation", () => geolocation);
  }

  // StorageManager: [SecureContext]; persist() is [Exposed=Window]
  const StorageManager = illegalPermClass("StorageManager");
  const isStorageManager = new WeakSet();
  const storageCall = (self, call) => new Promise((resolve, reject) => {
    if (self === null || typeof self !== "object" || !isStorageManager.has(self)) { reject(brandError(call, "StorageManager")); return; }
    permissionsBridge({ call }, "storage", [call, resolve, reject]);
  });
  permissionSettlers.storage = (answer, call, resolve, reject) => {
    if (answer.error) reject(permissionError(answer.error));
    // StorageEstimate's members in WebIDL's (alphabetical) order
    else resolve(call === "estimate" ? { quota: answer.value.quota, usage: answer.value.usage } : answer.value);
  };
  permissionSettlers.persist = (answer, resolve, reject) => {
    if (answer.error) reject(permissionError(answer.error));
    else if (!answer.pending) resolve(answer.value);
  };
  const storageMembers = {
    persisted() { return storageCall(this, "persisted"); },
    // PersistentStoragePermissionRequest: with the persistent-storage permission allowed for the
    // origin itself (the front end's exact check, not query()'s parent domains) Gecko persists the
    // origin, denied it answers false, otherwise it asks the user (a doorhanger) and the promise
    // waits for the answer (`pending`), which in a page nobody looks at never comes
    persist() {
      if (this === null || typeof this !== "object" || !isStorageManager.has(this)) return promiseReject(brandError("persist", "StorageManager"));
      return new Promise((resolve, reject) => {
        permissionsBridge({ call: "persist" }, "persist", [resolve, reject]);
      });
    },
    estimate() { return storageCall(this, "estimate"); },
  };
  for (const key of isWorker ? ["persisted", "estimate"] : ["persisted", "persist", "estimate"]) {
    defineOwn(StorageManager.prototype, key, { value: storageMembers[key], writable: true, configurable: true, enumerable: true });
  }
  defineOwn(StorageManager.prototype, Symbol.toStringTag, { value: "StorageManager", configurable: true });
  const storageManager = objectCreate(StorageManager.prototype);
  isStorageManager.add(storageManager);
  if (global.isSecureContext) {
    define(global, "StorageManager", StorageManager);
    if (!isWorker) getter(navigator, "storage", () => storageManager);
    if (!isWorker) global.__mrt.madeOnce["navigator.storage"] = [() => storageManager, () => {}];
  }
  // ---- Notification (Gecko's dom/notification), windows and workers ----
  //
  // The permission is Firefox's (its permission manager, for the page's principal), asked through
  // the bridge's `permissions` request on the first read and kept: it does not change while a page
  // is measured, except by requestPermission, whose answer replaces it. requestPermission is
  // Firefox's own call in the bridge tab, which has no user activation, so Firefox's front-end
  // cancels it and it resolves with the permission as it was (normally "default"); it resolves
  // after Firefox's time, at least 1 ms, as navigator.permissions does. The constructor converts
  // NotificationOptions as Gecko's binding does (members in name order) and ValidateAndCreate's
  // steps; Gecko then asks the parent process to show it, which refuses when the permission is
  // not granted, and the notification gets `error` after that round trip.
  // Not built: showing one with the permission granted (GAPS B101); `show`, `click` and `close`
  // never fire.
  // Notification is a piece (task 4c904), made when the page first names it
  lazyGlobals(["Notification"], () => {
  // @PIECE notification
    const notificationData = new WeakMap();
    const actionsMax = 2; // NotificationUtils.h kMaxActions
    let permission = null;
    const notificationPermission = () => {
      if (permission === null) {
        let answer;
        try { answer = bridge("permissions", { call: "notification" }); } catch (e) { answer = { value: "denied" }; }
        permission = answer.error ? "denied" : answer.value;
      }
      return permission;
    };
    const notificationBase = () => (isWorker ? String(global.location.href) : document.baseURI);
    // Notification::ResolveURL: an empty or unparsable URL is no URL
    const resolveNotificationURL = s => {
      if (s === "") return "";
      try { return new URL(s, notificationBase()).href; } catch (e) { return ""; }
    };
    const ctorError = msg => new TypeError(`Notification constructor: ${msg}`);
    // DOMString: ToString, which refuses a symbol
    const domString = v => `${v}`;
    // UTF8String: a DOMString whose lone surrogates become U+FFFD
    const utf8String = v => domString(v).replace(/[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/g, "�");
    const sequenceOf = (v, what, each) => {
      if (v === null || (typeof v !== "object" && typeof v !== "function")) throw ctorError(`${what} can't be converted to a sequence.`);
      const iter = v[Symbol.iterator];
      if (typeof iter !== "function") throw ctorError(`${what} can't be converted to a sequence.`);
      const out = [];
      for (const x of { [Symbol.iterator]: () => iter.call(v) }) out.push(each(x));
      return out;
    };
    const toUint32 = v => Number(v) >>> 0;
    // NotificationAction::Init: action, title (release Firefox's navigate pref is off, so no navigate)
    const notificationAction = v => {
      if (v !== undefined && v !== null && typeof v !== "object" && typeof v !== "function") throw ctorError("Element of 'actions' member of NotificationOptions can't be converted to a dictionary.");
      const o = v ?? {};
      const action = o.action;
      if (action === undefined) throw ctorError("Missing required 'action' member of NotificationAction.");
      const out = { action: domString(action) };
      const title = o.title;
      if (title === undefined) throw ctorError("Missing required 'title' member of NotificationAction.");
      out.title = domString(title);
      return out;
    };
    // NotificationOptions::Init: the members in name order, each read once (navigate's pref is off)
    const notificationOptions = v => {
      if (v !== undefined && v !== null && typeof v !== "object" && typeof v !== "function") throw ctorError("Argument 2 can't be converted to a dictionary.");
      const o = v ?? {};
      const read = name => (v === undefined || v === null ? undefined : o[name]);
      const r = {};
      let x;
      x = read("actions"); r.actions = x === undefined ? [] : sequenceOf(x, "'actions' member of NotificationOptions", notificationAction);
      x = read("badge"); if (x !== undefined) r.badge = utf8String(x);
      x = read("body"); r.body = x === undefined ? "" : domString(x);
      x = read("data"); r.data = x === undefined ? null : x;
      x = read("dir"); r.dir = x === undefined ? "auto" : domString(x);
      if (!["auto", "ltr", "rtl"].includes(r.dir)) throw ctorError(`'${r.dir}' (value of 'dir' member of NotificationOptions) is not a valid value for enumeration NotificationDirection.`);
      x = read("icon"); r.icon = x === undefined ? "" : utf8String(x);
      x = read("image"); if (x !== undefined) r.image = utf8String(x);
      x = read("lang"); r.lang = x === undefined ? "" : domString(x);
      x = read("renotify"); r.renotify = !!x;
      x = read("requireInteraction"); r.requireInteraction = !!x;
      x = read("silent"); r.silent = !!x;
      x = read("tag"); r.tag = x === undefined ? "" : domString(x);
      x = read("timestamp"); if (x !== undefined) r.timestamp = Number(x);
      x = read("vibrate");
      // (unsigned long or sequence<unsigned long>): an object is the sequence only if it is iterable
      if (x !== undefined) r.vibrate = x !== null && (typeof x === "object" || typeof x === "function") && x[Symbol.iterator] !== undefined
        ? sequenceOf(x, "'vibrate' member of NotificationOptions", toUint32) : toUint32(x);
      return r;
    };
    // (length 1: the options are optional)
    const Notification = function Notification(title) {
      if (new.target === undefined) throw new TypeError("Notification constructor: 'new' is required");
      if (arguments.length < 1) throw ctorError("At least 1 argument required, but only 0 passed");
      const t = domString(title);
      const o = notificationOptions(arguments[1]);
      // ValidateAndCreate: the data serialized first (a DataCloneError leaves no object), the URLs
      // resolved against the global's base, at most kMaxActions actions (vibrate's pref is off)
      let data = null;
      if (o.data !== null) {
        // nsStructuredCloneContainer's failure, not the clone's own message
        try { data = structuredClone(o.data); } catch (e) {
          throw e && e.name === "DataCloneError" ? new DOMException("The object could not be cloned.", "DataCloneError") : e;
        }
      }
      const actions = o.actions.slice(0, actionsMax);
      const self = reflectConstruct(EventTarget, [], new.target);
      notificationData.set(self, {
        title: t, dir: o.dir, lang: o.lang, body: o.body, tag: o.tag, icon: resolveNotificationURL(o.icon),
        requireInteraction: o.requireInteraction, silent: o.silent, data, actions, actionsArray: null,
      });
      // LoadImageAndShow, then the parent's RecvShow: refused unless the permission is granted
      let answer;
      try { answer = bridge("permissions", { call: "notification" }); } catch (e) { answer = { value: "denied", ms: 0 }; }
      if (!answer.error) permission = answer.value;
      if (permission !== "granted") global.__mrt.queueAt(eventTask(self, "error", null, "Event"), clockNow() + mathMax(answer.ms || 0, 1));
      return self;
    };
    objectSetPrototypeOf(Notification, EventTarget);
    objectSetPrototypeOf(Notification.prototype, EventTarget.prototype);
    defineOwn(Notification, "prototype", { writable: false, enumerable: false, configurable: false });
    const notificationOf = (self, member) => {
      const d = self !== null && typeof self === "object" ? notificationData.get(self) : undefined;
      if (!d) throw new TypeError(`'${member}' called on an object that does not implement interface Notification.`);
      return d;
    };
    // the statics: requestPermission only on the main thread (RequestPermissionEnabledForScope)
    if (!isWorker) {
      defineOwn(Notification, "requestPermission", {
        value: { requestPermission() {
          // the optional callback's conversion, its error a rejection (the method returns a Promise)
          const callback = arguments[0];
          if (callback !== undefined && typeof callback !== "function") {
            const what = callback !== null && typeof callback === "object" ? "is not callable" : "is not an object";
            return promiseReject(new TypeError(`Notification.requestPermission: Argument 1 ${what}.`));
          }
          return new Promise(resolve => {
            permissionsBridge({ call: "requestNotification" }, "requestNotification", [callback, resolve]);
          });
        } }.requestPermission,
        writable: true, enumerable: true, configurable: true,
      });
    }
    // (task 30f05) requestPermission's answer: the permission replaced, the callback, then the promise
    permissionSettlers.requestNotification = (answer, callback, resolve) => {
      if (answer.pending) return;
      const value = answer.error ? notificationPermission() : (permission = answer.value);
      if (callback !== undefined) {
        // the callback's exception is reported (CallbackObject's eReportExceptions), the promise resolves
        try { global.__mrt.callPage(callback, undefined, [value]); } catch (e) { global.__mrt.queueTask(() => { throw e; }); }
      }
      resolve(value);
    };
    defineOwn(Notification, "permission", {
      get: objectGetOwnPropertyDescriptor({ get permission() { return notificationPermission(); } }, "permission").get,
      enumerable: true, configurable: true,
    });
    defineOwn(Notification, "maxActions", {
      get: objectGetOwnPropertyDescriptor({ get maxActions() { return actionsMax; } }, "maxActions").get,
      enumerable: true, configurable: true,
    });
    // the prototype: close(), then the attributes in WebIDL order
    defineOwn(Notification.prototype, "close", {
      value: { close() { notificationOf(this, "close"); } }.close, writable: true, enumerable: true, configurable: true,
    });
    // the event handlers: prelude.js's, behind Gecko's names and brand checks
    const handlers = {};
    global.__mrt.defineEventHandlers(handlers, ["onclick", "onshow", "onerror", "onclose"]);
    for (const name of ["onclick", "onshow", "onerror", "onclose"]) {
      const inner = objectGetOwnPropertyDescriptor(handlers, name);
      const accessors = {
        get [name]() { notificationOf(this, `get ${name}`); return inner.get.call(this); },
        set [name](value) { notificationOf(this, `set ${name}`); inner.set.call(this, value); },
      };
      const d = objectGetOwnPropertyDescriptor(accessors, name);
      defineOwn(Notification.prototype, name, { get: d.get, set: d.set, enumerable: true, configurable: true });
    }
    for (const member of ["title", "dir", "lang", "body", "tag", "icon", "requireInteraction", "silent", "data", "actions"]) {
      const get = {
        get [member]() {
          const d = notificationOf(this, `get ${member}`);
          if (member !== "actions") return d[member];
          // [Frozen, Cached]: one frozen array, of plain dictionaries
          if (d.actionsArray === null) d.actionsArray = objectFreeze(d.actions.map(a => ({ ...a })));
          return d.actionsArray;
        },
      };
      defineOwn(Notification.prototype, member, { get: objectGetOwnPropertyDescriptor(get, member).get, enumerable: true, configurable: true });
    }
    defineOwn(Notification.prototype, Symbol.toStringTag, { value: "Notification", configurable: true });
    define(global, "Notification", Notification);
  // @END notification
  });
  // ---- Blob and File (dom/file), their bytes kept in the runtime (GAPS B69) ----
  //
  // As Gecko's: a Blob is a handle on a BlobImpl, which holds the bytes. The constructor builds a
  // MultipartBlobImpl through BlobSet: a buffer's bytes or a string's (as UTF-8) become a
  // MemoryBlobImpl, and a Blob part adds its impl's own sub-impls, so nesting stays flat. A slice
  // shares the bytes it covers. Reads resolve two tasks after the call, as BodyConsumer's do: a 0 ms
  // timer the page sets after the call runs first.
  class MemoryBlobImpl {
    constructor(bytes, contentType) { this.bytes = bytes; this.contentType = contentType; }
    get size() { return this.bytes.length; }
    get isFile() { return false; }
    getSubBlobImpls() { return null; }
    createSlice(start, length, contentType) { return new MemoryBlobImpl(this.bytes.subarray(start, start + length), contentType); }
    copyTo(out, at) { out.set(this.bytes, at); }
  }
  // `name` is a File's; a Blob's is undefined. Dates are in microseconds, as BaseBlobImpl's.
  class MultipartBlobImpl {
    constructor(blobImpls, contentType, name) {
      this.blobImpls = blobImpls;
      this.contentType = contentType;
      this.isFile = name !== undefined;
      this.name = name;
      this.setLengthAndModifiedDate();
    }
    // a File's date is the latest of its parts that are files, else now (JS_Now, at Firefox's 1 ms
    // timer precision); the unit mix-up when a part sets it is Gecko's
    setLengthAndModifiedDate() {
      let totalLength = 0, lastModified = 0, lastModifiedSet = false;
      for (const blob of this.blobImpls) {
        totalLength += blob.size;
        if (blob.isFile) {
          const partLastModified = blob.getLastModified();
          if (lastModified < partLastModified) { lastModified = partLastModified * 1000; lastModifiedSet = true; }
        }
      }
      this.size = totalLength;
      if (this.isFile) this.lastModificationDate = lastModifiedSet ? lastModified : Date.now() * 1000;
    }
    getLastModified() { return mathTrunc(this.lastModificationDate / 1000); }
    setLastModified(ms) { this.lastModificationDate = ms * 1000; }
    getSubBlobImpls() { return this.blobImpls; }
    createSlice(aStart, aLength, contentType) {
      const blobImpls = [];
      let length = aLength, skipStart = aStart, i;
      // prune the list of blobs if we can
      for (i = 0; length && skipStart && i < this.blobImpls.length; i++) {
        const blobImpl = this.blobImpls[i], l = blobImpl.size;
        if (skipStart < l) {
          const upperBound = mathMin(l - skipStart, length);
          const firstBlobImpl = blobImpl.createSlice(skipStart, upperBound, contentType);
          // avoid wrapping a single blob inside a MultipartBlobImpl
          if (length === upperBound) return firstBlobImpl;
          blobImpls.push(firstBlobImpl);
          length -= upperBound;
          i++;
          break;
        }
        skipStart -= l;
      }
      // now append enough blobs until we're done
      for (; length && i < this.blobImpls.length; i++) {
        const blobImpl = this.blobImpls[i], l = blobImpl.size;
        blobImpls.push(length < l ? blobImpl.createSlice(0, length, contentType) : blobImpl);
        length -= mathMin(l, length);
      }
      return new MultipartBlobImpl(blobImpls, contentType);
    }
    copyTo(out, at) { for (const b of this.blobImpls) { b.copyTo(out, at); at += b.size; } }
  }
  // BlobSet::AppendBlobImpl: a multipart impl adds its parts
  const appendBlobImpl = (list, impl) => {
    const subBlobs = impl.getSubBlobImpls();
    if (subBlobs) for (const sub of subBlobs) appendBlobImpl(list, sub);
    else list.push(impl);
  };
  // the impl's bytes, a fresh copy
  const readBlobImpl = impl => {
    const out = new Uint8Array(impl.size);
    impl.copyTo(out, 0);
    return out;
  };
  // Blob::MakeValidBlobType: lower case, or empty when a character is outside printable ASCII
  const makeValidBlobType = type => (/^[\x20-\x7e]*$/.test(type) ? type.replace(/[A-Z]+/g, c => c.toLowerCase()) : "");
  // WebIDL's conversions, with Gecko's messages
  const toSequence = (v, what) => {
    if ((typeof v !== "object" && typeof v !== "function") || v === null || typeof v[Symbol.iterator] !== "function")
      throw new TypeError(`${what} can't be converted to a sequence.`);
    return arrayFrom(v);
  };
  const toDictionary = (v, what) => {
    if (v === undefined || v === null) return {};
    if (typeof v !== "object" && typeof v !== "function") throw new TypeError(`${what} can't be converted to a dictionary.`);
    return v;
  };
  // (lone surrogates to U+FFFD, as WebIDL's USVString; a leading U+FEFF stays. Not through
  // TextEncoder, whose first use makes prelude.js's lazy group, runtime state a checkpoint refuses)
  const toUSVString = v => `${v}`.toWellFormed();
  // long long, and [Clamp] long long (rounded half to even)
  const toLongLong = v => { const n = Number(v); return numberIsFinite(n) ? Number(BigInt.asIntN(64, BigInt(mathTrunc(n)))) : 0; };
  const toClampedLongLong = v => {
    const n = Number(v);
    if (numberIsNaN(n)) return 0;
    const c = mathMin(mathMax(n, -(2 ** 63)), 2 ** 63 - 1), f = mathFloor(c), d = c - f;
    return d > 0.5 || (d === 0.5 && f % 2 !== 0) ? f + 1 : f;
  };
  // BlobPropertyBag's members, in Gecko's order (endings, type)
  const blobPropertyBag = (bag, iface) => {
    let native = false, type = "";
    const endingsValue = bag.endings;
    if (endingsValue !== undefined) {
      const endings = `${endingsValue}`;
      if (endings !== "transparent" && endings !== "native")
        throw new TypeError(`${iface} constructor: '${endings}' (value of 'endings' member of BlobPropertyBag) is not a valid value for enumeration EndingType.`);
      native = endings === "native";
    }
    const typeValue = bag.type;
    if (typeValue !== undefined) type = `${typeValue}`;
    return { native, type: makeValidBlobType(type) };
  };
  let blobImplOf, createBlob;
  // (the pieces' way to it, set below)
  const newBlob = impl => createBlob(impl);
  // MultipartBlobImpl::InitializeBlob over BlobSet
  const blobImplsOf = (parts, nativeEOL) => {
    const list = [];
    for (const data of parts) {
      const impl = blobImplOf(data);
      if (impl) { appendBlobImpl(list, impl); continue; }
      const bytes = bytesOf(data, "Blob constructor: Element of argument 1");
      if (bytes) { if (bytes.length) list.push(new MemoryBlobImpl(bytes, "")); continue; }
      // BlobSet::AppendUTF8String: native line endings are "\n" here, as on Linux
      let str = toUSVString(data);
      if (nativeEOL && str.includes("\r")) str = str.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
      list.push(new MemoryBlobImpl(new TextEncoder().encode(str), ""));
    }
    return list;
  };
  // a promise-returning operation: a wrong `this` rejects, as WebIDL's
  // BodyConsumer: the input stream is read on another task (hop 0), the promise settled on the next
  // (hop 1). (task 3c5e4: a maker whose scope capture.js savedTask knows, kind "blobRead"; the Blob's
  // bytes do not change, so reading them at the end reads what the call saw)
  const blobReaders = { text: b => new TextDecoder().decode(b), arrayBuffer: b => b.buffer, bytes: b => b };
  const blobReadTask = (blobReadBlob, blobReadMember, blobReadResolve, blobReadHop) => () => {
    if (blobReadHop === 0) global.__mrt.queueTask(blobReadTask(blobReadBlob, blobReadMember, blobReadResolve, 1));
    else blobReadResolve(blobReaders[blobReadMember](readBlobImpl(blobImplOf(blobReadBlob))));
  };
  const blobRead = (self, member) => {
    try { blobImplOf(self, member); } catch (e) { return promiseReject(e); }
    return new Promise(resolve => global.__mrt.queueTask(blobReadTask(self, member, resolve, 0)));
  };
  class BlobInterface {
    #impl;
    static {
      // the impl of a Blob, or null; with `member`, a brand check that throws as Gecko's
      blobImplOf = (v, member, iface = "Blob") => {
        if ((typeof v === "object" || typeof v === "function") && v !== null && #impl in v) return v.#impl;
        if (member) throw new TypeError(`'${member}' called on an object that does not implement interface ${iface}.`);
        return null;
      };
      // Blob::Create: a File when the impl is a file's
      createBlob = impl => {
        const proto = impl.isFile ? File.prototype : Blob.prototype;
        return reflectConstruct(BlobInterface, [blobToken, impl], proto.constructor);
      };
    }
    constructor(parts, options) {
      if (parts === blobToken) { this.#impl = options; return; }
      let blobParts = [];
      if (parts !== undefined) blobParts = toSequence(parts, "Blob constructor: Argument 1");
      const { native, type } = blobPropertyBag(toDictionary(options, "Blob constructor: Argument 2"), "Blob");
      this.#impl = new MultipartBlobImpl(blobImplsOf(blobParts, native), type);
    }
    get size() { return blobImplOf(this, "get size").size; }
    get type() { return blobImplOf(this, "get type").contentType; }
    // BlobImpl::Slice: ParseSize clamps start and end into the size; the type is made valid
    slice(start, end, contentType) {
      const impl = blobImplOf(this, "slice"), size = impl.size;
      const parse = (v, d) => {
        if (v === undefined) return d;
        const n = toClampedLongLong(v);
        return n < -size ? 0 : n < 0 ? n + size : n > size ? size : n;
      };
      let s = parse(start, 0), e = parse(end, size);
      if (s >= e) s = e = 0;
      const type = makeValidBlobType(contentType === undefined ? "" : `${contentType}`);
      return createBlob(impl.createSlice(s, e - s, type));
    }
    stream() {
      const bytes = readBlobImpl(blobImplOf(this, "stream"));
      return global.__mrt.bytesStream(bytes);
    }
    text() { return blobRead(this, "text"); }
    arrayBuffer() { return blobRead(this, "arrayBuffer"); }
    bytes() { return blobRead(this, "bytes"); }
  }
  // the token that makes a Blob over an impl (Blob::Create) instead of from parts
  const blobToken = {};
  class FileInterface extends BlobInterface {
    constructor(fileBits, fileName, options) {
      if (fileBits === blobToken) { super(blobToken, fileName); return; }
      const parts = toSequence(fileBits, "File constructor: Argument 1");
      const name = toUSVString(fileName);
      const bag = toDictionary(options, "File constructor: Argument 3");
      const { native, type } = blobPropertyBag(bag, "File");
      const lastModifiedValue = bag.lastModified;
      const lastModified = lastModifiedValue === undefined ? undefined : toLongLong(lastModifiedValue);
      // File::Constructor
      const impl = new MultipartBlobImpl(blobImplsOf(parts, native), type, name);
      if (lastModified !== undefined) impl.setLastModified(lastModified);
      super(blobToken, impl);
    }
    get name() { return fileImpl(this, "get name").name; }
    get lastModified() { return fileImpl(this, "get lastModified").getLastModified(); }
    get webkitRelativePath() { fileImpl(this, "get webkitRelativePath"); return ""; }
  }
  const fileImpl = (v, member) => {
    const impl = blobImplOf(v, member, "File");
    if (!impl.isFile) throw new TypeError(`'${member}' called on an object that does not implement interface File.`);
    return impl;
  };
  // Blob::ToFile(name): a File over the Blob's impl
  const blobToFile = (blob, name) => {
    const impl = blobImplOf(blob);
    return createBlob(new MultipartBlobImpl([impl], impl.contentType, name));
  };
  // the interface objects: functions, so that their length is WebIDL's and a call without `new`
  // throws Gecko's TypeError; their prototypes are the classes'
  const blobInterface = (name, Impl, length, parent) => {
    const F = { [name]: function () {
      if (!new.target) throw new TypeError(`${name} constructor: 'new' is required`);
      if (name === "File" && arguments.length < 2) throw new TypeError(`File constructor: At least 2 arguments required, but only ${arguments.length} passed`);
      return reflectConstruct(Impl, arguments, new.target);
    } }[name];
    defineOwn(F, "length", { value: length });
    defineOwn(F, "name", { value: name, configurable: true });   // (before "prototype": Web IDL's key order)
    if (parent) objectSetPrototypeOf(F, parent);
    defineOwn(F, "prototype", { value: Impl.prototype, writable: false });
    defineOwn(Impl.prototype, "constructor", { value: F, writable: true, configurable: true });
    defineOwn(Impl.prototype, Symbol.toStringTag, { value: name, configurable: true });
    // WebIDL members are enumerable
    for (const k of objectGetOwnPropertyNames(Impl.prototype)) {
      if (k !== "constructor") defineOwn(Impl.prototype, k, { enumerable: true });
    }
    return F;
  };
  const Blob = blobInterface("Blob", BlobInterface, 0);
  const File = blobInterface("File", FileInterface, 2, Blob);
  // FormData's entry values: a Blob becomes a File, "blob" when it has no name (FormData::
  // GetOrCreateFileCalledBlob); anything else a USVString
  const formDataValue = (value, filename) => {
    const impl = blobImplOf(value);
    if (!impl) return toUSVString(value);
    if (filename !== undefined) return blobToFile(value, toUSVString(filename));
    return impl.isFile ? value : blobToFile(value, "blob");
  };
  class FormData {
    constructor() { brand(this, FormData); this._list = []; }
    append(k, v, filename) { this._list.push([toUSVString(k), formDataValue(v, filename)]); }
    set(k, v, filename) { this.delete(k); this.append(k, v, filename); }
    get(k) { const e = this._list.find(p => p[0] === k); return e ? e[1] : null; } getAll(k) { return this._list.filter(p => p[0] === k).map(p => p[1]); }
    has(k) { return this._list.some(p => p[0] === k); } delete(k) { this._list = this._list.filter(p => p[0] !== k); }
    entries() { return this._list[Symbol.iterator](); } [Symbol.iterator]() { return this.entries(); }
    toString() { return new URLSearchParams(this._list.map(([k, v]) => [k, String(v)])).toString(); }
  }
  define(global, "Blob", Blob);
  define(global, "File", File);
  // A persistent checkpoint's Blobs and Files (task e39c6, src/checkpoint): what one holds, for the
  // writer ([bytes, type, a File's name or undefined, its lastModified]; null for anything that is no
  // Blob), and a new one over saved bytes, for the loader. Run no page code.
  global.__mrt.blobState = v => {
    const impl = blobImplOf(v);
    if (!impl) return null;
    return [readBlobImpl(impl), impl.contentType, impl.isFile ? impl.name : undefined, impl.isFile ? impl.getLastModified() : 0];
  };
  // A persistent checkpoint's Requests (task b7da4, src/checkpoint): the internal request one holds,
  // for the writer (null for anything that is no Request); a new Request, for the loader, which then
  // gives it its saved internal request. Run no page code.
  global.__mrt.requestState = requestStateOf;
  global.__mrt.makeRequest = () => new Request("about:blank");
  global.__mrt.setRequestState = (r, st) => {
    if (requestStateOf(r) === null || st === null || typeof st !== "object") throw new TypeError("not a Request");
    setRequestState(r, st);
  };
  global.__mrt.makeBlob = (bytes, type, name, lastModified) => {
    const memory = new MemoryBlobImpl(bytes, type);
    if (name === undefined) return createBlob(memory);
    const impl = new MultipartBlobImpl(bytes.length ? [memory] : [], type, name);
    impl.setLastModified(lastModified);
    return createBlob(impl);
  };
  pairIterable(FormData, "FormData", o => o._list);
  define(global, "FormData", FormData);

  // ---- FileReader and FileReaderSync (Gecko's dom/file/FileReader.cpp, FileReaderSync.cpp) ----
  //
  // A Blob's bytes are in this thread's heap, so a read takes Gecko's steps as tasks without a stream:
  // the read call makes the reader LOADING; a task dispatches loadstart (InitialAsyncWait); a task
  // reads every byte and dispatches progress (OnInputStreamReady); a task ends it (DONE, the result,
  // load and loadend; OnLoadEnd). abort() during them is DONE at once with abort and loadend, and the
  // tasks left do nothing.
  const fileReaderArgs = (what, args) => {
    if (args.length < 1) throw new TypeError(`${what}: At least 1 argument required, but only 0 passed`);
    const blob = args[0];
    if ((typeof blob !== "object" && typeof blob !== "function") || blob === null) throw new TypeError(`${what}: Argument 1 is not an object.`);
    const impl = blobImplOf(blob);
    if (!impl) throw new TypeError(`${what}: Argument 1 does not implement interface Blob.`);
    return impl;
  };
  // FileReader::GetAsText: the label given, else the Blob type's charset, else UTF-8; a BOM wins
  // (Encoding::Decode sniffs it)
  const decodeBlobText = (bytes, label, contentType) => {
    const encodingFor = l => { if (l == null) return null; try { return new TextDecoder(String(l)).encoding; } catch (e) { return null; } };
    let encoding = encodingFor(label);
    if (!encoding) {
      const m = /;\s*charset\s*=\s*"?([^";\s]+)/i.exec(contentType || "");
      encoding = encodingFor(m && m[1]) || "utf-8";
    }
    if (bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) encoding = "utf-8";
    else if (bytes[0] === 0xfe && bytes[1] === 0xff) encoding = "utf-16be";
    else if (bytes[0] === 0xff && bytes[1] === 0xfe) encoding = "utf-16le";
    return new TextDecoder(encoding).decode(bytes);
  };
  // FileReader::GetAsDataURL: the Blob's type, or application/octet-stream
  const blobDataURL = (bytes, contentType) => `data:${contentType || "application/octet-stream"};base64,${toBase64(bytes)}`;
  const binaryString = bytes => { let s = ""; for (let i = 0; i < bytes.length; i += 0x8000) s += stringFromCharCode.apply(null, bytes.subarray(i, i + 0x8000)); return s; };
  const blobResult = (format, bytes, impl, label) =>
    format === "arraybuffer" ? freshBuffer(bytes) : format === "dataurl" ? blobDataURL(bytes, impl.contentType)
      : format === "binary" ? binaryString(bytes) : decodeBlobText(bytes, label, impl.contentType);
  const EMPTY = 0, LOADING = 1, DONE = 2;
  const fileReaderStates = new WeakMap();
  const readerState = (r, member) => {
    const st = r !== null && typeof r === "object" ? fileReaderStates.get(r) : undefined;
    if (!st) throw new TypeError(`'${member}' called on an object that does not implement interface FileReader.`);
    return st;
  };
  // FileReader::DispatchProgressEvent: not cancelable, the bytes read so far of the total
  const progress = (reader, st, type) => reader.dispatchEvent(trustEvent(new global.ProgressEvent(type, { lengthComputable: true, loaded: st.transferred, total: st.total })));
  class FileReader extends global.EventTarget {
    constructor() {
      super();
      brand(this, FileReader);
      fileReaderStates.set(this, { readyState: EMPTY, result: null, error: null, read: 0, transferred: 0, total: 0, reading: null });
    }
    get readyState() { return readerState(this, "get readyState").readyState; }
    get result() { const st = readerState(this, "get result"); return st.readyState === DONE ? st.result : null; }
    get error() { return readerState(this, "get error").error; }
    // FileReader::Abort
    abort() {
      const st = readerState(this, "abort");
      if (st.readyState !== LOADING) return;
      st.readyState = DONE;
      st.read++;
      st.reading = null;
      st.error = new DOMException("The operation was aborted. ", "AbortError");
      st.result = null;
      progress(this, st, "abort");
      progress(this, st, "loadend");
    }
  }
  // FileReader::ReadFileContent and the tasks after it: the read's steps "start" (loadstart), "progress"
  // (every byte read) and "end" (DONE, the result, load and loadend), one task each, each doing nothing
  // once an abort or a newer read replaced its read. What is being read is on the reader's state
  // (`reading`: the format, the Blob, the text label), so a step needs only the reader, the read's
  // number and its name. (task 3c5e4: a maker whose scope capture.js savedTask knows, kind
  // "readerStep"; a Blob's bytes do not change, so reading them at the end reads what the call saw)
  const readerStepTask = (readerStepReader, readerStepRead, readerStepName) => () => {
    const st = fileReaderStates.get(readerStepReader);
    if (!st || st.read !== readerStepRead || st.readyState !== LOADING) return;
    const next = name => global.__mrt.queueTask(readerStepTask(readerStepReader, readerStepRead, name));
    if (readerStepName === "start") {
      progress(readerStepReader, st, "loadstart");
      next(st.total ? "progress" : "end");
    } else if (readerStepName === "progress") {
      st.transferred = st.total;
      progress(readerStepReader, st, "progress");
      next("end");
    } else {
      const { format, blob, label } = st.reading;
      const impl = blobImplOf(blob);
      st.readyState = DONE;
      st.reading = null;
      st.result = blobResult(format, readBlobImpl(impl), impl, label);
      progress(readerStepReader, st, "load");
      progress(readerStepReader, st, "loadend");
    }
  };
  const readAs = (format, member) => function (blob, label) {
    const st = readerState(this, member);
    const impl = fileReaderArgs(`FileReader.${member}`, arguments);
    if (st.readyState === LOADING) throw new DOMException("An attempt was made to use an object that is not, or is no longer, usable", "InvalidStateError");
    const read = ++st.read;
    const textLabel = format === "text" && label !== undefined ? String(label) : null;
    objectAssign(st, { error: null, result: null, transferred: 0, total: impl.size, readyState: LOADING, reading: { format, blob, label: textLabel } });
    global.__mrt.queueTask(readerStepTask(this, read, "start"));
  };
  for (const [name, format] of [["readAsArrayBuffer", "arraybuffer"], ["readAsBinaryString", "binary"], ["readAsText", "text"], ["readAsDataURL", "dataurl"]]) {
    defineOwn(FileReader.prototype, name, { value: { [name]: readAs(format, name) }[name], writable: true, enumerable: true, configurable: true });
  }
  for (const [k, v] of [["EMPTY", EMPTY], ["LOADING", LOADING], ["DONE", DONE]]) {
    defineOwn(FileReader, k, { value: v, enumerable: true });
    defineOwn(FileReader.prototype, k, { value: v, enumerable: true });
  }
  global.__mrt.defineEventHandlers(FileReader.prototype, ["onloadstart", "onprogress", "onload", "onabort", "onerror", "onloadend"]);
  defineOwn(FileReader.prototype, Symbol.toStringTag, { value: "FileReader", configurable: true });
  define(global, "FileReader", FileReader);
  // FileReaderSync (workers only): the same results, at once
  if (isWorker) {
    class FileReaderSync {}
    for (const [name, format] of [["readAsArrayBuffer", "arraybuffer"], ["readAsBinaryString", "binary"], ["readAsText", "text"], ["readAsDataURL", "dataurl"]]) {
      const method = { [name](blob, label) {
        const impl = fileReaderArgs(`FileReaderSync.${name}`, arguments);
        return blobResult(format, readBlobImpl(impl), impl, format === "text" && label !== undefined ? String(label) : null);
      } }[name];
      defineOwn(FileReaderSync.prototype, name, { value: method, writable: true, enumerable: true, configurable: true });
    }
    defineOwn(FileReaderSync.prototype, Symbol.toStringTag, { value: "FileReaderSync", configurable: true });
    define(global, "FileReaderSync", FileReaderSync);
  }
  // The legacy factory functions (WebIDL LegacyFactoryFunction): `new` is required, and `prototype`
  // is the interface's prototype object. Gecko: HTMLImageElement::Image, HTMLAudioElement::Audio
  // A legacy factory function (Web IDL #legacy-factory-functions): own "length", "name" and a
  // non-writable "prototype", in that order, and an object whose prototype is new.target's, so a
  // class may extend it
  // HTML's legacy factory functions (Image, Audio, Option) are native constructors (native_html.h,
  // task bd9f6) over the "make" functions of the piece html-misc, put on the window here
  const legacyFactory = (name, iface) => define(global, name, legacyFactoryNative(name, global[iface].prototype, LAZY_MISC));
  if (!isWorker) legacyFactory("Image", "HTMLImageElement");
  // ---- Images (Gecko's nsImageLoadingContent and HTMLImageElement; GAPS B128, task 09c9) ----
  //
  // An <img> whose src is set (by script, the parser or innerHTML) loads in Firefox: the bridge tab
  // loads the URL as an image (mini_realsites.py's "image" request) and answers whether it loaded and
  // its size; no pixels come back (SPEC decision 11). The image task runs in a microtask after the
  // change (QueueImageTask's ImageLoadTask), or at once for an image Firefox's cache has and for a
  // src removed or emptied while there is a current request (QueueImageTask's sync load); load or
  // error is a task at the image's network time (FireEvent's AsyncEventDispatcher). A request
  // starts as the current one unless the current one has loaded; then it is pending until it ends
  // and becomes current (PrepareNextRequest, MakePendingRequestCurrent). Loads started before the
  // window's load event block it (the document's load group). Not here: srcset and <picture>
  // (ResponsiveImageSelector) and loading="lazy" load nothing, as before; an image in a tree
  // innerHTML made outside the document loads when the tree is inserted, not at once; a clone does
  // not load; layout still sizes images from their attributes.
  const imageStates = share("imageStates", () => new WeakMap());
  // the images that loaded, by URL, with their sizes: Firefox's image cache, which keeps them for the
  // document's life (nsContentUtils::IsImageAvailable)
  const imageCache = share("imageCache", () => new Map());
  const imageState = el => {
    let st = imageStates.get(el);
    if (!st) imageStates.set(el, st = { current: null, pending: null, task: false, force: false, decodeGeneration: 0, decodes: [] });
    return st;
  };
  // An image's load or error event task: fired only while the request it is for is still current (a
  // newer src replaces it). (task 3c5e4: a maker whose scope capture.js savedTask knows, kind "image";
  // the state is looked up when it runs, as a restore puts the element's state back after the timers)
  const imageEventTask = (imageTaskElement, imageTaskRequest, imageTaskType) => () => {
    const st = imageStates.get(imageTaskElement);
    if (st && st.current === imageTaskRequest) imageTaskElement.dispatchEvent(trustEvent(new Event(imageTaskType)));
  };
  // the decode() promises waiting on the current request (RejectDecodePromises, MaybeResolveDecodePromises)
  const settleDecodes = (st, error) => {
    const decodes = st.decodes;
    st.decodes = [];
    for (const d of decodes) {
      if (error) d.reject(new DOMException(error, "EncodingError"));
      else d.resolve(undefined);
    }
  };
  // A new current request (PrepareCurrentRequest): replacing one for another URL rejects what waits
  // on decode() (MaybeAgeRequestGeneration)
  const makeCurrent = (st, request) => {
    const changed = !!st.current && (!request || st.current.url !== request.url);
    st.current = request;
    if (changed) {
      st.decodeGeneration++;
      settleDecodes(st, "Invalid image request.");
    }
  };
  const imageSource = el => {
    if (el.hasAttribute("srcset") || (el.parentNode && el.parentNode.localName === "picture")) return undefined;
    if ((el.getAttribute("loading") || "").toLowerCase() === "lazy") return undefined;
    const src = el.getAttribute("src");
    if (src === null || src === "") return src;
    try { return resolve(src, fallbackBase()); } catch (e) { return ""; }
  };
  // The image task (ImageLoadTask::Run, LoadSelectedImage). `force`: a src set by script, which loads
  // again even the URL it has (AfterMaybeChangeAttr); without it a src already loading or loaded stays
  // Network images the page loads outside its document, for the viewer to load too (B222): Google
  // Images sets the full-size image's src on a detached <img> and inserts it once it has loaded;
  // Firefox shows it from its image cache then, the viewer's browser had not even asked for it.
  // ([url, crossorigin, referrerpolicy], taken by the next mirror flush; the top window's only)
  const viewerPreloads = [];
  function runImageTask(el, force) {
    const st = imageState(el);
    st.task = false;
    st.force = false;
    const url = imageSource(el);
    if (url === undefined) return;
    if (url === null) {
      // src removed: the requests are cancelled, nothing fires (CancelImageRequests)
      st.pending = null;
      makeCurrent(st, null);
      return;
    }
    const last = st.pending || st.current;
    if (!force && last && last.url === url) return;
    const imageRequest = { url, status: "loading", width: 0, height: 0 };
    const cached = url ? imageCache.get(url) : undefined;
    if (cached) {
      // from Firefox's cache: current and complete now, its load event still a task
      objectAssign(imageRequest, { status: "loaded", width: cached.width, height: cached.height });
      st.pending = null;
      makeCurrent(st, imageRequest);
      global.__mrt.queueTask(imageEventTask(el, imageRequest, "load"));
      return;
    }
    // the new request is current unless the current one has its size (PrepareNextRequest)
    if (url && st.current && st.current.status === "loaded") st.pending = imageRequest;
    else {
      st.pending = null;
      makeCurrent(st, imageRequest);
    }
    // an empty or invalid src fails, with an error event (LoadImage's empty URI)
    if (!url) {
      imageRequest.status = "broken";
      global.__mrt.queueTask(imageEventTask(el, imageRequest, "error"));
      return;
    }
    const unblock = blockOnload("image " + url);
    let r;
    try {
      const ask = { url, crossOrigin: el.getAttribute("crossorigin"), referrerPolicy: el.getAttribute("referrerpolicy") };
      if (isBlobURL(url)) {
        // a blob: URL of this runtime: Firefox gets its bytes
        const entry = __mrtBlobURL(2, url, global.origin, true, clockNow());
        if (entry) objectAssign(ask, { bodyBase64: toBase64(entry[0]), type: entry[1] });
      }
      // A network image loads while the page runs (B218): a live job of the API process, polled
      // in timer tasks, as Gecko's image loads do not hold the task that started them.
      if (env.imageAsync && !isBlobURL(url)) ask.call = "start";
      r = isBlobURL(url) && !ask.bodyBase64 ? { ok: false, ms: 0 } : bridge("image", ask);
      if (r && r.job && !el.isConnected && !isFrameWindow && env.httpViewer && mirror.on && viewerPreloads.length < 64)
        viewerPreloads.push([url, ask.crossOrigin, ask.referrerPolicy]);
    } catch (e) { r = { ok: false, ms: 0 }; }
    if (r && r.job) {
      // (a request replaced meanwhile is cancelled at its next poll)
      receiveResponse(r, () => st.current !== imageRequest && st.pending !== imageRequest, "image")
        .then(response => { if (response) finishImage(el, st, imageRequest, response); }, () => finishImage(el, st, imageRequest, { ok: false }))
        .finally(unblock);
      return;
    }
    // still loading in Firefox (mini_realsites.py PENDING_MS): it stays loading, no event
    if (r && r.pending) { unblock(); return; }
    afterNetwork(r, () => { try { finishImage(el, st, imageRequest, r); } finally { unblock(); } });
  }
  // The request ended (OnLoadComplete): a pending one becomes current, then load or error at the element
  function finishImage(el, st, request, r) {
    if (st.current !== request && st.pending !== request) return;
    request.status = r && r.ok ? "loaded" : "broken";
    if (r && r.ok) {
      request.width = r.width | 0;
      request.height = r.height | 0;
      if (!isBlobURL(request.url)) imageCache.set(request.url, { width: request.width, height: request.height });
    }
    if (st.pending === request) {
      st.pending = null;
      makeCurrent(st, request);
    }
    el.dispatchEvent(trustEvent(new Event(request.status === "loaded" ? "load" : "error")));
    if (st.current === request) settleDecodes(st, request.status === "loaded" ? null : "Invalid encoded image data.");
  }
  // QueueImageTask: at once when Firefox would load synchronously, else one microtask per element
  // (a newer change replaces the queued one's src, and a forced one stays forced)
  const queueImageTask = (el, force) => {
    const st = imageState(el);
    const url = imageSource(el);
    if (url !== undefined && ((url && imageCache.has(url) && (force || !st.current || st.current.url !== url)) || (!url && st.current))) {
      runImageTask(el, force);
      return;
    }
    st.force = st.force || force;
    if (st.task) return;
    st.task = true;
    // the queued task delays the document's load until it runs (ImageLoadTask's BlockOnload), so a
    // frame's load cannot fire before its images start loading
    const unblock = blockOnload("image task");
    promiseResolve().then(() => {
      if (st.task) runImageTask(el, st.force);
      unblock();
    });
  };
  if (!isWorker) {
    global.__mrt.imageSrcChanged = el => queueImageTask(el, true);
    // inserted with a src the parser or innerHTML set: loads unless it already has that URL
    global.__mrt.imageInserted = el => { if (el.hasAttribute("src")) queueImageTask(el, false); };
    // (native stand-ins over the piece "images": native_html.h, task bd9f6)
    const LZ = (proto, name, kind, length = 0) => lazyMember(proto, name, kind, length, LAZY_IMAGES);
    const current = el => { const st = imageStates.get(el); return st && st.current; };
    LZ(HTMLImageElement.prototype, "naturalWidth", "getter");
    LZ(HTMLImageElement.prototype, "naturalHeight", "getter");
    // HTMLImageElement::Complete: no src (nor srcset); else no request pending nor task queued, and the
    // current one ended; without a current one, true unless the image is lazy
    LZ(HTMLImageElement.prototype, "complete", "getter");
    LZ(HTMLImageElement.prototype, "currentSrc", "getter");
    // HTMLImageElement::Width and Height when the image is not rendered (GetWidthHeightForImage):
    // the attribute, else the image's size; the setters set the attribute
    for (const name of ["width", "height"]) LZ(HTMLImageElement.prototype, name, "accessor");
    // nsImageLoadingContent::QueueDecodeAsync and DecodeAsync: in a microtask, the current request's
    // (a pending one does not count); rejected when the current request changes URL before it ends
    LZ(HTMLImageElement.prototype, "decode", "promise", 0);
    lazyPieces[LAZY_IMAGES] = () => {
      // @PIECE images
      const def = lazyDef, defM = lazyDefM;
      def("HTMLImageElement", "naturalWidth", function () { const c = current(this); return c && c.status === "loaded" ? c.width : 0; });
      def("HTMLImageElement", "naturalHeight", function () { const c = current(this); return c && c.status === "loaded" ? c.height : 0; });
      def("HTMLImageElement", "complete", function () {
            if (!this.hasAttribute("srcset") && !this.getAttribute("src")) return true;
            const st = imageStates.get(this);
            if (st && (st.pending || st.task)) return false;
            if (!st || !st.current) return (this.getAttribute("loading") || "").toLowerCase() !== "lazy";
            return st.current.status !== "loading";
          });
      def("HTMLImageElement", "currentSrc", function () { const c = current(this); return c && c.url || ""; });
      for (const [name, natural] of [["width", "naturalWidth"], ["height", "naturalHeight"]]) {
            def("HTMLImageElement", name, function () {
              const v = /^\s*\+?(\d+)/.exec(this.getAttribute(name) || "");
              return v ? mathMin(+v[1], 0x7fffffff) : this[natural];
            }, function (v) { this.setAttribute(name, String(Number(v) >>> 0)); });
          }
      defM("HTMLImageElement", "decode", function decode() {
            const el = this;
            return new Promise((resolve, reject) => {
              const generation = imageState(el).decodeGeneration;
              promiseResolve().then(() => {
                const st = imageState(el);
                if (generation !== st.decodeGeneration || !st.current) reject(new DOMException("Invalid image request.", "EncodingError"));
                else if (st.current.status === "broken") reject(new DOMException("Invalid encoded image data.", "EncodingError"));
                else if (st.current.status === "loaded") resolve(undefined);
                else st.decodes.push({ resolve, reject });
              });
            });
          });
      // @END images
    };
  }
  // YouTube's voice search makes one when the masthead's data arrives; without it the navigation
  // that applies the watch page's data threw before the page was built
  if (!isWorker) legacyFactory("Audio", "HTMLAudioElement");
  // Gecko's CSS::Supports: two arguments, a property and a value (Servo_CSSSupports2); one, a
  // condition such as "(display: grid) and selector(:has(a))" or a bare declaration (Servo_CSSSupports).
  // Instagram reveals its server-rendered app by removing `content-visibility: hidden` only when
  // CSS.supports("content-visibility", "hidden"); it was false here, so the app stayed hidden.
  // (one named parameter: WebIDL gives an overloaded operation the length of its shortest overload)
  define(CSS, "supports", function supports(property) {
    if (arguments.length === 0) throw new TypeError("CSS.supports: At least 1 argument required, but only 0 passed");
    if (arguments.length >= 2) return __mrtStyle(8, "", String(property), String(arguments[1]), false) === "1";
    return __mrtStyle(9, String(property), "", "", false) === "1";
  });

  // HTMLDivElement and the others are native interfaces since session 38 (glue/html_interfaces.h)
  for (const m of ["blur", "print", "alert", "stop", "moveTo", "resizeTo"]) define(global, m, () => {});
  // window.status: Gecko keeps the string and shows nothing (nsGlobalWindowInner::SetStatus);
  // guardGlobal makes it an accessor over windowValues
  define(global, "status", "");
  // window.focus(), as nsGlobalWindowOuter::FocusOuter: a window whose focused element is an
  // <iframe> clears its focus (blur at the iframe), then a frame's window moves its parent document's
  // focus to its frame element (without scrolling), through the parent window's own code (its realm
  // record's "Window.focusFrame", B286). The top window is not raised: the tab's window is the owner's.
  // Focus that enters or leaves a frame fires no focus or blur at its frame element (Gecko sends
  // them to the frame's window and document, which the runtime does not fire: GAPS B153).
  if (!isWorker) realmMember(null, "Window.focusFrame", el => {
    if (el.ownerDocument !== global.document || !isFocusable(el)) return;
    if (global.document.activeElement !== el) { focus.element = el; focus.seq++; }
  });
  define(global, "focus", { focus() {
    if (isWorker) return;
    if (focus.element && focus.element.localName === "iframe" && focus.element.namespaceURI === XHTML_NS &&
        global.document.activeElement === focus.element) { focus.element = null; focus.seq++; }
    if (!isFrameWindow) return;
    const frame = __mrtWindows(3);
    if (frame) realmMember(frame, "Window.focusFrame")(frame);
  } }.focus);
  define(global, "scroll", function scroll() { scrollTo(arguments, "Window.scroll"); });
  define(global, "scrollTo", function scrollTo_() { scrollTo(arguments, "Window.scrollTo"); });
  define(global, "scrollBy", function scrollBy_() { scrollBy(arguments, "Window.scrollBy"); });
  define(global, "confirm", () => false);
  define(global, "prompt", () => null);
  define(global, "open", function open(url, target, features) { return windowOpen(url, target, features); });
  define(global, "close", function close() { closeAuxiliarySelf(); });

  // ---- IndexedDB (dom/indexedDB), forwarded to Firefox (SPEC decision 12) ----
  //
  // The records, key order, indexes and cursor positions are Firefox's: every request goes through
  // the bridge to the bridge tab's real IndexedDB (bench/idb_bridge.js), which keeps each transaction
  // open until this side commits or aborts it. Kept here is what a page observes: the objects, as
  // handles; Gecko's transaction states (IDBTransaction.cpp); results delivered as tasks in request
  // order, as BackgroundRequestChild delivers the parent's responses; the events. A request is sent
  // when it is made, so Firefox does every check and raises its own errors; when this side's
  // transaction is not active, Firefox's is not either, and it raises TransactionInactiveError.
  // Values and keys cross as JSON (clone_codec.js). The registry of open databases and their live
  // transactions (`idbDatabases`, `IDBDatabase._transactions`) is what hibernation must look at
  // (DESIGN "IndexedDB, forwarded to Firefox").
  const CODEC = (
// @CLONE_CODEC@
  );
  const INTERNAL = {};
  const CLONE_FAIL = {};
  const queueTask = fn => global.__mrt.queueTask(fn);
  const idbClient = String(Date.now()) + ":" + String(mathRandom());
  // (task 3ccb9: and the streams, JS objects of data here, platform objects that never clone in Gecko)
  const isPlatform = v => (!isWorker && v instanceof Node) || v instanceof EventTarget || isPort(v) || keyStates.has(v) ||
    global.__mrt.isStreamObject(v);
  // a Blob's bytes for the codec; an object that only claims to be a Blob is cloned as an object
  const readBlob = (v, set) => {
    const impl = blobImplOf(v);
    if (impl) set(readBlobImpl(impl));
    return !!impl;
  };
  // which exception an object with DOMException's or QuotaExceededError's class string is, by their
  // native getters, which accept only real ones (of any window): null when it is neither
  const exceptionGetter = (C, key) => objectGetOwnPropertyDescriptor(C.prototype, key).get;
  const exceptionName = exceptionGetter(DOMException, "name"), exceptionQuota = exceptionGetter(QuotaExceededError, "quota");
  const exceptionKind = v => {
    try { reflectApply(exceptionName, v, []); } catch { return null; }
    try { reflectApply(exceptionQuota, v, []); return "QuotaExceededError"; } catch { return "DOMException"; }
  };
  const cloneOptions = { isPlatform, readBlob, fail: CLONE_FAIL, exceptionKind };
  // IndexedDB itself is a piece (task 4c904), made when the page first names one of its interfaces
  // or reads indexedDB. Until then the hooks stand in: with no database open there is nothing to
  // clean up after the microtasks, to report or to lose.
  const idbFactory = { value: null };
  // what this window's IndexedDB does when the window goes (set by the piece; windowClosed)
  const idbRelease = { run: null };
  define(global, "__mrtAfterMicrotasks", () => {});
  const ensureIndexedDB = lazyGlobals(["IDBVersionChangeEvent", "IDBFactory", "IDBDatabase", "IDBTransaction", "IDBObjectStore", "IDBIndex", "IDBCursor", "IDBCursorWithValue", "IDBKeyRange", "IDBRequest", "IDBOpenDBRequest", "DOMStringList"], () => {
  // @PIECE indexeddb
  let idbNative = false, idbPollQueued = false;
  const idbDatabases = new Map(); // Firefox's id -> IDBDatabase, while open
  const encodeArg = a => {
    if (a instanceof IDBKeyRange) return { range: [encodeKey(a._lower), encodeKey(a._upper), a._lowerOpen, a._upperOpen] };
    try {
      return { v: CODEC.encode(a, cloneOptions) };
    } catch (e) {
      if (e === CLONE_FAIL) return { fail: true };
      throw e;
    }
  };
  const encodeKey = k => CODEC.encode(k, { fail: CLONE_FAIL });
  const decodeValue = j => CODEC.decode(j, global);
  const idbException = e => (e.name === "TypeError" ? new TypeError(e.message) : new DOMException(e.message, e.name));
  const IDB_MSG = {
    InvalidStateError: "An attempt was made to use an object that is not, or is no longer, usable",
    AbortError: "A request was aborted, for example through a call to IDBTransaction.abort.",
    NotAllowed: "A mutation operation was attempted on a database that did not allow mutations.",
    ReadOnlyError: "A mutation operation was attempted in a READ_ONLY transaction.",
  };
  // One call to the bridge tab's IndexedDB; what Firefox fired at the databases meanwhile is queued.
  // How long Firefox took over the last call: its answer is delivered that much later on the clock
  // (SPEC decision 20). An answer still pending in Firefox adds nothing: it waits on this runtime.
  let idbLastMs = 0, idbLastWait = 0;
  const idbPending = v => v !== null && typeof v === "object" && (v.pending !== undefined || (v.state && v.state.kind === "pending"));
  const idbTask = idbCallback => function idbDelivery() { idbCallback(); };
  const afterIdb = fn => {
    const ms = idbLastMs, task = idbTask(fn);
    return ms > 0 ? global.__mrt.queueAt(task, clockNow() + ms) : queueTask(task);
  };
  // asking Firefox again for an answer it does not have yet: after the time Firefox waited for it in
  // the last call (at least a millisecond), so that the clock moves on as Firefox's did, and reaches
  // the deliveries Firefox's answer may wait for (an earlier transaction's, due later)
  const idbRetry = fn => global.__mrt.queueAt(idbTask(fn), clockNow() + mathMax(1, idbLastWait));
  // The bridge tab dropped (bridge()'s bridgeLost): the transactions it held are gone, so they are
  // aborted here without asking it (`idbLostTx`), and the open databases are opened again at their
  // version in the new tab at the next IndexedDB call (`idbReopen`), under new ids. A database whose
  // version moved on or that was deleted meanwhile is closed, as Gecko closes a frozen page's database
  // on a version change (DESIGN "IndexedDB, forwarded to Firefox").
  // Every transaction until its complete or abort fired (`idbLiveTx`), its database open or not: a
  // transaction of a closed database still commits. The answers Firefox had not given yet
  // (`idbAwaited`: a request's or a commit's, an open's) are lost with the tab: each comes back as
  // an abort (`idbLostPending`).
  const idbLostTx = new Set();
  const idbLiveTx = new Set();
  const idbAwaited = new Set();
  const idbLostPending = new Set();
  let idbReopen = false;
  global.__mrt.checkpointDatabases = () => {
    requireCheckpointServices();
    if (idbLiveTx.size || idbAwaited.size || idbCleanup.length) return null;
    return arrayFrom(idbDatabases.values());
  };
  global.__mrt.restoreCheckpointDatabase = (db, name, version, closed) => {
    requireCheckpointServices();
    db._id = -1;
    if (closed) return null;
    const reply = bridge("idb", { call: "reopen", name, version });
    if (reply?.value?.closed?.name === "VersionError") {
      db._closed = true;
      global.__mrt.queueTask(eventTask(db, "close", null, "Event"));
      return null;
    }
    if (!numberIsSafeInteger(reply?.value?.id) || reply.value.id < 0) throw new Error("IndexedDB checkpoint reopen failed");
    db._id = reply.value.id;
    idbDatabases.set(db._id, db);
    if (reply.native) {
      idbNative = true;
      if (!idbPollQueued) {
        idbPollQueued = true;
        global.__mrt.queueAt(pollNativeIdb, clockNow() + 100);
      }
    }
    return () => {
      idbDatabases.delete(reply.value.id);
      bridge("idb", { call: "close", db: reply.value.id });
    };
  };
  const LOST_ANSWER = { name: "AbortError", message: "A request was aborted, for example through a call to IDBTransaction.abort." };
  bridgeLostHooks.push(() => {
    const live = [...idbLiveTx];
    for (const id of idbAwaited) idbLostPending.add(id);
    idbAwaited.clear();
    for (const tx of live) idbLostTx.add(tx._id);
    if (live.length) calls["idb-lost-transactions"] = (calls["idb-lost-transactions"] || 0) + live.length;
    for (const tx of live) tx._abort(new DOMException(IDB_MSG.AbortError, "AbortError"));
    if (idbDatabases.size) idbReopen = true;
  });
  // the databases opened again; their old ids to the new ones
  function reopenDatabases() {
    idbReopen = false;
    const moved = new Map();
    for (const db of [...idbDatabases.values()]) {
      const r = bridge("idb", { call: "reopen", name: db._name, version: db._version }).value;
      idbDatabases.delete(db._id);
      calls["idb-reopen"] = (calls["idb-reopen"] || 0) + 1;
      if (r && r.id !== undefined) {
        moved.set(db._id, r.id);
        db._id = r.id;
        idbDatabases.set(db._id, db);
      } else {
        db._closed = true;
        calls["idb-reopen-closed"] = (calls["idb-reopen-closed"] || 0) + 1;
      }
    }
    return moved;
  }
  // (nsGlobalWindowInner::FreeInnerObjects: IDBDatabase::DisconnectFromOwner aborts the transactions
  // and closes) this window is gone, a removed frame's: the API process closes its connections,
  // aborts its live transactions and drops its opens not answered yet, which would otherwise block
  // another window's upgrade or delete for ever (task 9a797). A navigated page's runtime ends with
  // its API processes; Firefox's bridge tab closes them with its own window.
  idbRelease.run = () => {
    if (!idbNative) return;
    try { bridge("idb", { call: "release" }); } catch (e) {}
  };
  // Native connections in another window/worker need versionchange delivery
  // even while their owner makes no requests. Firefox's bridge has its own path.
  function pollNativeIdb() {
    idbPollQueued = false;
    if (!idbNative || !idbDatabases.size) return;
    try { idb("poll", {}); } catch (e) {}
    if (idbDatabases.size && !idbPollQueued) {
      idbPollQueued = true;
      global.__mrt.queueAt(pollNativeIdb, clockNow() + 100);
    }
  }
  function idb(call, args) {
    if (call === "result" && idbLostPending.has(args.id)) return { error: LOST_ANSWER, aborted: LOST_ANSWER };
    if (call === "openWait" && idbLostPending.has(args.req)) return { state: { kind: "error", error: LOST_ANSWER } };
    if (args.tx !== undefined && idbLostTx.has(args.tx)) {
      if (call === "abort" || call === "commit") return { aborted: null };
      throw new DOMException("A request was placed against a transaction which is currently not active, or which is finished.", "TransactionInactiveError");
    }
    if (idbReopen) {
      const moved = reopenDatabases();
      if (args.db !== undefined && moved.has(args.db)) args = { ...args, db: moved.get(args.db) };
    }
    const reply = bridge("idb", { call, ...args });
    if (reply.native) {
      idbNative = true;
      if (call !== "poll" && !idbPollQueued) {
        idbPollQueued = true;
        global.__mrt.queueAt(pollNativeIdb, clockNow() + 100);
      }
    }
    const v = reply.value;
    if (call === "result" && !(v && v.pending !== undefined)) idbAwaited.delete(args.id);
    else if (v && v.pending !== undefined) idbAwaited.add(v.pending);
    if (call === "openWait" && !(v && v.state && v.state.kind === "pending")) idbAwaited.delete(args.req);
    else if ((call === "open" || call === "deleteDatabase") && v && v.state && v.state.kind === "pending") idbAwaited.add(v.req);
    idbLastMs = idbPending(reply.value) ? 0 : reply.ms || 0;
    idbLastWait = idbPending(reply.value) ? reply.ms || 0 : 0;
    // `__mrt.idbTrace = true` (from MRT_EVAL_BEFORE) logs every call and Firefox's reply
    if (global.__mrt.idbTrace) console.log("idb", jsonStringify(objectAssign({ call }, args)).slice(0, 300), "->", jsonStringify(reply).slice(0, 300));
    if (reply.events && reply.events.length) firefoxEvents(reply.events);
    const t = reply.throw || (reply.value && reply.value.throw);
    if (t) throw idbException(t);
    return reply.value;
  }
  // versionchange and forced close (BackgroundDatabaseChild::RecvVersionChange, RecvCloseAfterInvalidationComplete)
  const versionChangeSent = new Set();
  function firefoxEvents(events) {
    for (const ev of events) {
      const db = idbDatabases.get(ev.db);
      if (!db) continue;
      if (ev.type === "versionchange") versionChangeSent.add(db);
      queueTask(() => {
        if (ev.type === "versionchange") {
          if (!db._closed) db.dispatchEvent(trustEvent(new IDBVersionChangeEvent("versionchange", { oldVersion: ev.oldVersion, newVersion: ev.newVersion })));
        } else if (ev.type === "close") {
          db._closePending();
          for (const tx of db._transactions) tx._abort(new DOMException(IDB_MSG.AbortError, "AbortError"));
          db.dispatchEvent(trustEvent(new Event("close")));
        }
      });
    }
  }

  // CycleCollectedJSContext::CleanupIDBTransactions, called after each microtask checkpoint (the C++
  // layer's AfterProcessMicrotasks): what this task left to do for its transactions.
  let idbCleanup = [];
  define(global, "__mrtAfterMicrotasks", () => {
    while (idbCleanup.length) {
      const list = idbCleanup;
      idbCleanup = [];
      for (const f of list) f();
    }
  });

  class DOMStringList {
    constructor(token, list) {
      brand(this, DOMStringList);
      if (token !== INTERNAL) throw new TypeError("Illegal constructor.");
      this._list = list.slice();
      this._list.forEach((s, i) => { this[i] = s; });
    }
    get length() { return this._list.length; }
    item(i) { const s = this._list[i >>> 0]; return s === undefined ? null : s; }
    contains(s) { return this._list.includes(String(s)); }
    [Symbol.iterator]() { return this._list[Symbol.iterator](); }
  }
  const stringList = list => new DOMStringList(INTERNAL, list.slice().sort());

  class IDBVersionChangeEvent extends Event {
    constructor(type, init = {}) {
      super(type, init);
      events.addInterface(this, "IDBVersionChangeEvent");
      const s = events.recordOf(this);
      s.oldVersion = init.oldVersion === undefined ? 0 : init.oldVersion;
      s.newVersion = init.newVersion === undefined ? null : init.newVersion;
    }
  }
  events.defineAttributes(IDBVersionChangeEvent.prototype, "IDBVersionChangeEvent", ["oldVersion", "newVersion"]);
  defineOwn(IDBVersionChangeEvent.prototype, Symbol.toStringTag, { value: "IDBVersionChangeEvent", configurable: true });
  define(global, "IDBVersionChangeEvent", IDBVersionChangeEvent);

  class IDBRequest extends EventTarget {
    constructor(token, source, transaction) {
      if (token !== INTERNAL) throw new TypeError("Illegal constructor.");
      super();
      brand(this, IDBRequest);
      this._source = source;
      this._transaction = transaction;
      this._readyState = "pending";
      this._result = undefined;
      this._error = null;
    }
    // IDBRequest::GetResult and GetError: only once the request is done
    get result() { if (this._readyState !== "done") throw new DOMException(IDB_MSG.InvalidStateError, "InvalidStateError"); return this._result; }
    get error() { if (this._readyState !== "done") throw new DOMException(IDB_MSG.InvalidStateError, "InvalidStateError"); return this._error; }
    get source() { return this._source; }
    get transaction() { return this._transaction; }
    get readyState() { return this._readyState; }
    _eventTargetParent() { return this._transaction; }
    _setResult(result) { this._readyState = "done"; this._result = result; this._error = null; }
    _setError(error) { this._readyState = "done"; this._result = undefined; this._error = error; }
  }
  class IDBOpenDBRequest extends IDBRequest {}

  // The transaction's states as Gecko's IDBTransaction: active in the task that made it and while
  // one of its requests delivers; inactive otherwise; committing once the commit is sent; finished.
  class IDBTransaction extends EventTarget {
    constructor(token, db, id, mode, durability, stores) {
      if (token !== INTERNAL) throw new TypeError("Illegal constructor.");
      super();
      brand(this, IDBTransaction);
      this._db = db;
      this._id = id;
      this._mode = mode;
      this._durability = durability;
      this._info = new Map(stores.map(s => [s.name, s]));
      this._scope = stores.map(s => s.name);
      this._stores = new Map();
      this._state = "active";
      this._pending = 0;
      this._started = false;
      this._sentCommitOrAbort = false;
      this._aborted = false;
      this._error = null;
      this._onFinish = null;
      this._responses = [];
      // IDBDatabase::RegisterTransaction, and the pending list cleaned up after this task
      // (nsContentUtils::AddPendingIDBTransaction; IDBTransaction::Run)
      db._transactions.add(this);
      idbLiveTx.add(this);
      idbCleanup.push(() => {
        if (this._state !== "active") return;
        this._state = "inactive";
        if (!this._started) this._sendCommit();
      });
    }
    get db() { return this._db; }
    get mode() { return this._mode; }
    get durability() { return this._durability; }
    get error() { return this._error; }
    get objectStoreNames() { return stringList(this._mode === "versionchange" ? this._db._stores : this._scope); }
    _eventTargetParent() { return this._db; }
    _finishedOrCommitting() { return this._state === "committing" || this._state === "finished"; }
    objectStore(name) {
      name = String(name);
      if (this._finishedOrCommitting()) throw new DOMException("IDBTransaction.objectStore: Transaction is already committing or done.", "InvalidStateError");
      const cached = this._stores.get(name);
      if (cached) return cached;
      // not seen yet: Firefox answers, or raises NotFoundError
      const info = this._info.get(name) || idb("store", { tx: this._id, store: name });
      const store = new IDBObjectStore(INTERNAL, this, info);
      this._stores.set(name, store);
      return store;
    }
    abort() {
      if (this._finishedOrCommitting()) throw new DOMException(IDB_MSG.NotAllowed, "InvalidStateError");
      this._abort(null);
    }
    commit() {
      if (this._state !== "active") throw new DOMException(IDB_MSG.InvalidStateError, "InvalidStateError");
      this._state = "committing";
      this._sendCommit();
    }
    // OnNewRequest, then the response delivered as a task (BackgroundRequestChild::HandleResponse):
    // `apply(reply)` sets the request's result from Firefox's reply
    _request(request, reply, apply) {
      if (!this._pending) this._started = true;
      this._pending++;
      this._responses.push({ request, reply, apply });
      this._lastDeliveryAt = mathMax(this._lastDeliveryAt || 0, clockNow() + idbLastMs);
      afterIdb(() => this._deliverNext());
    }
    // The oldest response not delivered yet: Firefox answers a transaction's requests in order. One it
    // has not answered (the transaction waits for an earlier one on the same stores, which may finish
    // only after another of this page's tasks) is asked for again behind the tasks queued meanwhile;
    // the transaction's other deliveries wait behind it.
    _deliverNext() {
      const next = this._responses[0];
      if (!next) return;
      if (next.waiting) return idbRetry(() => this._deliverNext());
      next.waiting = true;
      this._whenAnswered(next.reply, reply => {
        this._responses.shift();
        // a check Firefox could make only once the transaction started: reported as the request's error
        this._deliver(next.request, reply.throw ? { error: reply.throw } : reply, next.apply);
      });
    }
    _whenAnswered(reply, then, polls = 0) {
      if (reply.pending !== undefined) {
        const r = idb("result", { id: reply.pending });
        if (r.pending !== undefined) {
          if (polls < 300) return idbRetry(() => this._whenAnswered(reply, then, polls + 1));
          const none = { name: "UnknownError", message: "bridge: no answer from Firefox" };
          return then({ error: none, aborted: none });
        }
        if (idbLastMs > 0) return afterIdb(() => then(r));
        reply = r;
      }
      then(reply);
    }
    _deliver(request, reply, apply) {
      const committing = this._finishedOrCommitting();
      if (!committing) this._state = "active";
      let event;
      if (this._aborted || reply.error) {
        request._setError(this._aborted ? new DOMException(IDB_MSG.AbortError, "AbortError") : idbException(reply.error));
        event = new Event("error", { bubbles: true, cancelable: true });
        request.dispatchEvent(trustEvent(event));
        // DispatchErrorEvent: an error nobody prevented aborts the transaction with it
        const raised = events.recordOf(event)._exceptionWasRaised;
        if (!this._aborted && (raised || !event.defaultPrevented)) {
          this._abort(raised ? new DOMException(IDB_MSG.AbortError, "AbortError") : request._error);
        }
      } else {
        apply(reply);
        event = new Event("success");
        request.dispatchEvent(trustEvent(event));
        // DispatchSuccessEvent: an exception in a listener aborts the transaction
        if (events.recordOf(event)._exceptionWasRaised && !this._finishedOrCommitting()) this._abort(new DOMException(IDB_MSG.AbortError, "AbortError"));
      }
      // after this task's microtasks, which may have made more requests (the transaction is still
      // active for them, as in Firefox, where they run before the listener returns)
      idbCleanup.push(() => {
        if (this._state === "active") this._state = "inactive";
        this._onRequestFinished();
      });
    }
    _onRequestFinished() {
      this._pending--;
      if (this._pending || this._sentCommitOrAbort) return;
      if (this._state === "inactive") this._state = "committing";
      this._sendCommit();
    }
    _sendCommit() {
      if (this._sentCommitOrAbort) return;
      this._sentCommitOrAbort = true;
      if (this._state !== "committing") this._state = "committing";
      const result = idb("commit", { tx: this._id });
      afterIdb(() => this._whenAnswered(result, r => this._fireCompleteOrAbort(r)));
    }
    // AbortInternal: the transaction finishes; requests not yet delivered fail with AbortError;
    // `abort` fires after them
    _abort(error) {
      if (this._aborted || this._state === "finished") return;
      this._aborted = true;
      this._error = error;
      this._state = "finished";
      const sent = this._sentCommitOrAbort;
      this._sentCommitOrAbort = true;
      let result = { aborted: null };
      try { result = idb("abort", { tx: this._id }); } catch (e) {}
      // after the requests' error events already on their way (AbortInternal fires them first)
      const fire = () => this._whenAnswered(result, r => this._fireCompleteOrAbort(r));
      if (!sent) {
        if ((this._lastDeliveryAt || 0) > clockNow()) global.__mrt.queueAt(() => queueTask(fire), this._lastDeliveryAt);
        else queueTask(fire);
      }
    }
    // FireCompleteOrAbortEvents
    _fireCompleteOrAbort(result) {
      this._state = "finished";
      this._db._transactions.delete(this);
      idbLiveTx.delete(this);
      if (this._mode === "versionchange") this._db._versionChange = null;
      if (result && result.complete && !this._aborted) {
        this.dispatchEvent(trustEvent(new Event("complete")));
      } else {
        this._aborted = true;
        if (!this._error && result && result.aborted) this._error = idbException(result.aborted);
        if (this._mode === "versionchange") this._db._revert();
        this.dispatchEvent(trustEvent(new Event("abort", { bubbles: true })));
      }
      if (this._onFinish) this._onFinish();
    }
  }

  // A request on a store, an index or a cursor: made in Firefox at once (it checks the arguments),
  // its result delivered later
  function makeRequest(tx, source, target, method, args, apply) {
    const reply = idb("request", objectAssign({ tx: tx._id, method, args: arrayFrom(args, encodeArg), inactive: tx._state !== "active" }, target));
    const request = new IDBRequest(INTERNAL, source, tx);
    tx._request(request, reply, apply || (r => request._setResult(decodeValue(r.result))));
    return request;
  }
  function openCursor(tx, source, target, method, args) {
    const request = makeRequest(tx, source, target, method, args, r => {
      if (r.result === null) return request._setResult(null);
      const cursor = method === "openCursor" ? new IDBCursorWithValue(INTERNAL) : new IDBCursor(INTERNAL);
      cursor._init(request, source, tx, r.cursor, args.length > 1 && args[1] !== undefined ? String(args[1]) : "next");
      cursor._apply(r);
    });
    return request;
  }
  const keyPathOf = k => (arrayIsArray(k) ? k.slice() : k);

  class IDBObjectStore {
    constructor(token, tx, info) {
      brand(this, IDBObjectStore);
      if (token !== INTERNAL) throw new TypeError("Illegal constructor.");
      this._tx = tx;
      this._name = info.name;
      this._keyPath = keyPathOf(info.keyPath);
      this._autoIncrement = info.autoIncrement;
      this._indexNames = info.indexNames.slice();
      this._indexes = new Map();
    }
    get name() { return this._name; }
    set name(v) {
      v = String(v);
      idb("schema", { tx: this._tx._id, method: "renameStore", store: this._name, name: v, inactive: this._tx._state !== "active" });
      const db = this._tx._db;
      db._stores = db._stores.map(n => (n === this._name ? v : n));
      this._tx._stores.delete(this._name);
      this._tx._stores.set(v, this);
      this._name = v;
    }
    get keyPath() { return this._keyPath; }
    get indexNames() { return stringList(this._indexNames); }
    get transaction() { return this._tx; }
    get autoIncrement() { return this._autoIncrement; }
    _target() { return { store: this._name }; }
    put(value, key) { return makeRequest(this._tx, this, this._target(), "put", arguments); }
    add(value, key) { return makeRequest(this._tx, this, this._target(), "add", arguments); }
    delete(query) { return makeRequest(this._tx, this, this._target(), "delete", arguments); }
    clear() { return makeRequest(this._tx, this, this._target(), "clear", arguments); }
    get(query) { return makeRequest(this._tx, this, this._target(), "get", arguments); }
    getKey(query) { return makeRequest(this._tx, this, this._target(), "getKey", arguments); }
    getAll(query, count) { return makeRequest(this._tx, this, this._target(), "getAll", arguments); }
    getAllKeys(query, count) { return makeRequest(this._tx, this, this._target(), "getAllKeys", arguments); }
    count(query) { return makeRequest(this._tx, this, this._target(), "count", arguments); }
    openCursor(query, direction) { return openCursor(this._tx, this, this._target(), "openCursor", arguments); }
    openKeyCursor(query, direction) { return openCursor(this._tx, this, this._target(), "openKeyCursor", arguments); }
    index(name) {
      name = String(name);
      // IDBObjectStore::Index
      if (this._tx._finishedOrCommitting()) throw new DOMException(IDB_MSG.InvalidStateError, "InvalidStateError");
      const cached = this._indexes.get(name);
      if (cached) return cached;
      const index = new IDBIndex(INTERNAL, this, idb("index", { tx: this._tx._id, store: this._name, name }));
      this._indexes.set(name, index);
      return index;
    }
    createIndex(name, keyPath, options) {
      if (arguments.length < 2) throw new TypeError(`IDBObjectStore.createIndex: At least 2 arguments required, but only ${arguments.length} passed`);
      const opts = options && typeof options === "object" ? { unique: !!options.unique, multiEntry: !!options.multiEntry } : {};
      const info = idb("schema", { tx: this._tx._id, method: "createIndex", store: this._name, name: String(name),
                                   keyPath: typeof keyPath === "string" ? keyPath : arrayFrom(keyPath, String), options: opts, inactive: this._tx._state !== "active" });
      this._indexNames.push(info.name);
      const index = new IDBIndex(INTERNAL, this, info);
      this._indexes.set(info.name, index);
      return index;
    }
    deleteIndex(name) {
      name = String(name);
      idb("schema", { tx: this._tx._id, method: "deleteIndex", store: this._name, name, inactive: this._tx._state !== "active" });
      this._indexNames = this._indexNames.filter(n => n !== name);
      this._indexes.delete(name);
    }
  }

  class IDBIndex {
    constructor(token, store, info) {
      brand(this, IDBIndex);
      if (token !== INTERNAL) throw new TypeError("Illegal constructor.");
      this._store = store;
      this._name = info.name;
      this._keyPath = keyPathOf(info.keyPath);
      this._unique = info.unique;
      this._multiEntry = info.multiEntry;
    }
    get name() { return this._name; }
    set name(v) {
      v = String(v);
      const tx = this._store._tx;
      idb("schema", { tx: tx._id, method: "renameIndex", store: this._store._name, index: this._name, name: v, inactive: tx._state !== "active" });
      this._store._indexNames = this._store._indexNames.map(n => (n === this._name ? v : n));
      this._store._indexes.delete(this._name);
      this._store._indexes.set(v, this);
      this._name = v;
    }
    get objectStore() { return this._store; }
    get keyPath() { return this._keyPath; }
    get unique() { return this._unique; }
    get multiEntry() { return this._multiEntry; }
    _target() { return { store: this._store._name, index: this._name }; }
    get(query) { return makeRequest(this._store._tx, this, this._target(), "get", arguments); }
    getKey(query) { return makeRequest(this._store._tx, this, this._target(), "getKey", arguments); }
    getAll(query, count) { return makeRequest(this._store._tx, this, this._target(), "getAll", arguments); }
    getAllKeys(query, count) { return makeRequest(this._store._tx, this, this._target(), "getAllKeys", arguments); }
    count(query) { return makeRequest(this._store._tx, this, this._target(), "count", arguments); }
    openCursor(query, direction) { return openCursor(this._store._tx, this, this._target(), "openCursor", arguments); }
    openKeyCursor(query, direction) { return openCursor(this._store._tx, this, this._target(), "openKeyCursor", arguments); }
  }

  // The cursor's position comes from Firefox at each step; its request fires again (IDBCursor.cpp)
  class IDBCursor {
    constructor(token) {
      brand(this, IDBCursor);
      if (token !== INTERNAL) throw new TypeError("Illegal constructor.");
    }
    _init(request, source, tx, id, direction) {
      this._request = request;
      this._source = source;
      this._tx = tx;
      this._id = id;
      this._direction = direction;
      this._haveValue = false;
      this._continueCalled = false;
    }
    _apply(r) {
      this._continueCalled = false;
      this._haveValue = r.result !== null;
      if (r.result === null) {
        this._request._setResult(null);
        return;
      }
      this._key = decodeValue(r.key);
      this._primaryKey = decodeValue(r.primaryKey);
      if ("value" in r) this._value = decodeValue(r.value);
      this._request._setResult(this);
    }
    get source() { return this._source; }
    get direction() { return this._direction; }
    get key() { return this._key; }
    get primaryKey() { return this._primaryKey; }
    get request() { return this._request; }
    // The checks Gecko makes on the cursor's own state (IDBTypedCursor::Continue, Advance,
    // ContinuePrimaryKey, Update, Delete), in its order. Those it makes first are left to Firefox's
    // cursor: an inactive transaction, a zero count, a primary key on the wrong cursor. Firefox's
    // cursor is already at its next position once the bridge answers, so it cannot tell whether this
    // one has been delivered.
    _checkState(method, args) {
      const tx = this._tx;
      if (method === "advance" && !(Number(args[0]) >= 1)) return;
      if (tx._state !== "active") return;
      const write = method === "update" || method === "delete";
      if (write && tx._mode === "readonly") throw new DOMException(IDB_MSG.ReadOnlyError, "ReadOnlyError");
      if (method === "continuePrimaryKey" && (this._source instanceof IDBObjectStore || (this._direction !== "next" && this._direction !== "prev"))) return;
      if (!this._haveValue || this._continueCalled || (write && !(this instanceof IDBCursorWithValue))) {
        throw new DOMException(IDB_MSG.NotAllowed, "InvalidStateError");
      }
    }
    _move(method, args) {
      this._checkState(method, args);
      const tx = this._tx;
      const reply = idb("cursor", { tx: tx._id, cursor: this._id, method, args: arrayFrom(args, encodeArg), inactive: tx._state !== "active" });
      // IDBRequest::Reset
      this._request._readyState = "pending";
      this._request._result = undefined;
      this._continueCalled = true;
      tx._request(this._request, reply, r => this._apply(r));
    }
    advance(count) { this._move("advance", arguments); }
    continue(key) { this._move("continue", arguments); }
    continuePrimaryKey(key, primaryKey) { this._move("continuePrimaryKey", arguments); }
    update(value) { this._checkState("update", arguments); return makeRequest(this._tx, this, { cursor: this._id }, "update", arguments); }
    delete() { this._checkState("delete", arguments); return makeRequest(this._tx, this, { cursor: this._id }, "delete", arguments); }
  }
  class IDBCursorWithValue extends IDBCursor {
    get value() { return this._value; }
  }

  class IDBDatabase extends EventTarget {
    constructor(token, info) {
      if (token !== INTERNAL) throw new TypeError("Illegal constructor.");
      super();
      brand(this, IDBDatabase);
      this._id = info.id;
      this._name = info.name;
      this._version = info.version;
      this._stores = info.stores.slice();
      this._transactions = new Set();
      this._closed = false;
      this._versionChange = null;
      idbDatabases.set(this._id, this);
    }
    get name() { return this._name; }
    get version() { return this._version; }
    get objectStoreNames() { return stringList(this._stores); }
    transaction(storeNames, mode, options) {
      if (arguments.length < 1) throw new TypeError("IDBDatabase.transaction: At least 1 argument required, but only 0 passed");
      if (this._closed) throw new DOMException(IDB_MSG.InvalidStateError, "InvalidStateError");
      const stores = typeof storeNames === "string" ? [storeNames] : arrayFrom(storeNames, String);
      const args = { db: this._id, stores, mode: mode === undefined ? "readonly" : String(mode) };
      if (options && typeof options === "object" && options.durability !== undefined) args.durability = String(options.durability);
      const r = idb("transaction", args);
      return new IDBTransaction(INTERNAL, this, r.tx, r.mode, r.durability, r.stores);
    }
    close() {
      if (this._closed) return;
      this._closePending();
      idb("close", { db: this._id });
    }
    _closePending() {
      this._closed = true;
      idbDatabases.delete(this._id);
    }
    // a versionchange transaction that aborted: the database is back as it was, and closed
    _revert() {
      this._version = this._oldVersion;
      this._stores = this._oldStores;
      this._closePending();
    }
    _schema(method, args) {
      const tx = this._versionChange;
      if (!tx || tx._state === "finished") throw new DOMException(IDB_MSG.NotAllowed, "InvalidStateError");
      return idb("schema", objectAssign({ tx: tx._id, method, inactive: tx._state !== "active" }, args));
    }
    createObjectStore(name, options) {
      if (arguments.length < 1) throw new TypeError("IDBDatabase.createObjectStore: At least 1 argument required, but only 0 passed");
      const opts = {};
      if (options && typeof options === "object") {
        if (options.keyPath !== undefined) opts.keyPath = options.keyPath === null || typeof options.keyPath === "string" ? options.keyPath : arrayFrom(options.keyPath, String);
        if (options.autoIncrement !== undefined) opts.autoIncrement = !!options.autoIncrement;
      }
      const info = this._schema("createObjectStore", { name: String(name), options: opts });
      this._stores.push(info.name);
      const tx = this._versionChange;
      tx._info.set(info.name, info);
      const store = new IDBObjectStore(INTERNAL, tx, info);
      tx._stores.set(info.name, store);
      return store;
    }
    deleteObjectStore(name) {
      name = String(name);
      this._schema("deleteObjectStore", { name });
      this._stores = this._stores.filter(n => n !== name);
      this._versionChange._info.delete(name);
      this._versionChange._stores.delete(name);
    }
  }

  class IDBKeyRange {
    constructor(token, lower, upper, lowerOpen, upperOpen) {
      brand(this, IDBKeyRange);
      if (token !== INTERNAL) throw new TypeError("Illegal constructor.");
      this._lower = lower;
      this._upper = upper;
      this._lowerOpen = lowerOpen;
      this._upperOpen = upperOpen;
    }
    get lower() { return this._lower; }
    get upper() { return this._upper; }
    get lowerOpen() { return this._lowerOpen; }
    get upperOpen() { return this._upperOpen; }
    includes(key) {
      if (arguments.length < 1) throw new TypeError("IDBKeyRange.includes: At least 1 argument required, but only 0 passed");
      return idb("includes", { range: encodeArg(this), key: encodeArg(key) });
    }
    // Firefox checks the keys and their order (DataError); the bounds are the keys as Firefox converts them
    static _make(method, args, lower, upper, lowerOpen, upperOpen) {
      idb("keyRange", { method, args: arrayFrom(args, encodeArg) });
      const copy = k => (k === undefined ? undefined : decodeValue(encodeKey(k)));
      return new IDBKeyRange(INTERNAL, copy(lower), copy(upper), lowerOpen, upperOpen);
    }
    static only(value) { return IDBKeyRange._make("only", arguments, value, value, false, false); }
    static lowerBound(lower, open = false) { return IDBKeyRange._make("lowerBound", arguments, lower, undefined, !!open, true); }
    static upperBound(upper, open = false) { return IDBKeyRange._make("upperBound", arguments, undefined, upper, true, !!open); }
    static bound(lower, upper, lowerOpen = false, upperOpen = false) {
      return IDBKeyRange._make("bound", arguments, lower, upper, !!lowerOpen, !!upperOpen);
    }
  }

  // An open or delete request's states, as Firefox fires them, each delivered as a task
  function openStep(request, fid, state, isDelete, waits = 0) {
    afterIdb(() => {
      switch (state.kind) {
        case "pending":
          // still running in Firefox (blocked by another connection): ask again, for a while
          if (waits < 30) idbRetry(() => openWait(request, fid, isDelete, waits + 1));
          return;
        case "blocked": {
          // Firefox's side cannot close a connection for the page, so it reports blocked; Gecko fires
          // it only when a connection is still open once the versionchange events have run
          const open = [...versionChangeSent].some(db => !db._closed);
          versionChangeSent.clear();
          if (open) request.dispatchEvent(trustEvent(new IDBVersionChangeEvent("blocked", { oldVersion: state.oldVersion, newVersion: state.newVersion })));
          openWait(request, fid, isDelete, waits);
          return;
        }
        case "error":
          request._setError(idbException(state.error));
          request.dispatchEvent(trustEvent(new Event("error", { bubbles: true, cancelable: true })));
          return;
        case "success":
          if (isDelete) {
            request._setResult(undefined);
            request.dispatchEvent(trustEvent(new IDBVersionChangeEvent("success", { oldVersion: state.oldVersion, newVersion: null })));
          } else {
            let db = request._result;
            if (db instanceof IDBDatabase) {
              db._version = state.db.version;
              db._stores = state.db.stores.slice();
            } else db = new IDBDatabase(INTERNAL, state.db);
            request._transaction = null;
            request._setResult(db);
            request.dispatchEvent(trustEvent(new Event("success")));
          }
          return;
        case "upgradeneeded": {
          // IDBOpenDBRequest's upgradeneeded with a versionchange transaction (CreateVersionChange)
          const db = new IDBDatabase(INTERNAL, state.db);
          db._oldVersion = state.oldVersion;
          db._oldStores = state.db.stores.slice();
          const tx = new IDBTransaction(INTERNAL, db, state.tx, "versionchange", "default", []);
          db._versionChange = tx;
          request._transaction = tx;
          request._setResult(db);
          tx._onFinish = () => {
            request._transaction = null;
            openWait(request, fid, false, 0);
          };
          const event = new IDBVersionChangeEvent("upgradeneeded", { oldVersion: state.oldVersion, newVersion: state.newVersion });
          request.dispatchEvent(trustEvent(event));
          if (events.recordOf(event)._exceptionWasRaised) tx._abort(new DOMException(IDB_MSG.AbortError, "AbortError"));
          return;
        }
      }
    });
  }
  function openWait(request, fid, isDelete, waits) {
    openStep(request, fid, idb("openWait", { req: fid }).state, isDelete, waits);
  }

  class IDBFactory {
    constructor(token) {
      brand(this, IDBFactory);
      if (token !== INTERNAL) throw new TypeError("Illegal constructor.");
    }
    open(name, version) {
      if (arguments.length < 1) throw new TypeError("IDBFactory.open: At least 1 argument required, but only 0 passed");
      const args = { name: String(name) };
      if (version !== undefined) args.version = version;
      const r = idb("open", args);
      const request = new IDBOpenDBRequest(INTERNAL, null, null);
      openStep(request, r.req, r.state, false);
      return request;
    }
    deleteDatabase(name) {
      if (arguments.length < 1) throw new TypeError("IDBFactory.deleteDatabase: At least 1 argument required, but only 0 passed");
      const r = idb("deleteDatabase", { name: String(name) });
      const request = new IDBOpenDBRequest(INTERNAL, null, null);
      openStep(request, r.req, r.state, true);
      return request;
    }
    databases() {
      return new Promise((resolve, reject) => {
        let list;
        // (task 30f05) settle tasks, which a persistent checkpoint saves
        try { list = idb("databases", {}); } catch (e) { queueTask(settleTask(reject, e)); return; }
        queueTask(settleTask(resolve, list));
      });
    }
    cmp(a, b) {
      if (arguments.length < 2) throw new TypeError(`IDBFactory.cmp: At least 2 arguments required, but only ${arguments.length} passed`);
      return idb("cmp", { a: encodeArg(a), b: encodeArg(b) });
    }
  }
  for (const C of [IDBFactory, IDBDatabase, IDBTransaction, IDBObjectStore, IDBIndex, IDBCursor, IDBCursorWithValue, IDBKeyRange,
                   IDBRequest, IDBOpenDBRequest, IDBVersionChangeEvent, DOMStringList]) {
    defineOwn(C.prototype, Symbol.toStringTag, { value: C.name, configurable: true });
    define(global, C.name, C);
  }
  idbFactory.value = new IDBFactory(INTERNAL);
  // the registry hibernation must look at: open databases and their live transactions
  global.__mrt.indexedDB = () => arrayFrom(idbDatabases.values(), db => ({ name: db.name, version: db.version, transactions: db._transactions.size }));
  // what a drop of the bridge tab would lose: the transactions not finished, of open or closed
  // databases, and the answers Firefox has not given yet (realsite's MRT_BRIDGE_DROP waits for none)
  global.__mrt.indexedDBLive = () => idbLiveTx.size + idbAwaited.size;
  // @END indexeddb
  }, ["IDBFactory", "IDBDatabase", "IDBTransaction", "IDBObjectStore", "IDBIndex", "IDBCursor", "IDBCursorWithValue", "IDBKeyRange", "IDBRequest", "IDBOpenDBRequest", "DOMStringList"]);
  // (an accessor from the start, as the window's and a worker's guards make the attribute anyway)
  getter(global, "indexedDB", () => { ensureIndexedDB(); return idbFactory.value; });
  global.__mrt.indexedDB = () => [];
  global.__mrt.indexedDBLive = () => 0;

  // ---- Trusted Types at the sinks (GAPS B91; Gecko's TrustedTypeUtils.cpp) ----
  //
  // The document's CSP as Firefox parsed it: the page's from the bridge tab (env.csp), and a frame
  // whose document is about:blank or about:srcdoc inherits its parent's (its policy container).
  // Frames from the network and workers have none here (GAPS B91). In a window that requires Trusted
  // objects (require-trusted-types-for 'script'), each sink's value goes through the compliance check
  // (prelude.js's trustedTypes.compliant): a Trusted object of the sink's type gives its string, any
  // other value the default policy's, or a violation. Elsewhere the sinks take Trusted objects as the
  // strings they stringify to, as they did. eval and Function are checked by the C++ layer's hooks.
  if (!isWorker) {
    const tt = global.__mrt.trustedTypes;
    const inherited = isFrameWindow && pageURL.protocol === "about:" ? global.parent.__mrt.trustedTypes.policies : null;
    tt.setPolicies(inherited || (isFrameWindow ? [] : env.csp || []));
    if (tt.requireState() > 0) {
      // a sink's own work may use another sink (a script's src setter sets the attribute): only the
      // outer one checks, as each is one sink in Gecko
      let inSink = 0;
      const checked = (value, type, sink, context) => (inSink ? value : tt.compliant(value, type, sink, context));
      const within = f => { inSink++; try { return f(); } finally { inSink--; } };
      // a setter whose value is checked (the error's context names the interface that declares it)
      const setterSink = (proto, name, type, sink, iface = sink.split(" ")[0]) => {
        const d = objectGetOwnPropertyDescriptor(proto, name);
        if (!d || !d.set) return;
        const set = d.set;
        defineOwn(proto, name, { ...d, set: { [name](v) { const s = checked(v, type, sink, `${iface}.${name} setter`); within(() => set.call(this, s)); } }[name] });
      };
      // a method whose argument at `index` is checked (all of them for document.write)
      const methodSink = (proto, name, index, type, sink) => {
        const f = proto[name];
        if (typeof f !== "function") return;
        const context = sink.split(" ")[0] + "." + name;
        const wrapped = { [name](...args) {
          // document.write(...text) (Document::WriteCommon): the arguments joined, trusted when each
          // is a TrustedHTML, else checked as one string
          if (index < 0) {
            const data = args.map(a => tt.dataOf(a, type));
            args = [data.every(d => d !== undefined) ? data.join("") : checked(args.length === 1 ? args[0] : args.join(""), type, sink, context)];
          }
          else if (args.length > index) args[index] = checked(args[index], type, sink, context);
          return within(() => f.apply(this, args));
        } }[name];
        defineOwn(wrapped, "length", { value: f.length });
        define(proto, name, wrapped);
      };
      setterSink(Element.prototype, "innerHTML", "TrustedHTML", "Element innerHTML");
      setterSink(ShadowRoot.prototype, "innerHTML", "TrustedHTML", "ShadowRoot innerHTML");
      setterSink(Element.prototype, "outerHTML", "TrustedHTML", "Element outerHTML");
      methodSink(Element.prototype, "insertAdjacentHTML", 1, "TrustedHTML", "Element insertAdjacentHTML");
      methodSink(Range.prototype, "createContextualFragment", 0, "TrustedHTML", "Range createContextualFragment");
      methodSink(DOMParser.prototype, "parseFromString", 0, "TrustedHTML", "DOMParser parseFromString");
      methodSink(Document.prototype, "write", -1, "TrustedHTML", "Document write");
      methodSink(Document.prototype, "writeln", -1, "TrustedHTML", "Document writeln");
      setterSink(HTMLIFrameElement.prototype, "srcdoc", "TrustedHTML", "HTMLIFrameElement srcdoc");
      setterSink(HTMLScriptElement.prototype, "src", "TrustedScriptURL", "HTMLScriptElement src");
      setterSink(HTMLScriptElement.prototype, "text", "TrustedScript", "HTMLScriptElement text");
      // HTMLScriptElement's own textContent and innerText (HTMLScriptElement.webidl)
      for (const [name, from] of [["textContent", Node.prototype], ["innerText", HTMLElement.prototype]]) {
        const d = objectGetOwnPropertyDescriptor(from, name);
        if (d) defineOwn(HTMLScriptElement.prototype, name, { ...d, set: { [name](v) {
          const s = checked(v, "TrustedScript", "HTMLScriptElement " + name, `HTMLScriptElement.${name} setter`);
          within(() => d.set.call(this, s));
        } }[name] });
      }
      // the attributes that are sinks (GetTrustedTypesCompliantAttributeValue): event handlers, an
      // iframe's srcdoc, a script's src
      const NS = { "http://www.w3.org/1999/xhtml": "html", "http://www.w3.org/2000/svg": "svg", "http://www.w3.org/1998/Math/MathML": "mathml" };
      const attributeValue = (el, name, attrNs, value, context) => {
        const ns = NS[el.namespaceURI];
        const data = ns && tt.dataForAttribute(el.localName, ns, name, attrNs);
        return data ? checked(value, data[0], data[1], context) : value;
      };
      const setAttribute = Element.prototype.setAttribute;
      define(Element.prototype, "setAttribute", { setAttribute(name, value) {
        if (arguments.length < 2) return setAttribute.apply(this, arguments);
        // an HTML element in an HTML document matches its attributes' names in lower case
        const n = this.namespaceURI === "http://www.w3.org/1999/xhtml" ? String(name).toLowerCase() : String(name);
        return setAttribute.call(this, name, attributeValue(this, n, "none", value, "Element.setAttribute"));
      } }.setAttribute);
      const setAttributeNS = Element.prototype.setAttributeNS;
      if (typeof setAttributeNS === "function") define(Element.prototype, "setAttributeNS", { setAttributeNS(ns, qname, value) {
        if (arguments.length < 3) return setAttributeNS.apply(this, arguments);
        const attrNs = ns === null || ns === "" ? "none" : String(ns) === "http://www.w3.org/1999/xlink" ? "xlink" : null;
        const local = String(qname).slice(String(qname).indexOf(":") + 1);
        return setAttributeNS.call(this, ns, qname, attrNs ? attributeValue(this, local, attrNs, value, "Element.setAttributeNS") : value);
      } }.setAttributeNS);
    }
  }

  // ---- the missing-API log ----

  // For every name Firefox has and the mini runtime does not: counted when a script reads it or
  // tests for it with `in`, and still missing to the script (undefined, and `in` is false). A proxy
  // at the end of the prototype chains sees exactly those lookups, since nothing before it has the
  // name: one after EventTarget.prototype (the window, documents and nodes), one after navigator.
  // (A getter per name, as before session 38, made `in` true and broke feature detection.)
  const missing = share("missing", () => new Map());
  function logMissingAt(end, lists) {
    const labels = new Map();  // name -> [[label, test of the receiver]]
    for (const [label, holder, names, isReceiver] of lists) {
      for (const name of names) {
        if (name in holder || name === "constructor") continue;
        if (!labels.has(name)) labels.set(name, []);
        labels.get(name).push([label, isReceiver]);
      }
    }
    const count = (name, receiver) => {
      const candidates = typeof name === "string" && labels.get(name);
      if (!candidates) return;
      // the label of the receiver's kind; `in` has no receiver, so the first one
      const hit = (receiver !== undefined && candidates.find(([, is]) => is(receiver))) || candidates[0];
      const key = hit[0] + "." + name;
      missing.set(key, (missing.get(key) || 0) + 1);
    };
    const target = objectGetPrototypeOf(end);
    objectSetPrototypeOf(end, new Proxy(target, {
      has(t, name) { count(name); return reflectHas(t, name); },
      get(t, name, receiver) { count(name, receiver); return reflectGet(t, name, receiver); },
    }));
  }

  // ---- what the driver calls ----

  // ---- The bridge tab as the page's screen (realsite --interactive, SPEC decision 25) ----
  //
  // The bridge tab shows a copy of this document, which Firefox draws (the tab has JS off). Each
  // node sent has an id; `sent` keeps per node what the tab has (its attributes, text, child ids and
  // sheet edit count), and a flush walks the document and sends what differs, in order:
  //   ["c", parent, [child, ...]]  the parent's children: an id for a node the tab has, a spec for a
  //                                new one ({i, n: name, s: namespace, a: attributes, c: children,
  //                                r: open shadow root} for an element, {i, t} text, {i, m} comment)
  //   ["a", id, [[name, value], ...]]  an element's attributes ([name, value, namespace] for one in a
  //                                namespace, as SVG's xlink:href: B426)
  //   ["d", id, data]               a text or comment node's data
  //   ["s", id, [rule text, ...]]   the rules of a <style> or <link>'s sheet a script changed
  //   ["adopted-root", id, sheets]  shadow adopted sheets ({text, media, disabled}), also in root specs
  //   ["r", host, spec]             an open shadow root attached since
  //   ["u", href]                   the document's URL, after pushState or replaceState
  //   ["history", index, count, ack] HTTP toolbar history availability and completed command task
  //   ["adopted", text]             the document's adopted sheets, as one <style> in the tab
  //   ["escroll", id, x, y, seq]    an element scroll container the page scrolled (elementScroll)
  //   ["focus", id, seq]            the element the page focused, or 0 for none (focus)
  //   ["v", id, value, checked]     a form control's value and checkedness, once they are not what
  //                                 its attributes and text give
  //   ["f", id, spec or null]       (HTTP viewer) the document of a frame element now, or none
  //   ["fu", id, url]               (HTTP viewer) a frame document's base URL, changed since
  //   ["fadopted", id, text]        (HTTP viewer) a frame document's adopted sheets, as one <style>
  // In the HTTP viewer a frame element of a window of this runtime carries its document as `f`:
  // {i, u (its base URL), c (its children), adopted}, walked by that window's own code (the copy has
  // each node once, so the windows share this state, and ids are unique across the documents).
  // A walk rather than a MutationObserver: it also sees CSSOM edits and nodes changed while out of
  // the document, and puts no observer beside the page's. <noscript> is a comment (the tab has JS
  // off, and would show its contents). The document is id 0.
  // (`byId`: each id's node at the last flush, for the owner's input, which names nodes by id;
  // `windows`: the window that mirrored each node, whose fireInput runs the input on it (a frame's).
  // Unlike `sent` it outlives a detach, so input queued before one still reaches its frame.)
  const mirror = share("viewerMirror", () => ({ on: false, next: 1, ids: new WeakMap(), windows: new WeakMap(), snapshot: null, pendingSnapshot: null, sent: new WeakMap(), byId: new Map(), last: -Infinity, href: "", adopted: "", history: "", historyAck: 0,
    full: true, removed: [], controls: new Set(), frames: new Set(), roots: new Set(), resync: new Set(), templates: new WeakMap(),
    images: new WeakMap(), resourcesTouched: new Set(), styles: new WeakMap() }));
  // A frame runtime of the HTTP viewer (B201, task d0ea9; the driver's env `remoteFrame`, its frame
  // id): its document is a frame of the page's copy, which has one id space for every runtime, so its
  // ids start at its own base (http_viewer.py REMOTE_BASE), and its flush sends its document as
  // ["rf", frame id, spec or id] in place of the page's top-level ops
  const remoteFrame = !isWorker && env.httpViewer && env.remoteFrame ? env.remoteFrame : null;
  const REMOTE_BASE = 1e9;
  if (remoteFrame !== null && mirror.next < remoteFrame * REMOTE_BASE) mirror.next = remoteFrame * REMOTE_BASE + 1;
  const XHTML = "http://www.w3.org/1999/xhtml";
  // the DOM's own methods, as they were before the page's scripts, which may wrap them
  const domOwn = (proto, name) => {
    const d = objectGetOwnPropertyDescriptor(proto, name);
    return d ? (d.get || d.value) : null;
  };
  // (none in a worker, which has no DOM)
  const DOM_OWN = typeof Element === "undefined" ? {} : {
    attributeNames: domOwn(Element.prototype, "getAttributeNames"), attribute: domOwn(Element.prototype, "getAttribute"),
    attributeNode: domOwn(Element.prototype, "getAttributeNode"),
    attrNamespace: typeof Attr === "undefined" ? null : domOwn(Attr.prototype, "namespaceURI"),
    childNodes: domOwn(Node.prototype, "childNodes"), shadowRoot: domOwn(Element.prototype, "shadowRoot"),
    parentNode: domOwn(Node.prototype, "parentNode"),
    inputValue: domOwn(HTMLInputElement.prototype, "value"), inputChecked: domOwn(HTMLInputElement.prototype, "checked"),
    textareaValue: domOwn(HTMLTextAreaElement.prototype, "value"),
    setInputValue: objectGetOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set,
    setInputChecked: objectGetOwnPropertyDescriptor(HTMLInputElement.prototype, "checked").set,
    setTextareaValue: objectGetOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set,
  };
  const domCall = (fn, self, ...args) => (fn ? reflectApply(fn, self, args) : undefined);
  const childNodes = node => domCall(DOM_OWN.childNodes, node) || node.childNodes;
  const shadowOf = el => (DOM_OWN.shadowRoot ? domCall(DOM_OWN.shadowRoot, el) : el.shadowRoot);
  const isTemplate = node => node.nodeType === 1 && node.localName === "template" && node.namespaceURI === XHTML;
  const mirrorKids = node => {
    if (!isTemplate(node)) return childNodes(node);
    mirror.templates.set(node.content, node);
    return childNodes(node.content);
  };
  // The node at the top of the copy's tree that has `node`: up through parents, a shadow root's host
  // and a template's contents' template. The page's document when the copy has the node there.
  const mirrorRootOf = node => {
    for (let n = node; ;) {
      const p = domCall(DOM_OWN.parentNode, n);
      if (p) { n = p; continue; }
      const up = n.nodeType === 11 ? (n.host || mirror.templates.get(n)) : null;
      if (!up) return n;
      n = up;
    }
  };
  const isNoscript = node => node.nodeType === 1 && node.localName === "noscript" && node.namespaceURI === XHTML;
  // An element's attributes as [qualified name, value], and the namespace third for one that has
  // one (B426): the copy sets that one with setAttributeNS, or Facebook's SVG <image xlink:href>
  // avatars get a no-namespace "xlink:href" there and load nothing.
  //
  // Only a prefixed name or "xmlns" is looked up (its Attr node), so a plain attribute costs nothing
  // more. One a script put in a namespace without a prefix (setAttributeNS(ns, "href")) goes as a
  // plain attribute.
  const attrList = el => domCall(DOM_OWN.attributeNames, el).map(a => {
    const v = domCall(DOM_OWN.attribute, el, a) ?? "";
    if (a !== "xmlns" && !a.includes(":")) return [a, v];
    const node = domCall(DOM_OWN.attributeNode, el, a);
    const ns = node ? domCall(DOM_OWN.attrNamespace, node) : null;
    return ns ? [a, v, ns] : [a, v];
  });
  // A media element's resource through the API process (HTTP viewer, GAPS B172): the src of a
  // <video>, an <audio> or a <source> in one goes to the viewer as a URL of the viewer service
  // (http_viewer.py /media/<handle>), which loads it with this page's origin and cookie jar; a
  // runtime Blob's bytes go along, as the src setter took them (`_mediaBlob`), else as the table
  // has them now (a URL revoked since still loads for Gecko's RELEASING_TIMER, `parsedLive`; one
  // set with setAttribute and revoked longer ago does not). One handle per element, its value and
  // crossorigin; it is
  // released when they change or the element is collected. A MediaSource's blob: URL, or one this
  // runtime does not hold, goes as it is (the viewer's MediaSource has its own).
  // The viewer's proxy-resources option (task 6ba8a; env.proxyResources, tools/view.py
  // --proxy-resources): the copy loads no display resource from the page's site or any other. Each
  // URL it would load (an <img>'s src and srcset, a <picture>'s sources, a poster, a <track>, an SVG
  // image, a stylesheet <link>, and every URL of the CSS it gets: <style> text, style attributes,
  // sheets the CSSOM edited, adopted sheets) becomes a URL of the viewer service, which fetches it
  // through the API process as this document's load (http_viewer.py: its origin, referrer and
  // policies, cookie jar and partition). This document has one context handle there (`kind:
  // "context"`), and a resource's URL is the handle's URL with a base64url JSON payload: {u: the URL
  // without its fragment, k: its kind (image, style, font, track), c: its crossorigin, r: its
  // referrer when it is not the document's, p: its referrerpolicy}; the fragment stays outside, for
  // the copy (an SVG view). The service rewrites a stylesheet's own URLs the same way
  // (http_viewer.py proxy_css), with the sheet as referrer. The copy's frame CSP allows only the
  // service, so a URL missed here fails to load rather than going to the site. Other <link>s
  // (preload, preconnect, icon) lose their href, and links their host (`link` in proxyAttrs, B437).
  // Media srcs keep their own handles (mediaResources).
  const proxyMode = () => !!(env.httpViewer && env.proxyResources);
  const proxied = { ctx: undefined, prefix: "", ref: "", css: new Map(), urls: new Map() };
  // this document's context URL, made at its first use; null when the service refused it
  function proxyContext() {
    if (proxied.ctx === undefined) {
      let r = null;
      try { r = bridge("mediaResource", { kind: "context" }); } catch (e) {}
      proxied.ctx = r && typeof r.url === "string" ? r.url : null;
      proxied.ref = referrerURL();
      if (proxied.ctx) proxied.prefix = proxied.ctx.slice(0, proxied.ctx.indexOf("/media/") + 7);
    }
    return proxied.ctx;
  }
  const base64url = text => btoa(text).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  // `value` (resolved against `base`) as the service URL that loads it as `kind`; a value that is
  // no http(s) URL (data:, blob:, a fragment) or is the service's already stays as it is. The last
  // 4096 answers are kept: each walk of an element asks again.
  function proxyURL(value, base, kind, cors, policy, referrer) {
    if (typeof value !== "string" || !/\S/.test(value)) return value;
    const key = jsonStringify([value, base, kind, cors, policy || "", referrer || referrerURL()]);
    let known = proxied.urls.get(key);
    if (known === undefined) {
      known = proxyURLNow(value, base, kind, cors, policy, referrer);
      if (proxied.urls.size >= 4096) proxied.urls.delete(proxied.urls.keys().next().value);
      proxied.urls.set(key, known);
    }
    return known;
  }
  function proxyURLNow(value, base, kind, cors, policy, referrer) {
    let url;
    try { url = new URL(value.trim(), base); } catch (e) { return value; }
    if (url.protocol !== "http:" && url.protocol !== "https:") return value;
    const ctx = proxyContext();
    if (!ctx) return "about:invalid";
    if (url.href.startsWith(proxied.prefix)) return value;
    const hash = url.hash;
    url.hash = "";
    const p = { u: url.href, k: kind };
    if (cors !== null && cors !== undefined) p.c = cors;
    const ref = referrer || referrerURL();
    if (ref !== proxied.ref) p.r = ref;
    if (policy) p.p = policy;
    return ctx + "/" + base64url(jsonStringify(p)) + hash;
  }
  // `text` (CSS) with each URL it loads a service URL (http_viewer.py proxy_css, which this
  // follows): an @import's kind style, a url() in @font-face font, any other image; comments,
  // strings and fragment-only URLs as written. The last 256 answers are kept: adopted sheets'
  // texts are compared at every flush.
  function proxyCSS(text, base, referrer) {
    if (!proxyMode() || typeof text !== "string" || !/url\(|@import|image-set\(/i.test(text)) return text;
    const key = base + "\n" + (referrer || "") + "\n" + text;
    const known = proxied.css.get(key);
    if (known !== undefined) return known;
    const fonts = [];
    for (const m of text.matchAll(/@font-face\s*\{/gi)) {
      const end = text.indexOf("}", m.index);
      fonts.push([m.index, end < 0 ? text.length : end]);
    }
    const resolve = (raw, kind) => {
      const value = raw.replace(/\\([0-9a-fA-F]{1,6})[ \t\n]?|\\\n|\\([\s\S])/g, (m, hex, ch) => (hex ? String.fromCodePoint(Math.min(parseInt(hex, 16), 0x10ffff) || 0xfffd) : ch === undefined ? "" : ch)).trim();
      if (value === "" || value.startsWith("#")) return null;
      const out = proxyURL(value, base, kind, null, "", referrer);
      if (out === value) return null;
      return '"' + out.replace(/[\\"]/g, "\\$&").replace(/\n/g, "\\a ") + '"';
    };
    const unquote = q => q.slice(1, -1);
    const out = text.replace(cssURLPattern, (whole, imported, setName, setArgs, dq, sq, bare, at) => {
      if (imported !== undefined) { const r = resolve(unquote(imported), "style"); return r === null ? whole : "@import " + r; }
      if (setName !== undefined) {
        return setName + setArgs.replace(/"(?:[^"\\\n]|\\[\s\S])*"|'(?:[^'\\\n]|\\[\s\S])*'|\burl\([^)]*\)/gi, m => {
          if (m[0] === '"' || m[0] === "'") { const r = resolve(unquote(m), "image"); return r === null ? m : r; }
          return proxyCSS(m, base, referrer);
        }) + ")";
      }
      const raw = dq !== undefined ? dq : sq !== undefined ? sq : bare;
      if (raw === undefined) return whole;
      const kind = /@import\s*$/i.test(text.slice(mathMax(0, at - 32), at)) ? "style" : fonts.some(([s, e]) => at > s && at < e) ? "font" : "image";
      const r = resolve(raw, kind);
      return r === null ? whole : "url(" + r + ")";
    });
    if (proxied.css.size >= 256) proxied.css.delete(proxied.css.keys().next().value);
    proxied.css.set(key, out);
    return out;
  }
  // a text node's data for the copy: a <style>'s CSS with its URLs the service's
  const mirrorData = node => {
    if (!proxyMode()) return node.data;
    const p = domCall(DOM_OWN.parentNode, node);
    return p && p.nodeType === 1 && p.localName === "style" ? proxyCSS(node.data, document.baseURI) : node.data;
  };
  const LINK_RESOURCE_ATTRS = ["href", "imagesrcset", "imagesizes"];
  // an element's attributes (as mirrorAttrs made them) with the URLs the copy would load the
  // service's
  function proxyAttrs(el, a) {
    const base = document.baseURI, html = el.namespaceURI === XHTML, name = el.localName;
    const cors = el.getAttribute("crossorigin"), policy = el.getAttribute("referrerpolicy") || "";
    const image = v => proxyURL(v, base, "image", cors, policy);
    const srcset = v => {
      let out = v;
      for (const [u, start, end] of srcsetURLs(v).reverse()) out = out.slice(0, start) + image(u) + out.slice(end);
      return out;
    };
    // A link's target without its host (GAPS B437): Firefox looks up the host of every link in an
    // http: document (DNS prefetch) and opens a connection to it when the link is hovered, focused
    // or pressed, before any listener of the copy could stop it. An http(s) target goes to the copy
    // as "about:blank#" and the value as written: still a link (focusable, :any-link, Enter and
    // clicks fire and are forwarded to this runtime, which follows it), its target readable in the
    // status bar and to [href*=] and [href$=] selectors, but with no host to contact. Other schemes
    // (mailto:, blob:) contact none and stay.
    const link = v => {
      try { return /^https?:$/.test(new URL(v.trim(), base).protocol) ? "about:blank#" + v.trim() : v; } catch (e) { return v; }
    };
    let rel = "";
    if (html && name === "link") rel = (el.getAttribute("rel") || "").toLowerCase();
    const sheet = /(^|\s)stylesheet(\s|$)/.test(rel);
    const out = [];
    for (const e of a) {
      const [n, v] = e, lower = n.toLowerCase();
      let value = v;
      if (lower === "style") value = proxyCSS(v, base);
      else if (html) {
        if (name === "link" && LINK_RESOURCE_ATTRS.includes(lower)) {
          if (!sheet) continue;
          // (a data: href is styleAttrs's, its URLs already the service's)
          if (lower !== "href") continue;
          value = proxyURL(v, base, "style", cors, policy);
        }
        else if (lower === "src" && (name === "img" || (name === "input" && (el.getAttribute("type") || "").toLowerCase() === "image"))) value = image(v);
        else if (lower === "srcset" && (name === "img" || name === "source")) value = srcset(v);
        else if (lower === "poster" && name === "video") value = image(v);
        else if (lower === "background" && ["body", "table", "td", "th", "tr", "thead", "tbody", "tfoot"].includes(name)) value = image(v);
        else if (lower === "href" && (name === "a" || name === "area")) value = link(v);
        else if (lower === "src" && name === "track") {
          const media = el.parentNode && el.parentNode.nodeType === 1 ? el.parentNode.getAttribute("crossorigin") : null;
          value = proxyURL(v, base, "track", media);
        }
      } else if (el.namespaceURI === "http://www.w3.org/2000/svg" && (lower === "href" || lower === "xlink:href") && ["image", "feimage", "use"].includes(name.toLowerCase())) {
        if (!/^\s*#/.test(v)) value = image(v);
      } else if (el.namespaceURI === "http://www.w3.org/2000/svg" && (lower === "href" || lower === "xlink:href") && name === "a") {
        value = link(v);
      }
      out.push(value === v ? e : e.length > 2 ? [n, value, e[2]] : [n, value]);
    }
    return out;
  }
  // (canvas2d.js, webgl.js) the URL the viewer loads an image a canvas draws from: the service's
  // with the option, else none (it loads `url` itself)
  const viewerImageVia = (url, img) => (proxyMode() && !/^\s*(data|blob):/i.test(url)
    ? proxyURL(url, document.baseURI, "image", img.getAttribute("crossorigin"), img.getAttribute("referrerpolicy") || "") : undefined);
  const mediaResources = {
    held: new WeakMap(), released: [],
    finalizer: typeof FinalizationRegistry === "undefined" ? null : new FinalizationRegistry(h => mediaResources.released.push(h)),
    url(el, value, image) {
      const media = image || isMedia(el) ? el : el.parentNode;
      if (!/\S/.test(value) || (el._mediaSource && /^\s*blob:/i.test(value))) return value;
      const crossOrigin = media.getAttribute("crossorigin"), kind = image ? "image" : media.localName;
      const held = this.held.get(el);
      // a data: URL loads in the copy as it is (the /frame policy allows data: media; it needs no
      // origin or cookie jar). Dailymotion's autoplay probe plays a data: MP4 (task 4fee0)
      if (/^\s*data:/i.test(value)) { if (held) this.drop(el); return value; }
      if (held && held.value === value && held.crossOrigin === crossOrigin && held.kind === kind) return held.url;
      let url;
      try { url = new URL(value, document.baseURI).href; } catch (e) { return value; }
      const req = { url, crossOrigin, kind, release: this.released.splice(0) };
      if (image) req.referrerPolicy = el.getAttribute("referrerpolicy") || "";
      if (held && held.handle) req.release.push(held.handle);
      if (isBlobURL(url)) {
        const taken = el._mediaBlob && el._mediaBlob.url === url ? el._mediaBlob.entry : null;
        const entry = taken || __mrtBlobURL(2, url, global.origin, true, clockNow());
        if (!entry) return value;
        el._mediaBlob = null;
        objectAssign(req, { b64: toBase64(entry[0]), type: entry[1] });
      }
      let r = null;
      try { r = bridge("mediaResource", req); } catch (e) {}
      if (this.finalizer) this.finalizer.unregister(el);
      // a resource the viewer cannot have fails to load there, with the element's error event
      const next = { value, crossOrigin, kind, url: r ? r.url : "about:invalid", handle: r && r.handle };
      this.held.set(el, next);
      if (r && this.finalizer) this.finalizer.register(el, r.handle, el);
      return next.url;
    },
    // an element's handle given back (an <img> loaded directly again, GAPS B229)
    drop(el) {
      const held = this.held.get(el);
      if (!held) return;
      this.held.delete(el);
      if (this.finalizer) this.finalizer.unregister(el);
      if (held.handle) this.released.push(held.handle);
    },
    // the handles of collected elements, given back at a flush
    flush() {
      if (this.released.length) { try { bridge("mediaResource", { release: this.released.splice(0) }); } catch (e) {} }
    },
  };
  const isMediaSource = el => el.namespaceURI === XHTML && el.localName === "source" && el.parentNode &&
    el.parentNode.nodeType === 1 && isMedia(el.parentNode);
  // An <img> the viewer's copy could not load itself (GAPS B229): its browser loads it as a document
  // of the viewer service's origin, which a Cross-Origin-Resource-Policy refuses, as it would any
  // CORP-protected image of another site. The viewer says which URL failed ("viewer-image" input);
  // mirror.images keeps it for the element with the src and srcset it came from, and the copy gets
  // that URL (the src, or its candidate in srcset) as one of the viewer service's (mediaResources,
  // kind "image"), loaded through the API process with this document's origin, referrer and cookie
  // jar, so its CORP, CORS and cookies are the page's. A changed src or srcset loads directly again.
  // srcset's candidates with their places in it (HTML's srcset parsing, URLs only): [url, start, end]
  function srcsetURLs(text) {
    const out = [];
    if (!text) return out;
    let i = 0;
    while (i < text.length) {
      while (i < text.length && /[\s,]/.test(text[i])) i++;
      const start = i;
      while (i < text.length && !/\s/.test(text[i])) i++;
      let end = i;
      if (end === start) break;
      if (text[end - 1] === ",") {
        while (end > start && text[end - 1] === ",") end--;
        out.push([text.slice(start, end), start, end]);
        continue;
      }
      out.push([text.slice(start, end), start, end]);
      // the descriptors, to the next comma outside parentheses
      for (let depth = 0; i < text.length; i++) {
        if (text[i] === "(") depth++;
        else if (text[i] === ")") depth = mathMax(0, depth - 1);
        else if (text[i] === "," && !depth) break;
      }
    }
    return out;
  }
  // the record of the viewer's failed `url` for `el`, or null when neither its src nor a srcset
  // candidate is that URL (as the copy resolves it, against mirrorBase, or as this document does)
  function imageFailed(el, url) {
    const src = el.getAttribute("src"), srcset = el.getAttribute("srcset");
    const same = value => [document.baseURI, mirrorBase()].some(base => { try { return new URL(value, base).href === url; } catch (e) { return false; } });
    if (src !== null && /\S/.test(src) && same(src.trim())) return { src, srcset, url, at: null };
    const hit = srcsetURLs(srcset).find(([value]) => same(value));
    return hit ? { src, srcset, url, at: [hit[1], hit[2]] } : null;
  }
  function imageAttrs(el, a) {
    const r = mirror.images.get(el);
    if (!r) return a;
    if (r.src !== el.getAttribute("src") || r.srcset !== el.getAttribute("srcset")) {
      mirror.images.delete(el);
      mediaResources.drop(el);
      return a;
    }
    const url = mediaResources.url(el, r.url, true);
    return a.map(e => (e[0] === "src" && !r.at ? [e[0], url] : e[0] === "srcset" && r.at ? [e[0], e[1].slice(0, r.at[0]) + url + e[1].slice(r.at[1])] : e));
  }
  // A stylesheet <link> the viewer's copy could not load itself (B410): its browser asks for it as a
  // document of the viewer service's origin, a cross-site request, which a site can refuse (Discord
  // answers 403 to Sec-Fetch-Site: cross-site). The viewer says which URL failed ("viewer-style"
  // input); mirror.styles keeps the element with the href it came from, and the copy's href becomes
  // a data: URL of the rules this document loaded for it, each url() made absolute against the
  // sheet's URL, so the link keeps its place in the cascade and its fonts and images still come
  // from their own site. A changed href loads directly again.
  // the record of the viewer's failed `url` for `el`, or null when its href is not that URL
  function styleFailed(el, url) {
    const href = el.getAttribute("href");
    if (href === null || !/\S/.test(href)) return null;
    const same = [document.baseURI, mirrorBase()].some(base => { try { return new URL(href.trim(), base).href === url; } catch (e) { return false; } });
    return same ? { href, url, version: "", data: null } : null;
  }
  // `text` (a sheet's CSS, as the site wrote it or as Stylo serializes it) with each relative URL
  // made absolute against `base`: url() in any of its three forms, an @import's string and the
  // strings of image-set(). Comments and other strings are kept as they are, so a url( inside
  // `content: "..."` is not touched. A fragment-only URL (an SVG reference) stays relative.
  const cssURLPattern = new RegExp([
    String.raw`\/\*[\s\S]*?(?:\*\/|$)`,
    String.raw`@import\s+("(?:[^"\\\n]|\\[\s\S])*"|'(?:[^'\\\n]|\\[\s\S])*')`,
    String.raw`((?:-webkit-)?image-set\()([^()"']*(?:(?:\([^()]*\)|"(?:[^"\\\n]|\\[\s\S])*"|'(?:[^'\\\n]|\\[\s\S])*')[^()"']*)*)\)`,
    String.raw`\burl\(\s*(?:"((?:[^"\\\n]|\\[\s\S])*)"|'((?:[^'\\\n]|\\[\s\S])*)'|((?:[^)\s\\"']|\\[\s\S])*))\s*\)`,
    String.raw`"(?:[^"\\\n]|\\[\s\S])*"|'(?:[^'\\\n]|\\[\s\S])*'`,
  ].join("|"), "gi");
  function absoluteCSSURLs(text, base) {
    // a URL's text (CSS escapes undone) resolved and quoted again, or null to keep it as written
    const resolve = raw => {
      const value = raw.replace(/\\([0-9a-fA-F]{1,6})[ \t\n]?|\\\n|\\([\s\S])/g, (m, hex, ch) => (hex ? String.fromCodePoint(Math.min(parseInt(hex, 16), 0x10ffff) || 0xfffd) : ch === undefined ? "" : ch));
      if (value === "" || value.startsWith("#")) return null;
      try { return '"' + new URL(value, base).href.replace(/[\\"]/g, "\\$&").replace(/\n/g, "\\a ") + '"'; } catch (e) { return null; }
    };
    const unquote = q => q.slice(1, -1);
    return text.replace(cssURLPattern, (whole, imported, setName, setArgs, dq, sq, bare) => {
      if (imported !== undefined) { const r = resolve(unquote(imported)); return r === null ? whole : "@import " + r; }
      if (setName !== undefined) {
        // inside image-set(), a string is a URL as url() is
        return setName + setArgs.replace(/"(?:[^"\\\n]|\\[\s\S])*"|'(?:[^'\\\n]|\\[\s\S])*'|\burl\([^)]*\)/gi, m => {
          if (m[0] === '"' || m[0] === "'") { const r = resolve(unquote(m)); return r === null ? m : r; }
          return absoluteCSSURLs(m, base);
        }) + ")";
      }
      const raw = dq !== undefined ? dq : sq !== undefined ? sq : bare;
      if (raw === undefined) return whole;
      const r = resolve(raw);
      return r === null ? whole : "url(" + r + ")";
    });
  }
  // The copy gets the sheet's text as the site sent it (B412): the rules serialized again would
  // lose what Stylo here does not parse but the copy's Firefox does (Discord's app shell lays out
  // its columns with grid-template-columns: subgrid, GAPS C1). Once script changed the rules, the
  // text is no longer the sheet, and the copy gets the rules from the runtime's linked-sheet cache,
  // kept by node id (ownerSheet), not through `sheet`: that reads loadedLinks, a WeakSet of
  // reflectors, which forgets a link whose reflector GC collected (on Discord, 280 of 304 links
  // read null after the page's first idle GC). Either is taken again when script edits the sheet or
  // the link loads again (the CSSOM generation); while the runtime has neither, the copy keeps the
  // failed href and the next walk looks again.
  function styleAttrs(el, a) {
    const r = mirror.styles.get(el);
    if (!r) return a;
    if (r.href !== el.getAttribute("href")) { mirror.styles.delete(el); return a; }
    if (!inDocument(el)) return a;
    const version = (cssomEdits.get(el) || 0) + "/" + __mrtCssom(CSSOM.generation, el);
    if (r.version !== version || r.data === null) {
      let rules = __mrtCssom(CSSOM.sourceText, el);
      if (rules === "") try { rules = arrayFrom(ownerSheet(el).cssRules, rule => rule.cssText).join("\n"); } catch (e) {}
      r.version = version;
      r.data = rules === "" ? null : "data:text/css;charset=utf-8," + encodeURIComponent(proxyMode() ? proxyCSS(rules, r.url, r.url) : absoluteCSSURLs(rules, r.url));
    }
    return r.data === null ? a : a.map(e => (e[0] === "href" ? [e[0], r.data] : e));
  }
  // an element's attributes as the copy has them
  const mirrorAttrs = el => {
    const a = mirrorOwnAttrs(el);
    return env.httpViewer && proxyMode() ? proxyAttrs(el, a) : a;
  };
  const mirrorOwnAttrs = el => {
    const a = attrList(el);
    if (!env.httpViewer || el.namespaceURI !== XHTML) return a;
    if (el.localName === "img") return imageAttrs(el, a);
    if (el.localName === "link") return styleAttrs(el, a);
    if (!(isMedia(el) || isMediaSource(el))) return a;
    return a.map(e => (e[0] === "src" ? [e[0], mediaResources.url(el, e[1])] : e));
  };
  // (task 6ba8a) a sheet's rules as the copy gets them: their URLs relative to the sheet, and the
  // sheet as their referrer
  const sheetRules = el => {
    let rules;
    try { rules = arrayFrom(el.sheet ? el.sheet.cssRules : [], r => r.cssText); } catch (e) { return []; }
    if (!proxyMode()) return rules;
    let href = null;
    try { href = el.sheet ? el.sheet.href : null; } catch (e) {}
    return rules.map(r => proxyCSS(r, href || document.baseURI, href || undefined));
  };
  // a form control's value and checkedness as JSON (null for other elements), read with the DOM's
  // own getters (React puts a value property of its own on each input); and what the tab gives a new
  // one from its attributes and text
  const isControl = el => el.namespaceURI === XHTML && (el.localName === "input" || el.localName === "textarea");
  const controlState = el => (!isControl(el) ? null : el.localName === "input"
    ? jsonStringify([domCall(DOM_OWN.inputValue, el), domCall(DOM_OWN.inputChecked, el)])
    : jsonStringify([domCall(DOM_OWN.textareaValue, el), false]));
  const controlDefault = el => {
    if (el.localName === "textarea") return jsonStringify([el.textContent.replace(/\r\n?/g, "\n"), false]);
    const t = (el.getAttribute("type") || "").toLowerCase();
    const v = el.getAttribute("value") ?? (t === "checkbox" || t === "radio" ? "on" : "");
    return jsonStringify([v, el.hasAttribute("checked")]);
  };
  function mirrorControl(el, rec, ops) {
    const state = controlState(el);
    if (state !== null && state !== rec.v) { rec.v = state; ops.push(["v", rec.i, ...JSON.parse(state)]); }
  }
  // the spec of a node the tab does not have, its subtree's ids given now; a node the tab has (one
  // the page moved into a new parent) is its id, moved there and walked for what changed, so the
  // tab keeps its copy (a <video>'s copy holds what the tab plays, task 753cc)
  function mirrorSpec(node, ops) {
    const sent = mirror.sent.get(node);
    if (sent) { mirrorWalk(node, ops); return sent.i; }
    const i = mirror.ids.get(node) || mirror.next++;
    mirror.ids.set(node, i);
    if (node.nodeType === 3) { mirror.sent.set(node, { i, d: node.data }); return { i, t: mirrorData(node) }; }
    if (node.nodeType !== 1 || isNoscript(node)) {
      const data = node.nodeType === 8 ? node.data : "mrt-noscript";
      mirror.sent.set(node, { i, d: data, leaf: true });
      return { i, m: data };
    }
    if (env.httpViewer && isMedia(node)) mediaLink.els.set(i, new WeakRef(node));
    const a = mirrorAttrs(node);
    const rec = { i, a: jsonStringify(a), e: cssomEdits.get(node) || 0, k: "" };
    mirror.windows.set(node, global);
    mirror.sent.set(node, rec);
    mirror.byId.set(i, node);
    const spec = { i, n: node.localName, a };
    if (node.namespaceURI !== XHTML) spec.s = node.namespaceURI;
    const kids = arrayFrom(mirrorKids(node), k => mirrorSpec(k, ops));
    rec.k = kids.map(k => (typeof k === "number" ? k : k.i)).join(",");
    spec.c = kids;
    if (env.httpViewer && isFrameElement(node)) {
      const doc = mirrorFrame(node, ops);
      rec.f = doc ? (typeof doc === "number" ? doc : doc.i) : 0;
      if (doc) spec.f = doc;
      // a frame whose document is in another runtime: its frame id, which that runtime's "rf" names
      rec.rf = crossFrameOf.get(node) ?? null;
      if (rec.rf !== null) spec.rf = rec.rf;
      mirror.frames.add(node);
    }
    if (rec.e) ops.push(["s", i, sheetRules(node)]);
    if (isControl(node)) { rec.v = controlDefault(node); mirrorControl(node, rec, ops); mirror.controls.add(node); }
    const root = shadowOf(node);
    if (root) spec.r = mirrorRoot(root, ops);
    return spec;
  }
  // Each adopter has scoped state. Cache CSS serialization across roots sharing a sheet;
  // ordinary mirror ticks compare only identities, edit versions, media and disabled state.
  const mirrorAdoptedText = new WeakMap();
  function mirrorAdopted(root, rec) {
    const sheets = arrayFrom(root.adoptedStyleSheets);
    const state = sheets.map(s => [s._id, constructedEdits.get(s) || 0, s.media.mediaText, s.disabled]);
    const signature = jsonStringify(state);
    if (signature === rec.adopted) return null;
    rec.adopted = signature;
    return sheets.map((sheet, i) => {
      const version = state[i][1];
      let cached = mirrorAdoptedText.get(sheet);
      if (!cached || cached.version !== version) {
        cached = {version, text: proxyCSS(arrayFrom(sheet.cssRules, r => r.cssText).join("\n"), document.baseURI)};
        mirrorAdoptedText.set(sheet, cached);
      }
      return {text: cached.text, media: state[i][2], disabled: state[i][3]};
    });
  }
  function mirrorRoot(root, ops) {
    const i = mirror.ids.get(root) || mirror.next++;
    mirror.ids.set(root, i);
    const rec = { i, k: "" };
    mirror.sent.set(root, rec);
    mirror.byId.set(i, root);
    mirror.roots.add(root);
    const kids = arrayFrom(childNodes(root), k => mirrorSpec(k, ops));
    rec.k = kids.map(k => (typeof k === "number" ? k : k.i)).join(",");
    return { i, o: root.mode, c: kids, adopted: mirrorAdopted(root, rec) };
  }
  // a node the tab has: what changed in it and below it
  function mirrorWalk(node, ops) {
    const rec = mirror.sent.get(node);
    mirror.byId.set(rec.i, node);
    if (node.nodeType === 3 || rec.leaf) {
      if (node.nodeType !== 1 && rec.d !== node.data) { rec.d = node.data; ops.push(["d", rec.i, node.nodeType === 3 ? mirrorData(node) : node.data]); }
      return;
    }
    if (node.nodeType === 1) {
      const a = mirrorAttrs(node), text = jsonStringify(a);
      if (text !== rec.a) { rec.a = text; ops.push(["a", rec.i, a]); }
      const e = cssomEdits.get(node) || 0;
      if (e !== rec.e) { rec.e = e; ops.push(["s", rec.i, sheetRules(node)]); }
      if (rec.v !== undefined) { mirrorControl(node, rec, ops); mirror.controls.add(node); }
      if (rec.f !== undefined) mirror.frames.add(node);
      if (rec.f !== undefined) {
        // its document walked; a new one (the frame navigated) replaces the copy's
        const at = ops.push(null) - 1;
        const doc = mirrorFrame(node, ops);
        const i = doc ? (typeof doc === "number" ? doc : doc.i) : 0;
        if (i !== rec.f || (doc && typeof doc === "object")) { rec.f = i; ops[at] = ["f", rec.i, doc]; }
        else ops.splice(at, 1);
        mirrorRemoteFrame(node, rec, ops);
      }
      const root = shadowOf(node);
      if (root && !mirror.sent.has(root)) {
        const at = ops.push(null) - 1;
        ops[at] = ["r", rec.i, mirrorRoot(root, ops)];
      }
      else if (root) {
        mirror.byId.set(mirror.sent.get(root).i, root);
        mirror.roots.add(root);
        const rootRec = mirror.sent.get(root);
        const sheets = mirrorAdopted(root, rootRec);
        if (sheets !== null) ops.push(["adopted-root", rootRec.i, sheets]);
        mirrorChildren(root, rootRec, ops);
      }
    }
    mirrorChildren(node, rec, ops);
  }
  // `deep`: the children the copy had walked too (the whole walk); else only the ones new here,
  // which may have changed while out of the copy's tree (an incremental flush, mirrorTouch)
  function mirrorChildren(parent, rec, ops, deep = true) {
    const kids = arrayFrom(parent.nodeType === 9 ? arrayFrom(childNodes(parent)).filter(k => k.nodeType === 1 || k.nodeType === 8) : mirrorKids(parent));
    const ids = kids.map(k => { const r = mirror.sent.get(k); return r ? r.i : 0; }).join(",");
    if (ids === rec.k) {
      if (deep) for (const k of kids) if (mirror.sent.has(k)) mirrorWalk(k, ops);
      return;
    }
    const before = new Set(rec.k ? rec.k.split(",").map(Number) : []);
    // (its place taken first: the new nodes' own ops, as their sheets' rules, come after it)
    const at = ops.push(null) - 1;
    const specs = kids.map(k => (mirror.sent.has(k) ? mirror.sent.get(k).i : mirrorSpec(k, ops)));
    rec.k = specs.map(k => (typeof k === "number" ? k : k.i)).join(",");
    ops[at] = ["c", rec.i, specs];
    const now = new Set(specs.map(k => (typeof k === "number" ? k : k.i)));
    for (const i of before) if (!now.has(i)) mirror.removed.push(i);
    kids.forEach((k, at) => {
      const r = mirror.sent.get(k);
      if (r && (deep || (typeof specs[at] === "number" && !before.has(r.i)))) mirrorWalk(k, ops);
    });
  }
  // A node the copy has, its own state only: what an incremental flush does for a node the DOM says
  // changed (__mrtMirrorTake): its text, attributes, rules, control state, a new shadow root, and its
  // children's list (the frames, controls and shadow roots' sheets are checked by mirrorFlush)
  function mirrorTouch(node, ops) {
    const rec = mirror.sent.get(node);
    mirror.byId.set(rec.i, node);
    if (node.nodeType === 3 || rec.leaf) {
      if (node.nodeType !== 1 && rec.d !== node.data) { rec.d = node.data; ops.push(["d", rec.i, node.nodeType === 3 ? mirrorData(node) : node.data]); }
      return;
    }
    if (node.nodeType === 1) {
      const a = mirrorAttrs(node), text = jsonStringify(a);
      if (text !== rec.a) { rec.a = text; ops.push(["a", rec.i, a]); }
      // (a <source>'s src for the copy depends on its media element's crossorigin)
      if (env.httpViewer && isMedia(node)) {
        for (const k of mirrorKids(node)) if (k.nodeType === 1 && mirror.sent.has(k) && isMediaSource(k)) mirrorTouch(k, ops);
      }
      const root = shadowOf(node);
      if (root && !mirror.sent.has(root)) {
        const at = ops.push(null) - 1;
        ops[at] = ["r", rec.i, mirrorRoot(root, ops)];
      }
    }
    mirrorChildren(node, rec, ops, false);
  }
  // A node the copy has, and below it, sent again as the runtime has it although its records match:
  // the tab's own editor changed that subtree (droppedEdit). Its children's lists name the ids the
  // tab has, so the viewer removes the nodes its editor made; each text node's data is sent again.
  function mirrorResync(node, ops) {
    const rec = mirror.sent.get(node);
    mirror.byId.set(rec.i, node);
    if (node.nodeType === 3) { rec.d = node.data; ops.push(["d", rec.i, mirrorData(node)]); return; }
    if (node.nodeType !== 1 || rec.leaf) return;
    const kids = arrayFrom(mirrorKids(node));
    if (!kids.every(k => mirror.sent.has(k))) { mirrorChildren(node, rec, ops, true); return; }
    ops.push(["c", rec.i, kids.map(k => mirror.sent.get(k).i)]);
    for (const k of kids) mirrorResync(k, ops);
  }
  // An incremental flush (mirrorFlush): the nodes the DOM marked that the copy has in this document
  // (a frame's document is walked whole, by mirrorFrame), then what changes without a DOM mutation:
  // sheets the CSSOM edited, form controls' values, frames' documents and shadow roots' adopted sheets
  function mirrorChanges(dirty, ops) {
    const mine = n => mirrorRootOf(n) === document;
    for (let node of dirty) {
      if (node.nodeType === 11 && mirror.templates.has(node)) node = mirror.templates.get(node);
      if (mirror.sent.has(node) && mine(node)) mirrorTouch(node, ops);
    }
    for (const el of cssomTouched) {
      const rec = mirror.sent.get(el);
      if (!rec || rec.e === undefined || !mine(el)) continue;
      const e = cssomEdits.get(el) || 0;
      if (e !== rec.e) { rec.e = e; ops.push(["s", rec.i, sheetRules(el)]); }
    }
    cssomTouched.clear();
    for (const el of mirror.controls) {
      const rec = mirror.sent.get(el);
      if (!rec || !mine(el)) { mirror.controls.delete(el); continue; }
      mirrorControl(el, rec, ops);
    }
    for (const el of mirror.frames) {
      const rec = mirror.sent.get(el);
      if (!rec || !mine(el)) { mirror.frames.delete(el); continue; }
      // its document walked; a new one (the frame navigated) replaces the copy's
      const at = ops.push(null) - 1;
      const doc = mirrorFrame(el, ops);
      const i = doc ? (typeof doc === "number" ? doc : doc.i) : 0;
      if (i !== rec.f || (doc && typeof doc === "object")) { rec.f = i; ops[at] = ["f", rec.i, doc]; }
      else ops.splice(at, 1);
      mirrorRemoteFrame(el, rec, ops);
    }
    for (const root of mirror.roots) {
      const rec = mirror.sent.get(root);
      if (!rec || !mine(root)) { mirror.roots.delete(root); continue; }
      const sheets = mirrorAdopted(root, rec);
      if (sheets !== null) ops.push(["adopted-root", rec.i, sheets]);
    }
    mirrorForget();
  }
  // the ids no longer in the copy's tree after this flush (see mirror.removed), out of mirror.byId,
  // their subtrees with them: the map keeps what the viewer's input and media events refer to
  function mirrorForget() {
    const gone = mirror.removed.splice(0);
    for (const i of gone) {
      const node = mirror.byId.get(i);
      if (!node) continue;
      const top = mirrorRootOf(node);
      if (top.nodeType === 9 && mirror.sent.has(top)) continue;
      const stack = [node];
      while (stack.length) {
        const n = stack.pop();
        const r = mirror.sent.get(n);
        if (r && mirror.byId.get(r.i) === n) mirror.byId.delete(r.i);
        if (n.nodeType === 1 || n.nodeType === 11) {
          stack.push(...mirrorKids(n));
          const root = n.nodeType === 1 ? shadowOf(n) : null;
          if (root) stack.push(root);
        }
      }
    }
  }
  // The HTTP viewer's frames: a frame element's window, if this runtime has it, mirrors its own
  // document (its __mrt.mirrorDocument): the document's spec when the copy does not have it yet, else
  // its id, walked for what changed; null without a window here (a frame of another runtime's: the
  // copy's frame stays empty).
  const isFrameElement = el => el.namespaceURI === XHTML && (el.localName === "iframe" || el.localName === "frame");
  // a frame element that got (or lost) a document in another runtime since the copy had it (frameOpen
  // answers after the element was inserted): ["rfe", element id, frame id or null] (B201)
  function mirrorRemoteFrame(el, rec, ops) {
    const rf = crossFrameOf.get(el) ?? null;
    if (rf !== (rec.rf ?? null)) { rec.rf = rf; ops.push(["rfe", rec.i, rf]); }
  }
  function mirrorFrame(el, ops) {
    const win = frameWindowOf(el);
    if (!win || crossOriginWindowsHeld.has(win) || __mrtWindows(5, win)) return null;
    return win.__mrt.mirrorDocument(ops);
  }
  // a document's base URL as the copy's <base> gives it: an about:blank or about:srcdoc frame's is its
  // parent's (it has no URL of its own to resolve against)
  const mirrorBase = () => {
    if (!isFrameWindow || pageURL.protocol !== "about:") return pageURL.href;
    try { return global.parent.__mrt.mirrorBase(); } catch (e) { return pageURL.href; }
  };
  // the document's mode for the copy (task 32304): 2 quirks, else 0; limited quirks is not told
  // apart (compatMode reads CSS1Compat for it, as in Gecko)
  const mirrorMode = () => (document.compatMode === "BackCompat" ? 2 : 0);
  const adoptedText = () => proxyCSS((document.adoptedStyleSheets || []).map(sh => arrayFrom(sh.cssRules, r => r.cssText).join("\n")).join("\n"), document.baseURI);
  // what changed since the last flush, sent to the bridge tab; at most every 100 ms unless `force`
  function mirrorFlush(force) {
    if (!mirror.on) return 0;
    // A replacement viewer's snapshot waits for queued input (mirrorSnapshot): until it is taken, the
    // server drops every update, and the media replay and queued media ops would go with them, leaving
    // the new viewer's video without a source (task 51aca). They wait for the snapshot's flush.
    if (mirror.pendingSnapshot) return 0;
    // the runtime's clock, not the page's Date, which a page may replace (the replay's nearly still one)
    const now = global.__mrt.clockNow();
    if (!force && now - mirror.last < 100) return 0;
    mirror.last = now;
    const ops = [];
    // What the DOM marked since the last flush; the whole document walked when the copy is new (a
    // snapshot, a restarted copy) or the marks overflowed (task 9caa0, GAPS A23: the whole walk
    // before every wait took 21-26 ms on Google Images, 1-17 ms on X)
    crossFrameResizes();
    const dirty = __mrtMirrorTake();
    if (remoteFrame !== null) return mirrorFlushRemote(dirty);
    if (mirror.full || dirty === null || !mirror.sent.has(document)) {
      mirror.full = false;
      mirror.removed.length = 0;
      mirror.controls.clear(); mirror.frames.clear(); mirror.roots.clear();
      cssomTouched.clear();
      // Even an empty document must replace the viewer's old children in a fresh snapshot.
      if (!mirror.sent.has(document)) mirror.sent.set(document, { i: 0, k: null });
      mirror.byId = new Map([[0, document]]);
      mirrorChildren(document, mirror.sent.get(document), ops);
    } else mirrorChanges(dirty, ops);
    // a key the page cancelled (editCanceled), for the viewer to undo the edit its Firefox made
    if (mirror.keyCanceled) { ops.push(["kc", mirror.keyCanceled]); mirror.keyCanceled = 0; }
    // editing hosts whose edit in the tab the page cancelled (droppedEdit): the tab gets the
    // runtime's children and text back, which its own editor changed
    for (const host of mirror.resync) {
      if (mirrorRootOf(host) !== document) continue;
      mirror.resync.delete(host);
      if (host.isConnected && mirror.sent.has(host)) mirrorResync(host, ops);
    }
    // images and stylesheets the viewer could not load itself, in any document of the copy (GAPS B229,
    // B410), with the attributes their own window gives them
    for (const el of mirror.resourcesTouched) {
      mirror.resourcesTouched.delete(el);
      const rec = mirror.sent.get(el);
      const win = mirror.windows.get(el);
      if (!rec || !win || !mirror.sent.has(mirrorRootOf(el))) continue;
      const a = win === global ? mirrorAttrs(el) : win.__mrt.mirrorAttrsOf(el), text = jsonStringify(a);
      if (text !== rec.a) { rec.a = text; ops.push(["a", rec.i, a]); }
    }
    if (pageURL.href !== mirror.href) { mirror.href = pageURL.href; ops.push(["u", pageURL.href]); }
    if (env.httpViewer) {
      // the page's mode, with each snapshot: the viewer serves its copy in the same one
      const mode = mirrorMode();
      if (mirror.snapshot || mode !== mirror.mode) { mirror.mode = mode; ops.push(["mode", mode]); }
      const count = historyEntries().length;
      const state = jsonStringify([historyState.index, count, mirror.historyAck]);
      if (mirror.snapshot || state !== mirror.history) {
        mirror.history = state;
        ops.push(["history", historyState.index, count, mirror.historyAck]);
      }
    }
    const adopted = adoptedText();
    if (adopted !== mirror.adopted) { mirror.adopted = adopted; ops.push(["adopted", adopted]); }
    // the page scrolled since: the tab moves there, after the nodes it scrolls to. The layout is
    // flushed first when something is scrolled, so that what scroll anchoring does after these
    // changes goes with them (the tab's own anchoring then lands on the same offset).
    if (rootScroll._x || rootScroll._y || elementScroll.byElement.size) syncScrollAdjustments(true);
    // (with what scroll anchoring alone moved since the tab's last offset, which the tab adds to its
    // own: the owner may have scrolled it since, B433)
    if (rootScroll.sent !== rootScroll.seq) {
      const delta = anchorDelta(rootScroll.anchors, rootScroll.sent);
      rootScroll.sent = rootScroll.seq;
      ops.push(delta ? ["scroll", rootScroll.seq, rootScroll.x, rootScroll.y, delta] : ["scroll", rootScroll.seq, rootScroll.x, rootScroll.y]);
    }
    // and each element scroll container the page scrolled since, once the tab has the element
    if (elementScroll.changed) {
      elementScroll.changed = false;
      for (const [el, state] of elementScroll.byElement) {
        if (!el.isConnected) { elementScroll.byElement.delete(el); elementScroll.anchors.delete(el); continue; }
        const id = mirror.ids.get(el);
        if (state.sent === state.seq || !id || !mirror.sent.has(el)) continue;
        const delta = anchorDelta(elementScroll.anchors.get(el), state.sent);
        state.sent = state.seq;
        ops.push(delta ? ["escroll", id, state.x, state.y, state.seq, delta] : ["escroll", id, state.x, state.y, state.seq]);
      }
    }
    // the element the page focused since (or the body, after a blur()), once the tab has it; a new
    // tab gets the focused element with its snapshot
    if (focus.sent !== focus.seq || mirror.snapshot) {
      const el = global.document.activeElement, id = el === global.document.body ? 0 : mirror.ids.get(el);
      if (id === 0 || (id && mirror.sent.has(el))) { focus.sent = focus.seq; ops.push(["focus", id, focus.seq]); }
    }
    for (const [url, crossOrigin, referrerPolicy] of viewerPreloads.splice(0)) ops.push(["img", url, crossOrigin, referrerPolicy]);
    // what the page asked of its media, once their elements are in the copy
    mediaLink.flush(ops);
    if (env.httpViewer) mediaResources.flush();
    canvas2dLink.flush(ops);
    if (ops.length || mirror.snapshot) bridge("mirror", { ops, snapshot: mirror.snapshot });
    mirror.snapshot = null;
    return ops.length;
  }

  // A frame runtime's flush (B201): its document as a frame document of the page's copy, ["rf",
  // frame id, spec] when the copy does not have it (a snapshot), else what changed in it (its base
  // URL and adopted sheets as "fu" and "fadopted"); its own element scrolling, controls, images and
  // media as the page's. Not sent: the page's URL, mode, history, root scroll and focus, which are
  // the page's (the frame's own root scroll and focus are not mirrored, GAPS B201).
  function mirrorFlushRemote(dirty) {
    const ops = [];
    if (mirror.full || dirty === null || !mirror.sent.has(document)) {
      mirror.full = false;
      mirror.removed.length = 0;
      mirror.controls.clear(); mirror.frames.clear(); mirror.roots.clear();
      cssomTouched.clear();
      mirror.byId = new Map();
      const at = ops.push(null) - 1;
      ops[at] = ["rf", remoteFrame, global.__mrt.mirrorDocument(ops)];
    } else {
      mirrorChanges(dirty, ops);
      const rec = mirror.sent.get(document);
      const base = mirrorBase(), adopted = adoptedText();
      if (base !== rec.u) { rec.u = base; ops.push(["fu", rec.i, base]); }
      if (adopted !== rec.adopted) { rec.adopted = adopted; ops.push(["fadopted", rec.i, adopted]); }
    }
    if (mirror.keyCanceled) { ops.push(["kc", mirror.keyCanceled]); mirror.keyCanceled = 0; }
    for (const host of mirror.resync) {
      if (mirrorRootOf(host) !== document) continue;
      mirror.resync.delete(host);
      if (host.isConnected && mirror.sent.has(host)) mirrorResync(host, ops);
    }
    for (const el of mirror.resourcesTouched) {
      mirror.resourcesTouched.delete(el);
      const rec = mirror.sent.get(el);
      const win = mirror.windows.get(el);
      if (!rec || !win || !mirror.sent.has(mirrorRootOf(el))) continue;
      const a = win === global ? mirrorAttrs(el) : win.__mrt.mirrorAttrsOf(el), text = jsonStringify(a);
      if (text !== rec.a) { rec.a = text; ops.push(["a", rec.i, a]); }
    }
    if (elementScroll.changed) {
      elementScroll.changed = false;
      for (const [el, state] of elementScroll.byElement) {
        if (!el.isConnected) { elementScroll.byElement.delete(el); elementScroll.anchors.delete(el); continue; }
        const id = mirror.ids.get(el);
        if (state.sent === state.seq || !id || !mirror.sent.has(el)) continue;
        const delta = anchorDelta(elementScroll.anchors.get(el), state.sent);
        state.sent = state.seq;
        ops.push(delta ? ["escroll", id, state.x, state.y, state.seq, delta] : ["escroll", id, state.x, state.y, state.seq]);
      }
    }
    for (const [url, crossOrigin, referrerPolicy] of viewerPreloads.splice(0)) ops.push(["img", url, crossOrigin, referrerPolicy]);
    mediaLink.flush(ops);
    mediaResources.flush();
    canvas2dLink.flush(ops);
    if (ops.length || mirror.snapshot) bridge("mirror", { ops, snapshot: mirror.snapshot });
    mirror.snapshot = null;
    return ops.length;
  }

  // ---- Media in the bridge tab (realsite --interactive, SPEC decision 26, task 753cc) ----
  //
  // The copy's <video> and <audio> elements play in the bridge tab, in Firefox. What the page asks of
  // a media element, a MediaSource or a SourceBuffer goes to the tab as ["m", {o, el, seq, ...}]
  // mirror ops after a flush's DOM ops, once the element is in the copy (an element's ops wait until
  // then; `el` is its copy id, `seq` numbers the ops of all elements):
  //   attach {ms} / detach              a MediaSource's URL made the element's src, or replaced
  //   addsb {ms, sb, type}, rmsb, sbset {name, value}, changetype {type}, abort
  //   append {ms, sb, n, b64}, remove {ms, sb, n, start, end}
  //   duration {ms, value}, eos {ms, error}
  //   play {p}, pause, load, set {name, value}
  // The tab makes a real MediaSource for each (mini_realsites.py MEDIA_SETUP) and sends back, at the
  // waits (mediaEvents): each media event of a copy element, with the element's state then; the end
  // of each append and remove, with the buffer's ranges; each play()'s answer. The appended bytes go
  // to the tab's SourceBuffer, where Firefox keeps them as it would its own page's; the runtime keeps
  // none (SPEC decision 11). A number that JSON cannot carry (NaN, Infinity) is sent as its string.
  const mediaNum = v => (typeof v === "number" && !numberIsFinite(v) ? String(v) : v);
  const mediaValue = v => (typeof v === "string" ? Number(v) : v);
  // the largest piece of an append one op carries (the viewer's 4 MiB per op, as it counts base64:
  // a multiple of 3, so no padding takes it over), and the segment bytes sent to the viewer that it
  // has not yet answered (the viewer's own bound on queued live bytes; one flush's 8 MiB, 10.7 MiB
  // as base64, also fits the update journal, task d71f3)
  const MEDIA_PIECE = 4 * 1024 * 1024 - (4 * 1024 * 1024) % 3, MEDIA_IN_FLIGHT = 8 * 1024 * 1024;
  // One link for all the runtime's windows, as the copy (viewerMirror) is one: a same-site frame's
  // media (Dailymotion's player under www.dailymotion.com, task 10818) is flushed with the page's,
  // its MediaSource, SourceBuffer and play ids do not collide with the page's, and the tab's answers
  // and the viewer's state (viewerMedia, given to the page's window) reach it. Its methods are the
  // first window's, the page's.
  const mediaLink = share("mediaLink", () => ({
    on: () => mirror.on || !!env.httpViewer,
    // inFlight: the append pieces sent to the viewer and not yet answered, by "sb:n:part" ({bytes,
    // ms}). A flush sends a piece while they total under MEDIA_IN_FLIGHT (or none is out) and
    // leaves the rest of its element's queue for a later flush: appendBuffer itself refuses no
    // segment for the transport (B220, task f378d). Ops queued for elements not in the copy are not
    // counted (B212 follow-up, task daa9b).
    available: false, epoch: 0, inFlight: new Map(), inFlightBytes: 0,
    // shown: a viewer has been attached to this document; takeover: the current viewer came after
    // an earlier one. Only then do the replayed and restored media ops say so (`takeover`), and only
    // then does the viewer play a refused audible play() muted (B207, task 035f5): a document whose
    // first viewer gets sources the page made before it attached is a fresh load, whose audible
    // autoplay Firefox refuses (B241, task 1335f: YouTube's direct watch page played before input)
    shown: false, takeover: false,
    admit(op) {
      const bytes = op.b64.length * 3 / 4;
      if (this.inFlightBytes && this.inFlightBytes + bytes > MEDIA_IN_FLIGHT) return false;
      this.inFlight.set(op.sb + ":" + op.n + ":" + (op.part || 0), { bytes, ms: op.ms });
      this.inFlightBytes += bytes;
      return true;
    },
    // pieces the viewer answered, or dropped without an answer (an abort of their buffer, a
    // detach or new attach of their source, a lost source)
    answered(match) {
      for (const [key, entry] of this.inFlight) {
        if (!match(key, entry)) continue;
        this.inFlight.delete(key); this.inFlightBytes -= entry.bytes;
      }
    },
    history: new Map(), historyBytes: 0, historyOps: 0,
    // A source whose next op would take the retained history over its budget (B181, task 19b81)
    // keeps playing: its history is freed and no more of it is kept (`dropped`), its ops still go
    // to the viewer. Only a new viewer cannot rebuild it; flush fails it then, and the page makes
    // a new one. `live`: every op since its attach is in the queue for the current viewer.
    drop(rec) {
      this.historyBytes -= rec.bytes; this.historyOps -= rec.ops.length;
      rec.ops = []; rec.bytes = 0; rec.dropped = true;
    },
    forget(ms) {
      const rec = this.history.get(ms);
      if (!rec) return;
      this.historyBytes -= rec.bytes; this.historyOps -= rec.ops.length;
      this.history.delete(ms);
    },
    lose(ms, message) {
      const obj = this.objs.get(ms), el = obj?._element;
      this.forget(ms);
      if (!el) return;
      for (const [id, [, reject, target]] of this.plays) if (target === el) {
        this.plays.delete(id);
        global.__mrt.queueTask(() => reject(new DOMException(message, "AbortError")));
      }
      for (const sb of obj._sourceBuffers._list) sb._abortBufferAppend();
      obj._detach(); el._mediaSource = null;
      el._buffered = []; el._seekable = []; el._readyState = 0; el._duration = NaN; el._mediaSuspended = false;
      const error = brand(objectCreate(MediaError.prototype));
      error._code = 1; error._message = message; el._error = error;
      queueEvent(el, "error"); queueEvent(el, "emptied");
    },
    // (a frame runtime's MediaSource, SourceBuffer and play ids from its base, as its node ids)
    next: remoteFrame !== null ? remoteFrame * REMOTE_BASE + 1 : 1, objs: new Map(), queues: new Map(), plays: new Map(), seq: 0,
    // each element sent ops by its copy id, held weakly: the tab's events still find one the page took
    // out of the document (Firefox pauses its copy then)
    els: new Map(),
    stats: { ops: 0, bytes: 0, events: 0, plays: 0, twins: 0 },
    // Viewer twins (HTTP viewer, task 4fee0). A media element out of the document plays in Firefox
    // (an Audio() object, a probe's clone), but it is not in the copy, so its ops had no element to
    // run on and its play() never settled: Dailymotion's player probes the autoplay policy with
    // play() on a detached clone holding a data: MP4, waits 10 s and shows its play button. Such an
    // element (no MediaSource: that one waits for the copy, GAPS B158) gets a twin in the viewer, a
    // detached element of the copy's document, so Firefox's autoplay policy and the viewer's user
    // activation decide its play() as they decide the copy's. Its ops and the tab's events name it by
    // `d`, an id from `next` (a frame runtime's from its base, so the viewer routes its events). The
    // twin gets the element's attributes as the copy would (`twin` op), again when they change (a
    // new src reloads, as in Firefox); it is dropped (`untwin`) when the element comes into the
    // document, and once it stops playing after the element is collected (`gone`: an Audio() played
    // and forgotten still plays to its end). d -> {ref, attrs (as sent), epoch (the viewer's that has it)}
    twins: new Map(), twinsGone: [],
    twinFinalizer: typeof FinalizationRegistry === "undefined" ? null : new FinalizationRegistry(d => mediaLink.twinsGone.push(d)),
    // the ops that make or update `el`'s twin for this viewer, pushed to `ops`; its id
    twinOps(el, ops) {
      let d = el._mediaTwin, t = d && this.twins.get(d);
      if (!t) {
        d = el._mediaTwin = this.next++;
        t = { ref: new WeakRef(el), attrs: null, epoch: -1 };
        this.twins.set(d, t);
        if (this.twinFinalizer) this.twinFinalizer.register(el, d, el);
        this.stats.twins++;
      }
      const win = el.ownerDocument && el.ownerDocument.defaultView;
      const attrsOf = node => (win && win !== global && win.__mrt ? win.__mrt.mirrorAttrsOf(node) : mirrorAttrs(node));
      // (its <source> children too, when it has no src)
      const attrs = [attrsOf(el), arrayFrom(el.children, c => (c.localName === "source" ? attrsOf(c) : null)).filter(a => a)];
      const text = jsonStringify(attrs), fresh = t.epoch !== this.epoch;
      if (fresh || t.attrs !== text) {
        const op = { o: "twin", d, kind: el.localName, attrs: attrs[0], sources: attrs[1], seq: el._mediaSeq || 0 };
        // (a new twin starts with the element's sound and rates; later changes are `set` ops)
        // (and its position: an element the page took out of the document plays on from there)
        if (fresh) objectAssign(op, { muted: el.muted, volume: el.volume, playbackRate: el.playbackRate,
          defaultPlaybackRate: el.defaultPlaybackRate, currentTime: this.currentTime(el) });
        ops.push(["m", op]);
        t.epoch = this.epoch; t.attrs = text;
      }
      return d;
    },
    untwin(d, el) {
      this.twins.delete(d);
      if (el) { el._mediaTwin = 0; if (this.twinFinalizer) this.twinFinalizer.unregister(el); }
    },
    // a MediaSource's or SourceBuffer's id, which the tab's object has too; none while the link is
    // off, whose ops are dropped (task cdad1: the object is not kept, nor marked, for nothing)
    id(obj) {
      if (!this.on()) return 0;
      if (!obj._mediaId) { obj._mediaId = this.next++; this.objs.set(obj._mediaId, obj); }
      return obj._mediaId;
    },
    send(el, op) {
      if (env.httpViewer) {
        if (op.o === "detach" || op.detach) {
          for (const [ms, rec] of this.history) if (rec.el === el) this.forget(ms);
        } else if (op.o === "attach" || op.ms) {
          if (op.o === "attach") {
            // an element has one source: a new one replaces what was kept for the element
            for (const [ms, rec] of this.history) if (rec.el === el) this.forget(ms);
            this.forget(op.ms);
            this.history.set(op.ms, {el, ops: [], bytes: 0, live: this.available});
          }
          const rec = this.history.get(op.ms);
          if (rec && !this.available) rec.live = false;
          if (rec && !rec.dropped) {
            if (op.o === "abort") {
              // (every piece of the aborted append)
              for (let at; (at = rec.ops.findIndex(o => o.sb === op.sb && o.n === op.n && (o.o === "append" || o.o === "remove"))) >= 0;) {
                const bytes = jsonStringify(rec.ops[at]).length * 2;
                rec.ops.splice(at, 1); rec.bytes -= bytes; this.historyBytes -= bytes; this.historyOps--;
              }
            }
            const bytes = jsonStringify(op).length * 2;
            if (env.mediaReplayUnlimited !== true &&
                (this.historyBytes + bytes > 32 * 1024 * 1024 || this.historyOps >= 10000)) this.drop(rec);
            else {
              rec.ops.push(objectAssign({}, op)); rec.bytes += bytes;
              this.historyBytes += bytes; this.historyOps++;
            }
          }
        }
        if (!this.available && op.o !== "attach") return;
      }
      if (op.o === "abort") this.answered(key => key.startsWith(op.sb + ":"));
      else if (op.o === "detach" || op.o === "attach" || op.detach) this.answered((_, entry) => entry.ms === (op.ms || op.detach) || this.objs.get(entry.ms)?._element === el);
      op.seq = el._mediaSeq = ++this.seq;
      // a new load (AbortExistingLoads): the tab's events for the element from before it are dropped
      if (op.o === "load" || op.o === "attach" || op.o === "detach") el._mediaLoadSeq = op.seq;
      let q = this.queues.get(el);
      if (!q) this.queues.set(el, q = []);
      q.push(op);
    },
    // a source's or its buffers' op, sent with its element's (none once it is detached)
    msOp(ms, op) {
      if (!ms || !ms._element || !this.on()) return;
      op.ms = this.id(ms);
      this.send(ms._element, op);
    },
    // HTMLMediaElement::Play: paused at once, the promise settled by the tab's play()
    // (the current time held where it was: it moves on from now, not from the tab's last report;
    // an element that ended seeks to the start, as HTMLMediaElement::Play does). With no viewer
    // attached, the play waits for the next one (`waiting`), as a visible tab's play() waits for
    // its media: refusing it left Instagram's first reel paused when the page asked before the
    // viewer came (B220, task f378d)
    play(el) {
      el._currentTime = this.currentTime(el);
      if (el._ended) { el._ended = false; el._currentTime = 0; el._seeking = true; }
      el._mediaAt = clockNow();
      el._paused = false;
      const p = this.next++;
      this.stats.plays++;
      return new Promise((resolve, reject) => {
        this.plays.set(p, [resolve, reject, el]);
        if (env.httpViewer && !this.available) this.waiting.set(p, el); else this.send(el, { o: "play", p, muted: el.muted });
      });
    },
    // the plays made with no viewer: sent to a viewer when it attaches, or rejected as Gecko's
    // pause() and load() reject pending play promises (AbortError)
    waiting: new Map(),
    abortWaiting(el) {
      for (const [p, target] of this.waiting) {
        if (target !== el) continue;
        this.waiting.delete(p);
        const settle = this.plays.get(p);
        this.plays.delete(p);
        if (settle) global.__mrt.queueTask(() => settle[1](new DOMException("The operation was aborted. ", "AbortError")));
      }
    },
    pause(el) {
      this.abortWaiting(el);
      el._currentTime = this.currentTime(el);
      el._mediaAt = clockNow();
      el._paused = true;
      this.send(el, { o: "pause" });
    },
    set(el, name, v) {
      v = name === "muted" ? !!v : +v;
      el["_" + name] = v;
      if (name === "currentTime") { el._seeking = true; el._mediaAt = clockNow(); }
      this.send(el, { o: "set", name, value: mediaNum(v) });
    },
    // the tab's current time as of its last event, moved on by the time since while it plays
    currentTime(el) {
      const t = el._currentTime || 0;
      if (el._mediaSuspended || el._paused !== false || el._seeking || !(el._readyState >= 3) || el._mediaAt === undefined) return t;
      const now = t + (clockNow() - el._mediaAt) / 1000 * (el._playbackRate ?? 1);
      return numberIsFinite(el._duration) ? mathMin(now, el._duration) : now;
    },
    // the queued ops of the elements now in the copy
    flush(ops) {
      if (env.httpViewer && this.available) {
        // twins the viewer has: dropped when their element came into the document or was collected,
        // given their element's attributes when these changed
        for (const d of this.twinsGone.splice(0)) {
          if (this.twins.get(d)?.epoch === this.epoch) ops.push(["m", { o: "untwin", d, gone: true }]);
          this.twins.delete(d);
        }
        for (const [d, t] of this.twins) {
          const el = t.ref.deref();
          if (!el || t.epoch !== this.epoch) continue;
          if (el.isConnected || el._mediaSource) { ops.push(["m", { o: "untwin", d }]); this.untwin(d, el); }
          else if (!this.queues.has(el)) this.twinOps(el, ops);
        }
        for (const [ms, entry] of this.history) {
          const rec = mirror.sent.get(entry.el);
          if (entry.epoch === this.epoch || !rec || mirror.byId.get(rec.i) !== entry.el) continue;
          if (entry.dropped) {
            // sent as it was queued to a viewer that had it from its attach; any other cannot rebuild it
            entry.epoch = this.epoch;
            if (!entry.live) {
              const q = this.queues.get(entry.el) || [];
              this.queues.set(entry.el, q.filter(op => op.ms !== ms));
              this.lose(ms, "Media replay history dropped; rebuild MediaSource");
            }
            continue;
          }
          // Accepted source work is already retained, including not-yet-flushed commands.
          const q = this.queues.get(entry.el) || [];
          const keep = q.filter(op => op.o !== "attach" && !op.ms);
          this.queues.set(entry.el, keep);
          entry.epoch = this.epoch;
          for (const op of entry.ops) ops.push(["m", objectAssign({}, op, {
            el:rec.i, seq:entry.el._mediaSeq || 0, replay:true, takeover:this.takeover
          })]);
          const el = entry.el;
          ops.push(["m", {o:"resume", replay:true, takeover:this.takeover, ms, el:rec.i, seq:el._mediaSeq || 0,
            currentTime:this.currentTime(el), paused:el.paused, volume:el.volume,
            muted:el.muted, playbackRate:el.playbackRate, defaultPlaybackRate:el.defaultPlaybackRate}]);
        }
      }
      if (env.httpViewer && mirror.snapshot) {
        for (const [id, ref] of this.els) {
          const el = ref.deref();
          if (!el) { this.els.delete(id); continue; }
          // (a runtime Blob's src loads in the viewer too, GAPS B172: only a MediaSource's is rebuilt)
          if (el._mediaSource) continue;
          ops.push(["m", {o:"restore", takeover:this.takeover, el:id, seq:el._mediaSeq || 0, currentTime:this.currentTime(el), volume:el.volume,
            muted:el.muted, playbackRate:el.playbackRate, defaultPlaybackRate:el.defaultPlaybackRate}]);
        }
      }
      for (const [el, q] of this.queues) {
        const rec = mirror.sent.get(el);
        if (!rec || mirror.byId.get(rec.i) !== el) {
          // an element out of the document plays in its twin (see `twins`), made for a play() or a
          // load() (a removed element's mute or pause alone loads nothing in the viewer)
          if (env.httpViewer && this.available && !el.isConnected && !el._mediaSource &&
              (this.twins.has(el._mediaTwin) || q.some(op => op.o === "play" || op.o === "load"))) {
            const d = this.twinOps(el, ops);
            for (const op of q) { op.d = d; ops.push(["m", op]); }
            this.stats.ops += q.length;
            this.queues.delete(el);
            continue;
          }
          // a source the viewer has not had in this epoch is rebuilt from its history when its
          // element comes into the copy (above), so its queued ops are not kept twice
          const entry = env.httpViewer && [...this.history.values()].find(e => e.el === el);
          if (entry && !entry.dropped && entry.epoch !== this.epoch) {
            const keep = q.filter(op => op.o !== "attach" && !op.ms);
            if (keep.length) this.queues.set(el, keep); else this.queues.delete(el);
          }
          continue;
        }
        let sent = 0;
        for (const op of q) {
          if (op.b64 && !this.admit(op)) break;
          op.el = rec.i; ops.push(["m", op]); sent++;
        }
        this.els.set(rec.i, new WeakRef(el));
        this.stats.ops += sent;
        if (sent === q.length) this.queues.delete(el); else this.queues.set(el, q.slice(sent));
      }
    },
  }));
  global.__mrt.checkpointMediaActive = () => mediaLink.queues.size !== 0 || mediaLink.inFlight.size !== 0 ||
    mediaLink.history.size !== 0 || mediaLink.plays.size !== 0 || mediaLink.twins.size !== 0 ||
    arrayFrom(mediaLink.els.values()).some(ref => {
      const el = ref.deref();
      return el && (el._paused === false || el._readyState > 0 || el._mediaSource);
    });
  // HTTP decoder state is ephemeral; bounded source commands reconstruct it.
  global.__mrt.viewerMedia = state => {
    if (!env.httpViewer) return;
    if (state.epoch !== mediaLink.epoch) {
      mediaTypes.clear();
      // a new viewer has none of the queued ops: a dropped source cannot be sent to it (flush)
      for (const entry of mediaLink.history.values()) entry.live = false;
      if (mediaLink.available) {
        for (const [, reject] of mediaLink.plays.values())
          global.__mrt.queueTask(() => reject(new DOMException("Media viewer disconnected", "AbortError")));
        mediaLink.plays.clear(); mediaLink.queues.clear();
        for (const ref of mediaLink.els.values()) {
          const el = ref.deref();
          if (!el) continue;
          el._currentTime = mediaLink.currentTime(el); el._mediaAt = clockNow();
          if (el._mediaSource) { el._mediaSuspended = true; queueEvent(el, "waiting"); }
          else if (el._paused === false) { el._paused = true; queueEvent(el, "pause"); }
        }
        // (a new viewer has no twins: each is made again with its element's next op)
        for (const t of mediaLink.twins.values()) {
          const el = t.ref.deref();
          if (!el || el._paused !== false) continue;
          el._currentTime = mediaLink.currentTime(el); el._mediaAt = clockNow();
          el._paused = true; queueEvent(el, "pause");
        }
      }
    }
    // a new viewer answers none of the pieces sent to the last
    if (state.epoch !== mediaLink.epoch) { mediaLink.answered(() => true); mediaLink.takeover = mediaLink.shown; }
    mediaLink.epoch = state.epoch; mediaLink.available = state.attached;
    if (state.attached) mediaLink.shown = true;
    if (mediaLink.available) {
      // (with the page's muted value: what the page set with no viewer reaches this one only in the
      // source's resume, after the play; Firefox refused the unmuted copy's play() of Instagram's
      // muted feed video, task 1335f)
      for (const [p, el] of mediaLink.waiting) if (mediaLink.plays.has(p)) mediaLink.send(el, { o: "play", p, muted: el.muted });
      mediaLink.waiting.clear();
    }
  };
  // What the tab sent back since the last wait: {k: "el", el, ev, s, seq} a media event of a copy
  // element and its state, fired as a task with the state set just before (but what the page set
  // since the tab applied its op `seq`: paused, ended, currentTime, seeking, volume, muted, the rates);
  // {k: "sb", sb, n, buffered, dur, error} an append or remove ended; {k: "ms", ms, ev} the tab's
  // source opened; {k: "play", p, ok, name, message} a play()'s answer. Each is a task, in the
  // tab's order.
  const MEDIA_SET_HERE = new Set(["paused", "ended", "currentTime", "seeking", "volume", "muted", "playbackRate", "defaultPlaybackRate"]);
  const MEDIA_RANGES = new Set(["buffered", "seekable", "played"]);
  function mediaEvents(list) {
    const epoch = mediaLink.epoch;
    const queueMedia = fn => global.__mrt.queueTask(() => { if (!env.httpViewer || epoch === mediaLink.epoch) fn(); });
    for (const m of list) {
      if (m.k === "el") {
        mediaLink.stats.events++;
        queueMedia(() => {
          const el = m.d !== undefined ? mediaLink.twins.get(m.d)?.ref.deref() : mirror.byId.get(m.el) || mediaLink.els.get(m.el)?.deref();
          if (!el || !isMedia(el)) return;
          // fired for a load the page has since replaced: Gecko cancels such events (mCurrentLoadID),
          // and a page that already moved on would take an old resource's ended for the new one's
          if (m.seq < (el._mediaLoadSeq || 0)) return;
          if (m.resumed) el._mediaSuspended = false;
          // the tab refused the resume of an element the page already knows is paused: nothing changed
          const quiet = m.resumed && m.ev === "pause" && el._paused === true;
          const stale = m.seq < (el._mediaSeq || 0);
          for (const [k, v] of objectEntries(m.s)) {
            if (stale && MEDIA_SET_HERE.has(k)) continue;
            if (MEDIA_RANGES.has(k)) el["_" + k] = v.map(r => r.map(mediaValue));
            else if (k === "error") {
              if (!v) { el._error = null; continue; }
              const err = brand(objectCreate(MediaError.prototype));
              [err._code, err._message] = v;
              el._error = err;
            }
            else el["_" + k] = mediaValue(v);
          }
          el._mediaAt = clockNow();
          if (quiet) return;
          const e = new Event(m.ev);
          trustEvent(e);
          el.dispatchEvent(e);
        });
      } else if (m.k === "loss") {
        mediaLink.answered((_, entry) => entry.ms === m.ms);
        queueMedia(() => mediaLink.lose(m.ms, m.message || "Media reconstruction failed; rebuild MediaSource"));
      } else if (m.k === "sb") {
        mediaLink.answered(key => key === m.sb + ":" + m.n + ":" + (m.part || 0));
        const sb = mediaLink.objs.get(m.sb);
        if (sb) queueMedia(() => sb._tabDone(m));
      } else if (m.k === "ms") {
        // the tab's source opened (attach): open here, its sourceopen fired now
        const ms = mediaLink.objs.get(m.ms);
        if (ms && ms._element && ms._readyState === "closed" && m.ev === "sourceopen") {
          queueMedia(() => { ms._readyState = "open"; ms.dispatchEvent(trustEvent(new Event("sourceopen"))); });
        }
      } else if (m.k === "play") {
        const settle = mediaLink.plays.get(m.p);
        if (!settle) continue;
        queueMedia(() => {
          mediaLink.plays.delete(m.p);
          if (m.ok) { settle[0](); return; }
          // refused for want of user activation: Gecko's Play() returns before it unpauses, so the
          // page's rejection handler finds the element paused (unless another play() of it is
          // pending), and the tab's refused resume of it then brings no pause event (task 1335f)
          const el = settle[2];
          if (m.name === "NotAllowedError" && el && el._paused === false && ![...mediaLink.plays.values()].some(v => v[2] === el)) {
            el._currentTime = mediaLink.currentTime(el); el._mediaAt = clockNow(); el._paused = true;
          }
          settle[1](new DOMException(m.message || "", m.name || "AbortError"));
        });
      }
    }
  }
  // The owner's input, caught in the bridge tab (mini_realsites.py's INPUT_CAPTURE): each event as
  // the tab's Firefox dispatched it, {type, iface, target, related, submitter, active, selection,
  // task, bubbles, cancelable, composed, fields, value?}, its nodes named by the copy's ids. Each
  // event is fired here on its node, trusted, with the tab's fields. The events of one widget event
  // (`task`: in Gecko, pointerdown, mousedown and the focus they move are one task) run in one task,
  // in the tab's order, and each group's task is queued once the one before has run, so a 0 ms timer
  // set in pointerdown runs before pointerup, as in Firefox, where the next widget event comes later.
  // The groups go ahead of the tasks queued before their events came (queueInputTask).
  // Before each event, the focused element and the selection become the tab's, and so do a control's
  // value and checkedness (an input or change event): what Firefox's editor did there. The tab has
  // already done the default actions (focus, typing, scrolling); a click on a link the page did not
  // cancel, or a submit, would navigate, which the runtime does not do (GAPS B151): counted in
  // `input.unhandled`.
  const INPUT_INTERFACES = new Set(["Event", "UIEvent", "MouseEvent", "PointerEvent", "WheelEvent", "KeyboardEvent", "FocusEvent", "InputEvent", "SubmitEvent"]);
  const input = { events: 0, missed: 0, dropped: 0, unhandled: [] };
  const inputGroups = [];
  let inputQueued = false;
  // A driver control command (`control` input record): `source` is a function body compiled in this
  // window's realm and called once; its result goes back with the `controlResult` op.
  //
  // The driver keeps all policy (identities, order, deadlines, the meaning of the result); this only
  // carries a string. A non-string result or a result over `limit` characters is an error, as is a
  // throw, whose message is sent. The constructor and helpers are captured before the page's scripts
  // run, so a page that replaces Function or String does not change what runs here; the compile is
  // exempt from Trusted Types, as WebDriver's scripts are.
  const controlFunction = global.Function, controlApply = reflectApply, controlString = String, controlSlice = String.prototype.slice;
  function runControl(ev) {
    if (typeof ev.id !== "string" || typeof ev.source !== "string") return;
    const limit = numberIsSafeInteger(ev.limit) && ev.limit > 0 ? ev.limit : 1 << 20;
    let reply;
    try {
      global.__mrt.trustedTypes.exemptNextEval();
      const value = controlApply(controlApply(controlFunction, undefined, [ev.source]), undefined, []);
      if (typeof value !== "string") reply = { error: "result is not a string: " + typeof value };
      else if (value.length > limit) reply = { error: "result exceeds " + limit + " characters" };
      else reply = { value };
    } catch (e) {
      let message;
      try { message = controlString(e); } catch (_) { message = "exception that cannot be converted to a string"; }
      reply = { error: "threw", message: controlApply(controlSlice, message, [0, 4096]) };
    }
    bridge("controlResult", { id: ev.id, ...reply });
  }
  // (`done`, the WebDriver executor's: called once the last of these groups has fired)
  function inputEvents(list, done) {
    // the tasks queued so far wait for these events' (queueInputTask)
    const ahead = global.__mrt.taskOrder();
    for (const ev of list) {
      const last = inputGroups[inputGroups.length - 1];
      if (last && last.task === ev.task) last.events.push(ev);
      else inputGroups.push({ task: ev.task, events: [ev], ahead });
    }
    if (done && inputGroups.length) inputGroups[inputGroups.length - 1].done = done;
    if (!inputQueued && inputGroups.length) queueInputGroup();
  }
  function queueInputGroup() {
    inputQueued = true;
    global.__mrt.queueInputTask(() => {
      const group = inputGroups.shift();
      try {
        for (const e of group.events) fireInput(e);
      } finally {
        if (group.done) group.done();
        inputQueued = false;
        if (inputGroups.length) queueInputGroup();
        else if (mirror.pendingSnapshot) {
          // Snapshot after this group's microtasks, preserving accepted input
          // effects before a replacement viewer sees the document.
          global.__mrt.queueTask(() => {
            const pending = mirror.pendingSnapshot;
            if (pending) global.__mrt.mirrorSnapshot(pending);
          });
        } else if (!mirror.on) mirror.byId.clear();
      }
    }, inputGroups[0].ahead);
  }
  // The tab's focused element is the page's once the tab has the page's last focus() or blur()
  // (`focusSeq`, the "focus" op): before, it is the one the page moved the focus from. A frame's
  // window keeps its own focus, which is not sent (focus).
  // The point in editing host `host` (its text nodes `texts`, in order) for a position the tab gave:
  // `offset` characters of the host's text, and `endpoint` the node path and offset it had there. A
  // controlled editor may have replaced the text nodes since the browser captured the event, so the
  // path is taken only where it is still at that text offset; else the offset is counted through
  // the text nodes.
  function hostPoint(host, texts, offset, endpoint) {
    if (endpoint && arrayIsArray(endpoint.path) && endpoint.path.length <= 64 && numberIsSafeInteger(endpoint.offset) && endpoint.offset >= 0) {
      let candidate = host;
      for (const i of endpoint.path) candidate = candidate && numberIsSafeInteger(i) && i >= 0 ? childNodes(candidate)[i] : null;
      if (candidate && endpoint.offset <= (candidate.nodeType === 3 ? candidate.data.length : childNodes(candidate).length)) {
        let prefix = 0, found = false;
        const before = n => {
          if (found) return;
          if (n === candidate) {
            prefix += n.nodeType === 3 ? endpoint.offset : arrayFrom(childNodes(n)).slice(0, endpoint.offset).reduce((sum, c) => sum + c.textContent.length, 0);
            found = true;
          } else if (n.nodeType === 3) prefix += n.data.length;
          else for (const c of childNodes(n)) before(c);
        };
        before(host);
        if (found && prefix === offset) return [candidate, endpoint.offset];
      }
    }
    for (const t of texts) { if (offset <= t.data.length) return [t, offset]; offset -= t.data.length; }
    const last = texts[texts.length - 1];
    return last ? [last, last.data.length] : [host, 0];
  }
  const hostTexts = host => {
    const texts = [];
    const visit = n => { if (n.nodeType === 3) texts.push(n); else for (const c of childNodes(n)) visit(c); };
    visit(host);
    return texts;
  };
  // The target ranges of the owner's beforeinput in an editing host (InputEvent.getTargetRanges,
  // B423): StaticRanges in this document for the edit the tab's Firefox is about to make. Slate
  // (Discord's composer) takes its native beforeinput path only when the event has them, and edits
  // its model from them. The tab sends its own ranges as host text offsets (`targetRanges`); without
  // them they are made from the selection just set: the selection itself, or for a delete at a
  // caret in a text node, the code point before or after it. None for a text control, as in Firefox.
  let StaticRangeCtor = null;
  function beforeInputRanges(ev, target, host) {
    if (!host || !host.isContentEditable || !host.contains(target)) return [];
    StaticRangeCtor ??= global.__mrt.nativeInterface("StaticRange");
    const make = (sc, so, ec, eo) => new StaticRangeCtor({ startContainer: sc, startOffset: so, endContainer: ec, endOffset: eo });
    if (arrayIsArray(ev.targetRanges) && ev.targetRanges.length <= 16) {
      const texts = hostTexts(host), ranges = [];
      for (const r of ev.targetRanges) {
        if (!r || !numberIsSafeInteger(r.start) || !numberIsSafeInteger(r.end) || r.start < 0 || r.end < r.start) return [];
        const a = hostPoint(host, texts, r.start, r.s), b = hostPoint(host, texts, r.end, r.e);
        ranges.push(make(a[0], a[1], b[0], b[1]));
      }
      return ranges;
    }
    if (!selection.rangeCount) return [];
    const r = selection.getRangeAt(0);
    if (!host.contains(r.startContainer) || !host.contains(r.endContainer)) return [];
    const type = ev.fields && ev.fields.inputType, n = r.startContainer, at = r.startOffset;
    if (r.collapsed && n.nodeType === 3 && (type === "deleteContentBackward" || type === "deleteContentForward")) {
      const d = n.data, pair = (hi, lo) => /[\ud800-\udbff]/.test(d[hi] || "") && /[\udc00-\udfff]/.test(d[lo] || "");
      if (type === "deleteContentBackward") return at > 0 ? [make(n, at - (at > 1 && pair(at - 2, at - 1) ? 2 : 1), n, at)] : [];
      return at < d.length ? [make(n, at, n, at + (pair(at, at + 1) ? 2 : 1))] : [];
    }
    return [make(n, at, r.endContainer, r.endOffset)];
  }
  const tabHasFocus = ev => isFrameWindow || (ev.focusSeq ?? 0) === focus.seq;
  // The tab's document offset an input event carries (`scroll`, at the page's scroll number
  // `scrollSeq`), as the runtime takes it: the tab's when it had the page's last scroll; with the
  // adjustments scroll anchoring made since added when only they came after (B433); else null.
  // (`moved`: it is not where the runtime has the document.)
  // Adjustments a flush already made but the page has not read (a box read after a trim) are taken
  // first, so that the event's number is compared with the page's number after them (B434).
  function tabRootOffset(ev) {
    if (!arrayIsArray(ev.scroll)) return null;
    let [x, y] = ev.scroll;
    if (!numberIsFinite(x) || !numberIsFinite(y)) return null;
    syncScrollAdjustments(false);
    if (ev.scrollSeq !== rootScroll.seq) {
      const delta = anchorDelta(rootScroll.anchors, ev.scrollSeq);
      if (!delta) return null;
      const [mx, my] = scrollRange();
      x = mathRound(mathMin(mathMax(0, x + delta[0]), mx));
      y = mathRound(mathMin(mathMax(0, y + delta[1]), my));
    }
    const offset = [x, y];
    offset.moved = x !== rootScroll.x || y !== rootScroll.y;
    return offset;
  }
  function fireInput(ev) {
    // (not the owner's input: an <img> of the copy that its browser could not load, GAPS B229)
    if (env.httpViewer && ev.type === "viewer-image") {
      const el = mirror.byId.get(ev.target), win = el && mirror.windows.get(el);
      if (!win || el.nodeType !== 1 || el.namespaceURI !== XHTML || el.localName !== "img" || typeof ev.url !== "string") return;
      const failed = win === global ? imageFailed(el, ev.url) : win.__mrt.mirrorImageFailed(el, ev.url);
      if (failed) { mirror.images.set(el, failed); mirror.resourcesTouched.add(el); }
      return;
    }
    // (nor is a stylesheet <link> of the copy that its browser could not load, B410)
    if (env.httpViewer && ev.type === "viewer-style") {
      const el = mirror.byId.get(ev.target), win = el && mirror.windows.get(el);
      if (!win || el.nodeType !== 1 || el.namespaceURI !== XHTML || el.localName !== "link" || typeof ev.url !== "string") return;
      const failed = win === global ? styleFailed(el, ev.url) : win.__mrt.mirrorStyleFailed(el, ev.url);
      if (failed) { mirror.styles.set(el, failed); mirror.resourcesTouched.add(el); }
      return;
    }
    // a driver control command (bench/runtime_control.py, or the background driver's probes in a
    // bridge run, env.driverControl: task 9ccca): not the owner's input, so no activation and no
    // input counts; it runs here so that it keeps its place among the accepted input
    if ((env.httpViewer || env.driverControl) && ev.type === "control") {
      runControl(ev);
      return;
    }
    if (env.httpViewer && ev.type === "viewer-history") {
      if ((ev.delta !== -1 && ev.delta !== 1) || !numberIsSafeInteger(ev.task) || ev.task < 1) return;
      input.events++;
      navigation.input++;
      try { reflectApply(traverseHistory, pageHistory, [ev.delta]); }
      finally { navigation.input--; }
      // go() queues an in-document traversal; acknowledge after that task. For
      // document changes the driver freezes this runtime until commit or failure.
      global.__mrt.queueTask(() => { mirror.historyAck = ev.task; mirror.history = ""; });
      return;
    }
    // the runtime's own WebDriver input (testDriver below): no tab state to take
    if (ev.driver === true && env.testDriver) {
      fireDriverInput(ev);
      return;
    }
    const node = id => (id === null || id === undefined ? null : mirror.byId.get(id) || null);
    // The tab's scroll offset, once the tab has the page's last scroll (`scrollSeq`): the document
    // scrolled there before the event, as the owner saw it. A scroll or scrollend event of the tab's
    // is the document's, but for the tab's echo of the page's own scroll, whose events the runtime
    // fired itself (`echo`), and one from before the page's last scroll reached the tab. An offset
    // from before only scroll anchoring's adjustments since is the owner's in the layout before
    // them: it is taken with them added (anchorDelta, B433).
    const rootOffset = tabRootOffset(ev);
    if (rootOffset && (rootOffset[0] !== rootScroll.x || rootOffset[1] !== rootScroll.y)) setRootScroll(rootOffset[0], rootOffset[1]);
    // (the tab says where the copy ended after an adjustment it added to the owner's offset: the
    // owner's scroll, which the tab may not have sent, so the page gets a scroll as for one)
    if (env.httpViewer && ev.type === "viewer-scroll") {
      if (rootOffset?.moved) postRootScrollEvents();
      return;
    }
    // (an element's scroll, with its offset in the tab: `elementScroll`, below)
    const elementScrolled = (ev.type === "scroll" || ev.type === "scrollend") && arrayIsArray(ev.elementScroll);
    if (!elementScrolled && (ev.type === "scroll" || ev.type === "scrollend") && (ev.echo || !rootOffset)) return;
    const target = node(ev.target);
    if (!target) { input.missed++; return; }
    input.events++;
    // (task ded77) the owner's click on a frame the ad pilot holds asks for it
    if (ev.type === "click") frameLoadByInput(target);
    // a node of a frame's document: its window dispatches the event, with its own focus, selection
    // and default actions (the frame element is focused here); not the page's scroll
    const owner = mirror.windows.get(target);
    if (owner && owner !== global) {
      if ("outerActive" in ev && tabHasFocus(ev)) focus.element = node(ev.outerActive);
      owner.__mrt.fireViewerInput(objectAssign({}, ev, { scroll: null }));
      return;
    }
    if (tabHasFocus(ev)) focus.element = node(ev.active);
    if (env.httpViewer && implicitEcho(ev, target)) return;
    if (droppedEdit(ev, target)) return;
    // The owner scrolled an element scroll container in the tab (task 0bec4): it is at the tab's
    // offset before its event, unless the page scrolled it since the tab last had its offset (`seq`).
    // An offset from before only scroll anchoring's adjustments of it since is taken with them added
    // (anchorDelta, B433). The adjustments a flush already made are taken first (B434).
    if (elementScrolled) {
      let [x, y, seq] = ev.elementScroll;
      syncScrollAdjustments(false);
      const current = elementScroll.byElement.get(target)?.seq ?? 0;
      const delta = seq === current ? [0, 0] : anchorDelta(elementScroll.anchors.get(target), seq);
      if (!delta || !isScrollContainer(target)) return;
      if (!numberIsFinite(x) || !numberIsFinite(y)) return;
      [x, y] = clampElementScroll(target, x + delta[0], y + delta[1], mathRound);
      const o = elementOffset(target);
      if (x !== o.x || y !== o.y) setElementScroll(target, x, y);
    }
    if (env.httpViewer && ev.type === "input" && arrayIsArray(ev.editable) && ev.editSelection) {
      const host = node(ev.editSelection.host);
      if (host && host.isContentEditable && host.contains(target)) {
        // Native editing changed this inert browser subtree before its input event.
        // Keep compatible nodes (and React's fields on them); only browser-created
        // structure requires new runtime nodes. Reject excessive/active markup.
        let count = 0, size = 0;
        const tags = new Set(["div", "p", "span", "br", "b", "i", "u", "s", "strong", "em", "a", "code", "pre", "blockquote", "ul", "ol", "li"]);
        const valid = (spec, depth) => {
          if (++count > 2048 || depth > 64 || !spec || typeof spec !== "object") return false;
          if (typeof spec.t === "string") { size += spec.t.length; return size <= 65536; }
          return tags.has(spec.n) && arrayIsArray(spec.c) && arrayIsArray(spec.a) && spec.a.every(a => arrayIsArray(a) && a.length === 2 && a.every(v => typeof v === "string") && !/^on/i.test(a[0])) && spec.c.every(c => valid(c, depth + 1));
        };
        if (ev.editable.every(s => valid(s, 0))) {
          const sync = (parent, specs) => {
            const old = arrayFrom(childNodes(parent));
            const wanted = specs.map((spec, index) => {
              let n = old[index];
              if (typeof spec.t === "string") {
                if (!n || n.nodeType !== 3) n = document.createTextNode(spec.t);
                else if (n.data !== spec.t) n.data = spec.t;
              } else {
                if (!n || n.nodeType !== 1 || n.localName !== spec.n) {
                  n = document.createElement(spec.n);
                  for (const [name, value] of spec.a) if (!/^(src|href|style)$/i.test(name)) n.setAttribute(name, value);
                }
                sync(n, spec.c);
              }
              return n;
            });
            let cursor = parent.firstChild;
            for (const n of wanted) {
              if (n === cursor) cursor = cursor.nextSibling;
              else parent.insertBefore(n, cursor);
            }
            const keep = new Set(wanted);
            for (const n of arrayFrom(childNodes(parent))) if (!keep.has(n)) n.remove();
          };
          sync(host, ev.editable);
        }
      }
    }
    if (ev.selection) {
      const [type, text, anchor, anchorOffset, focusNode, focusOffset] = ev.selection;
      selection._set(type, node(anchor), anchorOffset, node(focusNode), focusOffset, text);
    }
    // A controlled editor may have replaced the text nodes since the browser
    // captured the event. Resolve positions inside the stable editing host.
    if (ev.editSelection) {
      const {host: hostId, anchor, focus: end, a: anchorPoint, f: focusPoint} = ev.editSelection;
      const host = node(hostId);
      if (host && host.isContentEditable && host.contains(target) && numberIsSafeInteger(anchor) && numberIsSafeInteger(end) && anchor >= 0 && end >= 0) {
        const texts = hostTexts(host);
        const a = hostPoint(host, texts, anchor, anchorPoint), f = hostPoint(host, texts, end, focusPoint);
        selection._set(anchor === end ? "Caret" : "Range", a[0], a[1], f[0], f[1], host.textContent.slice(mathMin(anchor, end), mathMax(anchor, end)));
      }
    }
    if (ev.value && isControl(target)) {
      const checked = ev.value[1], now = domCall(target.localName === "input" ? DOM_OWN.inputValue : DOM_OWN.textareaValue, target);
      // (the tab edited another value than the runtime's: the edit made on this one, task 464ad)
      const value = typeof ev.base === "string" && typeof ev.value[0] === "string" ? rebaseEdit(ev.base, ev.value[0], now) : ev.value[0];
      if (target.localName === "input") {
        // (only when it differs: a checkbox's value is its attribute, which setting would add)
        if (domCall(DOM_OWN.inputValue, target) !== value) domCall(DOM_OWN.setInputValue, target, value);
        if (domCall(DOM_OWN.inputChecked, target) !== checked) domCall(DOM_OWN.setInputChecked, target, checked);
      } else domCall(DOM_OWN.setTextareaValue, target, value);
      // the tab has it: no "v" op back, unless the tab's value is not the runtime's
      const rec = mirror.sent.get(target);
      if (rec) rec.v = value === ev.value[0] ? controlState(target) : jsonStringify(ev.value);
    }
    const C = INPUT_INTERFACES.has(ev.iface) && global[ev.iface] ? global[ev.iface] : Event;
    const init = { bubbles: ev.bubbles, cancelable: ev.cancelable, composed: ev.composed };
    if (C !== Event && C !== global.SubmitEvent) init.view = global;
    if (ev.type === "beforeinput" && ev.iface === "InputEvent" && ev.editSelection)
      init.targetRanges = beforeInputRanges(ev, target, node(ev.editSelection.host));
    const e = new C(ev.type, init);
    const extra = { isTrusted: true };
    if ("related" in ev) extra.relatedTarget = node(ev.related);
    if ("submitter" in ev) extra.submitter = node(ev.submitter);
    // the tab's values (Firefox's own: pageX, which, charCode, ...) in the event's record, over the
    // prototype's computed ones (prelude.js's setEventFields)
    events.setFields(e, { ...ev.fields, ...extra });
    // (the tab made the click's toggle and label forwarding: clickDispatch leaves it alone)
    replayedInput.add(e);
    // (the activation-triggering input events of HTML's user activation: keydown but for Escape,
    // mousedown, pointerdown and pointerup of a mouse, touchend)
    if ((ev.type === "keydown" && ev.fields && ev.fields.key !== "Escape") || ev.type === "mousedown" || ev.type === "touchend" ||
        ((ev.type === "pointerdown" || ev.type === "pointerup") && (!ev.fields || ev.fields.pointerType !== "touch")) || ev.type === "click")
      navigation.activatedAt = clockNow();
    navigation.input++;
    try { fireInputDefault(target, e, ev); } finally { navigation.input--; }
    editCanceled(ev, e);
  }
  // The value of a control after the edit the tab made from `base` to `edited`, made on the runtime's
  // value `current` instead (task 464ad): `base` is what the tab had, which differs from the
  // runtime's while a "v" op is on its way to it, as after an edit the page cancelled (droppedEdit),
  // when a key typed next carries the cancelled one. Each change is one splice; the runtime's goes
  // first where they meet (it is the older: the user's earlier key, or the page's own change). When
  // they overlap the tab's value is taken, as before.
  function rebaseEdit(base, edited, current) {
    if (base === current) return edited;
    const splice = (a, b) => {
      const n = mathMin(a.length, b.length);
      let s = 0, e = 0;
      while (s < n && a[s] === b[s]) s++;
      while (e < n - s && a[a.length - 1 - e] === b[b.length - 1 - e]) e++;
      return [s, a.length - e, b.length - e];
    };
    const [s1, e1, f1] = splice(base, edited), [s2, e2, f2] = splice(base, current);
    if (e2 <= s1) return current.slice(0, f2) + base.slice(e2, s1) + edited.slice(s1);
    if (e1 <= s2) return edited.slice(0, f1) + base.slice(e1, s2) + current.slice(s2);
    return edited;
  }
  // A key or edit the page cancels here (task 464ad, GAPS B224, B184). The tab has already done its
  // default: Firefox's textarea there inserted Enter's newline before Google's keydown handler ran
  // here and cancelled it. As in Firefox once keydown, keypress or beforeinput is cancelled, the
  // rest of that edit does not happen: its keypress (after a cancelled keydown), beforeinput and
  // input are not fired, and the tab's edit is not taken. The tab gets the runtime's value back (a
  // "v" op: its record is set to what the tab has) or, for an editing host, its children and text.
  // The cancellation lasts until the edit's input, the key's keyup or the next keydown. A key of an
  // IME composition is not cancelled (Firefox's editor composes regardless).
  // The viewer is also told at once, with a "kc" op naming the keydown's task, and undoes the key's
  // edit itself if nothing was edited after it: the rest of the key's events may never run here, as
  // when the cancelling handler starts a navigation (Google's search), which blocks this runtime
  // until the new document commits and drops the input that comes meanwhile.
  let canceledEdit = false, keydownTask = 0;
  function editCanceled(ev, e) {
    if (ev.type === "keydown") keydownTask = ev.task;
    if (ev.type === "keydown" || ev.type === "keyup" || ev.type === "input") canceledEdit = false;
    if (!e.defaultPrevented || !["keydown", "keypress", "beforeinput"].includes(ev.type)) return;
    if (ev.fields && (ev.fields.isComposing || ev.fields.keyCode === 229)) return;
    canceledEdit = true;
    if (env.httpViewer && ev.type !== "beforeinput" && keydownTask) mirror.keyCanceled = keydownTask;
  }
  // The copy's echo of Enter's implicit submission (task 1309b, B357). On an uncancelled Enter
  // keypress in a single-line field the copy's Firefox fires change, then a click at the form's
  // default button (HTMLInputElement::MaybeSubmitForm: a keyboard click, pointerId -1); its sandbox
  // stops only the submission itself. That click is Firefox's own, in Firefox's order, so it
  // activates the button here (implicitSubmit leaves a form with a default button to it). It is
  // dropped when this runtime did not fire the Enter's keypress uncancelled (the page cancelled
  // its keydown or keypress, where Firefox would not have clicked), and after its first one. Before,
  // the runtime also clicked at the keypress, so Yahoo Finance's search was submitted twice, the
  // second time with the box its handler had emptied. Kept from an Enter keydown at such a field
  // until that key's keyup or the next keydown.
  let enterKey = null;
  function implicitEcho(ev, target) {
    if (ev.type === "keydown") {
      enterKey = ev.fields && ev.fields.key === "Enter" && isImplicitField(target) ? { field: target, submits: false } : null;
      return false;
    }
    if (ev.type === "keyup") { enterKey = null; return false; }
    if (ev.type !== "click" || !enterKey || !ev.fields || ev.fields.pointerId !== -1 || target === enterKey.field) return false;
    const form = formOwner(enterKey.field);
    if (!form || formOwner(target) !== form) return false;
    const fire = enterKey.submits;
    enterKey.submits = false;
    if (!fire) input.dropped++;
    return !fire;
  }
  function droppedEdit(ev, target) {
    if (ev.type === "keydown" || ev.type === "keyup") canceledEdit = false;
    if (!canceledEdit || !["keypress", "beforeinput", "input"].includes(ev.type)) return false;
    input.dropped++;
    if (ev.type !== "input") return true;
    canceledEdit = false;
    const rec = mirror.sent.get(target);
    if (ev.value && isControl(target) && rec && rec.v !== undefined) rec.v = jsonStringify(ev.value);
    else if (arrayIsArray(ev.editable) && ev.editSelection) {
      const host = mirror.byId.get(ev.editSelection.host);
      if (host && mirror.sent.has(host)) mirror.resync.add(host);
    }
    return true;
  }
  function fireInputDefault(target, e, ev) {
    target.dispatchEvent(e);
    if (e.defaultPrevented) return;
    // the default actions the tab cancelled or could not make (DESIGN "Top-level navigation in the
    // HTTP viewer"): a submit the page let through is the form's submission; a click follows a link,
    // and in the HTTP viewer (whose frame has no forms) submits; Enter there submits implicitly
    if (ev.type === "submit" && target.localName === "form") submitForm(target, e.submitter || null, { request: false, user: true });
    else if (ev.type === "reset" && target.localName === "form") resetFormControls(target);
    else if (ev.type === "click") activate(target, e, true, !!env.httpViewer);
    else if (ev.type === "keypress" && env.httpViewer) {
      if (enterKey && enterKey.field === target) enterKey.submits = true;
      implicitSubmit(target, e, true, true);
    } else if (ev.type === "keydown" && e.key === "Escape") closeRequest();
  }
  // A close request (PresShell's Escape keydown the page did not cancel, Document::ProcessCloseRequest):
  // the topmost close watcher, the modal dialog opened last, is asked to close (requestClose: a
  // cancelable `cancel`, then close). Popovers and CloseWatcher objects are not close watchers here.
  // Yahoo Finance's quote page opens a modal spotlight that a person closes with Escape (task 2b4ea).
  function closeRequest() {
    const dialog = modalDialogs[modalDialogs.length - 1];
    if (dialog) reflectApply(global.__mrt.pieceMember(LAZY_HTML_MEMBERS, "HTMLDialogElement.requestClose"), dialog, []);
  }

  // ---- WebDriver input for the WPT runner (DESIGN "WebDriver input for the WPT runner", task df66f) ----
  //
  // testdriver.js's actions, performed by the runtime itself when the driver's env reply has
  // testDriver (mini_realsites.py TESTDRIVER=1, bench/wpt_run.py; bench/wpt/serve/testdriver-vendor.js
  // calls window.__mrtTestDriver). Each action becomes records that go through the owner's input
  // path (inputEvents: one input task; fireInput: trusted event, fields, activation, the click's
  // default) with nodes instead of mirror ids; the ticks run one after another, each hit test once
  // the previous group and its tasks' microtasks have run, as WebDriver dispatches them.

  // One record: its event fired by fireDriverInput. `skip()` leaves it out at its turn; `after(e)`
  // runs once it has been dispatched (in the same task).
  function fireDriverInput(ev) {
    if (ev.skip && ev.skip()) return;
    const target = ev.node;
    if (!target) return;
    input.events++;
    const C = DRIVER_INTERFACES.has(ev.iface) && global[ev.iface] ? global[ev.iface] : Event;
    const init = { bubbles: ev.bubbles, cancelable: ev.cancelable, composed: ev.composed };
    if (C !== Event) init.view = global;
    const e = new C(ev.type, init);
    events.setFields(e, { ...ev.fields, isTrusted: true, relatedTarget: ev.related || null });
    // (HTML's activation-triggering input events, as for the owner's input)
    if ((ev.type === "keydown" && ev.fields.key !== "Escape") || ev.type === "mousedown" || ev.type === "touchend" ||
        ((ev.type === "pointerdown" || ev.type === "pointerup") && ev.fields.pointerType !== "touch") || ev.type === "click")
      navigation.activatedAt = clockNow();
    navigation.input++;
    try { fireInputDefault(target, e, ev); } finally { navigation.input--; }
    if (ev.after) ev.after(e);
  }
  const DRIVER_INTERFACES = new Set(["Event", "UIEvent", "MouseEvent", "PointerEvent", "WheelEvent", "KeyboardEvent", "TouchEvent", "InputEvent"]);
  // WebDriver's normalized key values for the keys a test names by code point (keys "" on)
  const DRIVER_KEYS = { "": "Backspace", "": "Tab", "": "Enter", "": "Enter", "": "Shift",
    "": "Control", "": "Alt", "": "Escape", "": " ", "": "ArrowLeft", "": "ArrowUp",
    "": "ArrowRight", "": "ArrowDown", "": "Delete", "": "Meta" };
  // (a piece of its own, made only in a window the driver gives testDriver: the WPT runner's; task c395e)
  if (!isWorker && env.testDriver) {
    // @PIECE webdriver
    let driverTask = 0;
    const pointers = new Map();   // input source id -> pointer state
    const doc = () => global.document;
    // the flattened tree's parent: a shadow root's host, else the parent element
    const flatParent = n => n.parentNode && n.parentNode.nodeType === 11 && n.parentNode.host ? n.parentNode.host : n.parentElement;
    const chainOf = n => { const out = []; for (let c = n; c; c = flatParent(c)) out.push(c); return out; };
    const commonAncestor = (a, b) => { if (!a || !b) return null; const set = new Set(chainOf(a)); return chainOf(b).find(n => set.has(n)) || null; };
    // the element at a client point (elementFromPoint's hit test); the root element where nothing is
    const hit = (x, y) => __mrtNodesFromPoint(doc(), mathFround(x), mathFround(y), false)[0] || doc().documentElement;
    // a trusted wheel or touch event is cancelable when a listener of its type on its path is not
    // passive (Gecko's APZ; UI Events #cancelability-of-wheel-events)
    const anyActive = (n, type) => {
      for (let c = n; c; c = c.parentNode && c.parentNode.nodeType === 11 && c.parentNode.host ? c.parentNode.host : c.parentNode)
        if (events.hasActiveListener(c, type)) return true;
      return events.hasActiveListener(global, type);
    };
    // Gecko's IsDisabledForEvents: mouse events are not dispatched to a disabled form control
    const disabledForEvents = n => isHTMLElement(n) && /^(button|input|select|textarea|optgroup|option|fieldset)$/.test(n.localName) && n.matches(":disabled");
    const record = (type, iface, node, fields, opts = {}) => {
      const noBubble = /enter$|leave$/.test(type);
      return { driver: true, type, iface, node, fields, related: opts.related || null, bubbles: !noBubble,
        cancelable: opts.cancelable ?? !noBubble, composed: true, skip: opts.skip, after: opts.after };
    };
    // the fields of a mouse or pointer event at the pointer's position
    const pointerFields = (p, extra) => ({ clientX: p.x, clientY: p.y, screenX: p.x + global.screenX, screenY: p.y + global.screenY,
      button: -1, buttons: p.buttons, detail: 0, pointerId: p.pointerId, pointerType: p.type, isPrimary: true,
      width: 1, height: 1, pressure: p.buttons ? 0.5 : 0, ...extra });
    // Gecko's boundary events from `from` to `to`: out at the old node, leave from it out to the
    // common ancestor, over at the new node, enter from the common ancestor in
    const boundary = (prefix, iface, from, to, fields) => {
      if (from === to) return [];
      const out = [], common = commonAncestor(from, to);
      if (from && from.isConnected) {
        out.push(record(prefix + "out", iface, from, fields, { related: to }));
        for (const n of chainOf(from)) { if (n === common) break; out.push(record(prefix + "leave", iface, n, fields, { related: to })); }
      }
      if (to) {
        out.push(record(prefix + "over", iface, to, fields, { related: from }));
        const enters = [];
        for (const n of chainOf(to)) { if (n === common) break; enters.push(n); }
        for (const n of enters.reverse()) out.push(record(prefix + "enter", iface, n, fields, { related: from }));
      }
      return out;
    };
    // one input group, and a promise of its having run with the microtasks it queued
    const group = recs => new Promise(resolve => {
      driverTask--;
      for (const r of recs) r.task = driverTask;
      if (!recs.length) return resolve();
      inputEvents(recs, () => global.__mrt.queueTask(resolve));
    });
    const pointerOf = source => {
      let p = pointers.get(source.id);
      const type = (source.parameters && source.parameters.pointerType) || "mouse";
      if (!p) {
        p = { type, x: 0, y: 0, buttons: 0, over: null, down: null, canceled: false, moved: false, clicks: 0, clickAt: -1e9, startX: 0, startY: 0,
          pointerId: type === "mouse" ? 0 : 2 + pointers.size };
        pointers.set(source.id, p);
      }
      return p;
    };
    // WebDriver's origin: the viewport, the pointer, or an element's in-view center point
    const target = (a, p) => {
      const x = +a.x || 0, y = +a.y || 0;
      if (a.origin === undefined || a.origin === "viewport") return [x, y];
      if (a.origin === "pointer") return [p.x + x, p.y + y];
      const r = a.origin.getClientRects()[0];
      if (!r) throw new Error("move target out of bounds: the element has no box");
      const left = mathMax(r.left, 0), right = mathMin(r.right, global.innerWidth), top = mathMax(r.top, 0), bottom = mathMin(r.bottom, global.innerHeight);
      return [mathFloor((left + right) / 2) + x, mathFloor((top + bottom) / 2) + y];
    };
    const touchList = (p, node) => [{ identifier: p.pointerId, target: node, clientX: p.x, clientY: p.y, screenX: p.x + global.screenX,
      screenY: p.y + global.screenY, pageX: p.x + global.scrollX, pageY: p.y + global.scrollY, radiusX: 1, radiusY: 1, rotationAngle: 0, force: 0.5 }];
    // nsFocusManager on a mousedown nobody cancelled: the nearest focusable inclusive ancestor takes
    // the focus, or none does (EventStateManager::PostHandleEvent eMouseDown)
    const focusFromPress = node => {
      let el = node;
      while (el && !(el.nodeType === 1 && isFocusable(el))) el = flatParent(el);
      const now = focus.element && focus.element.isConnected ? focus.element : null;
      if ((el || null) !== now) moveFocus(el || null);
    };
    async function pointerMove(p, a) {
      const [x, y] = target(a, p);
      p.x = x; p.y = y;
      if (p.down) p.moved = p.moved || mathAbs(x - p.startX) > 5 || mathAbs(y - p.startY) > 5;
      if (p.type === "touch") {
        if (!p.down) return;
        const fields = pointerFields(p, { button: -1 });
        await group([record("pointermove", "PointerEvent", p.down, fields),
          record("touchmove", "TouchEvent", p.down, { touches: touchList(p, p.down) }, { cancelable: anyActive(p.down, "touchmove") })]);
        return;
      }
      const node = hit(x, y), fields = pointerFields(p);
      const from = p.over;
      p.over = node;
      await group([...boundary("pointer", "PointerEvent", from, node, fields), record("pointermove", "PointerEvent", node, fields),
        ...boundary("mouse", "MouseEvent", from, node, fields),
        record("mousemove", "MouseEvent", node, fields, { skip: () => p.canceled || disabledForEvents(node) })]);
    }
    async function pointerDown(p, a) {
      const button = +a.button || 0;
      const node = hit(p.x, p.y);
      p.buttons |= 1 << [0, 2, 1, 3, 4][button];
      p.down = node; p.button = button; p.startX = p.x; p.startY = p.y; p.moved = false; p.canceled = false;
      if (p.type === "touch") {
        const fields = pointerFields(p, { button: 0, pressure: 0.5 });
        p.over = node;
        await group([...boundary("pointer", "PointerEvent", null, node, fields), record("pointerdown", "PointerEvent", node, fields),
          record("touchstart", "TouchEvent", node, { touches: touchList(p, node) }, { cancelable: anyActive(node, "touchstart"),
            after: e => { if (e.defaultPrevented) p.canceled = true; } })]);
        return;
      }
      const now = clockNow();
      p.clicks = now - p.clickAt < 500 && p.lastButton === button ? p.clicks + 1 : 1;
      const fields = pointerFields(p, { button });
      const mouse = { button, detail: p.clicks };
      await group([
        record("pointerdown", "PointerEvent", node, fields, { after: e => { if (e.defaultPrevented) p.canceled = true; } }),
        record("mousedown", "MouseEvent", node, pointerFields(p, mouse), { skip: () => p.canceled || disabledForEvents(node),
          after: e => { if (!e.defaultPrevented) focusFromPress(node); } }),
        ...(button === 2 ? [record("contextmenu", "MouseEvent", node, pointerFields(p, mouse), { skip: () => disabledForEvents(node) })] : []),
      ]);
    }
    async function pointerUp(p, a) {
      const button = +a.button || 0;
      p.buttons &= ~(1 << [0, 2, 1, 3, 4][button]);
      if (p.type === "touch") {
        const node = p.down, fields = pointerFields(p, { button: 0, pressure: 0 });
        p.down = null; p.over = null;
        await group([record("pointerup", "PointerEvent", node, fields), ...boundary("pointer", "PointerEvent", node, null, fields),
          record("touchend", "TouchEvent", node, { touches: [] })]);
        // a tap's compatibility mouse events and click (Gecko's TouchManager / APZ's single tap)
        if (!p.canceled && !p.moved) {
          const at = hit(p.x, p.y), mf = pointerFields(p, { button: 0, buttons: 0, detail: 1, pointerType: "touch" });
          await group([record("mousemove", "MouseEvent", at, mf), record("mousedown", "MouseEvent", at, { ...mf, buttons: 1 },
            { after: e => { if (!e.defaultPrevented) focusFromPress(at); } }), record("mouseup", "MouseEvent", at, mf),
            record("click", "PointerEvent", at, mf)]);
        }
        return;
      }
      const node = hit(p.x, p.y), fields = pointerFields(p, { button }), down = p.down;
      const mouse = pointerFields(p, { button, detail: p.clicks });
      const clickAt = commonAncestor(down, node);
      p.down = null;
      p.clickAt = clockNow(); p.lastButton = button;
      const canceled = p.canceled;
      p.canceled = false;
      const recs = [record("pointerup", "PointerEvent", node, fields),
        record("mouseup", "MouseEvent", node, mouse, { skip: () => canceled || disabledForEvents(node) })];
      if (clickAt) {
        const skip = () => disabledForEvents(clickAt);
        recs.push(record(button === 0 ? "click" : "auxclick", "PointerEvent", clickAt, mouse, { skip }));
        if (button === 0 && p.clicks === 2) recs.push(record("dblclick", "MouseEvent", clickAt, mouse, { skip }));
      }
      await group(recs);
    }
    // a wheel action: the WheelEvent at the hit element, then, unless cancelled, the scroll of its
    // nearest scroll container that can move that way, or the root
    async function scroll(p, a) {
      const [x, y] = target(a, p);
      const node = hit(x, y), dx = +a.deltaX || 0, dy = +a.deltaY || 0;
      const fields = { clientX: x, clientY: y, screenX: x + global.screenX, screenY: y + global.screenY, deltaX: dx, deltaY: dy, deltaZ: 0, deltaMode: 0, buttons: 0 };
      await group([record("wheel", "WheelEvent", node, fields, { cancelable: anyActive(node, "wheel"), after: e => {
        if (e.defaultPrevented) return;
        for (let el = node; el && el.nodeType === 1; el = flatParent(el)) {
          if (el === doc().documentElement || el === doc().body) break;
          if (!isScrollContainer(el)) continue;
          const can = (dy > 0 && el.scrollTop + el.clientHeight < el.scrollHeight) || (dy < 0 && el.scrollTop > 0) ||
            (dx > 0 && el.scrollLeft + el.clientWidth < el.scrollWidth) || (dx < 0 && el.scrollLeft > 0);
          if (can) { el.scrollBy(dx, dy); return; }
        }
        global.scrollBy(dx, dy);
      } })]);
    }
    const keyFields = value => {
      const key = DRIVER_KEYS[value] || value;
      return { key, code: "", charCode: 0, keyCode: key.length === 1 ? key.toUpperCase().charCodeAt(0) : 0, repeat: false, isComposing: false, location: 0 };
    };
    async function keyAction(a) {
      const at = focus.element && focus.element.isConnected ? focus.element : (doc().body || doc().documentElement);
      const f = keyFields(a.value);
      if (a.type === "keyUp") return group([record("keyup", "KeyboardEvent", at, f)]);
      let prevented = false;
      const recs = [record("keydown", "KeyboardEvent", at, f, { after: e => { prevented = e.defaultPrevented; } })];
      if (f.key.length === 1 || f.key === "Enter")
        recs.push(record("keypress", "KeyboardEvent", at, { ...f, charCode: f.key === "Enter" ? 13 : f.key.charCodeAt(0), keyCode: 0 }, { skip: () => prevented }));
      return group(recs);
    }
    // WebDriver's dispatch actions: tick by tick, each source's action of the tick in order
    async function actions(sequence) {
      if (!arrayIsArray(sequence)) throw new TypeError("actions: a list of input sources");
      const ticks = mathMax(0, ...sequence.map(s => (arrayIsArray(s.actions) ? s.actions.length : 0)));
      for (let i = 0; i < ticks; i++) {
        for (const source of sequence) {
          const a = source.actions[i];
          if (!a || a.type === "pause") continue;
          if (source.type === "pointer") {
            const p = pointerOf(source);
            if (a.type === "pointerMove") await pointerMove(p, a);
            else if (a.type === "pointerDown") await pointerDown(p, a);
            else if (a.type === "pointerUp") await pointerUp(p, a);
            else throw new Error(`unsupported pointer action ${a.type}`);
          } else if (source.type === "wheel") {
            if (a.type === "scroll") await scroll(pointerOf({ id: "\0wheel", parameters: { pointerType: "mouse" } }), a);
            else throw new Error(`unsupported wheel action ${a.type}`);
          } else if (source.type === "key") {
            if (a.type === "keyDown" || a.type === "keyUp") await keyAction(a);
            else throw new Error(`unsupported key action ${a.type}`);
          } else if (source.type !== "none") throw new Error(`unsupported input source ${source.type}`);
        }
      }
    }
    // WebDriver's Element Send Keys: the element takes the focus, then each character is a key press
    // at it; in a text <input> or <textarea> a printable one is typed at its selection (keydown,
    // keypress, beforeinput, the insertion, input, keyup; a cancelled keydown, keypress or
    // beforeinput types nothing), as Gecko's editor does. Not built: other editing hosts, the
    // modifier keys' state.
    async function sendKeys(element, keys) {
      if (!(element instanceof Element)) throw new TypeError("send_keys: an element");
      if (focus.element !== element) { if (isFocusable(element)) moveFocus(element); }
      // (a control the editor types into: a textarea, or an input of a text or number type; at its
      // selection, or at the end when it has none, as a number input)
      const text = isControl(element) && (element.localName === "textarea" ||
        /^(|text|search|url|tel|email|password|number)$/.test((element.getAttribute("type") || "").toLowerCase()));
      for (const ch of String(keys)) {
        const f = keyFields(ch);
        let prevented = false;
        const stop = e => { if (e.defaultPrevented) prevented = true; };
        const typed = f.key.length === 1;
        const recs = [record("keydown", "KeyboardEvent", element, f, { after: stop })];
        if (typed || f.key === "Enter")
          recs.push(record("keypress", "KeyboardEvent", element, { ...f, charCode: f.key === "Enter" ? 13 : f.key.charCodeAt(0), keyCode: 0 }, { skip: () => prevented, after: stop }));
        if (typed && text) {
          const edit = { inputType: "insertText", data: f.key, isComposing: false };
          recs.push(record("beforeinput", "InputEvent", element, edit, { skip: () => prevented, after: e => {
            if (e.defaultPrevented) { prevented = true; return; }
            const v = element.value, ranged = typeof element.selectionStart === "number";
            const start = ranged ? element.selectionStart : v.length, end = ranged ? element.selectionEnd : v.length;
            element.value = v.slice(0, start) + f.key + v.slice(end);
            if (ranged) element.setSelectionRange(start + 1, start + 1);
          } }));
          recs.push({ ...record("input", "InputEvent", element, edit, { skip: () => prevented }), cancelable: false });
        }
        await group(recs);
        await group([record("keyup", "KeyboardEvent", element, f)]);
      }
    }
    // WebDriver's Element Click at testdriver.js's in-view center point: move there, press, release
    const click = (element, coords) => actions([{ type: "pointer", id: "\0click", parameters: { pointerType: "mouse" },
      actions: [{ type: "pointerMove", x: coords.x, y: coords.y }, { type: "pointerDown", button: 0 }, { type: "pointerUp", button: 0 }] }]);
    defineOwn(global, "__mrtTestDriver", { value: objectFreeze({ actions, click, sendKeys }), writable: false, enumerable: false, configurable: true });
    // @END webdriver
  }

  // the document as the tab should have it, one line a node, for the driver to compare with the tab
  function mirrorDigest() {
    const out = [];
    const visit = (node, depth) => {
      const pad = " ".repeat(depth);
      if (node.nodeType === 3) out.push(pad + "#text " + jsonStringify(node.data));
      else if (node.nodeType === 8) out.push(pad + "#comment " + jsonStringify(node.data));
      else if (isNoscript(node)) out.push(pad + "#comment " + jsonStringify("mrt-noscript"));
      else if (node.nodeType === 1) {
        // (nonce values left out: Firefox's tab hides them, GAPS B150; and a media element's blob:
        // src, which is the runtime's MediaSource here and the tab's own there)
        const attrs = attrList(node).filter(([a, v]) => !(a === "src" && isMedia(node) && v.startsWith("blob:")))
          .map(([a, v]) => [a, a === "nonce" ? "" : v]).sort();
        out.push(pad + (node.namespaceURI === XHTML ? "" : node.namespaceURI + " ") + node.localName + " " + jsonStringify(attrs));
        const root = shadowOf(node);
        if (root) { out.push(pad + " #shadow-root " + root.mode); for (const k of childNodes(root)) visit(k, depth + 2); }
        for (const k of mirrorKids(node)) visit(k, depth + 1);
      }
    };
    for (const k of childNodes(document)) if (k.nodeType === 1 || k.nodeType === 8) visit(k, 0);
    return out.join("\n");
  }

  objectAssign(global.__mrt, {
    principalURL: () => cookiePrincipal(),
    setURL(u) {
      pageURL = new URL(u);
      principalURL = pageURL.href;
      // the runtime's first window: its site is the runtime's (SPEC decision 19)
      shared.rootURL = u;
    },
    // a frame's window after its document changed (prelude.js's loadFrame): the document's URL
    // (about:srcdoc, or the src resolved against the parent's), and readyState back to loading
    frameNavigated(url) {
      // (an absolute URL needs no base: a frame of another origin cannot read its parent's location)
      pageURL = new URL(url === "about:srcdoc" || /^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(url) ? url : resolve(url, global.parent.location.href));
      principalURL = pageURL.protocol === "about:" ? inheritedPrincipal() : pageURL.href;
      readyState = "loading";
      loadGeneration++;
      onloadBlockCount = 0;
      onloadBlockers.clear();
      loadArmed = loadFired = false;
      onLoaded = null;
    },
    // a frame's document once it is in its window: as realsite loads the page's (loadScripts,
    // DOMContentLoaded, then load once nothing blocks it); `loaded` after the load event
    runDocument(loaded) {
      global.__mrt.loadScripts();
      global.__mrt.domContentLoaded();
      global.__mrt.documentLoaded(loaded);
    },
    blockOnload,
    onloadBlockers: () => arrayFrom(onloadBlockers, b => b.what),
    // The document is parsed and DOMContentLoaded fired: readyState complete and the window's load
    // event now if nothing blocks it, else in a task after the last unblocking; then `loaded`. A
    // cross-origin frame's runtime tells the driver, which passes the load on to its embedder.
    documentLoaded(loaded) {
      loadArmed = true;
      onLoaded = () => {
        if (isFrameRuntime) bridge("frameLoaded", { frame: rootFrameId });
        if (loaded) loaded();
      };
      fireLoad();
    },
    // as Document::SetReadyStateInternal: every change fires readystatechange on the document (not
    // bubbling), before the driver's DOMContentLoaded or load
    setReadyState(s) {
      readyState = s;
      document.dispatchEvent(trustEvent(new Event("readystatechange")));
    },
    // The page's document is parsed at its scripts' pace (Page::parse_step): the parser stops after
    // each <script> it pops and calls parserScript, after parsedLink for each <link> it inserted
    // since its last stop; parsingDone once the whole document is parsed. Firefox's order: a
    // parser-blocking or async script runs where the parser is, after the events of the sheets
    // before it; a deferred one (a classic script with defer and src, a module script without
    // async) waits for the end of the document (ScriptLoader's mDeferRequests); then readyState
    // "interactive" and the deferred scripts in tree order, before DOMContentLoaded. An async script
    // runs where the parser is, not when its fetch completes as in Firefox (the bridge's fetches
    // complete at once).
    parsedLink(el) { loadParsedLink(el); },
    parserScript(el) {
      // a script in a template's contents, or one a script took out of the document, does not run
      // (ScriptLoader::ProcessScriptElement needs it in the composed document)
      if (!el.isConnected || el.ownerDocument !== document) return;
      if (deferredScript(el)) { parserDeferred.push(el); return; }
      fireParsedLinkEvents();
      // a parser-blocking script raises the parser's script nesting level, which defines the
      // insertion point of its document.write (prelude.js); an async one does not
      const blocking = !isModule(el) && !(el.hasAttribute("src") && el.hasAttribute("async"));
      if (blocking) global.__mrt.scriptNesting(document, 1);
      try { runScriptElement(el, false); } finally { if (blocking) global.__mrt.scriptNesting(document, -1); }
    },
    // A script-created parser finished document `doc` (document.close): the deferred scripts it met
    // (HTML's "the end" step 3).
    writtenParsingDone(doc) {
      if (doc !== document) return;
      const list = parserDeferred;
      parserDeferred = [];
      for (const el of list) runScriptElement(el, false);
    },
    parsingDone() {
      this.setReadyState("interactive");
      const list = parserDeferred;
      parserDeferred = [];
      for (const el of list) runScriptElement(el, false);
      cancelParsedPrefetches();
    },
    // A frame's document's scripts, all after the whole document is parsed (GAPS B8: a frame's
    // document is still parsed in one go), in the order above: the parser-blocking and async ones
    // in tree order; then readyState "interactive"; then the deferred ones in tree order.
    loadScripts() {
      // the frames in the document as parsed, before its scripts: each gets its window, and its src
      // loads in a task, blocking the document's load
      __mrtWindows(9, document);
      // (HTML elements by local name and namespace: in an XML document their tagName is lowercase,
      // and an SVG <script> is left out, as the HTML ones' loader does not read its href)
      const html = (el, name) => el.localName === name && el.namespaceURI === "http://www.w3.org/1999/xhtml";
      const ordered = [...document.querySelectorAll("script, link")].filter(el => html(el, "script") || html(el, "link"));
      const all = ordered.filter(el => html(el, "script"));
      // (the prolog's <?xml-stylesheet?> PIs come before every element)
      for (const n of document.childNodes) if (n.nodeType === 7) loadParsedLink(n);
      for (const el of ordered) {
        if (html(el, "link")) loadParsedLink(el);
        else if (!deferredScript(el)) { fireParsedLinkEvents(); runScriptElement(el, false); }
      }
      this.setReadyState("interactive");
      for (const el of all) if (deferredScript(el)) runScriptElement(el, false);
    },
    // realsite's DOMContentLoaded step: the events of the parsed links after the last script,
    // DOMContentLoaded, then the events of the links whose media does not match (before the window's
    // load, the driver's next step)
    domContentLoaded() {
      fireParsedLinkEvents();
      scrollInitialFragment();
      document.dispatchEvent(trustEvent(new Event("DOMContentLoaded", { bubbles: true })));
      const deferred = deferredLinkEvents;
      deferredLinkEvents = [];
      for (const [el, type] of deferred) el.dispatchEvent(trustEvent(new Event(type)));
    },
    // Web IDL's immutable prototypes of the global's chain (#interface-prototype-object: the
    // window's interface prototype objects, and the window): after the missing-API log, which
    // puts its proxy after EventTarget.prototype; realsite calls it for the page's window, a frame
    // window locks its own when bridge.js has run
    lockPrototypes,
    installMissingLog() {
      const n = env.names;
      logMissingAt(EventTarget.prototype, [
        ["window", global, n.window, r => r === global],
        ["Document", Document.prototype, n.Document, r => r instanceof Document],
        ["HTMLElement", HTMLElement.prototype, n.HTMLElement, r => r instanceof HTMLElement],
        ["Element", Element.prototype, n.Element, r => r instanceof Element],
        ["Node", Node.prototype, n.Node, r => r instanceof Node],
      ]);
      logMissingAt(Navigator.prototype, [["Navigator", Navigator.prototype, n.Navigator, () => true]]);
    },
    // The final DOM, for rendering in a Firefox tab (bench/mini_realsites.py RENDER=1): a <base> so
    // that relative stylesheets, images and links resolve, and no <noscript> (scripts ran here; the
    // render tab has JS off and would show it).
    // the bridge tab as the page's screen (realsite --interactive)
    // (HTTP viewer) this window's document for its frame element's spec (mirrorFrame): its spec the
    // first time, else its id once walked for what changed
    mirrorDocument(ops) {
      const doc = document;
      let rec = mirror.sent.get(doc);
      if (rec) {
        mirror.byId.set(rec.i, doc);
        mirrorChildren(doc, rec, ops);
        const base = mirrorBase(), adopted = adoptedText();
        if (base !== rec.u) { rec.u = base; ops.push(["fu", rec.i, base]); }
        if (adopted !== rec.adopted) { rec.adopted = adopted; ops.push(["fadopted", rec.i, adopted]); }
        return rec.i;
      }
      const i = mirror.ids.get(doc) || mirror.next++;
      mirror.ids.set(doc, i);
      rec = { i, k: "", u: mirrorBase(), adopted: adoptedText() };
      mirror.sent.set(doc, rec);
      mirror.windows.set(doc, global);
      mirror.byId.set(i, doc);
      const kids = arrayFrom(childNodes(doc)).filter(k => k.nodeType === 1 || k.nodeType === 8).map(k => mirrorSpec(k, ops));
      rec.k = kids.map(k => (typeof k === "number" ? k : k.i)).join(",");
      return { i, u: rec.u, c: kids, adopted: rec.adopted, q: mirrorMode() };
    },
    mirrorBase,
    // (HTTP viewer) an <img> of this window's document that the copy could not load (GAPS B229)
    mirrorImageFailed: imageFailed,
    // (HTTP viewer) a stylesheet <link> of this window's document that the copy could not load (B410)
    mirrorStyleFailed: styleFailed,
    mirrorAttrsOf: el => mirrorAttrs(el),
    // (HTTP viewer) an input event on a node of this frame's document, from the page's window's
    // queue (fireInput), run here as the page's window runs its own
    fireViewerInput(ev) { fireInput(ev); },
    // (HTTP viewer control) the default action the runtime makes after an input event it fired
    // itself (fireInputDefault: a link followed, a form submitted, Enter's implicit submission),
    // for event `e` a driver helper dispatched at `target` as basic input
    // (bench/runtime_control.js). Not the owner's input: its navigation is not a user one.
    controlDefault(target, e) {
      if (!env.httpViewer) return;
      // (task ded77) a click on a frame the ad pilot holds asks for it, whatever the page did
      if (e.type === "click") frameLoadByInput(target);
      if (e.defaultPrevented) return;
      if (e.type === "submit" && target.localName === "form") submitForm(target, e.submitter || null, { request: false, user: false });
      else if (e.type === "click") activate(target, e, false, true);
      else if (e.type === "keypress") implicitSubmit(target, e, false);
    },
    // (HTTP viewer control) where the page's session history is, which no web API tells: the
    // current entry, how many there are, whether the entries before and after are this document's
    // (go() traverses within it) or another's (go() loads it), and a navigation not yet started
    historyPosition() {
      if (isWorker || isFrameWindow) return null;
      const entries = historyEntries(), i = historyState.index;
      const kind = e => (e ? (e.other ? "other-document" : "same-document") : null);
      return { index: i, length: entries.length, back: kind(entries[i - 1]), forward: kind(entries[i + 1]),
               pending: navigation.pending ? navigation.pending.url : null };
    },
    mirrorNodeId(node) {
      let id = mirror.ids.get(node);
      if (!id) { id = mirror.next++; mirror.ids.set(node, id); }
      return id;
    },
    mirrorStart() { mirror.on = true; mirror.full = true; },
    // HTTP attachment retains node ids but resets incremental bookkeeping.
    mirrorSnapshot(session) {
      if (inputQueued) { mirror.pendingSnapshot = session; return 0; }
      mirror.pendingSnapshot = null;
      mirror.on = true;
      mirror.sent = new WeakMap();
      mirror.full = true;
      mirror.href = ""; mirror.adopted = "";
      mirror.snapshot = session;
      rootScroll.sent = -1;
      for (const state of elementScroll.byElement.values()) state.sent = -1;
      elementScroll.changed = true;
      return mirrorFlush(true);
    },
    viewerMirror(enabled) {
      if (!enabled && mirror.on) {
        if (!inputQueued) mirror.byId.clear();
        mirror.pendingSnapshot = null;
        mirror.sent = new WeakMap();
      }
      if (enabled && !mirror.on) mirror.full = true;
      mirror.on = enabled;
    },
    viewerViewport(width, height) {
      env.innerWidth = width; env.innerHeight = height;
      setWindowValue("innerWidth", width); setWindowValue("innerHeight", height);
    },
    mirrorFlush,
    inputEvents,
    mediaEvents,
    // at the stop: the check against the tab, then the copy's state dropped before the page is measured
    mirrorCheck() {
      if (!mirror.on) return;
      mirrorFlush(true);
      // each sheet's rule count, by the element's id in the tab
      const sheets = [];
      for (const el of document.querySelectorAll("style, link[rel~=stylesheet]")) {
        const rec = mirror.sent.get(el);
        if (rec) sheets.push([rec.i, el.localName, sheetRules(el).length]);
      }
      bridge("mirrorCheck", { digest: mirrorDigest(), sheets, input: objectAssign({}, input, { media: mediaLink.stats }) });
    },
    mirrorStop() { mirror.on = false; mirror.sent = new WeakMap(); mirror.byId = new Map(); },
    render() {
      const de = document.documentElement;
      if (!de) return;
      let base = null;
      if (document.head && !document.head.querySelector("base")) {
        base = document.createElement("base");
        base.setAttribute("href", pageURL.href);
        document.head.insertBefore(base, document.head.firstChild);
      }
      const html = "<!DOCTYPE html>" + nativeSerialize(de, true);
      if (base) base.remove();
      bridge("render", { html });
    },
    report(measured) {
      const log = [...missing].sort((a, b) => b[1] - a[1]);
      const stubs = [...stubbed].sort((a, b) => b[1] - a[1]);
      const [fetched, fetch_failed, in_map] = __mrtModuleStats();
      const modules = { fetched, fetch_failed, in_map };
      bridge("report", { data: objectAssign({}, measured, { scripts, modules, bridge_calls: calls, missing_apis: log, stubbed_apis: stubs, readyState, webgl: shared.webglStats || null, canvas2d: shared.canvas2d ? canvas2dLink.stats() : null }) });
    },
  });

  // A frame's window starts at its initial about:blank, already loaded (nsDocShell's initial
  // document); a frame's src is fetched through the bridge and loaded as a same-origin document. A
  // cross-origin src gets its own mini runtime (SPEC decision 15), not built yet: the frame stays at
  // about:blank (GAPS B52).
  if (isFrameWindow) {
    pageURL = new URL("about:blank");
    readyState = "complete";
  }
  // ---- the standalone viewer's opt-in ad frame pilot (task ded77, DESIGN "Frame lazy-loading policy") ----
  //
  // The launch's reviewed rules (env.frameAdRules, from bench/frame_ad_rules.py; absent when the
  // pilot is off): prelude.js's decideFrameNavigation asks frameAdRule about a frame's resolved
  // destination, which gives { rule } for an HTTP(S) URL of another site than this window's whose
  // host is a rule's host or under it (on a label boundary) and whose path starts with the rule's
  // path, if it has one; else { fallback }: why it loads now ("not-http", "same-site", "unmatched").
  // The scripted frame policy (task 85de4, env.framePolicyScript, from bench/frame_policy_script.py)
  // turns the pilot's matching on too, with no rules when the launch has none, so the decisions,
  // releases and frame-policy lines below serve it as well. Its native leaves page script's reach.
  const framePolicyNative = typeof global.__mrtFramePolicy === "function" ? global.__mrtFramePolicy : null;
  delete global.__mrtFramePolicy;
  const framePolicyScript = !isWorker && env.httpViewer && framePolicyNative && typeof env.framePolicyScript === "string" ? env.framePolicyScript : null;
  const frameAdRulesOn = arrayIsArray(env.frameAdRules) && env.frameAdRules.length > 0;
  if (!isWorker && env.httpViewer && (frameAdRulesOn || framePolicyScript !== null)) {
    const adRules = frameAdRulesOn ? env.frameAdRules : [];
    global.__mrt.frameAdRule = url => {
      let u;
      try { u = new URL(url); } catch (e) { return { fallback: "bad-url" }; }
      if (u.protocol !== "http:" && u.protocol !== "https:") return { fallback: "not-http" };
      const host = u.hostname.toLowerCase();
      const hit = adRules.find(r => (host === r.host || host.endsWith("." + r.host)) && (r.path === null || u.pathname.startsWith(r.path)));
      if (!hit) return { fallback: "unmatched" };
      // (an opaque embedder has no site: every destination is of another)
      const own = global.origin === "null" ? null : siteOf(global.origin + "/");
      if (own !== null && siteOf(u.href) === own) return { fallback: "same-site" };
      return { rule: hit.id };
    };
    // The expanded pilot (task f07c5, env.frameAdExpanded): prelude.js also holds frames of other
    // sites that are hidden or 1 x 1 out of view (frameHiddenHold, at the tick that would open their
    // runtime) and the frames of an ad's runtime. This runtime is an ad's when its embedder said so
    // in frameOpen (`adFrame`, the identifying rule, which the driver puts in env.navigation).
    // The script's facts carry that provenance too (frameAdProvenance), with or without the expansion.
    if (env.frameAdExpanded) global.__mrt.frameAdExpanded = true;
    if (env.frameAdExpanded || framePolicyScript !== null) {
      global.__mrt.frameAdProvenance = true;
      const adFrame = !isFrameWindow && env.navigation ? env.navigation.adFrame : null;
      if (typeof adFrame === "string" && adFrame !== "") global.__mrt.adRuntimeRule = adFrame;
    }
    if (framePolicyScript !== null) setUpFramePolicyScript();
  }
  // The scripted frame policy (task 85de4, docs/viewer.md "Scripted frame policy"). The operator's
  // script runs in a global of its own with only the ECMAScript builtins (mrt_js.cpp's
  // __mrtFramePolicy), installed here before any page script runs, once per runtime process.
  // prelude.js's decideFrameNavigation and frameHiddenHold hand __mrt.framePolicyDecide the facts
  // they know; this adds the destination's and the embedder's sites. It returns { decision: "load"
  // | "defer", label } or { fallback }: "pass" (the script's answer), "invalid" (an answer other
  // than the contract's), "error" (it threw; `message`), "budget" (it ran out of time) or "off" (it
  // is not installed, `message` says why, or ran out of time 3 times: kFramePolicyMaxOverruns).
  function setUpFramePolicyScript() {
    const BUDGET_SETUP_MS = 100, BUDGET_DECIDE_MS = 5;
    const name = typeof env.framePolicyName === "string" ? env.framePolicyName : "frame-policy.js";
    const setupError = framePolicyNative(0, framePolicyScript, name, BUDGET_SETUP_MS);
    global.__mrt.framePolicySetupError = setupError;
    const LABEL = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/;
    const DECISIONS = ["load", "defer", "pass"];
    const own = () => (global.origin === "null" ? null : siteOf(global.origin + "/"));
    global.__mrt.framePolicyDecide = facts => {
      const embedderSite = own();
      let site = null, host = "", path = "";
      try { const u = new URL(facts.url); host = u.hostname; path = u.pathname; site = siteOf(u.href); } catch (e) {}
      const full = {
        version: 1, phase: facts.phase, trigger: facts.trigger, url: facts.url, host, path, site,
        embedder: { origin: global.origin, site: embedderSite },
        crossSite: embedderSite === null || site !== embedderSite,
        element: facts.element, loading: facts.loading, geometry: facts.geometry, contentRead: facts.contentRead,
        adRule: facts.adRule || null, adRuntime: facts.adRuntime || null, builtin: facts.builtin,
      };
      const answer = framePolicyNative(1, jsonStringify(full), BUDGET_DECIDE_MS);
      const kind = answer[0], text = answer[1];
      if (kind !== "ok") return { fallback: kind, message: text };
      let out;
      try { out = text === "undefined" ? undefined : jsonParse(text); } catch (e) { return { fallback: "invalid" }; }
      let decision = out, label = null;
      if (out !== null && typeof out === "object" && !arrayIsArray(out)) {
        const keys = objectKeys(out);
        if (!keys.every(k => k === "decision" || k === "label")) return { fallback: "invalid" };
        decision = out.decision;
        if (out.label !== undefined) {
          if (typeof out.label !== "string" || !LABEL.test(out.label)) return { fallback: "invalid" };
          label = out.label;
        }
      }
      if (typeof decision !== "string" || !DECISIONS.includes(decision)) return { fallback: "invalid" };
      if (decision === "pass") return { fallback: "pass" };
      return { decision, label };
    };
  }
  // A trusted request to load the frame of `target`, which the ad pilot may hold: the frame element
  // itself, or a node of its placeholder document (this window being that frame's). From the
  // viewer's click (fireInput) and the control service's (controlDefault), never from page script.
  function frameLoadByInput(target) {
    if (!global.__mrt.frameAdRule || !target) return;
    let el = null;
    if (target.nodeType === 1 && isFrameElement(target)) el = target;
    else if (isFrameWindow && target.ownerDocument === document) { try { el = __mrtWindows(3); } catch (e) {} }
    if (!el) return;
    const win = el.ownerDocument && el.ownerDocument.defaultView;
    if (win && win.__mrt && win.__mrt.frameLoadRequest) win.__mrt.frameLoadRequest(el);
  }
  const loadFrameDocument = global.__mrt.loadFrame;
  global.__mrt.loadFrame = (el, html, url, unblock = () => {}) => {
    // a new document for the element: its document in another runtime, and any not yet opened, are
    // gone, as Firefox's frame navigation replaces the browsing context's document (B253)
    replaceCrossOriginFrame(el);
    if (html === null) {
      let abs;
      try { abs = resolve(url, pageURL.href); } catch (e) { unblock(); return; }
      // a data: URL: a window of an opaque origin in this runtime (Firefox loads a data: frame in its
      // creator's process)
      if (/^data:/i.test(abs)) { openDataFrame(el, abs, unblock); return; }
      if (new URL(abs).origin !== global.origin) {
        // of this runtime's site: a window in this runtime, as Firefox keeps a site's frames in one
        // process (SPEC decision 19); of another site: a runtime of its own
        const site = siteOf(abs);
        if (site !== null && site === siteOf(shared.rootURL)) openSameSiteFrame(el, abs, unblock);
        else {
          // its size comes from this window's next layout, in the refresh tick (nsSubDocumentFrame's
          // reflow sends a remote frame its dimensions, BrowserParent::UpdateDimensions); its load
          // starts now, as Firefox's does at insertion
          const time = performance.now(), load = crossFrameLoads.get(el);
          share("refresh", () => null).opens.push(() => {
            // the element loaded another document, or left its document, before this one opened: it
            // never runs (B249)
            if (crossFrameLoads.get(el) !== load || !el.isConnected) { unblock(); return; }
            // (the expanded ad pilot, task f07c5: a hidden or 1 x 1 frame out of view waits in
            // prelude.js's scheduler instead, and the parent's load no longer waits for it)
            // (the scripted policy, task 85de4, decides here too, with the frame's geometry)
            if ((global.__mrt.frameAdExpanded || global.__mrt.framePolicyDecide) && global.__mrt.frameHiddenHold(el, abs)) { unblock(); return; }
            openCrossOriginFrame(el, abs, unblock, time);
          });
        }
        return;
      }
      let r;
      try {
        // as bytes: the runtime decodes them as the document's type and encoding say (B282)
        r = bridge("fetch", { url: abs, method: "GET", bytes: true, headers: [["accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"]] });
      } catch (e) { unblock(); return; }
      // the document keeps the fragment it was asked for, which Response.url never has (Gecko's
      // HttpBaseChannel::PropagateReferenceIfNeeded, across redirects too; GAPS D71)
      let docURL = r.url || abs;
      if (abs.includes("#") && !docURL.includes("#")) docURL += abs.slice(abs.indexOf("#"));
      // loaded when its answer arrives (SPEC decision 20)
      const type = ((r.headers || []).find(([k]) => k.toLowerCase() === "content-type") || [, ""])[1];
      // (a reply without bytes, from a bridge that sent text, is parsed as that text)
      const bytes = r.bodyBase64 != null ? fromBase64(r.bodyBase64) : r.body || "";
      // the parent's encoding is the fallback of a same-origin response's (TryParentCharset)
      let sameOrigin = false;
      try { sameOrigin = new URL(docURL).origin === global.origin; } catch (e) {}
      afterNetwork(r, () => loadFrameDocument(el, bytes, docURL, unblock, type, sameOrigin));
      return;
    }
    loadFrameDocument(el, html, url, unblock);
  };

  // ---- cross-origin frames, each in a mini runtime of its own (SPEC decisions 15 and 16) ----
  //
  // A frame whose src is of another origin is loaded by the driver in a runtime of its own (its
  // requests served by an <iframe> of its URL in the bridge tab, so that Firefox partitions its
  // storage as a third-party frame's). Each side sees the other as a cross-origin WindowProxy: only
  // postMessage, closed, length, frames, top, parent, window, self, location (set only), close, focus
  // and blur; every other access throws SecurityError (Gecko's RemoteOuterWindowProxy and the
  // cross-origin properties of HTML's WindowProxy). Messages go through the driver, which hands them
  // over at the sender's time, as tasks of the merged event loop (realsite's run_tasks). A
  // message is dispatched a task after it arrives, as Gecko's PostMessageEvent is dispatched as a task
  // of its own once the message reaches the target's process; a frame's load notification fires its
  // element's load event as it arrives (MaybeFireEmbedderLoadEvents), so it comes before a message the
  // frame posted during its load.
  const CROSS_ORIGIN_ALLOWED = new Set(["postMessage", "closed", "length", "frames", "top", "parent", "window", "self", "location", "opener",
    "close", "focus", "blur", "then", Symbol.toPrimitive, Symbol.toStringTag]);
  const crossOriginWindows = new Map();
  // (the proxies above: windows of other runtimes)
  const crossOriginWindowsHeld = new WeakSet();
  // (B260) the frame element's WindowProxy of each one whose frame has one in this runtime, by the
  // driver's id: what this window's script gets for that frame (contentWindow, frames, window[name],
  // a message's source), one object for the frame's lifetime, which forwards to the proxy while the
  // frame's document runs in that runtime (__mrtWindows 16)
  const crossOriginFaces = new Map();
  // each proxy's target (an id, or "parent")
  const crossOriginTargets = new WeakMap();
  // a window of another runtime as this window's script sees it
  const faceOf = win => {
    const face = crossOriginWindowsHeld.has(win) ? crossOriginFaces.get(crossOriginTargets.get(win)) : undefined;
    return face === undefined ? win : face;
  };
  // A cross-origin window's location: Gecko's cross-origin Location, which allows setting href and
  // calling replace() only (CrossOriginProperties in the HTML spec); `navigate` gets the URL. The
  // frames do not navigate yet (GAPS B52), so both do nothing.
  function crossOriginLocation(navigate) {
    const deny = name => new DOMException(`Permission denied to access property "${String(name)}" on cross-origin object`, "SecurityError");
    return new Proxy(objectCreate(null), {
      get(_, name) {
        if (name === "replace") return url => navigate(String(url));
        if (name === "then" || typeof name === "symbol") return undefined;
        throw deny(name);
      },
      set(_, name, value) {
        if (name === "href") { navigate(String(value)); return true; }
        throw deny(name);
      },
      has(_, name) { return name === "href" || name === "replace" || name === "then"; },
    });
  }
  // this runtime is a cross-origin frame's: its load is passed to its embedder by the driver
  let isFrameRuntime = false;
  // a root window: a frame whose embedder is in another runtime, opened in this one because it is
  // of this runtime's site (SPEC decision 19); the driver's id of the frame, which its requests
  // about its embedder carry (null: the runtime's first window, whose frame is the runtime's)
  let rootFrameId = null;
  function crossOriginWindow(remoteTarget) {
    if (crossOriginWindows.has(remoteTarget)) return crossOriginWindows.get(remoteTarget);
    const methods = {
      postMessage(message, options = "/", transfer) {
        // targetOrigin parsed as a URL and compared by origin (Window::GetPrincipalForPostMessage), so
        // "https://www.reddit.com:443" is "https://www.reddit.com"
        let targetOrigin = typeof options === "string" ? options : (options && options.targetOrigin) || "/";
        if (targetOrigin === "/") targetOrigin = global.origin;
        else if (targetOrigin !== "*") {
          try { targetOrigin = new URL(targetOrigin).origin; } catch (e) { throw new DOMException("The string did not match the expected pattern.", "SyntaxError"); }
        }
        const list = transferList("Window.postMessage", typeof options === "string" ? transfer : options);
        const data = encodeMessage(message, list, "local");
        bridge("frameMessage", { to: remoteTarget, frame: rootFrameId, origin: global.origin, data,
          targetOrigin, time: performance.now() });
        portsSentToRuntime(data);
      },
      close() {}, focus() {}, blur() {},
    };
    const location = crossOriginLocation(url => bridge("frameNavigate", { to: remoteTarget, url }));
    const remoteProxy = new Proxy(objectCreate(null), {
      get(_, name) {
        if (name in methods) return methods[name];
        if (name === "closed") return false;
        if (name === "length") return 0;
        if (name === "window" || name === "self" || name === "frames") return faceOf(remoteProxy);
        if (name === "top") return remoteTarget === "parent" ? remoteProxy : global.top;
        if (name === "parent") return remoteTarget === "parent" ? remoteProxy : global;
        if (name === "opener") return null;
        if (name === "location") return location;
        if (name === "then" || typeof name === "symbol") return undefined;
        throw new DOMException(`Permission denied to access property "${String(name)}" on cross-origin object`, "SecurityError");
      },
      set(_, name, value) {
        if (name === "location") { bridge("frameNavigate", { to: remoteTarget, url: String(value) }); return true; }
        throw new DOMException(`Permission denied to access property "${String(name)}" on cross-origin object`, "SecurityError");
      },
      has(_, name) { return CROSS_ORIGIN_ALLOWED.has(name); },
    });
    crossOriginWindows.set(remoteTarget, remoteProxy);
    crossOriginWindowsHeld.add(remoteProxy);
    crossOriginTargets.set(remoteProxy, remoteTarget);
    return remoteProxy;
  }
  // ---- top-level windows of other runtimes (DESIGN "Top-level windows in the HTTP viewer", GAPS B188) ----
  //
  // A new window runs in a runtime, driver and browser tab of its own; the driver gives it a number
  // and answers at once, so window.open returns before its document loads, as Gecko's does. Its
  // WindowProxy here (and its opener's, "opener", in it) is a cross-runtime one, as a cross-origin
  // frame's: also for a window of this origin, whose document is in another process (no synchronous
  // access). Messages, location changes and close go through the drivers' link; "windowClosed" says
  // the window ended.
  const auxWindows = new Map();   // its number, or "opener" -> { closed, proxy }
  function auxState(id) {
    let w = auxWindows.get(id);
    if (!w) auxWindows.set(id, w = { closed: false, proxy: null });
    return w;
  }
  function auxiliaryWindow(id) {
    const w = auxState(id);
    if (w.proxy) return w.proxy;
    const deny = name => new DOMException(`Permission denied to access property "${String(name)}" on cross-origin object`, "SecurityError");
    const navigate = u => {
      let url;
      try { url = new URL(resolve(String(u), documentBase())).href; }
      catch (e) { throw new DOMException(`Location.href: '${u}' is not a valid URL.`, "SyntaxError"); }
      if (!w.closed) bridge("windowNavigate", { to: id, url, referrer: referrerURL() });
    };
    const methods = {
      postMessage(message, options = "/") {
        let targetOrigin = typeof options === "string" ? options : (options && options.targetOrigin) || "/";
        if (targetOrigin === "/") targetOrigin = global.origin;
        else if (targetOrigin !== "*") {
          try { targetOrigin = new URL(targetOrigin).origin; } catch (e) { throw new DOMException("The string did not match the expected pattern.", "SyntaxError"); }
        }
        let data;
        try { data = CODEC.encode(message, cloneOptions); } catch (e) {
          if (e === CLONE_FAIL) throw new DOMException("The object could not be cloned.", "DataCloneError");
          throw e;
        }
        if (!w.closed) bridge("windowMessage", { to: id, origin: global.origin, data, targetOrigin });
      },
      // (only a window this one opened: an opener is not closed by the window it opened)
      close() { if (!w.closed && id !== "opener") { try { bridge("windowClose", { to: id }); } catch (e) {} } },
      focus() {}, blur() {},
    };
    const location = crossOriginLocation(navigate);
    const proxy = new Proxy(objectCreate(null), {
      get(_, name) {
        if (name in methods) return methods[name];
        if (name === "closed") return w.closed;
        if (name === "length") return 0;
        if (name === "window" || name === "self" || name === "frames" || name === "top" || name === "parent") return proxy;
        if (name === "opener") return null;
        if (name === "location") return location;
        if (name === "then" || typeof name === "symbol") return undefined;
        throw deny(name);
      },
      set(_, name, value) {
        if (name === "location") { navigate(value); return true; }
        throw deny(name);
      },
      has(_, name) { return CROSS_ORIGIN_ALLOWED.has(name); },
    });
    w.proxy = proxy;
    return proxy;
  }
  // A new window for a link, form or window.open (`opts`: navigateTo's, with noopener): its
  // WindowProxy, or null with noopener and when Firefox's popup blocker would refuse it (no
  // transient user activation; the window consumes it)
  function openAuxiliary(href, rawTarget, opts) {
    const now = clockNow();
    if (!(navigation.input > 0 || now - navigation.activatedAt < 5000)) {
      refuseNavigation(href, "pop-up blocked");
      return null;
    }
    navigation.activatedAt = -Infinity;
    const blank = rawTarget.toLowerCase() === "_blank";
    const noopener = !!opts.noopener || !!opts.noReferrer;
    // (HTML copies the opener's session storage into a new auxiliary window; the driver gives it to
    // the new document if it is of this origin)
    const items = noopener ? [] : __mrtSessionStorage(pageURL.origin, "names").map(k => [k, __mrtSessionStorage(pageURL.origin, "getItem", k)]);
    let reply;
    try {
      reply = bridge("openWindow", { url: href, method: opts.method || "GET", body: opts.body, contentType: opts.contentType,
        origin: global.origin, referrer: opts.noReferrer ? "" : referrerURL(), referrerPolicy: opts.referrerPolicy || "",
        metaReferrer: docMetaReferrer(), user: true, name: blank ? "" : rawTarget, opener: !noopener,
        sessionStorage: { origin: pageURL.origin, items } });
    } catch (e) {
      report("console", "warn", ["window not opened:", href, String(e.message).replace(/^openWindow: /, "")]);
      return null;
    }
    if (!reply || reply.id === undefined) return null;
    if (reply.reused) auxState(reply.id).closed = false;
    return noopener ? null : auxiliaryWindow(reply.id);
  }
  // window.open(url, target, features) (nsGlobalWindowOuter::OpenInternal): `features` only for
  // noopener and noreferrer; every window is a tab. Not in a frame window or a worker.
  function windowOpen(url, target, features) {
    if (isWorker || !navigable || !env.httpViewer) return null;
    const href = url === undefined || url === null ? "" : String(url);
    let rawTarget = target === undefined || target === null ? "_blank" : String(target);
    if (rawTarget === "") rawTarget = "_blank";
    const tokens = new Map();
    for (const part of String(features ?? "").split(/[\s,]+/)) {
      if (!part) continue;
      const eq = part.indexOf("=");
      tokens.set((eq < 0 ? part : part.slice(0, eq)).toLowerCase(), eq < 0 ? "" : part.slice(eq + 1).toLowerCase());
    }
    const on = k => tokens.has(k) && (["", "yes", "true"].includes(tokens.get(k)) || (parseInt(tokens.get(k), 10) || 0) !== 0);
    const noReferrer = on("noreferrer"), noopener = on("noopener") || noReferrer;
    let resolved;
    try { resolved = new URL(resolve(href === "" ? "about:blank" : href, documentBase())); }
    catch (e) { throw new DOMException(`Window.open: '${href}' is not a valid URL.`, "SyntaxError"); }
    const t = rawTarget.toLowerCase();
    if (t === "_self" || t === "_top" || t === "_parent" || rawTarget === contextNames.byWindow.get(global)) {
      if (resolved.href !== "about:blank") navigateTo(resolved.href, { user: navigation.input > 0 });
      return noopener ? null : global;
    }
    // (an about:blank window would be written by its opener, which another runtime cannot do)
    if (resolved.protocol === "about:" || resolved.protocol === "javascript:") {
      refuseNavigation(resolved.href, "a new " + resolved.protocol + " window is not supported");
      return null;
    }
    return openAuxiliary(resolved.href, rawTarget, { noopener, noReferrer });
  }
  // window.close() of a window opened by a link, form or script (Gecko lets script close a window it
  // opened, or one with a single history entry); the original page's stays a no-op
  function closeAuxiliarySelf() {
    if (isWorker || !navigable || !env.httpViewer || !env.navigation || !env.navigation.auxiliary) return;
    try { bridge("windowClose", { to: "self" }); } catch (e) {}
  }
  // A driver message about another top-level window: a message, its end, or (from the opener) a
  // location change of this window
  function deliverWindowEvent(m) {
    if (m.kind === "windowClosed") { auxState(m.from).closed = true; return; }
    if (m.kind === "windowNavigate") { navigateTo(m.url, { referrer: m.referrer || "" }); return; }
    const source = auxiliaryWindow(m.from);
    let data;
    try { data = CODEC.decode(m.data, global); } catch (e) {
      global.dispatchEvent(trustEvent(new global.MessageEvent("messageerror", { origin: m.origin, source })));
      return;
    }
    global.dispatchEvent(trustEvent(new global.MessageEvent("message", { data, origin: m.origin, source, ports: [] })));
  }
  // this window's opener and name, when the driver opened it for another window
  if (!isWorker && navigable && env.navigation && env.navigation.auxiliary) {
    let opener = env.navigation.opener ? auxiliaryWindow("opener") : null;
    getter(global, "opener", () => opener, v => { opener = v; });
    if (env.navigation.name) setContextName(global, env.navigation.name);
  }
  // A URL's site (scheme and registrable domain), as Firefox's eTLD service gives it, or null; asked
  // once per origin for all the runtime's windows
  function siteOf(url) {
    let origin;
    try { origin = new URL(url).origin; } catch (e) { return null; }
    if (origin === "null") return null;
    const sites = share("sites", () => new Map());
    if (!sites.has(origin)) {
      let site = null;
      try { site = bridge("site", { url: origin + "/" }); } catch (e) {}
      sites.set(origin, site);
    }
    return sites.get(origin);
  }
  // A frame of this runtime's site and another origin: the driver opens its context in the bridge
  // tab and fetches its document there; the frame's initial about:blank gives way to a window of the
  // frame's origin (its own compartment), which loads the document. Not loaded by Firefox (tracking
  // protection), or its document failed: the frame keeps its initial about:blank and gets no load.
  // The size a frame element gives its document: its content box in this window's layout (flushed),
  // as nsSubDocumentFrame gives a remote frame's process (BrowserParent::UpdateDimensions); 0 by 0
  // without a frame. Later changes of it do not reach a frame in another runtime (GAPS B75).
  function frameSize(el) {
    const v = __mrtViewport(el);
    return v ? { width: v[0], height: v[1] } : { width: 0, height: 0 };
  }
  function openSameSiteFrame(el, url, unblock) {
    // (the size of its context's <iframe> in the bridge tab; the window's own comes from the layout)
    const width = parseInt(el.getAttribute("width"), 10) || 300, height = parseInt(el.getAttribute("height"), 10) || 150;
    let r;
    try { r = bridge("frameContext", { url, width, height, origin: global.origin, referrer: document.URL }); } catch (e) { unblock(); return; }
    if (!r || r.loaded === false) { unblock(); return; }
    const before = frameWindowOf(el);
    // (the response's bytes when the driver sent them, decoded here as their type says, B282)
    const body = r.bodyBase64 != null ? fromBase64(r.bodyBase64) : r.body;
    const win = __mrtWindows(10, el, body, r.origin, r.secure, r.isolated, r.type || "", r.url);
    if (!win) { unblock(); return; }
    // the browsing context keeps its name
    if (before) setContextName(win, contextNames.byWindow.get(before) ?? "");
    win.__mrt.setBridgeContext(r.ctx, foreignAncestor);
    win.__mrt.frameNavigated(r.url);
    win.__mrt.runDocument(() => {
      el.dispatchEvent(trustEvent(new Event("load")));
      unblock();
    });
  }
  // A frame's data: URL document (B282): its bytes and type from the data: URL processor, in a new
  // window of an opaque origin, secure and isolated as this window is (an opaque origin's document
  // takes its creator's), decoded as its type says with no parent encoding to inherit
  function openDataFrame(el, url, unblock) {
    let r;
    try { r = bridge("fetch", { url, method: "GET", bytes: true, headers: [] }); } catch (e) { unblock(); return; }
    afterNetwork(r, () => {
      if (!r || r.status === undefined) { unblock(); return; }
      const type = ((r.headers || []).find(([k]) => k.toLowerCase() === "content-type") || [, ""])[1];
      const bytes = r.bodyBase64 != null ? fromBase64(r.bodyBase64) : r.body || "";
      const before = frameWindowOf(el);
      const win = __mrtWindows(10, el, bytes, "null", global.isSecureContext, global.crossOriginIsolated, type, url);
      if (!win) { unblock(); return; }
      if (before) setContextName(win, contextNames.byWindow.get(before) ?? "");
      win.__mrt.frameNavigated(url);
      win.__mrt.runDocument(() => {
        el.dispatchEvent(trustEvent(new Event("load")));
        unblock();
      });
    });
  }
  // Another window of this runtime, of another origin, as this window sees it (ViewOfWindow in the
  // C++ layer asks for it): Gecko's cross-origin WindowProxy over a window in the same process. The
  // same properties as crossOriginWindow's; postMessage queues the message as a task of the target
  // window (PostMessageEvent), on the loop the runtime's windows share.
  //
  // One view of a window for all the windows of one origin-domain (B376, task ff3fd): Gecko keeps a
  // compartment per origin, and its cross-origin wrapper of a window per compartment, so a nested
  // window's top and its same-origin parent's parent are one object. Open Measurement's
  // walkUpWindows climbs parent until it reaches window.top and never stopped otherwise. The key
  // is the C++ layer's (__mrtWindows 19); a window of an opaque origin keeps its own views.
  const ownViews = new WeakMap();
  const sharedViews = share("crossOriginViews", () => new Map());
  function viewsHere() {
    const key = __mrtWindows(19);
    if (key === null) return ownViews;
    let views = sharedViews.get(key);
    if (!views) sharedViews.set(key, views = new WeakMap());
    return views;
  }
  // each view's window, for this window's own code (frames by name, the viewer's mirror)
  const viewTargets = share("crossOriginViewTargets", () => new WeakMap());
  // (task 64af4) every view made, weakly, for a checkpoint: it saves each live one, as the census
  // counts it
  const viewRefs = share("crossOriginViewRefs", () => []);
  const MakeWeakRef = WeakRef, derefView = WeakRef.prototype.deref;
  function liveViews() {
    const live = [];
    let kept = 0;
    for (let i = 0; i < viewRefs.length; i++) {
      const view = viewRefs[i]();
      if (view !== undefined) { viewRefs[kept++] = viewRefs[i]; live.push(view); }
    }
    viewRefs.length = kept;
    return live;
  }
  function crossOriginView(viewedWindow) {
    const inProcessViews = viewsHere();
    let crossView = inProcessViews.get(viewedWindow);
    if (crossView) return crossView;
    const methods = {
      // (the message's source is the window whose script called it, which may be another window of
      // this origin than the one that made the view)
      postMessage: __mrtWithIncumbent((caller, message, options = "/", transfer = []) => {
        let targetOrigin = typeof options === "string" ? options : (options && options.targetOrigin) || "/";
        const list = windowTransferList(options, transfer);
        const from = caller && caller !== global && caller.__mrt && typeof caller.__mrt.receiveMessage === "function" ? caller : global;
        const origin = from.origin;
        if (targetOrigin === "/") targetOrigin = origin;
        else if (targetOrigin !== "*") {
          try { targetOrigin = new URL(targetOrigin).origin; } catch (e) { throw new DOMException("The string did not match the expected pattern.", "SyntaxError"); }
        }
        const env = encodeMessage(message, list, "local");
        // targetOrigin is checked when the message is dispatched (the target may have navigated);
        // the task is the target's own windowMessageTask, which a checkpoint saves (task 64af4)
        viewedWindow.__mrt.queueWindowMessage(env, targetOrigin, origin, from);
      }, "postMessage", 1),
      close() {}, focus() {}, blur() {},
    };
    const location = crossOriginLocation(() => {});
    // the window itself, once both set document.domain to one domain (Gecko recomputes its wrappers
    // then): a view taken before forwards to it
    const reachable = () => __mrtWindows(12, viewedWindow) !== crossView;
    crossView = new Proxy(objectCreate(null), {
      get(_, name) {
        if (reachable()) return Reflect.get(viewedWindow, name);
        if (name in methods) return methods[name];
        if (name === "closed") return __mrtWindows(5, viewedWindow);
        if (name === "length") return viewedWindow.length;
        if (name === "window" || name === "self" || name === "frames") return crossView;
        if (name === "top") return __mrtWindows(11, viewedWindow, true);
        if (name === "parent") return __mrtWindows(11, viewedWindow, false);
        if (name === "opener") return null;
        if (name === "location") return location;
        // its frames by index, while the index is below its length (CrossOriginGetOwnPropertyHelper)
        if (typeof name === "string" && /^(0|[1-9][0-9]*)$/.test(name)) {
          const frame = __mrtWindows(13, viewedWindow, Number(name));
          if (frame !== undefined) return frame;
        }
        if (name === "then" || typeof name === "symbol") return undefined;
        // its frames by name (CrossOriginGetOwnPropertyHelper's child navigable target names)
        const child = typeof name === "string" ? viewedWindow.__mrt.namedFrame(name) : undefined;
        if (child !== undefined) return asSeenHere(child);
        throw new DOMException(`Permission denied to access property "${String(name)}" on cross-origin object`, "SecurityError");
      },
      set(_, name, value) {
        if (reachable()) return Reflect.set(viewedWindow, name, value);
        if (name === "location") return true;
        throw new DOMException(`Permission denied to access property "${String(name)}" on cross-origin object`, "SecurityError");
      },
      has(_, name) {
        if (reachable()) return name in viewedWindow;
        return CROSS_ORIGIN_ALLOWED.has(name) || (typeof name === "string" && viewedWindow.__mrt.namedFrame(name) !== undefined);
      },
    });
    inProcessViews.set(viewedWindow, crossView);
    viewTargets.set(crossView, viewedWindow);
    // (each window's own WeakRef, read by its own deref: the list is shared by windows of other
    // compartments)
    const ref = new MakeWeakRef(crossView);
    viewRefs.push(() => reflectApply(derefView, ref, []));
    return crossView;
  }
  // ---- frames by name (window[name], HTML's document-tree child navigable target name property set) ----
  //
  // A frame element's window as this window's code has it: the window itself, also when it is of
  // another origin (not the view a page gets), or, for a frame in another runtime, its proxy; null
  // without one.
  const qsaOwn = isWorker ? null : Document.prototype.querySelectorAll, attrOwn = isWorker ? null : Element.prototype.getAttribute;
  function frameWindowOf(el) {
    const id = crossFrameOf.get(el);
    if (id !== undefined) return crossOriginWindow(id);
    const v = __mrtWindows(0, el);
    return v ? viewTargets.get(v) || v : null;
  }
  // a window of this runtime as this window sees it (a proxy of another runtime's is already a view)
  const asSeenHere = win => (crossOriginWindowsHeld.has(win) ? faceOf(win) : __mrtWindows(12, win));
  // This document's frames by browsing-context name, the first in tree order for each, leaving out a
  // frame of another origin whose name is not its element's name attribute (a name its own script
  // set). Made again when the DOM or a name changed.
  const namedFrames = { generation: -1, version: -1, map: new Map() };
  function framesByName() {
    const generation = __mrtRefresh(1);
    if (generation === namedFrames.generation && contextNames.version === namedFrames.version) return namedFrames.map;
    const map = new Map();
    for (const el of reflectApply(qsaOwn, document, ["iframe, frame"])) {
      const win = frameWindowOf(el);
      if (!win) continue;
      const remote = crossOriginWindowsHeld.has(win);
      const attr = reflectApply(attrOwn, el, ["name"]) ?? "";
      const name = remote ? attr : contextNames.byWindow.get(win) ?? "";
      if (name === "" || map.has(name)) continue;
      if (!remote && __mrtWindows(12, win) !== win && name !== attr) continue;
      map.set(name, win);
    }
    objectAssign(namedFrames, { generation, version: contextNames.version, map });
    return map;
  }
  // Window's named properties object (Web IDL #named-properties-object, Gecko's
  // WindowNamedPropertiesHandler) between Window.prototype and EventTarget.prototype: window[name]
  // is HTML's named access on Window (#named-access-on-the-window-object). Its names are the child
  // frames' names (a frame wins), then the `name` of embed, form, img and object elements and the
  // `id` of any HTML element in the document tree (not in shadow trees): one element is itself,
  // several a live HTMLCollection. A name is visible only when neither the window, Window.prototype
  // nor anything above has it (the named property visibility algorithm), so window.addEventListener
  // never looks at the DOM. The object cannot get other properties, lose its own, change prototype
  // or stop being extensible.
  let hasFrames = false;
  if (!isWorker) {
    const windowProto = objectGetPrototypeOf(global);
    const above = objectGetPrototypeOf(windowProto);
    // The named elements by name, for one DOM generation: each name's query runs once until the DOM
    // changes, so a page reading a global it does not define again and again walks nothing more.
    const namedCache = { generation: -1, byName: new Map() };
    const cssString = s => `"${s.replace(/["\\\x00-\x1f\x7f]/g, c => `\\${c.charCodeAt(0).toString(16)} `)}"`;
    const NAMED_TAGS = ["embed", "form", "img", "object"];
    const isNamedElement = (el, name) => isHTMLNamespace(el) && (reflectApply(attrOwn, el, ["id"]) === name ||
      (NAMED_TAGS.indexOf(el.localName) >= 0 && reflectApply(attrOwn, el, ["name"]) === name));
    // the document tree's named elements of `name`, in tree order (an array)
    const namedElements = name => {
      const doc = global.document;
      // (CSS turns U+0000 into U+FFFD: such a name is looked for over every element)
      // (itemsOf: the list's members as this file holds them, not through the page's NodeList.prototype)
      const found = itemsOf(name.includes("\0") ? reflectApply(qsaOwn, doc, ["*"])
        : reflectApply(qsaOwn, doc, [`[id=${cssString(name)}],${NAMED_TAGS.map(t => `${t}[name=${cssString(name)}]`).join(",")}`]));
      const out = [];
      for (let i = 0; i < found.length; i++) if (isNamedElement(found[i], name)) out[out.length] = found[i];
      return out;
    };
    const namedElementsNow = name => {
      const generation = __mrtRefresh(1);
      if (generation !== namedCache.generation) objectAssign(namedCache, { generation, byName: new Map() });
      let els = namedCache.byName.get(name);
      if (els === undefined) namedCache.byName.set(name, els = namedElements(name));
      return els;
    };
    // the named property's value, undefined when `name` is not a supported name
    const named = name => {
      if (typeof name !== "string" || name === "") return undefined;
      const win = hasFrames ? framesByName().get(name) : undefined;
      if (win !== undefined) return asSeenHere(win);
      const els = namedElementsNow(name);
      if (els.length === 0) return undefined;
      if (els.length === 1) return els[0];
      const doc = global.document;
      return sameObject(doc, `windowNamed\0${name}`, () => liveList(HTMLCollection, () => namedElementsNow(name), { cached: false }));
    };
    // The named property visibility algorithm (Web IDL #dfn-named-property-visibility) with the
    // value: undefined when the name is hidden or not supported.
    //
    // A frame index's getter on the global (Global_resolve's) stands for WindowProxy's indexed
    // getter: the Window itself never has an array index property, so it hides no name.
    const visible = name => {
      if (typeof name !== "string" || (listIndex(name) < 0 && reflectGetOwnPropertyDescriptor(global, name) !== undefined) ||
          reflectGetOwnPropertyDescriptor(windowProto, name) !== undefined || reflectHas(above, name)) return undefined;
      return named(name);
    };
    const properties = objectCreate(above);
    defineOwn(properties, Symbol.toStringTag, { value: "WindowProperties", configurable: true });
    const namedProperties = new Proxy(properties, {
      get(target, name, receiver) {
        const v = visible(name);
        return v !== undefined ? v : reflectGet(target, name, receiver);
      },
      has(target, name) { return reflectHas(target, name) || visible(name) !== undefined; },
      getOwnPropertyDescriptor(target, name) {
        const v = visible(name);
        return v !== undefined ? objectAssign(objectCreate(null), { value: v, writable: true, enumerable: false, configurable: true })
          : reflectGetOwnPropertyDescriptor(target, name);
      },
      defineProperty() { return false; },
      deleteProperty() { return false; },
      preventExtensions() { return false; },
      // an immutable prototype: setting the one it has succeeds
      setPrototypeOf(target, proto) { return proto === above; },
    });
    objectSetPrototypeOf(windowProto, namedProperties);
    const frameInserted = global.__mrt.frameInserted;
    objectAssign(global.__mrt, {
      frameInserted(el) { hasFrames = true; return frameInserted(el); },
      // a frame of this runtime by name, for another window's cross-origin view of this one
      namedFrame(name) {
        const win = hasFrames ? framesByName().get(String(name)) : undefined;
        return win === undefined || crossOriginWindowsHeld.has(win) ? undefined : win;
      },
      // the C++ layer's: a frame element's name attribute was set or removed
      frameNameChanged(el) {
        const win = frameWindowOf(el);
        if (win && !crossOriginWindowsHeld.has(win)) setContextName(win, reflectApply(attrOwn, el, ["name"]) ?? "");
      },
    });
  }
  // The driver's "open": a frame of this runtime's site whose embedder is in another runtime (a page's
  // second frame of a site, or a frame of the page's site inside another site's frame) becomes a root
  // window here, as Firefox runs it in the site's process (SPEC decision 19); it loads its document
  // as a frame runtime's first window does, and its load goes to the driver.
  function openRootWindow(m) {
    // (the response's bytes when the driver sent them, decoded here as their type says, B282)
    const body = m.bodyBase64 != null ? fromBase64(m.bodyBase64) : m.html;
    const win = __mrtWindows(14, body, m.origin, m.secure, m.isolated, m.width, m.height, m.type || "", m.url);
    if (!win) return;
    share("rootWindows", () => new Map()).set(m.frame, win);
    // its browsing context's name, from its embedder (B390)
    if (typeof m.name === "string") setContextName(win, m.name);
    win.__mrt.becomeRootFrame(m.frame, `mrt-frame-${m.frame}`);
    win.__mrt.frameNavigated(m.url);
    win.__mrt.runDocument(() => {});
  }
  // The driver's "close": a root window's frame took another document, or its element left its
  // document (GAPS B254), so the window is discarded as a removed frame's is (__mrtWindows 15), with
  // the cross-origin frames it opened (its windowClosed hook)
  // (B257) `main`: the frame is this runtime's first, its main window, closed the same way while the
  // runtime goes on with its root windows (the runtime's own tasks are of no window, queueRuntimeAt)
  function closeRootWindow(m) {
    const roots = share("rootWindows", () => new Map());
    const win = m.main ? global : roots.get(m.frame);
    if (!win) return;
    roots.delete(m.frame);
    __mrtWindows(15, win);
  }
  // the frame elements of the cross-origin frames this runtime opened, by the driver's id
  const crossFrames = new Map();
  // (HTTP viewer, B201) each one's size as its runtime last had it: a frame element laid out anew
  // (Google's video panel sizes its YouTube embed after inserting it) resizes its frame runtime's
  // viewport, as BrowserParent::UpdateDimensions resizes a remote frame's
  const crossFrameSizes = new Map();
  function crossFrameResizes() {
    if (!env.httpViewer || !crossFrames.size) return;
    for (const [id, el] of crossFrames) {
      if (!el.isConnected) continue;
      const { width, height } = frameSize(el), last = crossFrameSizes.get(id);
      if (width < 1 || height < 1 || (last && last[0] === width && last[1] === height)) continue;
      crossFrameSizes.set(id, [width, height]);
      try { bridge("frameResize", { to: id, width, height }); } catch (e) {}
    }
  }
  const crossFrameOf = new WeakMap();
  // a frame element's own contentWindow and contentDocument accessors (the C++ layer's), which the
  // piece "html-misc" wraps
  const frameContent = { __proto__: null, window: undefined, document: undefined };
  // the unblocking of this window's load for each cross-origin frame still loading, by the driver's id
  const crossFrameUnblocks = new Map();
  // each frame element's count of document loads, so that an open queued for the refresh tick is
  // dropped when the element loaded another document meanwhile
  const crossFrameLoads = new WeakMap();
  // A frame element takes a new document (its src or srcdoc changed): the frame runtime it had ends.
  // The driver ends that runtime and the frames it opened and drops it from the viewer and runtime
  // control (frameClose); this window forgets its id, and its load no longer waits for it.
  function replaceCrossOriginFrame(el) {
    crossFrameLoads.set(el, (crossFrameLoads.get(el) || 0) + 1);
    const id = crossFrameOf.get(el);
    if (id === undefined) return;
    crossFrameOf.delete(el);
    crossFrames.delete(id);
    crossFrameSizes.delete(id);
    if (crossOriginFaces.delete(id)) __mrtWindows(16, el, null);
    const owners = shared.crossFrameOwners;
    if (owners) owners.delete(id);
    shared.crossFrames--;
    try { bridge("frameClose", { to: id }); } catch (e) {}
    const unblock = crossFrameUnblocks.get(id);
    crossFrameUnblocks.delete(id);
    if (unblock) unblock();
  }
  // (task 64af4) for the checkpoint writer: this window's frames whose documents run in other
  // runtimes, as [the driver's id, the frame element, its size]; null while one still loads (its
  // load blocks this window's); and the targets of the windows of other runtimes this window made
  // proxies for. For the loader: a frame made again with its id, and such a window's proxy.
  function remoteFrameState() {
    if (crossFrameUnblocks.size) return null;
    const list = [];
    for (const [id, el] of crossFrames) list.push([id, el, crossFrameSizes.get(id) || [0, 0]]);
    return list;
  }
  function restoreRemoteFrame(id, el, size) {
    crossFrames.set(id, el);
    crossFrameSizes.set(id, size);
    crossFrameOf.set(el, id);
    if (__mrtWindows(16, el, crossOriginWindow(id))) crossOriginFaces.set(id, __mrtWindows(0, el));
    share("crossFrameOwners", () => new Map()).set(id, { deliver: deliverFrameMessage, mrt: global.__mrt });
    shared.crossFrames = (shared.crossFrames || 0) + 1;
  }
  // (task 64af4) the root windows this runtime runs for embedders in other runtimes, as [the
  // driver's frame id, the window, its requests' context]; and one made again for its frame id
  function rootWindowState() {
    const list = [];
    for (const [frame, win] of share("rootWindows", () => new Map())) list.push([frame, win, win.__mrt.bridgeContext()]);
    return list;
  }
  function restoreRootWindow(frame, win, context) {
    share("rootWindows", () => new Map()).set(frame, win);
    win.__mrt.becomeRootFrame(frame, context);
  }
  objectAssign(global.__mrt, {
    rootWindowState,
    restoreRootWindow,
    remoteFrameState,
    restoreRemoteFrame,
    remoteWindowTargets: () => Array.from(crossOriginWindows.keys()),
    remoteWindow: target => crossOriginWindow(target),
    remoteWindowTarget: proxy => crossOriginTargets.get(proxy),
  });
  objectAssign(global.__mrt, {
    // (the C++ layer's RemoveChildNode, B249) a frame element left its document: its browsing
    // context is discarded (nsFrameLoader::Destroy from UnbindFromTree), so the runtime of its
    // cross-origin document ends as a replaced one does, an open still queued is dropped, and a
    // deferred navigation (prelude.js's frameDetached) is discarded
    frameRemoved(el) { global.__mrt.frameDetached(el); replaceCrossOriginFrame(el); },
    // (the C++ layer's CloseWindow) this window is gone, a removed frame's or a navigated one's: the
    // cross-origin frames it opened go with it
    windowClosed() {
      // (first: the releases may go over the document's direct channel)
      if (idbRelease.run) idbRelease.run();
      if (wsRelease.run) wsRelease.run();
      if (fetchDocument) {
        bridgeNative("!close/" + fetchDocument + ":{}");
        fetchDocument = 0;
      }
      for (const el of [...crossFrames.values()]) replaceCrossOriginFrame(el);
    },
  });
  function openCrossOriginFrame(el, url, unblock, time) {
    const { width, height } = frameSize(el);
    // the driver could not fetch its document (Firefox would show an error page; GAPS B57), or
    // Firefox did not load it (tracking protection refused it): the frame keeps its initial
    // about:blank, of this window's origin, and its element gets no load event
    // The frame's browsing-context name goes with it (B390): the name its initial about:blank
    // window has here (its element's name attribute, or what a script of this origin set), as
    // Gecko's BrowsingContext keeps the name for the document it loads.
    const view = __mrtWindows(0, el), blank = view ? viewTargets.get(view) || view : null;
    const initial = blank && !crossOriginWindowsHeld.has(blank) ? contextNames.byWindow.get(blank) : undefined;
    const name = initial ?? reflectApply(attrOwn, el, ["name"]) ?? "";
    // (the expanded ad pilot, task f07c5, and the scripted policy's facts, task 85de4) the ad rule
    // its runtime inherits: the one this frame was identified by, or the one this window inherits
    const adFrame = global.__mrt.frameAdProvenance ? global.__mrt.frameAdIdentity(el) || global.__mrt.inheritedAdRule() : null;
    let r;
    try { r = bridge("frameOpen", { url, width, height, origin: global.origin, referrer: document.URL, time, name, adFrame: adFrame || undefined }); } catch (e) { unblock(); return; }
    if (r.loaded === false) { unblock(); return; }
    crossFrames.set(r.id, el);
    crossFrameSizes.set(r.id, [width, height]);
    crossFrameUnblocks.set(r.id, unblock);
    crossFrameOf.set(el, r.id);
    // its WindowProxy forwards to the frame's runtime (B260)
    if (__mrtWindows(16, el, crossOriginWindow(r.id))) crossOriginFaces.set(r.id, __mrtWindows(0, el));
    // its messages are this window's (a frame opened by a same-origin frame's window is that
    // window's child); takeStep, run in the page's window, hands them here
    // (with this window's __mrt, which queues them as its tasks)
    share("crossFrameOwners", () => new Map()).set(r.id, { deliver: deliverFrameMessage, mrt: global.__mrt });
    // counted for the whole runtime (a frame of a same-origin frame's window counts too): realsite
    // steps the page's tasks while there is one
    shared.crossFrames = (shared.crossFrames || 0) + 1;
  }
  if (!isWorker) {
  // (prelude.js's accessors are the same on HTMLIFrameElement and HTMLFrameElement)
  frameContent.window = objectGetOwnPropertyDescriptor(global.HTMLIFrameElement.prototype, "contentWindow");
  frameContent.document = objectGetOwnPropertyDescriptor(global.HTMLIFrameElement.prototype, "contentDocument");
  // (native stand-ins over the piece "html-misc")
  for (const frameProto of [global.HTMLIFrameElement.prototype, global.HTMLFrameElement.prototype]) {
    lazyMember(frameProto, "contentWindow", "getter", 0, LAZY_MISC);
    lazyMember(frameProto, "contentDocument", "getter", 0, LAZY_MISC);
  }
  }
  // A message the driver hands over: dispatched at the window as a MessageEvent, its source the
  // sender's WindowProxy; a frame runtime's load fires its frame element's load event
  function deliverFrameMessage(m) {
    if (m.kind === "load" || m.kind === "gone") {
      const el = crossFrames.get(m.from);
      if (el && m.kind === "load") el.dispatchEvent(trustEvent(new Event("load")));
      // a frame runtime that ended before its load (the driver's "gone") unblocks it too
      const unblock = crossFrameUnblocks.get(m.from);
      crossFrameUnblocks.delete(m.from);
      if (unblock) unblock();
      return;
    }
    const source = m.from === "parent" ? crossOriginWindow("parent") : faceOf(crossOriginWindow(m.from));
    portsFromRuntime(m.data);
    let message;
    try { message = decodeEnvelope(m.data); } catch (e) {
      global.dispatchEvent(trustEvent(new global.MessageEvent("messageerror", { origin: m.origin, source })));
      return;
    }
    global.dispatchEvent(trustEvent(new global.MessageEvent("message", {
      data: message.value, origin: m.origin, source, ports: message.ports
    })));
  }
  // Where a message of another runtime goes (`frameMessage`, as the driver handed it over): from its
  // embedder to a root window of this runtime, that window; from a frame, the window that opened it;
  // else this one. Its arrival is queued at the sender's time; a message (not a load or an end) is
  // then dispatched as a task of its own, dropped if its window closes. Each step's bindings are
  // named, so that a persistent checkpoint finds the task and saves the message (task 64af4).
  function frameMessageRoute(m) {
    const owners = shared.crossFrameOwners;
    const root = m.from === "parent" && m.to !== undefined && share("rootWindows", () => new Map()).get(m.to);
    const owner = !root && m.from !== "parent" && owners && owners.get(m.from);
    return {
      deliver: root ? root.__mrt.deliverFromEmbedder : owner ? owner.deliver : deliverFrameMessage,
      mrt: root ? root.__mrt : owner ? owner.mrt : global.__mrt,
    };
  }
  const frameMessageArrival = frameMessage => () => {
    const { deliver, mrt } = frameMessageRoute(frameMessage);
    if (frameMessage.kind === "load" || frameMessage.kind === "gone") deliver(frameMessage);
    else mrt.queueTask(frameMessageDispatch(frameMessage));
  };
  const frameMessageDispatch = frameDispatch => () => frameMessageRoute(frameDispatch).deliver(frameDispatch);
  objectAssign(global.__mrt, {
    // the driver's answer to a step (realsite's take_turn): its messages queued as tasks at their
    // senders' times; 1 to run the next task, 0 to finish
    takeStep(reply) {
      const r = (reply && reply.ok) || {};
      for (const m of r.messages || []) {
        if (m.kind === "framePort") {
          global.__mrt.queueAt(framePortArrival(m), m.time);
          continue;
        }
        // (the runtime's own tasks, which stay when this window closes, GAPS B257)
        if (m.kind === "open") {
          global.__mrt.queueRuntimeAt(() => openRootWindow(m), m.time);
          continue;
        }
        if (m.kind === "close") {
          global.__mrt.queueRuntimeAt(() => closeRootWindow(m), m.time);
          continue;
        }
        // (another top-level window's message, end or location change: a task of the page's window)
        if (m.kind === "windowMessage" || m.kind === "windowClosed" || m.kind === "windowNavigate") {
          global.__mrt.queueAt(() => global.__mrt.queueTask(() => deliverWindowEvent(m)), m.time);
          continue;
        }
        const { mrt } = frameMessageRoute(m);
        mrt.queueAt(frameMessageArrival(m), m.time);
      }
      return r.finish ? 0 : 1;
    },
    // (task 64af4) a message of another runtime in this one's queue, saved by a checkpoint as the
    // message (JSON) and whether it arrived: made again here, for the window it is for now
    frameMessageTask(json, arrived) {
      const m = jsonParse(json);
      if (m === null || typeof m !== "object") throw new TypeError("checkpoint frame message");
      return arrived ? frameMessageDispatch(m) : frameMessageArrival(m);
    },
    // the messages of a wait's answer on the real clock (HTTP viewer, B201): the frame runtimes run
    // beside this one, so each is a task from now, in the order they came
    takeMessages(list) {
      const now = clockNow();
      global.__mrt.takeStep({ ok: { messages: list.map(m => objectAssign({}, m, { time: now })) } });
    },
    crossOriginView,
    // (task 64af4) for the checkpoint writer and loader: the window a view of this runtime shows
    // (undefined for any other object), and this window's view of a window of this runtime
    crossOriginViewTarget: view => viewTargets.get(view),
    liveCrossOriginViews: () => liveViews(),
    windowView: win => __mrtWindows(12, win),
    // a message from another window of this runtime, as a task of this window: its source this
    // window's view of the sender
    // (its ports made in this window's realm)
    receiveMessage(env, origin, from) {
      const source = __mrtWindows(12, from);
      let m;
      try { m = decodeEnvelope(env); } catch (e) {
        global.dispatchEvent(trustEvent(new global.MessageEvent("messageerror", { origin, source })));
        return;
      }
      global.dispatchEvent(trustEvent(new global.MessageEvent("message", { data: m.value, origin, source, ports: m.ports })));
    },
    setBridgeContext(ctx, ancestor) { bridgeContext = ctx; foreignAncestor = !!ancestor; },
    bridgeContext: () => bridgeContext,
    foreignAncestor: () => foreignAncestor,
    deliverFromEmbedder: m => deliverFrameMessage(m),
    // a root window (openRootWindow): its parent and top are its embedder in another runtime; its
    // requests are served in its frame's <iframe> in the bridge tab
    becomeRootFrame(frameId, context) {
      rootFrameId = frameId;
      bridgeContext = context;
      // in the page's runtime, the embedder is another site's frame (a frame runtime's windows are
      // third parties anyway, with no foreign-ancestor bit)
      foreignAncestor = !shared.frameProcess;
      global.__mrt.becomeFrameRuntime();
    },
    // a frame runtime's or a root window's embedder, as its own parent and top give it (the C++
    // layer's walks up the frames of its windows end there, __mrtWindows 2, 7 and 11), or undefined
    embedderWindow: () => (isFrameRuntime ? crossOriginWindow("parent") : undefined),
    // a frame runtime: its parent and top are its embedder, of another origin
    becomeFrameRuntime() {
      if (rootFrameId === null) shared.frameProcess = true;
      isFrameRuntime = true;
      defineOwn(global, "parent", { get: () => crossOriginWindow("parent"), configurable: true, enumerable: true });
      setUnforgeableTop(() => crossOriginWindow("parent"));
    },
  });

  // ---- dedicated workers (DESIGN, "Workers: the build plan"; Gecko's dom/workers) ----
  //
  // The page's side is the Worker interface (Worker.cpp); a worker's side, in its own global,
  // DedicatedWorkerGlobalScope and WorkerGlobalScope (WorkerScope.cpp). Between them, worker.rs: a
  // message is a task at the sender's time in the other side's queue (MessageEventRunnable).
  // What a worker hands its parent comes back when its task ends, as JSON texts, each with `at`, the
  // worker's time:
  //   {m}       a message, an envelope of encodeMessage's (its encoding and the ports it carries)
  //   {port, m} a message for a port in another thread (routePort); `m` {c: 1} is that port closed
  //   {error}   an error its global did not cancel: message, filename, lineno, colno (WorkerErrorReport)
  //   {load}    its script did not load or compile: a plain `error` event at the Worker

  // The Worker constructor's arguments (Worker::Constructor, WorkerPrivate::Constructor), in a window
  // and in a worker (a nested worker): WorkerOptions' members read in WebIDL's order (by name), the
  // URL against `base` (the document's base, or the worker's script URL)
  const ENUM = (what, value, allowed, member, enumName) => {
    const s = String(value);
    if (!allowed.includes(s)) throw new TypeError(`${what}: '${s}' (value of '${member}' member of WorkerOptions) is not a valid value for enumeration ${enumName}.`);
    return s;
  };
  const workerArgs = (args, base) => {
    const what = "Worker constructor";
    if (args.length < 1) throw new TypeError(`${what}: At least 1 argument required, but only 0 passed`);
    // (TrustedScriptURL or USVString): a Trusted Types sink
    const url = global.__mrt.trustedTypes.compliant(args[0], "TrustedScriptURL", what, what);
    const options = args[1];
    let credentials = "same-origin", name = "", type = "classic";
    if (options !== undefined && options !== null) {
      if (typeof options !== "object" && typeof options !== "function") throw new TypeError(`${what}: Value can't be converted to a dictionary.`);
      const c = options.credentials;
      if (c !== undefined) credentials = ENUM(what, c, ["omit", "same-origin", "include"], "credentials", "RequestCredentials");
      const n = options.name;
      if (n !== undefined) name = String(n);
      const t = options.type;
      if (t !== undefined) type = ENUM(what, t, ["classic", "module"], "type", "WorkerType");
    }
    let resolved;
    try { resolved = new URL(url, base).href; } catch (e) {
      throw new DOMException(`${what}: Failed to load worker script at "${url}"`, "SyntaxError");
    }
    return { resolved, name, type, credentials };
  };
  // the worker's script URL, with a blob: URL's revoked flag when parsed (WorkerPrivate::GetLoadInfo)
  const workerScript = url => ({ url, blobLive: isBlobURL(url) && __mrtBlobURL(3, url) });
  // the worker's origin: a data: URL's script gets an opaque one (a null principal), any other its
  // parent's
  const workerOrigin = url => (/^data:/i.test(url) ? "null" : global.origin);

  if (!isWorker) {
    // Worker and SharedWorker: a piece (task 4c904), made when the page first names one
    lazyGlobals(["Worker", "SharedWorker"], () => {
    // @PIECE workers
    // ---- the page's side: Worker ----
    // per Worker: its id in worker.rs, and whether terminate() was called
    const workerStates = new WeakMap();
    // the prefix of the port ids a worker makes (newPortId)
    const workerPortTag = () => portScope + "w" + (shared.nextWorkerTag = (shared.nextWorkerTag || 0) + 1);
    // An item a worker handed over that is for the hub, done at once: a message for a port, routed
    // on (routePort); a message for this side, whose ports are on their way here. True when done.
    // A worker's nested workers (GAPS B82) are workers of this list too, the hub between them and
    // their parent: a worker asks for one ({spawn}), posts to it ({toChild}) and ends it
    // ({terminateChild}); what the nested worker hands over goes to its parent ({child, item}), at
    // the nested worker's time; a worker that ends ends its nested workers.
    const fromWorker = (item, fromId) => {
      if ("port" in item) { routePort(item.port, item.m, true, item.at); return true; }
      if ("locks" in item) { lockHub.handle(item.locks, workerLockClient(fromId, item.locks.client), item.at); return true; }
      if ("spawn" in item) { startNested(fromId, item.spawn, item.at); return true; }
      if ("toChild" in item) {
        const c = nested.get(item.toChild);
        if (c && !c.ended) { portsToWorker(c.id, item.m); __mrtWorker(1, c.id, jsonStringify(item.m), item.at); }
        return true;
      }
      if ("terminateChild" in item) { const c = nested.get(item.terminateChild); if (c) endNested(c); return true; }
      if ("closed" in item) { endNestedOf(fromId); dropWorkerLocks(fromId); }
      if ("m" in item) portsArrived(item.m);
      return false;
    };
    // Web Locks: a worker's client, its answers sent to it as worker messages; the client ids each
    // worker used, dropped from the hub when it ends
    const workerLockClients = new Map();
    const workerLockClient = (workerId, clientId) => {
      if (!workerLockClients.has(workerId)) workerLockClients.set(workerId, new Set());
      workerLockClients.get(workerId).add(clientId);
      return { id: clientId, deliver: (m, at) => __mrtWorker(1, workerId, jsonStringify({ locks: m }), at) };
    };
    const dropWorkerLocks = workerId => {
      const ids = workerLockClients.get(workerId);
      if (!ids) return;
      workerLockClients.delete(workerId);
      for (const id of ids) lockHub.dropClient(id, clockNow());
    };
    // by tag: {id, parent, tag, ended}
    const nested = share("nestedWorkers", () => new Map());
    const startNested = (parentId, spawn, at) => {
      const id = __mrtWorker(0, jsonStringify(spawn.config), spawn.origin, global.isSecureContext, global.crossOriginIsolated, at);
      attachNested({ id, parent: parentId, tag: spawn.config.portTag, ended: false });
    };
    // A nested worker `nestedC` registered with the hub: what it hands over goes to its parent. Also
    // how a persistent checkpoint's loader registers a saved one again (task 355af: restoreNested).
    const attachNested = nestedC => {
      const id = nestedC.id, parentId = nestedC.parent;
      workerOfTag.set(nestedC.tag, id);
      nested.set(nestedC.tag, nestedC);
      if (nestedC.ended) return;
      shared.workers.set(id, items => {
        for (const item of items) {
          if (fromWorker(item, id) || nestedC.ended) continue;
          if ("m" in item) portsToWorker(parentId, item.m);
          __mrtWorker(1, parentId, jsonStringify({ child: nestedC.tag, item }), item.at);
        }
      });
    };
    // (task 355af) the hub's nested workers, [tag, id, parent id, ended], and one registered again
    objectAssign(workerHooks, {
      nestedList: () => arrayFrom(nested.values(), c => [c.tag, c.id, c.parent, c.ended]),
      restoreNested(tag, id, parent, ended) {
        if (typeof tag !== "string" || typeof id !== "number" || typeof parent !== "number" || typeof ended !== "boolean" || nested.has(tag)) {
          throw new TypeError("checkpoint nested worker");
        }
        attachNested({ id, parent, tag, ended });
      },
    });
    const endNested = c => {
      if (c.ended) return;
      c.ended = true;
      __mrtWorker(4, c.id);
      dropWorkerLocks(c.id);
      __mrtBlobURL(4, c.tag, clockNow());
      shared.workers.delete(c.id);
      endNestedOf(c.id);
    };
    const endNestedOf = parentId => { for (const c of nested.values()) if (c.parent === parentId) endNested(c); };
    const workerState = (w, member) => {
      const st = w !== null && typeof w === "object" ? workerStates.get(w) : undefined;
      if (!st) throw new TypeError(`'${member}' called on an object that does not implement interface Worker.`);
      return st;
    };
    // Worker::Constructor and WorkerPrivate::Constructor
    const Worker = function Worker(scriptURL) {
      if (!new.target) throw new TypeError("Worker constructor: 'new' is required");
      const { resolved, name, type, credentials } = workerArgs(arguments, document.baseURI);
      const portTag = workerPortTag();
      const config = jsonStringify(objectAssign({ name, type, credentials, ctx: currentBridgeContext(), owner: global.origin, portTag }, workerScript(resolved)));
      const id = __mrtWorker(0, config, workerOrigin(resolved), global.isSecureContext, global.crossOriginIsolated, clockNow());
      attachWorker(this, { id, terminated: false, portTag });
    };
    // A Worker object's side of worker `workerSt.id` (worker.rs): its state, and what the worker hands
    // back, each a task of this loop at the worker's time. Also how a persistent checkpoint's loader
    // makes a saved Worker again (task 355af: makeWorker); the bindings are named so that the
    // checkpoint's rules can name them.
    const attachWorker = (madeWorker, workerSt) => {
      workerStates.set(madeWorker, workerSt);
      brand(madeWorker, Worker);
      if (workerSt.terminated) return;
      const id = workerSt.id;
      workerOfTag.set(workerSt.portTag, id);
      shared.workers.set(id, items => {
        for (const item of items) {
          if (fromWorker(item, id)) continue;
          global.__mrt.queueAt(workerItemTask(madeWorker, workerSt, item), item.at);
        }
      });
    };
    // The task that gives a Worker what its worker handed over (`workerItem`: a message, an error, a
    // script that did not load). Its bindings are named so that a persistent checkpoint finds them
    // and saves the task (task 355af: itemTask makes it again).
    const workerItemTask = (madeWorker, workerSt, workerItem) => () => {
      if (workerSt.terminated) return;
      if ("m" in workerItem) dispatchMessage(madeWorker, workerItem.m);
      else if ("error" in workerItem) {
        // WorkerErrorReport::ReportError at the parent: cancelable; not cancelled, the console
        const e = workerItem.error;
        const ev = new ErrorEvent("error", { message: e.message, filename: e.filename, lineno: e.lineno, colno: e.colno, error: null, cancelable: true })
        trustEvent(ev);
        if (madeWorker.dispatchEvent(ev)) report("uncaught", "error", [e.message]);
      } else if ("load" in workerItem) {
        madeWorker.dispatchEvent(trustEvent(new Event("error")));
      }
    };
    // (task 355af) the persistent checkpoint's hooks (workerHooks): a Worker's state [id,
    // terminated, port tag] (null for anything that is no Worker), and a Worker made again with it
    objectAssign(workerHooks, {
      state(v) {
        const st = v !== null && typeof v === "object" ? workerStates.get(v) : undefined;
        return st ? [st.id, st.terminated, st.portTag] : null;
      },
      make(id, terminated, portTag) {
        if (typeof id !== "number" || !(id >= 0) || typeof portTag !== "string" || typeof terminated !== "boolean" ||
            (!terminated && shared.workers.has(id))) {
          throw new TypeError("checkpoint worker");
        }
        const w = objectCreate(Worker.prototype);
        attachWorker(w, { id, terminated, portTag });
        return w;
      },
      // the task giving Worker `w` an item its worker handed over (JSON), queued again by the loader
      itemTask(w, json) {
        const st = w !== null && typeof w === "object" ? workerStates.get(w) : undefined;
        const item = jsonParse(json);
        if (!st || item === null || typeof item !== "object") throw new TypeError("checkpoint worker item");
        return workerItemTask(w, st, item);
      },
    });
    objectSetPrototypeOf(Worker, EventTarget);
    objectSetPrototypeOf(Worker.prototype, EventTarget.prototype);
    for (const [key, desc] of objectEntries(objectGetOwnPropertyDescriptors({
      // Worker::PostMessage: nothing once terminated; otherwise cloned now, a task in the worker
      postMessage(message) {
        const st = workerState(this, "postMessage");
        if (arguments.length < 1) throw new TypeError("Worker.postMessage: At least 1 argument required, but only 0 passed");
        const transfer = transferList("Worker.postMessage", arguments[1]);
        const env = encodeMessage(message, transfer, st.id);
        if (st.terminated) return;
        postToWorker(st.id, env);
      },
      // Worker::Terminate: the worker ends; what it posted and was not delivered is dropped
      terminate() {
        const st = workerState(this, "terminate");
        if (st.terminated) return;
        st.terminated = true;
        __mrtWorker(4, st.id);
        dropWorkerLocks(st.id);
        __mrtBlobURL(4, st.portTag, clockNow());
        endNestedOf(st.id);
        shared.workers.delete(st.id);
      },
    }))) defineOwn(Worker.prototype, key, { ...desc, enumerable: true });
    global.__mrt.defineEventHandlers(Worker.prototype, ["onmessage", "onmessageerror", "onerror"]);
    defineOwn(Worker.prototype, Symbol.toStringTag, { value: "Worker", configurable: true });
    define(global, "Worker", Worker);

    // ---- the page's side: SharedWorker (GAPS B85; Gecko's SharedWorker.cpp, SharedWorkerManager.cpp,
    // SharedWorkerChild.cpp) ----
    // The runtime's shared workers by script URL and name (SharedWorkerManager::MatchSharedWorker; a
    // runtime is one origin and one partition): its id in worker.rs, its type and credentials, the
    // SharedWorker objects connected to it by port id, and whether it has ended (close(), or a script
    // that did not load), after which a new SharedWorker starts another.
    const sharedWorkers = new Map();
    // per SharedWorker: its port
    const sharedWorkerStates = new WeakMap();
    const startSharedWorker = (key, config) => {
      const id = __mrtWorker(0, jsonStringify(config), workerOrigin(config.url), global.isSecureContext, global.crossOriginIsolated, clockNow(), true);
      return attachSharedWorker(key, { id, type: config.type, credentials: config.credentials, clients: new Map(), ended: false, portTag: config.portTag });
    };
    // A running shared worker `sharedSw` of key `sharedKey`, registered: what the worker hands back,
    // its end at once (a SharedWorker made after it starts a new worker), the rest each a task of this
    // loop at the worker's time. Also how a persistent checkpoint's loader registers a saved one again
    // (task 355af); the bindings are named so that its rules can name them.
    const attachSharedWorker = (sharedKey, sharedSw) => {
      const id = sharedSw.id;
      workerOfTag.set(sharedSw.portTag, id);
      sharedWorkers.set(sharedKey, sharedSw);
      shared.workers.set(id, items => {
        for (const item of items) {
          if ("closed" in item) {
            sharedSw.ended = true;
            endNestedOf(id);
            dropWorkerLocks(id);
            if (sharedWorkers.get(sharedKey) === sharedSw) sharedWorkers.delete(sharedKey);
            continue;
          }
          if (fromWorker(item, id)) continue;
          global.__mrt.queueAt(() => {
            if ("error" in item) {
              // SharedWorkerChild::RecvError: an ErrorEvent at each SharedWorker of the worker,
              // cancelable, its `error` not set; one not cancelled, the console
              const e = item.error;
              for (const target of sharedSw.clients.values()) {
                const ev = new ErrorEvent("error", { message: e.message, filename: e.filename, lineno: e.lineno, colno: e.colno, cancelable: true })
                trustEvent(ev);
                if (target.dispatchEvent(ev)) report("uncaught", "error", [e.message]);
              }
            } else if ("load" in item) {
              // SharedWorker::ErrorPropagation: a plain error event
              for (const target of sharedSw.clients.values()) target.dispatchEvent(trustEvent(new Event("error")));
            }
          }, item.at);
        }
      });
      return sharedSw;
    };
    // (task 355af) the persistent checkpoint's hooks for SharedWorker objects: the state of `v`
    // [its port, the key of the shared worker it is a client of (null: connected to none, or one
    // that ended), that worker's id, type, credentials and port tag], and a SharedWorker made again
    // (`make`, before its port exists; `attach`, with it, registering its shared worker once)
    objectAssign(workerHooks, {
      sharedState(v) {
        const st = v !== null && typeof v === "object" ? sharedWorkerStates.get(v) : undefined;
        if (!st) return null;
        for (const [key, sw] of sharedWorkers) {
          for (const client of sw.clients.values()) if (client === v) return [st.port, key, sw.id, sw.type, sw.credentials, sw.portTag];
        }
        return [st.port, null, -1, "", "", ""];
      },
      makeShared: () => brand(objectCreate(SharedWorker.prototype), SharedWorker),
      attachShared(v, port, key, id, type, credentials, portTag) {
        const portSt = isPort(port) ? portStates.get(port) : undefined;
        if (!portSt || sharedWorkerStates.has(v) || (key !== null && (typeof key !== "string" || typeof id !== "number" || typeof portTag !== "string"))) {
          throw new TypeError("checkpoint shared worker");
        }
        sharedWorkerStates.set(v, { port });
        if (key === null) return;
        const sw = sharedWorkers.get(key) || attachSharedWorker(key, { id, type, credentials, clients: new Map(), ended: false, portTag });
        if (sw.id !== id) throw new TypeError("checkpoint shared worker");
        sw.clients.set(portSt.id, v);
      },
    });
    // SharedWorker::Constructor
    const SharedWorker = function SharedWorker(scriptURL) {
      const what = "SharedWorker constructor";
      if (!new.target) throw new TypeError(`${what}: 'new' is required`);
      if (arguments.length < 1) throw new TypeError(`${what}: At least 1 argument required, but only 0 passed`);
      const url = global.__mrt.trustedTypes.compliant(scriptURL, "TrustedScriptURL", what, what);
      // (DOMString or WorkerOptions): a string is the name; a dictionary's members in WebIDL's order
      const options = arguments[1];
      let credentials = "same-origin", name = "", type = "classic";
      if (options !== undefined && options !== null && typeof options !== "object" && typeof options !== "function") {
        name = String(options);
      } else if (options !== undefined && options !== null) {
        const c = options.credentials;
        if (c !== undefined) credentials = ENUM(what, c, ["omit", "same-origin", "include"], "credentials", "RequestCredentials");
        const n = options.name;
        if (n !== undefined) name = String(n);
        const t = options.type;
        if (t !== undefined) type = ENUM(what, t, ["classic", "module"], "type", "WorkerType");
      }
      // the URL against the document's base (WorkerPrivate::GetLoadInfo); a script of another origin
      // fails at load, not here
      let resolved;
      try { resolved = new URL(url, document.baseURI).href; } catch (e) {
        throw new DOMException("An invalid or illegal string was specified", "SyntaxError");
      }
      // SharedWorker.port and the worker's end of it, a MessageChannel's two ports (as Gecko's)
      const portId = newPortId(), workerPortId = newPortId();
      const st = { port: makePort({ id: portId, other: workerPortId }) };
      sharedWorkerStates.set(this, st);
      brand(this, SharedWorker);
      const key = resolved + "\n" + name;
      const found = sharedWorkers.get(key);
      if (found && (found.type !== type || found.credentials !== credentials)) {
        // the same URL and name with another type or credentials (ErrorMismatchOptions): the
        // console, then a plain error event; this one connects to nothing
        global.__mrt.queueTask(() => {
          report("console", "error", ["Failed to connect an existing shared worker because the type or credentials given on the SharedWorker constructor do not match the existing shared worker's type or credentials"]);
          this.dispatchEvent(trustEvent(new Event("error")));
        });
        return;
      }
      const sw = found || startSharedWorker(key, objectAssign({ name, type, credentials, ctx: currentBridgeContext(), owner: global.origin, kind: "shared", portTag: workerPortTag() }, workerScript(resolved)));
      sw.clients.set(portId, this);
      // the worker's connect event for its end of the port (WorkerPrivate::ConnectMessagePort)
      const env = { d: "", t: [{ id: workerPortId, other: portId, held: [] }] };
      portsToWorker(sw.id, env);
      postToWorker(sw.id, { connect: env });
    };
    objectSetPrototypeOf(SharedWorker, EventTarget);
    objectSetPrototypeOf(SharedWorker.prototype, EventTarget.prototype);
    defineOwn(SharedWorker.prototype, "port", {
      get() {
        const st = this !== null && typeof this === "object" ? sharedWorkerStates.get(this) : undefined;
        if (!st) throw new TypeError("'get port' called on an object that does not implement interface SharedWorker.");
        return st.port;
      },
      configurable: true, enumerable: true,
    });
    global.__mrt.defineEventHandlers(SharedWorker.prototype, ["onerror"]);
    defineOwn(SharedWorker.prototype, Symbol.toStringTag, { value: "SharedWorker", configurable: true });
    define(global, "SharedWorker", SharedWorker);
    // @END workers
    }, ["Worker", "SharedWorker"]);
  } else {
    // ---- a worker's side: DedicatedWorkerGlobalScope or SharedWorkerGlobalScope, and WorkerGlobalScope ----
    // @WORKER_NAMES@
    // a shared worker's global (the C++ layer made it a SharedWorkerGlobalScope; GAPS B85)
    const isShared = typeof global.SharedWorkerGlobalScope === "function";
    let config = null, started = false, closing = false, reporting = false;
    // what came before the script ran, messages and a shared worker's connections, each a task to
    // queue then (Gecko queues them until the worker runs)
    const early = [];
    const runEarly = () => { for (const task of early.splice(0)) global.__mrt.queueTask(task); };
    const out = item => __mrtWorkerOut(jsonStringify(objectAssign(item, { at: clockNow() })));
    // Web Locks: this worker's requests go to the hub with the task's items
    lockLink.toHub = msg => out({ locks: objectAssign(msg, { client: lockClient() }) });
    const scope = global.__mrtWorkerScope;
    // the worker ends after this task (close(), or a script that did not load); a shared worker's page
    // forgets it, so that a SharedWorker made after this starts another
    // the worker ends: a shared worker tells its parent, and the blob: URLs it made are revoked
    // (WorkerGlobalScope::UnregisterHostObjectURI)
    const closeScope = () => {
      if (!closing) out({ closed: 1 });
      if (!closing) __mrtBlobURL(4, blobURLOwner, clockNow());
      closing = true;
    };

    // An uncaught exception (WorkerPrivate::ReportError, WorkerErrorReport): an ErrorEvent at the
    // global, its onerror called with the error's parts; not cancelled, the parent gets it. One thrown
    // while that runs goes to the parent at once.
    const errorParts = e => (e !== null && typeof e === "object" && "message" in e && "fileName" in e
      ? { message: `${e.name}: ${e.message}`, filename: String(e.fileName), lineno: e.lineNumber | 0, colno: e.columnNumber | 0 }
      : { message: "uncaught exception: " + String(e), filename: config ? config.url : "", lineno: 0, colno: 0 });
    const reportError = (e, parts = errorParts(e)) => {
      if (reporting) { out({ error: parts }); return; }
      reporting = true;
      let cancelled = false;
      try {
        const ev = new ErrorEvent("error", { message: parts.message, filename: parts.filename, lineno: parts.lineno, colno: parts.colno, error: e, cancelable: true });
        trustEvent(ev);
        events.recordOf(ev)._onErrorArgs = [parts.message, parts.filename, parts.lineno, parts.colno, e];
        cancelled = !global.dispatchEvent(ev);
      } finally {
        reporting = false;
      }
      if (!cancelled) out({ error: parts });
    };
    global.__mrt.setWorkerErrorReport(reportError);

    // WorkerLocation and WorkerNavigator, interfaces as Gecko's
    const illegal = name => ({ [name]: function () { throw new TypeError("Illegal constructor."); } })[name];
    const WorkerLocation = illegal("WorkerLocation");
    let scriptURL = null;
    for (const part of ["href", "origin", "protocol", "host", "hostname", "port", "pathname", "search", "hash"]) {
      defineOwn(WorkerLocation.prototype, part, { get() { return scriptURL[part]; }, configurable: true, enumerable: true });
    }
    defineOwn(WorkerLocation.prototype, "toString", { value: function toString() { return scriptURL.href; }, writable: true, configurable: true, enumerable: true });
    defineOwn(WorkerLocation.prototype, Symbol.toStringTag, { value: "WorkerLocation", configurable: true });
    const workerLocation = objectCreate(WorkerLocation.prototype);
    const WorkerNavigator = illegal("WorkerNavigator");
    for (const member of isShared ? SHARED_WORKER_NAVIGATOR_MEMBERS : WORKER_NAVIGATOR_MEMBERS) {
      if (member in env.navigator) defineOwn(WorkerNavigator.prototype, member, { get() { return env.navigator[member]; }, configurable: true, enumerable: true });
    }
    if (global.isSecureContext) defineOwn(WorkerNavigator.prototype, "locks", { get() { makeLocks(); return lockLink.manager; }, configurable: true, enumerable: true });
    defineOwn(WorkerNavigator.prototype, "permissions", { get() { return permissions; }, configurable: true, enumerable: true });
    if (global.isSecureContext) defineOwn(WorkerNavigator.prototype, "storage", { get() { return storageManager; }, configurable: true, enumerable: true });
    defineOwn(WorkerNavigator.prototype, Symbol.toStringTag, { value: "WorkerNavigator", configurable: true });
    const workerNavigator = objectCreate(WorkerNavigator.prototype);
    define(global, "WorkerLocation", WorkerLocation);
    define(global, "WorkerNavigator", WorkerNavigator);
    getter(global, "location", () => workerLocation);
    getter(global, "navigator", () => workerNavigator);

    // a script fetched for the worker (WorkerScriptLoader), loaded for `origin`: a data: URL's text; a
    // blob: URL's bytes from the table when that origin made it (`parsedLive`: the URL was not revoked
    // when parsed); otherwise, for the main script, the owner's origin only, and for an imported one
    // any origin (GetClassicSecFlags: SEC_REQUIRE_SAME_ORIGIN_DATA_IS_BLOCKED for the main script,
    // SEC_ALLOW_CROSS_ORIGIN_INHERITS_SEC_CONTEXT for importScripts). Any content type runs. Null when
    // it does not load.
    const fetchWorkerScript = (url, parsedLive, origin, isMainScript) => {
      if (/^data:/i.test(url)) {
        const d = global.__mrt.readDataURL(url);
        return d ? { status: 200, body: d.text } : null;
      }
      if (isBlobURL(url)) {
        const entry = __mrtBlobURL(2, url, origin, !!parsedLive, clockNow());
        return entry ? { status: 200, body: new TextDecoder().decode(entry[0]) } : null;
      }
      if (isMainScript && new URL(url).origin !== config.owner) return null;
      let r = null;
      try { r = bridge("fetch", { url, method: "GET", headers: [], body: null, script: true, dest: isMainScript ? "worker" : "script" }); } catch (e) {}
      return r && r.status >= 200 && r.status < 300 && r.body != null ? r : null;
    };
    // WorkerGlobalScope::ImportScripts: every URL resolved first, then each fetched and run in order,
    // at once; one that does not load throws a NetworkError, one that does not compile its SyntaxError.
    // A script of another origin runs with muted errors (NetworkLoadHandler: the channel's principal
    // not subsumed), and what it throws, compiling or running, becomes a NetworkError
    // (WorkerScriptLoader::ShutdownScriptLoader).
    define(global, "importScripts", function importScripts(...urls) {
      if (config && config.type === "module") throw new TypeError("WorkerGlobalScope.importScripts: Using `ImportScripts` inside a Module Worker is disallowed.");
      // a blob: URL revoked before it is parsed does not parse (ChannelFromScriptURL)
      const resolved = urls.map(u => {
        let url;
        try { url = new URL(String(u), scriptURL.href).href; } catch (e) {}
        if (url === undefined || (isBlobURL(url) && !__mrtBlobURL(3, url))) throw new DOMException(`WorkerGlobalScope.importScripts: Failed to load worker script at "${u}"`, "SyntaxError");
        return url;
      });
      for (const url of resolved) {
        const r = fetchWorkerScript(url, true, global.origin, false);
        if (!r) throw new DOMException("A network error occurred.", "NetworkError");
        const muted = !isBlobURL(url) && new URL(url).origin !== global.origin;
        let result;
        try {
          result = scope.runScript(r.body, url, muted);
        } catch (e) {
          if (muted) throw new DOMException("A network error occurred.", "NetworkError");
          throw e;
        }
        if (result !== 0) throw muted ? new DOMException("A network error occurred.", "NetworkError") : result;
      }
    });
    // WorkerGlobalScopeBase::ReportError: the value's report (reportedParts) through WorkerPrivate's,
    // as an uncaught exception's (moved to WorkerGlobalScope's prototype below)
    define(global, "reportError", { reportError(e) {
      const stack = new Error().stack;
      if ((this ?? global) !== global) throw new TypeError("'reportError' called on an object that does not implement interface WorkerGlobalScope.");
      if (arguments.length < 1) throw new TypeError("WorkerGlobalScope.reportError: At least 1 argument required, but only 0 passed");
      reportError(e, reportedParts(e, stack));
    } }.reportError);
    // DedicatedWorkerGlobalScope's or SharedWorkerGlobalScope's own members, on the global as Firefox
    // has them; a shared worker has no postMessage, its ports do
    const ownMembers = {
      postMessage(message) {
        if (arguments.length < 1) throw new TypeError("DedicatedWorkerGlobalScope.postMessage: At least 1 argument required, but only 0 passed");
        out({ m: encodeMessage(message, transferList("DedicatedWorkerGlobalScope.postMessage", arguments[1]), "out") });
      },
      // WorkerGlobalScope::Close: what was posted in this task still goes; nothing runs after it
      close() { closeScope(); },
      get name() { return config ? config.name : ""; },
    };
    if (isShared) delete ownMembers.postMessage;
    for (const [key, desc] of objectEntries(objectGetOwnPropertyDescriptors(ownMembers))) {
      defineOwn(global, key, { ...desc, enumerable: true, configurable: true });
    }
    global.__mrt.defineEventHandlers(global, isShared ? ["onconnect"] : ["onmessage", "onmessageerror", "onrtctransform"]);
    global.__mrt.defineEventHandlers(global, ["onerror", "onlanguagechange", "onoffline", "ononline", "onrejectionhandled", "onunhandledrejection"]);

    // Each name where Firefox's worker has it (worker_names.js): WorkerGlobalScope's members on its
    // prototype; a name Firefox's worker lacks (a window's that bridge.js defined anyway) removed,
    // except the [Exposed=*] interfaces of the pinned Web IDL that release Firefox does not build yet
    // (QuotaExceededError, task 54dce). Only names: the standard classes that are not made yet stay
    // unmade.
    {
      const EXPOSED_EVERYWHERE = ["QuotaExceededError"];
      const wgs = objectGetPrototypeOf(objectGetPrototypeOf(global));
      for (const name of objectGetOwnPropertyNames(global)) {
        if (name.startsWith("__")) continue;
        if (WORKER_GLOBAL_SCOPE_MEMBERS.includes(name)) {
          const desc = objectGetOwnPropertyDescriptor(global, name);
          delete global[name];
          defineOwn(wgs, name, { ...desc, enumerable: true, configurable: true });
        } else if (!(isShared ? SHARED_WORKER_GLOBAL_NAMES : WORKER_GLOBAL_NAMES).has(name) && !EXPOSED_EVERYWHERE.includes(name)) {
          delete global[name];
        }
      }
    }

    // A module worker (WorkerModuleLoader): its graph fetched, linked and evaluated by the C++ layer's
    // module loader, which reports what it throws (workerError); a graph that does not load is a
    // plain error event at the Worker
    const runModuleWorker = () => {
      started = true;
      const url = config.url;
      blobModuleParsedLive = u => u === url && config.blobLive;
      const result = !/^data:/i.test(url) && new URL(url).origin !== config.owner ? 1 : __mrtModuleScript(url);
      if (result === 1 || result === 3) {
        out({ load: "failed" });
        closeScope();
        return;
      }
      runEarly();
    };
    // a message for a port in another thread, to the hub (routePort)
    portOut = (id, msg) => out({ port: id, m: msg });
    // WorkerPrivate::ConnectMessagePort: the worker's end of the SharedWorker's port, made here, in a
    // connect event at the global
    const connect = env => {
      const ports = receivePorts(env);
      global.dispatchEvent(trustEvent(new MessageEvent("connect", { data: "", source: ports[0], ports: objectFreeze(ports) })));
    };

    // ---- a worker's side: nested workers (Worker in a worker; GAPS B82) ----
    // The hub (the page's thread) starts each one and routes between it and this worker: this side
    // names it with a tag now, and its requests go out when the task ends.
    const nestedWorkers = new Map();
    const nestedStates = new WeakMap();
    let nestedCount = 0;
    const nestedState = (w, member) => {
      const st = w !== null && typeof w === "object" ? nestedStates.get(w) : undefined;
      if (!st) throw new TypeError(`'${member}' called on an object that does not implement interface Worker.`);
      return st;
    };
    const NestedWorker = function Worker(url) {
      if (!new.target) throw new TypeError("Worker constructor: 'new' is required");
      // the URL against this worker's script URL
      const { resolved, name, type, credentials } = workerArgs(arguments, scriptURL.href);
      const tag = config.portTag + "c" + ++nestedCount;
      nestedStates.set(this, { tag, terminated: false });
      brand(this, NestedWorker);
      nestedWorkers.set(tag, this);
      out({ spawn: { config: objectAssign({ name, type, credentials, ctx: bridgeContext, owner: global.origin, portTag: tag }, workerScript(resolved)),
                     origin: workerOrigin(resolved) } });
    };
    // what the nested worker handed over, at this worker's task: a message, an error (not cancelled
    // here, it goes on to this worker's parent, WorkerErrorReport), a script that did not load
    const nestedEvent = (w, item) => {
      if (nestedState(w, "event").terminated) return;
      if ("m" in item) dispatchMessage(w, item.m);
      else if ("error" in item) {
        const e = item.error;
        const ev = new ErrorEvent("error", { message: e.message, filename: e.filename, lineno: e.lineno, colno: e.colno, error: null, cancelable: true })
        trustEvent(ev);
        if (w.dispatchEvent(ev)) out({ error: e });
      } else if ("load" in item) w.dispatchEvent(trustEvent(new Event("error")));
    };
    // (task 355af) a persistent checkpoint's hooks for this worker's Worker objects: one's state [its
    // tag, terminated] (null for anything else), and one made again with it
    objectAssign(global.__mrt, {
      nestedWorkerState(v) {
        const st = v !== null && typeof v === "object" ? nestedStates.get(v) : undefined;
        return st ? [st.tag, st.terminated] : null;
      },
      makeNestedWorker(tag, terminated) {
        if (typeof tag !== "string" || typeof terminated !== "boolean" || (!terminated && nestedWorkers.has(tag))) throw new TypeError("checkpoint nested worker");
        const w = brand(objectCreate(NestedWorker.prototype), NestedWorker);
        nestedStates.set(w, { tag, terminated });
        if (!terminated) nestedWorkers.set(tag, w);
        return w;
      },
    });
    objectSetPrototypeOf(NestedWorker, EventTarget);
    objectSetPrototypeOf(NestedWorker.prototype, EventTarget.prototype);
    for (const [key, desc] of objectEntries(objectGetOwnPropertyDescriptors({
      postMessage(message) {
        const st = nestedState(this, "postMessage");
        if (arguments.length < 1) throw new TypeError("Worker.postMessage: At least 1 argument required, but only 0 passed");
        const env = encodeMessage(message, transferList("Worker.postMessage", arguments[1]), "out");
        if (!st.terminated) out({ toChild: st.tag, m: env });
      },
      terminate() {
        const st = nestedState(this, "terminate");
        if (st.terminated) return;
        st.terminated = true;
        nestedWorkers.delete(st.tag);
        out({ terminateChild: st.tag });
      },
    }))) defineOwn(NestedWorker.prototype, key, { ...desc, enumerable: true });
    global.__mrt.defineEventHandlers(NestedWorker.prototype, ["onmessage", "onmessageerror", "onerror"]);
    defineOwn(NestedWorker.prototype, Symbol.toStringTag, { value: "Worker", configurable: true });
    define(global, "Worker", NestedWorker);

    // The task that gives the worker's global a message from its parent (`workerMessage`, the
    // envelope's JSON), named so that a persistent checkpoint finds it and saves the task (task 355af)
    const workerMessageTask = workerMessage => () => { if (!closing) dispatchMessage(global, jsonParse(workerMessage)); };
    objectAssign(global.__mrt, {
      // worker.rs, once the global is set up: the worker's config (the Worker constructor's JSON), its
      // script loaded in a task at `at` and run when its response comes (SPEC decision 20)
      workerStart(json, at, missingLog) {
        // the worker's clock reads its parent's (the same real clock, from the parent's time now)
        global.__mrt.setClock(at);
        // the missing-API log (as installMissingLog's for a window, and like it only on a measurement
        // run, MRT_MISSING_LOG) against Firefox's worker names.
        // Not on the navigator: a proxy after WorkerNavigator.prototype would be seen by a script
        // that walks the chain to Object.prototype (the worker-names case does), where the global's
        // stands in Object.prototype's place with its names.
        if (missingLog) logMissingAt(EventTarget.prototype, [["WorkerGlobalScope", global, [...(isShared ? SHARED_WORKER_GLOBAL_NAMES : WORKER_GLOBAL_NAMES), ...WORKER_GLOBAL_SCOPE_MEMBERS], r => r === global]]);
        // then the global's chain immutable (after the log's proxy, as realsite does for a window)
        lockPrototypes();
        config = jsonParse(json);
        portPrefix = config.portTag;
        blobURLOwner = config.portTag;
        scriptURL = new URL(config.url);
        pageURL = scriptURL;
        bridgeContext = config.ctx;
        if (config.type === "module") {
          global.__mrt.queueAt(runModuleWorker, at);
          return;
        }
        global.__mrt.queueAt(() => {
          const r = fetchWorkerScript(config.url, config.blobLive, config.owner, true);
          afterNetwork(r, () => {
            const fail = () => { out({ load: "failed" }); closeScope(); };
            if (!r) return fail();
            started = true;
            try {
              const result = scope.runScript(r.body, config.url);
              if (result !== 0) return fail();
            } catch (e) {
              reportError(e);
            }
            runEarly();
          });
        }, at);
      },
      // a message from the parent (an envelope as JSON): a task at the parent's time, or waiting for
      // the script. A shared worker's is a connection ({connect}). A message for a port ({port, m})
      // goes to the port, or waits for it (routePort).
      workerReceive(json, at) {
        if (closing) return;
        const data = jsonParse(json);
        if ("port" in data) { routePort(data.port, data.m, true, at); return; }
        if ("locks" in data) { global.__mrt.queueAt(() => locksFromHub(data.locks), at); return; }
        if ("child" in data) { const w = nestedWorkers.get(data.child); if (w) global.__mrt.queueAt(() => nestedEvent(w, data.item), at); return; }
        if ("connect" in data) {
          const task = () => connect(data.connect);
          if (!started) early.push(task);
          else global.__mrt.queueAt(() => { if (!closing) task(); }, at);
          return;
        }
        if (!started) early.push(() => dispatchMessage(global, data));
        else global.__mrt.queueAt(workerMessageTask(json), at);
      },
      // (task 355af) a message's task, made again by a persistent checkpoint's loader
      workerMessageTask: json => workerMessageTask(json),
      // (task 355af) a persistent checkpoint's loader, in place of workerStart on a worker made again
      // from its state: what workerStart set from the config, the script not loaded again (it ran)
      workerResume(json) {
        if (config !== null) return false;
        lockPrototypes();
        config = jsonParse(json);
        portPrefix = config.portTag;
        blobURLOwner = config.portTag;
        scriptURL = new URL(config.url);
        pageURL = scriptURL;
        bridgeContext = config.ctx;
        started = true;
        return true;
      },
      workerClosed: () => closing,
      // worker.rs's Memory command: the missing-API log, most read first
      workerMissingAPIs: () => jsonStringify([...missing].sort((a, b) => b[1] - a[1])),
      // an uncaught exception of a module (the C++ layer's ReportModuleException in a worker)
      workerError: e => reportError(e),
    });
  }

  // ---- function names (GAPS B148) and receiver checks (GAPS B147) ----
  //
  // The members this file and prelude.js write in JS check `this` first, as Firefox's bindings do
  // (prelude.js, "receiver checks"): every node interface's (and EventTarget's), and those of the
  // interfaces below, whose objects are registered where they are made (brand). A lazy global's
  // members are guarded when it is made (prelude.js's lazyGlobals). Each member is also named as
  // Web IDL names it, which Function.prototype.toString shows: guardInterface's wrappers by their
  // labels, then prelude.js's nameGlobal for the rest.
  const GUARDED_INTERFACES = [
    "BroadcastChannel", "Location", "Navigator", "CSSRule", "CSSGroupingRule", "CSSConditionRule", "CSSMediaRule", "CSSSupportsRule",
    "CSSContainerRule", "CSSLayerBlockRule", "CSSStyleRule", "CSSImportRule", "CSSNamespaceRule", "CSSKeyframesRule",
    "CSSKeyframeRule", "CSSPageRule", "CSSScopeRule", "CSSStartingStyleRule", "CSSRuleList", "StyleSheet", "CSSStyleSheet",
    "Crypto", "DOMStringList", "FileReader", "FontFace", "FontFaceSet", "FormData", "Headers",
    "IDBCursor", "IDBCursorWithValue", "IDBDatabase", "IDBFactory", "IDBIndex", "IDBKeyRange", "IDBObjectStore", "IDBRequest",
    "IDBOpenDBRequest", "IDBTransaction", "LockManager", "MediaError", "MediaList", "MediaQueryList", "MediaSource", "MessagePort", "MimeType", "MimeTypeArray",
    "PerformanceObserver", "PermissionStatus", "Plugin", "PluginArray", "Request", "Response",
    "SharedWorker", "SourceBuffer", "SourceBufferList", "TextTrack", "TextTrackCue", "VTTCue", "TextTrackCueList",
    "TextTrackList", "TimeRanges", "URL", "URLSearchParams", "WebSocket", "Worker",
    "XMLHttpRequestEventTarget", "XMLHttpRequest", "XMLHttpRequestUpload",
  ];
  // The operations whose objects belong to their receiver's window (Web IDL's [NewObject] results
  // and the cached lists, made from this file's closures): called on another window's object, each
  // goes to that window's member (prelude.js's forwardToReceiverRealm, GAPS B286). The C++ layer's
  // own factories (createElement, cloneNode, ...) make their reflectors in the node's window already.
  // (the lists are the C++ layer's, made in their receiver's window: native_lists.h)
  const REALM_FACTORIES = [
    ["HTMLCanvasElement", ["getContext"]], ["CanvasRenderingContext2D", ["createImageData", "getImageData"]],
  ];
  // The piece "html-misc" (native_html.h, task bd9f6): click, contentEditable, isContentEditable,
  // Document's title, focus and blur, LinkStyle's sheet, a frame's contentWindow and contentDocument,
  // a script's async; their native stand-ins are where the JS members were.
  if (!isWorker) lazyPieces[LAZY_MISC] = () => {
    // @PIECE html-misc
    // the legacy factory functions' make functions (HTMLImageElement::Image, HTMLAudioElement::Audio,
    // HTMLOptionElement::Option: the option's selectedness is the `selected` argument, kept as if
    // script had set it)
    lazyImpls["Window.Image"] = (w, h) => {
      const img = document.createElement("img");
      if (w !== undefined) img.setAttribute("width", w);
      if (h !== undefined) img.setAttribute("height", h);
      return img;
    };
    lazyImpls["Window.Audio"] = src => {
      const audio = document.createElement("audio");
      audio.setAttribute("preload", "auto");
      if (src !== undefined) audio.src = String(src);
      return audio;
    };
    lazyImpls["Window.Option"] = (text = "", value, defaultSelected = false, selected = false) => {
      const option = document.createElement("option");
      text = String(text);
      if (text !== "") option.appendChild(document.createTextNode(text));
      if (value !== undefined) option.setAttribute("value", String(value));
      if (defaultSelected) option.setAttribute("selected", "");
      setRawSelected(option, !!selected);
      return option;
    };
    lazyDefM("HTMLElement", "click", function click() {
      if (handlingClick.has(this) || (isHTMLElement(this) && this.localName !== "fieldset" && isDisabledControl(this))) return;
      const e = newClick();
      handlingClick.add(this);
      try { this.dispatchEvent(e); } finally { handlingClick.delete(this); }
      activate(this, e, false, true);
    });
    lazyDef("HTMLElement", "contentEditable", function () { return editableState(this); }, function (v) {
      const m = String(v).toLowerCase();
      if (m === "inherit") this.removeAttribute("contenteditable");
      else if (m === "true" || m === "false" || m === "plaintext-only") this.setAttribute("contenteditable", m);
      else throw new DOMException("An invalid or illegal string was specified", "SyntaxError");
    });
    lazyDef("HTMLElement", "isContentEditable", function () {
      if (this.ownerDocument && this.ownerDocument.designMode === "on") return true;
      for (let n = this; n && n.nodeType === 1; n = n.parentNode) {
        const st = n instanceof HTMLElement ? editableState(n) : "inherit";
        if (st !== "inherit") return st !== "false";
      }
      return false;
    });
    lazyDef("Document", "title", function () { const t = this.querySelector("title"); return t ? t.textContent.trim() : ""; },
      function (v) { let t = this.querySelector("title"); if (!t && this.head) { t = this.createElement("title"); this.head.appendChild(t); } if (t) t.textContent = String(v); });
    const focus_ = function focus(options) {
      if (this.ownerDocument !== global.document || !isFocusable(this)) return;
      if (global.document.activeElement !== this) moveFocus(this);
      if (options !== null && typeof options === "object" && options.preventScroll) return;
      const r = this.getBoundingClientRect();
      const block = r.bottom <= 0 || r.top >= global.innerHeight, inline = r.right <= 0 || r.left >= global.innerWidth;
      if (block || inline) ownScrollIntoView.call(this, { block: block ? "center" : "nearest", inline: inline ? "center" : "nearest" });
    };
    const blur_ = function blur() {
      if (this.ownerDocument === global.document && global.document.activeElement === this) moveFocus(null);
    };
    for (const iface of ["HTMLElement", "SVGElement"]) { lazyDefM(iface, "focus", focus_); lazyDefM(iface, "blur", blur_); }
    for (const iface of HTML_ATTRIBUTE_OWNERS.sheet || ["Element"]) {
      lazyDef(iface, "sheet", function () { return isSheetOwner(this) ? ownerSheet(this) : undefined; });
    }
    for (const iface of ["HTMLIFrameElement", "HTMLFrameElement"]) {
      lazyDef(iface, "contentWindow", function () {
        const id = crossFrameOf.get(this);
        return id !== undefined && this.isConnected ? faceOf(crossOriginWindow(id)) : frameContent.window.get.call(this);
      });
      lazyDef(iface, "contentDocument", function () {
        return crossFrameOf.has(this) ? null : frameContent.document.get.call(this);
      });
    }
    lazyDef("HTMLScriptElement", "async", scriptAsync.get, function (v) { global.__mrt.scriptAsyncSet(this); scriptAsync.set.call(this, v); });
    // @END html-misc
  };
  // ---- the window's own members (Web IDL #dfn-attribute-getter, #dfn-attribute-setter,
  // #dfn-create-operation-function, #Replaceable; HTML's Window interface) ----
  //
  // Window is a [Global] interface: its attributes and operations are own properties of the window.
  // Each one called with an undefined or null `this` runs on the window, and with anything that is
  // not a window throws a TypeError (Object.create(window).setInterval(), focus.call(document.all)).
  // guardGlobal puts that check in front of the window's own operations and accessors written here
  // (the event handlers' accessors check in prelude.js's defineEventHandlers), and turns the
  // attributes kept as data properties into enumerable accessors: a [Replaceable] one's setter
  // defines an own data property in its place (and throws when that fails, as when a page made it
  // non-configurable), status (WINDOW_STRINGS) keeps the string it is given, the others are
  // read-only; the [LegacyUnforgeable] location and top become non-configurable accessors (GAPS
  // B287). Runs at the end of this file, before the page's scripts: whatever function the window
  // has then is the runtime's. Left as they are: ECMAScript's own globals, the interface objects
  // and namespaces, window and document (the C++ layer's unforgeable accessors), postMessage (a
  // native that reads its caller's window, which a wrapper would hide), and the runtime's `_` names. windowValues holds the converted attributes' values;
  // setWindowValue changes one (the viewer's resize).
  const immutablePrototype = global.__mrtImmutablePrototype;
  delete global.__mrtImmutablePrototype;
  function lockPrototypes() {
    if (!isWorker) {
      for (const o of [global, objectGetPrototypeOf(global), EventTarget.prototype]) immutablePrototype(o);
      return;
    }
    // a worker's: the global, its own scope's and WorkerGlobalScope's prototypes, EventTarget.prototype
    for (let o = global; o !== null; o = objectGetPrototypeOf(o)) {
      immutablePrototype(o);
      if (o === EventTarget.prototype) break;
    }
  }
  const ES_GLOBALS = new Set(["eval", "isNaN", "isFinite", "parseInt", "parseFloat", "escape", "unescape", "decodeURI", "encodeURI",
    "decodeURIComponent", "encodeURIComponent", "globalThis", "console", "postMessage"]);
  const WINDOW_REPLACEABLE = new Set(["self", "locationbar", "menubar", "personalbar", "scrollbars", "statusbar", "toolbar",
    "event", "frames", "length", "parent", "origin", "screen", "visualViewport", "innerWidth", "innerHeight", "scrollX", "pageXOffset",
    "scrollY", "pageYOffset", "screenX", "screenLeft", "screenY", "screenTop", "outerWidth", "outerHeight", "devicePixelRatio",
    "performance", "external", "opener"]);
  const WINDOW_READONLY = new Set(["customElements", "isSecureContext", "crossOriginIsolated", "navigator", "clientInformation",
    "localStorage", "sessionStorage", "history", "crypto", "indexedDB", "closed", "frameElement", "trustedTypes", "scheduler", "caches",
    "speechSynthesis", "cookieStore"]);
  // (plain DOMString attributes kept in windowValues: status, which Gecko keeps and does not show)
  const WINDOW_STRINGS = new Set(["status"]);
  const windowValues = objectCreate(null);
  // The [LegacyUnforgeable] location and top, made non-configurable accessors by guardGlobal (window
  // and document are the C++ layer's): what each one reads and writes, here so that a frame runtime
  // (becomeFrameRuntime) can still point top at its embedder.
  const unforgeable = objectCreate(null);
  const setUnforgeableTop = get => {
    if (unforgeable.top !== undefined) unforgeable.top.get = get;
    else defineOwn(global, "top", { __proto__: null, get, configurable: true, enumerable: true });
  };
  function guardGlobal() {
    const self = (v, label) => {
      const t = v ?? global;
      if (t !== global && !implementsInterface(t, "Window")) throw new TypeError(`'${label}' called on an object that does not implement interface Window.`);
      return t;
    };
    for (const key of ["location", "top"]) {
      const d = objectGetOwnPropertyDescriptor(global, key);
      if (d === undefined || !d.configurable || d.get === undefined) continue;
      unforgeable[key] = { get: d.get, set: key === "location" ? d.set : undefined };
      const label = `get ${key}`, setLabel = `set ${key}`;
      defineOwn(global, key, {
        __proto__: null,
        get: { [label]() { return reflectApply(unforgeable[key].get, self(this, label), []); } }[label],
        set: unforgeable[key].set === undefined ? undefined
          : { [setLabel](v) { return reflectApply(unforgeable[key].set, self(this, setLabel), [v]); } }[setLabel],
        enumerable: true,
        configurable: false,
      });
    }
    const replace = name => ({ [`set ${name}`](v) {
      self(this, `set ${name}`);
      objectDefineProperty(global, name, { __proto__: null, value: v, writable: true, enumerable: true, configurable: true });
    } })[`set ${name}`];
    for (const key of objectGetOwnPropertyNames(global)) {
      if (key[0] === "_" || /^[A-Z]/.test(key) || ES_GLOBALS.has(key) || (key.startsWith("on") && key !== "opener")) continue;
      const d = objectGetOwnPropertyDescriptor(global, key);
      if (!d.configurable) continue;
      if (d.get !== undefined || d.set !== undefined) {
        const get = d.get, set = d.set;
        const label = `get ${key}`, setLabel = `set ${key}`;
        defineOwn(global, key, {
          __proto__: null,
          get: get === undefined ? undefined : { [label]() { return reflectApply(get, self(this, label), []); } }[label],
          set: set !== undefined ? { [setLabel](v) { return reflectApply(set, self(this, setLabel), [v]); } }[setLabel]
            : WINDOW_REPLACEABLE.has(key) ? replace(key) : undefined,
          enumerable: true,
          configurable: true,
        });
      } else if (typeof d.value === "function") {
        const f = d.value;
        if (typeof f.prototype === "object" && f.prototype !== null && f.prototype.constructor === f) continue;
        const g = { [key](...args) { return reflectApply(f, self(this, key), args); } }[key];
        defineOwn(g, "length", { __proto__: null, value: f.length, configurable: true });
        defineOwn(global, key, { __proto__: null, value: g, writable: true, enumerable: true, configurable: true });
      } else if (WINDOW_REPLACEABLE.has(key) || WINDOW_READONLY.has(key) || WINDOW_STRINGS.has(key)) {
        windowValues[key] = d.value;
        const label = `get ${key}`, setLabel = `set ${key}`;
        defineOwn(global, key, {
          __proto__: null,
          get: { [label]() { self(this, label); return windowValues[key]; } }[label],
          set: WINDOW_REPLACEABLE.has(key) ? replace(key)
            : WINDOW_STRINGS.has(key) ? { [setLabel](v) { self(this, setLabel); windowValues[key] = `${v}`; } }[setLabel] : undefined,
          enumerable: true,
          configurable: true,
        });
      }
    }
  }
  // A worker's global is a [Global] too (DedicatedWorkerGlobalScope or SharedWorkerGlobalScope): as
  // guardGlobal for the window, each of its own members and WorkerGlobalScope.prototype's runs on the
  // global with an undefined or null `this` and throws for anything else (Object.create(self).self,
  // a Proxy of the global), and the attributes kept as data properties become enumerable accessors,
  // the [Replaceable] ones (origin, performance, scheduler, name) with a setter that defines an own
  // data property of the global in their place (GAPS B299). Left as they are: the interface objects,
  // ECMAScript's globals, the event handlers (checked by defineEventHandlers), reportError (it checks
  // itself, and reads its caller's stack) and the runtime's `_` names.
  function guardWorkerGlobal() {
    const ownInterface = typeof global.SharedWorkerGlobalScope === "function" ? "SharedWorkerGlobalScope" : "DedicatedWorkerGlobalScope";
    const WORKER_REPLACEABLE = new Set(["origin", "performance", "scheduler", "name"]);
    const values = objectCreate(null);
    const scopeProto = objectGetPrototypeOf(objectGetPrototypeOf(global));
    for (const [holder, iface] of [[global, ownInterface], [scopeProto, "WorkerGlobalScope"]]) {
      const self = (v, label) => {
        const t = v ?? global;
        if (t !== global) throw new TypeError(`'${label}' called on an object that does not implement interface ${iface}.`);
        return t;
      };
      const replace = name => ({ [`set ${name}`](v) {
        self(this, `set ${name}`);
        objectDefineProperty(global, name, { __proto__: null, value: v, writable: true, enumerable: true, configurable: true });
      } })[`set ${name}`];
      for (const key of objectGetOwnPropertyNames(holder)) {
        if (key[0] === "_" || /^[A-Z]/.test(key) || (ES_GLOBALS.has(key) && key !== "postMessage") || key.startsWith("on") ||
            key === "constructor" || key === "reportError") continue;
        const d = objectGetOwnPropertyDescriptor(holder, key);
        if (!d.configurable) continue;
        const label = `get ${key}`, setLabel = `set ${key}`;
        if (d.get !== undefined || d.set !== undefined) {
          const get = d.get, set = d.set;
          defineOwn(holder, key, {
            __proto__: null,
            get: get === undefined ? undefined : { [label]() { return reflectApply(get, self(this, label), []); } }[label],
            set: set !== undefined ? { [setLabel](v) { return reflectApply(set, self(this, setLabel), [v]); } }[setLabel]
              : WORKER_REPLACEABLE.has(key) ? replace(key) : undefined,
            enumerable: true,
            configurable: true,
          });
        } else if (typeof d.value === "function") {
          const f = d.value;
          if (typeof f.prototype === "object" && f.prototype !== null && f.prototype.constructor === f) continue;
          const g = { [key](...args) { return reflectApply(f, self(this, key), args); } }[key];
          defineOwn(g, "length", { __proto__: null, value: f.length, configurable: true });
          defineOwn(holder, key, { __proto__: null, value: g, writable: true, enumerable: true, configurable: true });
        } else {
          values[key] = d.value;
          defineOwn(holder, key, {
            __proto__: null,
            get: { [label]() { self(this, label); return values[key]; } }[label],
            set: WORKER_REPLACEABLE.has(key) ? replace(key) : undefined,
            enumerable: true,
            configurable: true,
          });
        }
      }
    }
  }
  // the runtime's own change to a converted attribute (an attribute the page replaced stays the page's)
  const setWindowValue = (key, v) => {
    const d = objectGetOwnPropertyDescriptor(global, key);
    if (d !== undefined && d.get !== undefined && key in windowValues) windowValues[key] = v;
    else if (d === undefined || !("get" in d)) define(global, key, v);
  };
  // Moves what the window's navigator has as its own properties to Navigator.prototype, enumerable
  // and configurable as Web IDL's attributes and operations: an accessor stays one, a function is an
  // operation, any other value a read-only attribute that returns it
  function navigatorMembers() {
    const proto = Navigator.prototype;
    for (const key of reflectOwnKeys(navigator)) {
      const d = objectGetOwnPropertyDescriptor(navigator, key);
      delete navigator[key];
      if (d.get !== undefined || d.set !== undefined) {
        defineOwn(proto, key, { get: d.get, set: d.set, enumerable: true, configurable: true });
      } else if (typeof d.value === "function") {
        defineOwn(proto, key, { value: d.value, writable: true, enumerable: true, configurable: true });
      } else {
        const value = d.value, label = `get ${typeof key === "symbol" ? `[${key.description}]` : key}`;
        defineOwn(proto, key, { get: { [label]() { return value; } }[label], enumerable: true, configurable: true });
      }
    }
  }
  {
    // an interface object this window has made (not a lazy global's accessor, nor a missing one)
    const made = name => {
      const d = objectGetOwnPropertyDescriptor(global, name);
      return d !== undefined && typeof d.value === "function" && d.value.prototype !== null && typeof d.value.prototype === "object" ? d.value : null;
    };
    const guarded = [["EventTarget", EventTarget]];
    if (!isWorker) {
      const nodeProto = Node.prototype;
      for (const name of objectGetOwnPropertyNames(global)) {
        const C = /^[A-Z]/.test(name) && name !== "Attr" ? made(name) : null;
        if (C !== null && (C.prototype === nodeProto || nodeProto.isPrototypeOf(C.prototype))) guarded.push([name, C]);
      }
    }
    if (!isWorker) navigatorMembers();
    for (const name of GUARDED_INTERFACES) { const C = made(name); if (C !== null) guarded.push([name, C]); }
    for (const [name, C] of guarded) guardInterface(C.prototype, name);
    // the operations that make objects, in their receiver's window (prelude.js, "realms", GAPS B286)
    for (const [name, keys] of REALM_FACTORIES) { const C = made(name); if (C !== null) forwardToReceiverRealm(C.prototype, name, keys); }
    // an HTML element interface the window makes from now on gets the same (prelude.js's
    // htmlInterfaceMade then names and shapes it), and enumerating the window names them all
    if (!isWorker) {
      global.__mrt.setHTMLFinish((name, C) => {
        guardInterface(C.prototype, name);
        for (const [iface, keys] of REALM_FACTORIES) if (iface === name) forwardToReceiverRealm(C.prototype, name, keys);
      });
    }
    if (isWorker) guardWorkerGlobal();
    else guardGlobal();
    if (isFrameWindow) lockPrototypes();
    // then every member not named so (GAPS B148)
    nameGlobal();
    if (!isWorker) {
      nameMembers(location);
      // Location's [LegacyUnforgeable] members
      for (const key of reflectOwnKeys(location)) {
        defineOwn(location, key, "value" in objectGetOwnPropertyDescriptor(location, key) ? { writable: false, configurable: false } : { configurable: false });
      }
      bindingsLoaded();
    }
  }
})(this);
