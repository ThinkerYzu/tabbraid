// The runtime-control helper (bench/runtime_control.py): page.evaluate's in-page half.
//
// The driver injects this before the page's own scripts in every runtime process of a control-mode
// service (MRT_EVAL_BEFORE), so each document, and each child-frame runtime's document, has its own
// copy, whose tables die with that document. It defines one global, `__mrtControl`, which the
// driver's control records (bridge.js runControl) call:
//
//   start(request)       compile `request.script` (a function expression), call it once as
//                        fn(args, context) and answer with an envelope string
//   act(request)         a basic action (click, type, key, scroll, navigate, set_files; below), its first step
//   poll(id)             the envelope of a pending evaluation once it has settled, or an action's
//                        next step
//   state()              the document's URL, title and session-history position, and how many
//                        diagnostics it has recorded
//   drain(maxBytes)      page.diagnostics: hand over the console, error and rejection records made
//                        since the last drain (below)
//   read(request)        page.read: the document's content (below)
//   clear()              page.clear_history: forget earlier documents' history and sessionStorage, and
//                        the diagnostics not handed over yet
//   cancel(id, reason)   end a pending evaluation: abort its signal, run its cleanups, forget it
//   stats()              what the tables hold, for the checks
//
// An envelope is a JSON string the driver parses: {"s":"done","k":"value","v":...},
// {"s":"done","k":"undefined"}, {"s":"pending"}, {"s":"cancelled",...} or
// {"s":"error","code","phase","message"}. The value is encoded here, strictly and within bounds,
// with built-ins captured before the page's scripts ran, so a page that replaces JSON, Array or
// Promise does not change what is sent. This is the page's realm, not an isolated world: a page can
// still disturb the helper (a proxy's traps run during encoding, for one); the driver's deadline and
// termination bound that.
(function (global) {
  "use strict";
  if (Reflect.getOwnPropertyDescriptor(global, "__mrtControl")) return;

  // ---- built-ins, captured now ----
  const apply = Reflect.apply, ownKeys = Reflect.ownKeys, getDescriptor = Reflect.getOwnPropertyDescriptor;
  const getPrototype = Reflect.getPrototypeOf, defineProperty = Reflect.defineProperty;
  const create = Object.create, freeze = Object.freeze, is = Object.is, hasOwn = Object.hasOwn;
  const splice = Array.prototype.splice;
  const ObjectPrototype = Object.prototype, ArrayPrototype = Array.prototype, isArray = Array.isArray;
  const isFiniteNumber = Number.isFinite, isSafeInteger = Number.isSafeInteger;
  const stringify = JSON.stringify, parse = JSON.parse;
  const toStr = String, slice = String.prototype.slice, replace = String.prototype.replace;
  const FunctionCtor = global.Function;
  const PromiseCtor = Promise, promiseResolve = Promise.resolve, promiseThen = Promise.prototype.then;
  const AbortControllerCtor = typeof global.AbortController === "function" ? global.AbortController : null;
  const abort = AbortControllerCtor && AbortControllerCtor.prototype.abort;
  const signalOf = AbortControllerCtor && getDescriptor(AbortControllerCtor.prototype, "signal")?.get;
  const nodeGetter = name => {
    for (let p = typeof global.Node === "function" ? global.Node.prototype : null; p; p = getPrototype(p)) {
      const d = getDescriptor(p, name);
      if (d && d.get) return d.get;
    }
    return function () { return this[name]; };
  };
  const nodeConnected = nodeGetter("isConnected"), nodeDocument = nodeGetter("ownerDocument");
  const NodeCtor = typeof global.Node === "function" ? global.Node : null;
  // (one document per runtime process: a navigation starts a new process, and a new copy of this)
  const ownDocument = global.document;
  const mrt = global.__mrt;
  const exemptNextEval = mrt && mrt.trustedTypes && mrt.trustedTypes.exemptNextEval;
  const exempt = () => { if (exemptNextEval) apply(exemptNextEval, mrt.trustedTypes, []); };

  // ---- bounds (the driver sends its own; these are the most it may ask for) ----
  const MAX_BYTES = 1 << 20, MAX_DEPTH = 64;
  const MAX_REFS = 1024;          // node references per document; the oldest is dropped first
  const MAX_CLEANUPS = 64;        // cleanup handlers per evaluation
  const MAX_PENDING = 64;         // evaluations awaiting settlement (the driver allows fewer)

  // ---- tables (null prototype: the page's Object.prototype cannot reach them) ----
  const pending = create(null);   // operation id -> {settled, envelope, cleanups, controller, cancelled}
  let pendingCount = 0;
  const refs = create(null);      // reference -> {ref, node, place, newer, older}; strong (see refFor)
  const refOf = new WeakMap(), weakGet = WeakMap.prototype.get, weakSet = WeakMap.prototype.set;   // node -> its entry
  let refOldest = null, refNewest = null, refCount = 0, refNext = 0;
  const counts = { started: 0, settled: 0, cancelled: 0, cleanups: 0, cleanupErrors: 0, refsEvicted: 0 };

  class Refusal {
    constructor(code, message) { this.code = code; this.message = message; }
  }

  // ---- the strict encoder ----

  // `value` as JSON text: null, booleans, strings, finite numbers (-0 as 0), dense arrays and plain
  // data objects (own enumerable string-keyed data properties), nested at most `maxDepth` deep and at
  // most `maxBytes` characters long. Anything else is refused, never dropped or coerced: undefined
  // below the root, functions, symbols, BigInt, cycles, accessors, sparse arrays, extra array
  // properties, and objects whose prototype is not Object.prototype or null (nodes, Date, Map...).
  // Only property descriptors are read, so no getter or toJSON runs; a proxy's traps do run.
  function encode(value, maxBytes, maxDepth) {
    const parts = [];
    const stack = [];
    let size = 0;
    const emit = text => {
      size += text.length;
      if (size > maxBytes) throw new Refusal("result_too_large", "the result is larger than " + maxBytes + " characters");
      parts[parts.length] = text;
    };
    const where = path => path === "" ? "the result" : "result" + path;
    const walk = (v, path, depth) => {
      switch (typeof v) {
        case "string": emit(stringify(v)); return;
        case "boolean": emit(v ? "true" : "false"); return;
        case "number":
          if (!isFiniteNumber(v)) throw new Refusal("unsupported_value", where(path) + " is " + toStr(v) + ", which JSON cannot hold");
          emit(is(v, -0) ? "0" : stringify(v));
          return;
        case "undefined": throw new Refusal("unsupported_value", where(path) + " is undefined");
        case "function": throw new Refusal("unsupported_value", where(path) + " is a function");
        case "symbol": throw new Refusal("unsupported_value", where(path) + " is a symbol");
        case "bigint": throw new Refusal("unsupported_value", where(path) + " is a BigInt");
      }
      if (v === null) { emit("null"); return; }
      if (typeof v !== "object") throw new Refusal("unsupported_value", where(path) + " is a " + typeof v);
      if (depth >= maxDepth) throw new Refusal("result_too_large", where(path) + " is nested deeper than " + maxDepth);
      for (let i = 0; i < stack.length; i++) {
        if (stack[i] === v) throw new Refusal("unsupported_value", where(path) + " is a cycle");
      }
      const proto = getPrototype(v);
      const keys = ownKeys(v);
      stack[stack.length] = v;
      if (isArray(v)) {
        if (proto !== ArrayPrototype) throw new Refusal("unsupported_value", where(path) + " is an array of another class");
        const lengthDesc = getDescriptor(v, "length");
        const length = lengthDesc && hasOwn(lengthDesc, "value") ? lengthDesc.value : -1;
        if (!isSafeInteger(length) || length < 0 || keys.length !== length + 1)
          throw new Refusal("unsupported_value", where(path) + " is a sparse array or has properties other than its elements");
        emit("[");
        for (let i = 0; i < length; i++) {
          const d = getDescriptor(v, toStr(i));
          if (!d) throw new Refusal("unsupported_value", where(path + "[" + i + "]") + " is a hole");
          if (!hasOwn(d, "value")) throw new Refusal("unsupported_value", where(path + "[" + i + "]") + " is an accessor");
          if (i) emit(",");
          walk(d.value, path + "[" + i + "]", depth + 1);
        }
        emit("]");
      } else {
        if (proto !== ObjectPrototype && proto !== null) {
          let kind = "";
          try { kind = " (" + apply(ObjectPrototype.toString, v, []) + ")"; } catch (_) {}
          throw new Refusal("unsupported_value", where(path) + " is not a plain object" + kind + "; convert it to JSON data first");
        }
        emit("{");
        let first = true;
        for (let i = 0; i < keys.length; i++) {
          const key = keys[i];
          const d = getDescriptor(v, key);
          if (!d || !d.enumerable) continue;
          if (typeof key === "symbol") throw new Refusal("unsupported_value", where(path) + " has an enumerable symbol key");
          const sub = path + "." + key;
          if (!hasOwn(d, "value")) throw new Refusal("unsupported_value", where(sub) + " is an accessor");
          if (!first) emit(",");
          first = false;
          emit(stringify(key));
          emit(":");
          walk(d.value, sub, depth + 1);
        }
        emit("}");
      }
      stack.length--;
    };
    walk(value, "", 0);
    let out = "";
    for (let i = 0; i < parts.length; i++) out += parts[i];
    return out;
  }

  // ---- envelopes ----

  const errorEnvelope = (code, phase, message) =>
    '{"s":"error","code":' + stringify(code) + ',"phase":' + stringify(phase) + ',"message":' + stringify(apply(slice, toStr(message), [0, 4096])) + "}";

  // A thrown value's description, without trusting it: "Name: message" for an error object.
  function describe(e) {
    try {
      if (e !== null && (typeof e === "object" || typeof e === "function")) {
        const name = e.name, message = e.message;
        if (typeof message === "string") return (typeof name === "string" ? name + ": " : "") + message;
      }
      return toStr(e);
    } catch (_) {
      return "an exception that cannot be described";
    }
  }

  // The settled value's envelope; the encoder's refusal or a trap's throw is an error envelope.
  function valueEnvelope(value, request) {
    if (value === undefined) return '{"s":"done","k":"undefined"}';
    try {
      return '{"s":"done","k":"value","v":' + encode(value, request.maxBytes, request.maxDepth) + "}";
    } catch (e) {
      if (e instanceof Refusal) return errorEnvelope(e.code, "result", e.message);
      return errorEnvelope("unsupported_value", "result", "reading the result threw: " + describe(e));
    }
  }

  // ---- node references ----

  // A reference for `node`, a node of this document. The table holds nodes strongly: a WeakRef to
  // a reflector nothing else holds is cleared by a GC while its node lives on (the runtime's
  // wrapper cache is weak and does not preserve WeakRef targets), and nodes are never freed (GAPS
  // B10), so at most MAX_REFS reflectors per document is the whole cost. The oldest goes first.
  function refFor(node) {
    if (!NodeCtor || !(node instanceof NodeCtor) || apply(nodeDocument, node, []) !== ownDocument)
      throw new TypeError("context.ref: not a node of this document");
    return addRef(node, home);
  }
  // (also page.read's, which gives it nodes only, with the place they are in)
  function addRef(node, place) {
    let entry = apply(weakGet, refOf, [node]);
    if (entry !== undefined && refs[entry.ref] === entry) unlinkRef(entry);
    else {
      entry = create(null);
      entry.ref = "n-" + toStr(++refNext);
      entry.node = node;
      refs[entry.ref] = entry;
      apply(weakSet, refOf, [node, entry]);
      refCount++;
    }
    entry.place = place;
    // (the newest, also when it is given again: it is the last to be dropped)
    entry.older = refNewest;
    entry.newer = null;
    if (refNewest !== null) refNewest.newer = entry; else refOldest = entry;
    refNewest = entry;
    while (refCount > MAX_REFS) {
      const old = refOldest;
      unlinkRef(old);
      delete refs[old.ref];
      refCount--;
      counts.refsEvicted++;
    }
    return entry.ref;
  }
  function unlinkRef(entry) {
    if (entry.older !== null) entry.older.newer = entry.newer; else refOldest = entry.newer;
    if (entry.newer !== null) entry.newer.older = entry.older; else refNewest = entry.older;
  }

  // whether `entry`'s node is still in the document it was found in, and that one in the page
  const refHolds = entry =>
    apply(nodeConnected, entry.node, []) && apply(nodeDocument, entry.node, []) === entry.place.doc && isCurrent(entry.place);
  // The entry of `ref`; a dropped or unknown one, or one whose node or document is gone, throws a
  // stale_node error.
  function entryFor(ref) {
    const entry = typeof ref === "string" && ref in refs ? refs[ref] : undefined;
    if (entry === undefined) throw makeError("stale_node", "no such node reference (unknown, dropped or of another document)");
    if (!refHolds(entry)) throw makeError("stale_node", "the referenced node is not in the document");
    return entry;
  }

  function makeError(code, message) {
    const e = new Error(message);
    e.name = "ControlError";
    e.code = code;
    return e;
  }

  // ---- evaluations ----

  function runCleanups(entry) {
    const list = entry.cleanups;
    entry.cleanups = null;
    if (!list) return 0;
    for (let i = 0; i < list.length; i++) {
      counts.cleanups++;
      try { apply(list[i], undefined, []); } catch (_) { counts.cleanupErrors++; }
    }
    return list.length;
  }

  function settle(id, entry, envelope) {
    if (entry.settled || pending[id] !== entry) return;
    entry.settled = true;
    counts.settled++;
    runCleanups(entry);
    entry.envelope = envelope;
  }

  function makeContext(id, operation, entry) {
    const context = create(null);
    defineProperty(context, "operation_id", { __proto__: null, value: operation, enumerable: true });
    defineProperty(context, "ref", { __proto__: null, value: node => refFor(node), enumerable: true });
    defineProperty(context, "node", { __proto__: null, value: ref => entryFor(ref).node, enumerable: true });
    defineProperty(context, "onCleanup", { __proto__: null,
      enumerable: true,
      value: fn => {
        if (typeof fn !== "function") throw new TypeError("context.onCleanup: not a function");
        if (!entry.cleanups) throw makeError("cancelled", "the evaluation has ended");
        if (entry.cleanups.length >= MAX_CLEANUPS) throw new RangeError("context.onCleanup: more than " + MAX_CLEANUPS + " handlers");
        entry.cleanups[entry.cleanups.length] = fn;
      },
    });
    defineProperty(context, "cancelled", { __proto__: null, get: () => entry.cancelled, enumerable: true });
    if (entry.controller) defineProperty(context, "signal", { __proto__: null, value: apply(signalOf, entry.controller, []), enumerable: true });
    return freeze(context);
  }

  // Run one evaluation. `request`: {id (the helper's key), operation (the caller's operation_id),
  // script, args (JSON text), name (for the source URL), maxBytes, maxDepth}.
  function start(request) {
    const id = request.id;
    if (typeof id !== "string" || typeof request.script !== "string" || typeof request.args !== "string")
      return errorEnvelope("invalid_request", "admission", "malformed start request");
    if (id in pending) return errorEnvelope("invalid_request", "admission", "the evaluation is already running");
    if (pendingCount >= MAX_PENDING) return errorEnvelope("queue_full", "admission", "too many evaluations are awaiting");
    request.maxBytes = isSafeInteger(request.maxBytes) && request.maxBytes > 0 && request.maxBytes <= MAX_BYTES ? request.maxBytes : MAX_BYTES;
    request.maxDepth = isSafeInteger(request.maxDepth) && request.maxDepth > 0 && request.maxDepth <= MAX_DEPTH ? request.maxDepth : MAX_DEPTH;
    counts.started++;
    let args;
    try { args = parse(request.args); } catch (e) { return errorEnvelope("invalid_request", "admission", "args are not JSON"); }
    let fn;
    try {
      const name = apply(replace, toStr(request.name || "evaluate"), [/[^A-Za-z0-9._-]/g, "_"]);
      exempt();
      fn = apply(FunctionCtor, undefined, ["return (\n" + request.script + "\n);\n//# sourceURL=mcp-evaluate/" + name])();
    } catch (e) {
      return errorEnvelope("script_error", "compile", describe(e));
    }
    if (typeof fn !== "function") return errorEnvelope("script_error", "compile", "the script is not a function expression");
    const entry = { settled: false, envelope: null, cleanups: [], controller: null, cancelled: false };
    if (AbortControllerCtor) {
      try { entry.controller = new AbortControllerCtor(); } catch (_) {}
    }
    pending[id] = entry;
    pendingCount++;
    let value;
    try {
      value = apply(fn, undefined, [args, makeContext(id, typeof request.operation === "string" ? request.operation : id, entry)]);
    } catch (e) {
      settle(id, entry, errorEnvelope(e && e.code === "stale_node" ? "stale_node" : "script_error", "execution", describe(e)));
      return take(id);
    }
    let thenable = false;
    try {
      thenable = value !== null && (typeof value === "object" || typeof value === "function") && typeof value.then === "function";
    } catch (e) {
      settle(id, entry, errorEnvelope("script_error", "execution", "reading the result's then threw: " + describe(e)));
      return take(id);
    }
    if (!thenable) {
      settle(id, entry, valueEnvelope(value, request));
      return take(id);
    }
    // a Promise or thenable: awaited while the page's event loop goes on; polled until it settles
    try {
      const promise = apply(promiseResolve, PromiseCtor, [value]);
      apply(promiseThen, promise, [
        v => settle(id, entry, valueEnvelope(v, request)),
        e => settle(id, entry, errorEnvelope(e && e.code === "stale_node" ? "stale_node" : "script_error", "execution", "rejected: " + describe(e))),
      ]);
    } catch (e) {
      settle(id, entry, errorEnvelope("script_error", "execution", describe(e)));
      return take(id);
    }
    return '{"s":"pending"}';
  }

  // A settled evaluation's or action's envelope (and it is forgotten), or pending. An action's
  // next step runs here, in this poll's task.
  function take(id) {
    const entry = pending[id];
    if (!entry) return errorEnvelope("execution_unknown", "result", "no such evaluation in this document");
    if (!entry.settled && entry.next) {
      const fn = entry.next;
      entry.next = null;
      step(id, entry, fn);
    }
    if (!entry.settled) return '{"s":"pending"}';
    delete pending[id];
    pendingCount--;
    return entry.envelope;
  }

  function cancel(id, reason) {
    const entry = pending[id];
    if (!entry) return '{"s":"cancelled","known":false,"cleanups":0}';
    delete pending[id];
    pendingCount--;
    entry.cancelled = true;
    counts.cancelled++;
    if (entry.controller) {
      try { apply(abort, entry.controller, [toStr(reason || "cancelled")]); } catch (_) {}
    }
    const ran = entry.settled ? 0 : runCleanups(entry);
    entry.settled = true;
    entry.envelope = null;
    return '{"s":"cancelled","known":true,"cleanups":' + ran + "}";
  }

  function stats() {
    return stringify({ pending: pendingCount, refs: refCount, refsEvicted: counts.refsEvicted, started: counts.started,
                       settled: counts.settled, cancelled: counts.cancelled, cleanups: counts.cleanups,
                       cleanupErrors: counts.cleanupErrors });
  }

  // ---- basic interactions: page.click, page.type, page.key, page.scroll, page.navigate ----
  //
  // With a renderer attached, the owner's browser makes the native part of an action (focus, the
  // edit, the caret, a checkbox's toggle) and the runtime replays its events (bridge.js fireInput).
  // A driver action has no browser behind it, so this makes that part itself, in Firefox's order,
  // with the built-ins captured here, and dispatches the events at their place in it. The
  // runtime's own default actions after an event (a link followed, a form submitted, Enter's
  // implicit submission) are its own (__mrt.controlDefault), and so are a click's toggle of a
  // checkbox or radio and a label's click of its control (bridge.js clickDispatch); a navigation they start is not a user
  // navigation. The events are trusted, as the runtime's replayed input is, and no user activation
  // is given (the runtime keeps none). The edit changes the runtime's value, which reaches an
  // attached renderer as the page's own changes do (its "v" op), so the browser never edits twice.
  //
  // An action runs in steps, one per input task: a click's press, then its release; a key each.
  // The first step runs in the start record, each next one in a poll record, so other tasks (a 0 ms
  // timer set in pointerdown, the owner's input) run between them. A step that starts a navigation
  // ends the action: its result goes back in the same record, before the navigation's task runs.
  //
  // A target may be in a same-origin frame of this runtime, which has no copy of this file at work:
  // the action then runs in that frame's place (below), with its window's own members.

  const W = global;
  const findMember = (obj, name, kind) => {
    for (let p = obj; p; p = getPrototype(p)) {
      const d = getDescriptor(p, name);
      if (d) return d[kind];
    }
    return undefined;
  };
  const protoIn = (win, name) => (typeof win[name] === "function" ? win[name].prototype : null);
  const protoOf = name => protoIn(W, name);
  // The DOM members a window's actions use. Focus, form values, the selection and hit tests are the
  // glue's, and work only on their own window's document, so each window has its own set.
  function membersOf(W) {
    const NodeProto = protoIn(W, "Node"), ElementProto = protoIn(W, "Element"), HTMLElementProto = protoIn(W, "HTMLElement");
    const DocumentProto = protoIn(W, "Document"), InputProto = protoIn(W, "HTMLInputElement"), TextAreaProto = protoIn(W, "HTMLTextAreaElement");
    return {
      qsa: findMember(DocumentProto, "querySelectorAll", "value"),
      qsaElement: findMember(ElementProto, "querySelectorAll", "value"),
      getElementById: findMember(DocumentProto, "getElementById", "value"),
      elementFromPoint: findMember(DocumentProto, "elementFromPoint", "value"),
      activeElement: findMember(DocumentProto, "activeElement", "get"),
      body: findMember(DocumentProto, "body", "get"),
      title: findMember(DocumentProto, "title", "get"),
      getSelection: findMember(DocumentProto, "getSelection", "value"),
      createTextNode: findMember(DocumentProto, "createTextNode", "value"),
      createElement: findMember(DocumentProto, "createElement", "value"),
      contains: findMember(NodeProto, "contains", "value"),
      parentNode: findMember(NodeProto, "parentNode", "get"),
      nodeType: findMember(NodeProto, "nodeType", "get"),
      childNodes: findMember(NodeProto, "childNodes", "get"),
      lastChild: findMember(NodeProto, "lastChild", "get"),
      insertBefore: findMember(NodeProto, "insertBefore", "value"),
      textContent: findMember(NodeProto, "textContent", "get"),
      getRootNode: findMember(NodeProto, "getRootNode", "value"),
      data: findMember(protoIn(W, "CharacterData"), "data", "get"),
      setData: findMember(protoIn(W, "CharacterData"), "data", "set"),
      nextSibling: findMember(NodeProto, "nextSibling", "get"),
      localName: findMember(ElementProto, "localName", "get"),
      namespaceURI: findMember(ElementProto, "namespaceURI", "get"),
      getAttribute: findMember(ElementProto, "getAttribute", "value"),
      hasAttribute: findMember(ElementProto, "hasAttribute", "value"),
      closest: findMember(ElementProto, "closest", "value"),
      rect: findMember(ElementProto, "getBoundingClientRect", "value"),
      scrollIntoView: findMember(ElementProto, "scrollIntoView", "value"),
      elementScrollTo: findMember(ElementProto, "scrollTo", "value"),
      scrollTop: findMember(ElementProto, "scrollTop", "get"),
      scrollLeft: findMember(ElementProto, "scrollLeft", "get"),
      scrollWidth: findMember(ElementProto, "scrollWidth", "get"),
      scrollHeight: findMember(ElementProto, "scrollHeight", "get"),
      clientWidth: findMember(ElementProto, "clientWidth", "get"),
      clientHeight: findMember(ElementProto, "clientHeight", "get"),
      offsetWidth: findMember(HTMLElementProto, "offsetWidth", "get"), offsetHeight: findMember(HTMLElementProto, "offsetHeight", "get"),
      focus: findMember(ElementProto, "focus", "value") || findMember(HTMLElementProto, "focus", "value"),
      blur: findMember(ElementProto, "blur", "value") || findMember(HTMLElementProto, "blur", "value"),
      isContentEditable: findMember(HTMLElementProto, "isContentEditable", "get"),
      dispatch: findMember(protoIn(W, "EventTarget"), "dispatchEvent", "value"),
      addListener: findMember(protoIn(W, "EventTarget"), "addEventListener", "value"),
      removeListener: findMember(protoIn(W, "EventTarget"), "removeEventListener", "value"),
      inputValue: findMember(InputProto, "value", "get"), setInputValue: findMember(InputProto, "value", "set"),
      areaValue: findMember(TextAreaProto, "value", "get"), setAreaValue: findMember(TextAreaProto, "value", "set"),
      inputType: findMember(InputProto, "type", "get"),
      checked: findMember(InputProto, "checked", "get"),
      selStart: findMember(InputProto, "selectionStart", "get"), selEnd: findMember(InputProto, "selectionEnd", "get"),
      setRange: findMember(InputProto, "setSelectionRange", "value"),
      areaSelStart: findMember(TextAreaProto, "selectionStart", "get"), areaSelEnd: findMember(TextAreaProto, "selectionEnd", "get"),
      areaSetRange: findMember(TextAreaProto, "setSelectionRange", "value"),
      selAnchor: findMember(protoIn(W, "Selection"), "anchorNode", "get"), selAnchorOffset: findMember(protoIn(W, "Selection"), "anchorOffset", "get"),
      selFocus: findMember(protoIn(W, "Selection"), "focusNode", "get"), selFocusOffset: findMember(protoIn(W, "Selection"), "focusOffset", "get"),
      selCollapse: findMember(protoIn(W, "Selection"), "collapse", "value"),
      historyGo: findMember(protoIn(W, "History"), "go", "value"),
      setTimeout: W.setTimeout,
      getComputedStyle: W.getComputedStyle,
      windowScrollTo: W.scrollTo,
      scrollX: findMember(W, "scrollX", "get"), scrollY: findMember(W, "scrollY", "get"),
      windowFocus: W.focus,
      shadowFromPoint: findMember(protoIn(W, "ShadowRoot"), "elementFromPoint", "value"),
    };
  }
  const NodeProto = protoOf("Node"), ElementProto = protoOf("Element");
  const prim = membersOf(W);
  const ownHistory = W.history, ownLocation = W.location;
  const locationAssign = ownLocation && findMember(ownLocation, "assign", "value");
  const locationReload = ownLocation && findMember(ownLocation, "reload", "value");
  const locationHref = ownLocation && findMember(ownLocation, "href", "get");
  const historyPosition = mrt && mrt.historyPosition;
  const driverFilePiece = mrt && mrt.driverFilePiece;
  const forgetEarlierDocuments = mrt && mrt.forgetEarlierDocuments;
  // What actions in window `win` use, taken before its scripts run
  function inputOf(win, members) {
    const own = win.__mrt, input = create(null);
    input.win = win;
    input.prim = members;
    input.mrt = own;
    input.trust = own && own.events && own.events.trust ? own.events.trust : e => e;
    input.controlDefault = own && own.controlDefault;
    input.nativeInterface = own && own.nativeInterface;
    input.focusState = own && own.focusState;
    input.filePiece = own && own.filePiece;
    input.filesChosen = own && own.filesChosen;
    input.inputText = own && own.inputText;
    input.valueTyped = own && own.valueTyped;
    input.StaticRange = null;
    input.ctors = { __proto__: null, Event: win.Event, MouseEvent: win.MouseEvent, PointerEvent: win.PointerEvent || win.MouseEvent,
                    KeyboardEvent: win.KeyboardEvent, InputEvent: win.InputEvent || win.Event };
    return input;
  }
  const XHTML = "http://www.w3.org/1999/xhtml";
  const MAX_TEXT = 1024, MAX_LOG = 256;
  const call = (fn, self, ...args) => apply(fn, self, args);
  const toLower = String.prototype.toLowerCase, toUpper = String.prototype.toUpperCase, indexOf = String.prototype.indexOf;
  const lastIndexOf = String.prototype.lastIndexOf, regexpTest = RegExp.prototype.test;
  const lower = s => apply(toLower, s, []);
  const parseNumber = global.parseFloat;
  const floor = global.Math.floor;
  const fromCodePoint = String.fromCodePoint, codePointAt = String.prototype.codePointAt;
  const test = (re, s) => apply(regexpTest, re, [s]);
  const inList = (list, x) => { for (let i = 0; i < list.length; i++) if (list[i] === x) return true; return false; };
  const assign = (target, ...sources) => {
    for (let i = 0; i < sources.length; i++) {
      const src = sources[i];
      if (!src) continue;
      const keys = ownKeys(src);
      for (let k = 0; k < keys.length; k++) target[keys[k]] = src[keys[k]];
    }
    return target;
  };
  const sliceOf = (s, a, b) => apply(slice, s, b === undefined ? [a] : [a, b]);

  const isElement = n => n !== null && typeof n === "object" && call(prim.nodeType, n) === 1;
  const tag = el => (isElement(el) && call(prim.namespaceURI, el) === XHTML ? call(prim.localName, el) : "");
  const attr = (el, name) => call(prim.getAttribute, el, name);
  const has = (el, name) => call(prim.hasAttribute, el, name);
  const typeOf = el => lower(attr(el, "type") || "");
  const parentOf = n => call(prim.parentNode, n);

  // ---- places: this document, and the documents of the same-origin frames in it ----
  //
  // A place is a document as it was found: `up` the place its frame element `frame` is in (null for
  // this file's own document), `doc` the document and `input` its window's (inputOf). A frame keeps
  // its window when it navigates, and the nodes of its old document stay connected in that one, so
  // whether a reference still holds is asked of the whole chain (isCurrent).
  function placeOf(up, frame, doc, entry) {
    const place = create(null);
    place.up = up;
    place.frame = frame;
    place.doc = doc;
    place.input = entry.input;
    place.reads = entry.read;
    return place;
  }
  // the place of the document in frame element `el` of place `up`, or null: none, or another
  // origin's or runtime's
  function placeIn(up, el) {
    const entry = windowOfFrame(el), doc = entry && frameWindows(1, el);
    return doc ? placeOf(up, el, doc, entry) : null;
  }
  function isCurrent(place) {
    for (let p = place; p.up !== null; p = p.up)
      if (!call(nodeConnected, p.frame) || call(nodeDocument, p.frame) !== p.up.doc || frameWindows(1, p.frame) !== p.doc) return false;
    return true;
  }
  // The place the running step of an action works in: `here.prim` and the like. Set by `within`
  // alone, but for resolveTarget and keyTarget, which move the step to their element's place.
  let home = null, here = null;            // (home: this document; both made with the window table)
  let on = null;                           // here.input
  function moveTo(place) { here = place; on = place.input; }
  function within(place, fn) {
    const before = here;
    moveTo(place);
    try { return fn(); } finally { moveTo(before); }
  }
  const isFrame = el => { const name = tag(el); return name === "iframe" || name === "frame"; };

  // (an element named for a result: tag, id and the caller's reference, never its content)
  function nodeName(n) {
    if (!isElement(n)) return n === ownDocument ? "#document" : n ? "#node" : null;
    const id = attr(n, "id");
    return call(prim.localName, n) + (id ? "#" + id : "");
  }
  // (the focused element itself when it is in a shadow tree, not the host document.activeElement gives)
  const activeElement = () => {
    const el = call(on.prim.activeElement, here.doc);
    return el === null || el === call(on.prim.body, here.doc) || !on.focusState ? el : call(on.focusState, on.mrt)[0];
  };
  const TEXT_TYPES = { "": 1, text: 1, search: 1, url: 1, tel: 1, email: 1, password: 1, number: 1 };
  const isTextInput = el => tag(el) === "input" && hasOwn(TEXT_TYPES, typeOf(el));
  const isTextControl = el => isTextInput(el) || tag(el) === "textarea";
  const editingHost = el => {
    if (!isElement(el) || !on.prim.isContentEditable || !call(on.prim.isContentEditable, el)) return null;
    let host = el;
    for (let p = parentOf(host); isElement(p) && call(on.prim.isContentEditable, p); p = parentOf(p)) host = p;
    return host;
  };
  const disabled = el => {
    if (!isElement(el)) return false;
    if (inList(["button", "input", "select", "textarea", "optgroup", "option", "fieldset"], tag(el)) && has(el, "disabled")) return true;
    const set = parentOf(el) && isElement(parentOf(el)) ? call(on.prim.closest, parentOf(el), "fieldset[disabled]") : null;
    if (!set || !inList(["button", "input", "select", "textarea"], tag(el))) return false;
    const legend = call(on.prim.qsaElement, set, ":scope > legend")[0];
    return !(legend && call(on.prim.contains, legend, el));
  };

  // ---- targets ----

  // The one element `target` names: {selector} (in this document; not into frames or shadow trees)
  // or {node_ref} (a reference context.ref or page.read gave, also in a same-origin frame). The
  // action goes on in that element's place.
  function resolveTarget(run, target) {
    if (target === null || typeof target !== "object") throw makeError("invalid_request", "target must be {selector} or {node_ref}");
    const hasSel = typeof target.selector === "string", hasRef = typeof target.node_ref === "string";
    if (hasSel === hasRef) throw makeError("invalid_request", "target needs exactly one of selector and node_ref");
    if (hasRef) {
      const entry = entryFor(target.node_ref);
      if (!isElement(entry.node)) throw makeError("invalid_request", "the referenced node is not an element");
      moveTo(run.place = entry.place);
      return entry.node;
    }
    let list;
    try { list = call(on.prim.qsa, here.doc, target.selector); }
    catch (e) { throw makeError("invalid_request", "the selector is not valid: " + describe(e)); }
    if (list.length === 0) throw makeError("target_not_found", "no element matches the selector");
    if (list.length > 1) throw makeError("ambiguous_target", list.length + " elements match the selector; it must match one");
    return list[0];
  }
  // (a getter, or a value the driver's resize sets)
  const windowNumber = name => { const d = getDescriptor(on.win, name); return d ? (d.get ? call(d.get, on.win) : d.value) : 0; };
  const viewport = () => ({ width: windowNumber("innerWidth"), height: windowNumber("innerHeight") });
  const inView = (x, y) => { const v = viewport(); return x >= 0 && y >= 0 && x < v.width && y < v.height; };
  const isShown = (el, r) => {
    const style = on.prim.getComputedStyle ? call(on.prim.getComputedStyle, on.win, el) : null;
    return r.width > 0 && r.height > 0 && !(style && (style.visibility !== "visible" || style.display === "none"));
  };
  // The target's box, visible and in the viewport (scrolled there if not, as Firefox's WebDriver
  // does), and the point at its centre: a path of {place, el, x, y, screenX, screenY}, the target's
  // own first, then each frame element around it with the point in that one's document. The screen
  // is the outermost document's viewport.
  function pointOf(el) {
    let r = call(on.prim.rect, el);
    if (!isShown(el, r)) throw makeError("target_not_visible", nodeName(el) + " is not rendered or not visible");
    const inside = r => inView(r.left + r.width / 2, r.top + r.height / 2);
    if (!inside(r)) {
      call(on.prim.scrollIntoView, el, { block: "center", inline: "center", behavior: "instant" });
      r = call(on.prim.rect, el);
      if (!inside(r)) throw makeError("target_not_visible", nodeName(el) + "'s centre cannot be scrolled into the viewport");
    }
    const path = [{ place: here, el, x: r.left + r.width / 2, y: r.top + r.height / 2 }];
    for (let place = here; place.up !== null; place = place.up) {
      const inner = path[path.length - 1], frame = place.frame;
      path[path.length] = within(place.up, () => outerPoint(frame, inner));
    }
    const outermost = path[path.length - 1];
    for (let i = 0; i < path.length; i++) { path[i].screenX = outermost.x; path[i].screenY = outermost.y; }
    return path;
  }
  // The point `inner` of `frame`'s document in the frame element's own (here), scrolled into view:
  // the frame itself first, then, when it is larger than the viewport, the point
  function outerPoint(frame, inner) {
    const point = () => {
      if (!isShown(frame, call(on.prim.rect, frame))) throw makeError("target_not_visible", "the target's frame " + nodeName(frame) + " is not rendered or not visible");
      const box = contentBox(frame);
      return { place: here, el: frame, x: box.x + inner.x * box.scaleX, y: box.y + inner.y * box.scaleY };
    };
    let p = point();
    if (!inView(p.x, p.y)) {
      call(on.prim.scrollIntoView, frame, { block: "center", inline: "center", behavior: "instant" });
      p = point();
    }
    if (!inView(p.x, p.y)) {
      const v = viewport();
      call(on.prim.windowScrollTo, on.win, { left: call(on.prim.scrollX, on.win) + p.x - v.width / 2, top: call(on.prim.scrollY, on.win) + p.y - v.height / 2, behavior: "instant" });
      p = point();
      if (!inView(p.x, p.y)) throw makeError("target_not_visible", "the target's place in its frame " + nodeName(frame) + " cannot be scrolled into the viewport");
    }
    return p;
  }
  // Where a frame element's document is in the element's own (here): the client position of its
  // origin, inside the border and padding, and its scale (a CSS transform's; a rotation is not
  // followed, and its point then fails the hit test or hits what is there)
  function contentBox(frame) {
    const r = call(on.prim.rect, frame), edge = side => (parseNumber(css(frame, "border-" + side + "-width")) || 0) + (parseNumber(css(frame, "padding-" + side)) || 0);
    // (offsetWidth and offsetHeight are rounded)
    const scale = (size, own) => (own > 0 && (size - own > 1 || own - size > 1) ? size / own : 1);
    const scaleX = scale(r.width, call(on.prim.offsetWidth, frame)), scaleY = scale(r.height, call(on.prim.offsetHeight, frame));
    return { x: r.left + edge("left") * scaleX, y: r.top + edge("top") * scaleY, scaleX, scaleY };
  }
  // whether `n` is `el` or in it as rendered: through slots and shadow roots
  function renderedIn(el, n) {
    for (let at = n; at; at = (isElement(at) && slotOf(at)) || (isShadow(at) ? call(readDom.host, at) : parentOf(at))) if (at === el) return true;
    return false;
  }
  // what is at the point: the target or a node inside it, else the target is covered. A target in a
  // shadow tree (page.read gives references to those) is looked for in that tree: the document has
  // only its host there.
  function hitAt(el, p) {
    if (!on.prim.elementFromPoint) return el;
    const root = call(on.prim.getRootNode, el);
    const hit = call(isShadow(root) ? on.prim.shadowFromPoint : on.prim.elementFromPoint, isShadow(root) ? root : here.doc, p.x, p.y);
    if (hit && renderedIn(el, hit)) return hit;
    throw makeError("target_obscured", nodeName(el) + " is covered at " + (p.inner ? "the target's place" : "its centre") + " by " + (nodeName(hit) || "nothing"));
  }
  // what is at the target's point (hitAt), with each frame around it uncovered there too: the path
  // with that node as its first element
  function hitPath(path) {
    path[0].el = hitAt(path[0].el, path[0]);
    for (let i = 1; i < path.length; i++) {
      path[i].inner = true;
      within(path[i].place, () => hitAt(path[i].el, path[i]));
    }
    return path;
  }

  // ---- events ----

  // Dispatch a trusted `type` event of interface `iface` at `target`, with `fields` as its own
  // values (as fireInput sets the browser's); logged. Returns whether it was cancelled.
  function fire(run, target, iface, type, init, fields) {
    const C = on.ctors[iface] || on.ctors.Event;
    const e = new C(type, init);
    if (fields) {
      const keys = ownKeys(fields);
      for (let i = 0; i < keys.length; i++) defineProperty(e, keys[i], { __proto__: null, value: fields[keys[i]], writable: true, enumerable: true, configurable: true });
    }
    // (isTrusted is the event's own unforgeable accessor: the runtime marks it, just before the
    // dispatch, as it does its own events)
    const cancelled = !call(on.prim.dispatch, target, on.trust(e));
    if (run.log.length < MAX_LOG) run.log[run.log.length] = { type, target: nodeName(target), cancelled };
    else run.logDropped++;
    run.dispatched = true;
    run.lastEvent = e;
    return cancelled;
  }
  const modifierFields = m => ({ ctrlKey: !!m.ctrl, shiftKey: !!m.shift, altKey: !!m.alt, metaKey: !!m.meta });
  // A mouse or pointer event at the point `p`, with Firefox's members (GAPS B568, B594).
  //
  // The mouse is at whole pixels, and its pointer id is 0. `press` has the members of a button's
  // press or release: `buttons`, the ones still down, and `detail`, the click count. Of the
  // PointerEvents only click, auxclick and contextmenu have the count; the others' detail is 0. In
  // a move no button changed: `button` is -1 in its PointerEvents and 0 in its MouseEvents.
  function mouse(run, target, type, p, press, related) {
    const pointer = sliceOf(type, 0, 7) === "pointer";
    const bubbles = !test(/(enter|leave)$/, type);
    const x = floor(p.x), y = floor(p.y);
    const fields = assign(modifierFields(run.modifiers), {
      clientX: x, clientY: y, screenX: floor(p.screenX), screenY: floor(p.screenY), x, y,
      pageX: floor(x + call(on.prim.scrollX, on.win) + 0.5), pageY: floor(y + call(on.prim.scrollY, on.win) + 0.5),
      button: press ? run.button : pointer ? -1 : 0, buttons: press ? press.buttons : 0,
      detail: press && !pointer ? press.detail : 0, view: on.win,
    });
    if (related !== undefined) fields.relatedTarget = related;
    fields.mozInputSource = 1;
    fields.mozPressure = fields.buttons ? 0.5 : 0;
    // (these are PointerEvents too)
    const click = type === "click" || type === "auxclick" || type === "contextmenu";
    if (pointer || click) assign(fields, { pointerId: 0, pointerType: "mouse", isPrimary: true, width: 1, height: 1, pressure: fields.mozPressure });
    return fire(run, target, pointer || click ? "PointerEvent" : "MouseEvent", type, { bubbles, cancelable: bubbles, composed: true, view: on.win }, fields);
  }
  // The click that Enter or Space makes at a focused button or link: no pointer (id -1), and
  // MOZ_SOURCE_KEYBOARD as its input source
  const keyClick = (run, el, init, m) => fire(run, el, "PointerEvent", "click", init,
    assign(modifierFields(m), { button: 0, detail: 0, pointerId: -1, pointerType: "", isPrimary: true, mozInputSource: 6 }));

  // ---- pointer: hover, press, release, click ----

  // what the last action's pointer was over: {place, el}, this document's first, then, while it was
  // in a frame's, that one's
  let hovered = [];
  const ancestry = el => { const out = []; for (let n = el; isElement(n); n = parentOf(n)) out[out.length] = n; return out; };
  // The pointer goes from `from` to `to`, elements of here or null (outside this document)
  function cross(run, from, to, p) {
    const fromChain = from ? ancestry(from) : [], toChain = to ? ancestry(to) : [];
    const inTo = n => inList(toChain, n), inFrom = n => inList(fromChain, n);
    if (from) {
      mouse(run, from, "pointerout", p, null, to);
      for (let i = 0; i < fromChain.length; i++) if (!inTo(fromChain[i])) mouse(run, fromChain[i], "pointerleave", p, null, to);
      mouse(run, from, "mouseout", p, null, to);
      for (let i = 0; i < fromChain.length; i++) if (!inTo(fromChain[i])) mouse(run, fromChain[i], "mouseleave", p, null, to);
    }
    if (!to) return;
    mouse(run, to, "pointerover", p, null, from);
    for (let i = toChain.length - 1; i >= 0; i--) if (!inFrom(toChain[i])) mouse(run, toChain[i], "pointerenter", p, null, from);
    mouse(run, to, "mouseover", p, null, from);
    for (let i = toChain.length - 1; i >= 0; i--) if (!inFrom(toChain[i])) mouse(run, toChain[i], "mouseenter", p, null, from);
  }
  // The pointer moves to `path` (hitPath's). A document sees it leave for a frame as a move to the
  // frame element, and a frame's sees it come from and go to nothing, as in Firefox: first the
  // frames it leaves, the innermost first, then the documents it is in from the outermost.
  function hover(run, path) {
    const last = path.length - 1, was = hovered;
    let shared = 0;
    while (shared < was.length && shared <= last && was[shared].place.doc === path[last - shared].place.doc) shared++;
    // (the point in each frame left, from its place in the document around it)
    const left = [];
    for (let i = shared, p = path[last - shared + 1]; i < was.length && isCurrent(was[i].place); i++) {
      const box = within(was[i].place.up, () => contentBox(was[i].place.frame));
      p = { x: (p.x - box.x) / box.scaleX, y: (p.y - box.y) / box.scaleY, screenX: p.screenX, screenY: p.screenY };
      left[left.length] = p;
    }
    const inPlace = at => call(on.prim.contains, here.doc, at.el) ? at.el : null;
    for (let i = left.length - 1; i >= 0; i--) within(was[shared + i].place, () => cross(run, inPlace(was[shared + i]), null, left[i]));
    for (let i = 0; i <= last; i++) {
      const at = path[last - i];
      within(at.place, () => { if (i >= shared || was[i].el !== at.el) cross(run, i < shared ? inPlace(was[i]) : null, at.el, at); });
    }
    hovered = [];
    for (let i = last; i >= 0; i--) hovered[hovered.length] = { place: path[i].place, el: path[i].el };
    mouse(run, path[0].el, "pointermove", path[0]);
    mouse(run, path[0].el, "mousemove", path[0]);
  }

  // ---- focus ----

  // The element with the focus and its place: a focused frame element's document has it
  function focusedNow() {
    for (let place = home; ;) {
      const el = within(place, activeElement);
      const inner = isFrame(el) ? placeIn(place, el) : null;
      if (inner === null) return { place, el };
      place = inner;
    }
  }
  // whether `el` of here (or the editing host it is in) has the focus
  function hasFocus(el) {
    if (focusedNow().place.doc !== here.doc) return false;
    const active = activeElement();
    return active === el || (active !== null && active === editingHost(el));
  }
  // The focus moves into here's document from another: the element that has it loses it, and each
  // frame element around here is its document's active one (Window.focus, which fires nothing at
  // the frame element, as in Firefox). Unlike Firefox, the document left forgets which element had it.
  function focusDocument() {
    const now = focusedNow();
    if (now.place.doc === here.doc) return;
    const drop = () => {
      const el = activeElement();
      if (el && el !== call(on.prim.body, here.doc) && !isFrame(el)) call(on.prim.blur, el);
    };
    within(now.place, drop);
    // (a frame here that had it: no longer active)
    if (isFrame(activeElement())) call(on.prim.windowFocus, on.win);
    const chain = [];
    for (let p = here; p.up !== null; p = p.up) chain[chain.length] = p;
    for (let i = chain.length - 1; i >= 0; i--) {
      const p = chain[i];
      if (within(p.up, activeElement) === p.frame) continue;
      within(p.up, drop);
      call(p.input.prim.windowFocus, p.input.win);
    }
  }
  // nsFocusManager on mousedown: the nearest focusable element from the target up takes the focus;
  // with none, the focused element loses it
  function focusFrom(el) {
    for (let n = el; isElement(n); n = parentOf(n)) {
      call(on.prim.focus, n, { preventScroll: true });
      if (activeElement() === n) return n;
    }
    const old = activeElement();
    if (old && old !== call(on.prim.body, here.doc)) call(on.prim.blur, old);
    return null;
  }
  // A text control or editing host the action focused: its caret at the end (no text positions
  // are hit-tested here), as Firefox's WebDriver puts it when it focuses an element to type.
  function caretToEnd(el) {
    if (isTextControl(el)) {
      const n = textValue(el).length;
      setTextSelection(el, n, n);
      return;
    }
    const host = editingHost(el);
    if (!host) return;
    const sel = call(on.prim.getSelection, here.doc);
    const last = lastText(host);
    if (last) call(on.prim.selCollapse, sel, last, call(on.prim.data, last).length);
    else call(on.prim.selCollapse, sel, host, call(on.prim.childNodes, host).length);
  }
  const lastText = n => {
    const kids = call(on.prim.childNodes, n);
    for (let i = kids.length - 1; i >= 0; i--) {
      const k = kids[i];
      if (call(on.prim.nodeType, k) === 3) return k;
      const t = lastText(k);
      if (t) return t;
    }
    return null;
  };
  // A click's activation, then the runtime's own default (a link, a submit button). A checkbox's
  // or radio's toggle (with its input and change) and a label's click of its control come with
  // the click's dispatch (bridge.js clickDispatch, GAPS B251). `dispatchClick` fires click itself.
  function activateClick(run, el, dispatchClick) {
    const cancelled = dispatchClick();
    if (cancelled || (tag(el) === "input" && (typeOf(el) === "checkbox" || typeOf(el) === "radio"))) return;
    if (on.controlDefault) call(on.controlDefault, on.mrt, el, run.lastEvent);
  }
  const BUTTONS = { left: 0, middle: 1, right: 2 };
  function clickAction(run, params) {
    const el = resolveTarget(run, params.target);
    if (disabled(el)) throw makeError("target_disabled", nodeName(el) + " is disabled");
    if (tag(el) === "input" && typeOf(el) === "file")
      throw makeError("unsupported_target", nodeName(el) + " opens a file picker, which actions do not drive; give it files with page.set_files");
    if (tag(el) === "select" || (tag(el) === "input" && inList(["color", "date", "time", "datetime-local", "month", "week"], typeOf(el))))
      throw makeError("unsupported_target", nodeName(el) + " opens a browser picker, which actions do not drive; set it with page.evaluate");
    const button = params.button === undefined ? "left" : params.button;
    if (!hasOwn(BUTTONS, button)) throw makeError("invalid_request", "button must be left, middle or right");
    run.button = BUTTONS[button];
    const path = hitPath(pointOf(el));
    const p = path[0], hit = p.el;
    const pressed = { buttons: [1, 4, 2][run.button], detail: 1 }, released = { buttons: 0, detail: 1 };
    run.target = hit;
    // press: one task (pointerdown, mousedown and the focus they move)
    hover(run, path);
    const downCancelled = mouse(run, hit, "pointerdown", p, pressed);
    // (a cancelled pointerdown suppresses the compatibility mouse events)
    const mouseDownCancelled = downCancelled ? true : mouse(run, hit, "mousedown", p, pressed);
    if (!mouseDownCancelled) {
      const was = focusedNow().el;
      focusDocument();
      const focused = focusFrom(hit);
      if (focused && focused !== was && (isTextControl(focused) || editingHost(focused))) caretToEnd(focused);
    }
    const stillThere = () => {
      if (!call(nodeConnected, hit)) throw makeError("stale_node", "the target left the document between press and release");
    };
    // release, in the next task
    const release = () => {
      stillThere();
      mouse(run, hit, "pointerup", p, released);
      if (!downCancelled) mouse(run, hit, "mouseup", p, released);
      if (run.button === 0) activateClick(run, hit, () => mouse(run, hit, "click", p, released));
      else mouse(run, hit, "auxclick", p, released);
      return null;
    };
    if (run.button !== 2) return release;
    // The right button's contextmenu, in a task between the two
    //
    // Firefox on Linux sends it with the button still down, also when the page cancelled
    // pointerdown or mousedown.
    return () => {
      stillThere();
      mouse(run, hit, "contextmenu", p, pressed);
      return release;
    };
  }

  // ---- keys and editing ----

  // (an input's text and not its value: that of a number input with "-" in it is "")
  const textValue = el => tag(el) === "textarea" ? call(on.prim.areaValue, el) : on.inputText(el);
  const setTextValue = (el, v) => {
    if (tag(el) !== "textarea") return on.inputText(el, v);
    call(on.prim.setAreaValue, el, v);
    on.valueTyped(el);
  };
  // (an email or number input has a caret its members do not show: selectionStart is null and
  // setSelectionRange throws, so it stays where setting the value puts it, at the end)
  const hidesSelection = el => tag(el) === "input" && inList(["email", "number"], typeOf(el));
  const textSelection = el => hidesSelection(el) ? [textValue(el).length, textValue(el).length] : tag(el) === "textarea" ? [call(on.prim.areaSelStart, el), call(on.prim.areaSelEnd, el)] : [call(on.prim.selStart, el), call(on.prim.selEnd, el)];
  const setTextSelection = (el, s, e) => hidesSelection(el) ? undefined : call(tag(el) === "textarea" ? on.prim.areaSetRange : on.prim.setRange, el, s, e);

  const NAMED = {
    Enter: { code: "Enter", keyCode: 13, press: true }, Backspace: { code: "Backspace", keyCode: 8 },
    Delete: { code: "Delete", keyCode: 46 }, Escape: { code: "Escape", keyCode: 27 }, Tab: { code: "Tab", keyCode: 9, refuse: true },
    ArrowLeft: { code: "ArrowLeft", keyCode: 37 }, ArrowRight: { code: "ArrowRight", keyCode: 39 },
    ArrowUp: { code: "ArrowUp", keyCode: 38, refuse: true }, ArrowDown: { code: "ArrowDown", keyCode: 40, refuse: true },
    Home: { code: "Home", keyCode: 36 }, End: { code: "End", keyCode: 35 },
  };
  const PUNCT = { " ": ["Space", 32], "-": ["Minus", 173], "=": ["Equal", 61], "[": ["BracketLeft", 219], "]": ["BracketRight", 221],
                  "\\": ["Backslash", 220], ";": ["Semicolon", 59], "'": ["Quote", 222], ",": ["Comma", 188], ".": ["Period", 190],
                  "/": ["Slash", 191], "`": ["Backquote", 192] };
  // A key's KeyboardEvent fields on a US layout, as Firefox gives them; a character elsewhere has
  // no code and keyCode 0
  function keyInfo(key) {
    if (hasOwn(NAMED, key)) return { key, code: NAMED[key].code, keyCode: NAMED[key].keyCode, press: !!NAMED[key].press, refuse: !!NAMED[key].refuse, char: null };
    const cp = typeof key === "string" ? call(codePointAt, key, 0) : undefined;
    if (cp === undefined || fromCodePoint(cp) !== key || cp < 32 || cp === 127) return null;
    let code = "", keyCode = 0;
    if (test(/^[a-zA-Z]$/, key)) { code = "Key" + apply(toUpper, key, []); keyCode = call(codePointAt, code, 3); }
    else if (test(/^[0-9]$/, key)) { code = "Digit" + key; keyCode = cp; }
    else if (hasOwn(PUNCT, key)) { code = PUNCT[key][0]; keyCode = PUNCT[key][1]; }
    return { key, code, keyCode, press: true, refuse: false, char: key };
  }
  // What an uncancelled key does in `el` (the focused element): an edit {inputType, data} of a
  // text control or of the basic editing-host subset, a caret move, or nothing
  function keyEdit(el, info, m) {
    const chord = m.ctrl || m.alt || m.meta;
    if (chord) return null;
    const host = isTextControl(el) ? null : editingHost(el);
    if (!isTextControl(el) && !host) return null;
    if (isTextControl(el) && (has(el, "readonly") || disabled(el))) return null;
    if (info.char !== null) return { inputType: "insertText", data: info.char };
    switch (info.key) {
      case "Enter": return tag(el) === "textarea" || host ? { inputType: "insertLineBreak", data: null } : null;
      case "Backspace": return { inputType: "deleteContentBackward", data: null };
      case "Delete": return { inputType: "deleteContentForward", data: null };
      case "ArrowLeft": case "ArrowRight": case "Home": case "End": return { move: info.key, extend: !!m.shift };
    }
    return null;
  }
  // The text control's edit: the new value and caret, or null when there is nothing to change
  function controlEdit(el, edit) {
    const v = textValue(el), [s, e] = textSelection(el);
    let from = s, to = e, text = "";
    if (edit.inputType === "insertText") text = edit.data;
    else if (edit.inputType === "insertLineBreak") text = "\n";
    else if (s === e) {
      // (one code point: a surrogate pair together)
      if (edit.inputType === "deleteContentBackward") from = s > 0 ? s - 1 - (s > 1 && test(/[\udc00-\udfff]/, v[s - 1]) && test(/[\ud800-\udbff]/, v[s - 2]) ? 1 : 0) : s;
      else to = e < v.length ? e + 1 + (test(/[\ud800-\udbff]/, v[e]) && test(/[\udc00-\udfff]/, v[e + 1] || "") ? 1 : 0) : e;
      if (from === to) return null;
    }
    const max = has(el, "maxlength") ? Number(attr(el, "maxlength")) : -1;
    if (text && max >= 0 && Number.isFinite(max) && v.length - (to - from) + text.length > max) return null;
    return { value: sliceOf(v, 0, from) + text + sliceOf(v, to), caret: from + text.length };
  }
  // The basic editing-host subset: a caret, or a selection within one text node, inside the host.
  // Text is inserted into that text node (or a new one at an element boundary); a delete removes
  // one character within the text node; Enter inserts a <br> (a line break: Firefox would split
  // the paragraph). Anything else is refused.
  function hostEdit(host, edit) {
    const sel = call(on.prim.getSelection, here.doc);
    const a = call(on.prim.selAnchor, sel), ao = call(on.prim.selAnchorOffset, sel), f = call(on.prim.selFocus, sel), fo = call(on.prim.selFocusOffset, sel);
    if (!a || !call(on.prim.contains, host, a)) throw makeError("unsupported_edit", "the selection is not inside the editing host");
    if (a !== f) throw makeError("unsupported_edit", "the selection spans nodes; only a caret or a selection in one text node is edited");
    const isText = call(on.prim.nodeType, a) === 3;
    const start = ao < fo ? ao : fo, end = ao < fo ? fo : ao;
    if (!isText) {
      if (start !== end || edit.inputType !== "insertText" && edit.inputType !== "insertLineBreak")
        throw makeError("unsupported_edit", "the caret is not in a text node");
      return withRange(() => {
        const node = edit.inputType === "insertText" ? call(on.prim.createTextNode, here.doc, edit.data) : call(on.prim.createElement, here.doc, "br");
        call(on.prim.insertBefore, a, node, call(on.prim.childNodes, a)[start] || null);
        if (edit.inputType === "insertText") call(on.prim.selCollapse, sel, node, edit.data.length);
        else call(on.prim.selCollapse, sel, a, start + 1);
      }, a, start, start);
    }
    const data = call(on.prim.data, a);
    let from = start, to = end;
    if (start === end && edit.inputType === "deleteContentBackward") { if (start === 0) throw makeError("unsupported_edit", "deleting across nodes is not in the basic subset"); from = start - 1; }
    if (start === end && edit.inputType === "deleteContentForward") { if (end >= data.length) throw makeError("unsupported_edit", "deleting across nodes is not in the basic subset"); to = end + 1; }
    return withRange(() => {
      const text = edit.inputType === "insertText" ? edit.data : "";
      call(on.prim.setData, a, sliceOf(data, 0, from) + text + sliceOf(data, to));
      if (edit.inputType === "insertLineBreak") {
        // (Text.splitText: the rest of the text in a new node after it)
        const whole = call(on.prim.data, a);
        const rest = call(on.prim.createTextNode, here.doc, sliceOf(whole, from));
        call(on.prim.setData, a, sliceOf(whole, 0, from));
        call(on.prim.insertBefore, parentOf(a), rest, call(on.prim.nextSibling, a));
        const br = call(on.prim.createElement, here.doc, "br");
        call(on.prim.insertBefore, parentOf(a), br, rest);
        call(on.prim.selCollapse, sel, rest, 0);
      } else call(on.prim.selCollapse, sel, a, from + text.length);
    }, a, from, to);
  }
  // (the edit's target range in `node`, from..to: its beforeinput's getTargetRanges, B423)
  function withRange(doEdit, node, from, to) {
    doEdit.range = { __proto__: null, node, from, to };
    return doEdit;
  }
  const staticRange = r => {
    if (on.StaticRange === null) on.StaticRange = on.nativeInterface ? call(on.nativeInterface, on.mrt, "StaticRange") : on.win.StaticRange;
    return new on.StaticRange({ startContainer: r.node, startOffset: r.from, endContainer: r.node, endOffset: r.to });
  };
  function moveCaret(el, move) {
    if (!isTextControl(el)) return false;
    const v = textValue(el), [s, e] = textSelection(el);
    const multi = tag(el) === "textarea";
    let to;
    if (move.move === "ArrowLeft") to = s !== e && !move.extend ? s : Math.max(0, (move.extend ? e : s) - 1);
    else if (move.move === "ArrowRight") to = s !== e && !move.extend ? e : Math.min(v.length, e + 1);
    else if (move.move === "Home") to = multi && s > 0 ? apply(lastIndexOf, v, ["\n", s - 1]) + 1 : 0;
    else { const i = multi ? apply(indexOf, v, ["\n", e]) : -1; to = i < 0 ? v.length : i; }
    if (move.extend) setTextSelection(el, Math.min(s, to), Math.max(s, to));
    else setTextSelection(el, to, to);
    return true;
  }
  // One key, in Firefox's order: keydown; keypress for a character or Enter (not for a chord);
  // then for an edit beforeinput, the edit and input; keyup. A cancelled keydown, keypress or
  // beforeinput stops the rest of the edit (keyup still fires). Enter's keypress in a text input is
  // implicit submission, and on a button or link a click; Space's keyup clicks a button, checkbox
  // or radio.
  function pressKey(run, el, info, m) {
    const base = assign(modifierFields(m), { key: info.key, code: info.code, keyCode: info.keyCode, charCode: 0, which: info.keyCode,
                                                    location: 0, repeat: false, isComposing: false, view: on.win });
    const init = { bubbles: true, cancelable: true, composed: true, view: on.win };
    const edit = keyEdit(el, info, m);
    // (refused before any event: an edit outside the basic subset)
    const host = edit && edit.inputType && !isTextControl(el) ? editingHost(el) : null;
    if (host) hostEdit(host, edit);
    let cancelled = fire(run, el, "KeyboardEvent", "keydown", init, base);
    const chord = m.ctrl || m.alt || m.meta;
    if (!cancelled && info.press && !chord) {
      const ch = info.char !== null ? call(codePointAt, info.char, 0) : 13;
      cancelled = fire(run, el, "KeyboardEvent", "keypress", init, assign({}, base, { keyCode: info.char !== null ? 0 : 13, charCode: ch, which: ch }));
      if (!cancelled && info.key === "Enter" && !edit) {
        if (isTextInput(el) && on.controlDefault) call(on.controlDefault, on.mrt, el, run.lastEvent);
        else if (tag(el) === "button" || (tag(el) === "a" && has(el, "href")) || (tag(el) === "input" && inList(["submit", "button", "reset", "image"], typeOf(el))))
          activateClick(run, el, () => keyClick(run, el, init, m));
      }
    }
    if (!cancelled && edit) {
      if (edit.move) { if (moveCaret(el, edit)) run.edits++; }
      else {
        const doEdit = isTextControl(el) ? controlEdit(el, edit) : hostEdit(editingHost(el), edit);
        if (doEdit) {
          const fields = { inputType: edit.inputType, data: edit.data, isComposing: false };
          // (an editing host's edit has its target range; a text control's none, as in Firefox)
          const targetRanges = typeof doEdit === "function" && doEdit.range ? [staticRange(doEdit.range)] : [];
          if (!fire(run, el, "InputEvent", "beforeinput", { bubbles: true, cancelable: true, composed: true, view: on.win, targetRanges }, fields)) {
            if (typeof doEdit === "function") doEdit();
            else { setTextValue(el, doEdit.value); setTextSelection(el, doEdit.caret, doEdit.caret); }
            run.edits++;
            fire(run, el, "InputEvent", "input", { bubbles: true, cancelable: false, composed: true, view: on.win }, fields);
          }
        }
      }
    }
    fire(run, el, "KeyboardEvent", "keyup", init, base);
    if (info.key === " " && !chord && !cancelled && (tag(el) === "button" || (tag(el) === "input" && inList(["checkbox", "radio", "submit", "button", "reset"], typeOf(el)))))
      activateClick(run, el, () => keyClick(run, el, init, m));
  }
  // The element keys go to: `target` focused first (its caret at the end when the action moved
  // the focus to it), else the focused element (in a focused same-origin frame, that one's), else
  // the body
  function keyTarget(run, params, needEditable) {
    if (params.target === undefined || params.target === null) {
      const now = focusedNow();
      moveTo(run.place = now.place);
      const el = now.el || call(on.prim.body, here.doc);
      if (!el) throw makeError("target_not_found", "nothing is focused and the document has no body");
      if (needEditable && !isTextControl(el) && !editingHost(el)) throw makeError("target_not_editable", nodeName(el) + " is not a text control or editing host");
      return el;
    }
    const el = resolveTarget(run, params.target);
    if (disabled(el)) throw makeError("target_disabled", nodeName(el) + " is disabled");
    if (needEditable) {
      if (tag(el) === "input" && !isTextInput(el)) throw makeError("unsupported_target", nodeName(el) + " is an input of type " + typeOf(el) + ", which typing does not edit");
      if (!isTextControl(el) && !editingHost(el)) throw makeError("target_not_editable", nodeName(el) + " is not a text control or editing host");
      if (isTextControl(el) && has(el, "readonly")) throw makeError("target_not_editable", nodeName(el) + " is read-only");
    }
    if (!hasFocus(el)) {
      pointOf(el);
      focusDocument();
      call(on.prim.focus, editingHost(el) || el, { preventScroll: true });
      if (!hasFocus(el)) throw makeError("target_not_focusable", nodeName(el) + " cannot take the focus");
      caretToEnd(el);
    }
    return el;
  }
  function modifiersOf(params) {
    const list = params.modifiers === undefined ? [] : params.modifiers;
    if (!isArray(list)) throw makeError("invalid_request", "modifiers must be an array");
    const m = { ctrl: false, shift: false, alt: false, meta: false };
    for (let i = 0; i < list.length; i++) {
      if (typeof list[i] !== "string" || !hasOwn(m, list[i])) throw makeError("invalid_request", "modifiers are ctrl, shift, alt and meta");
      m[list[i]] = true;
    }
    return m;
  }
  function keyAction(run, params) {
    const m = run.modifiers = modifiersOf(params);
    const info = typeof params.key === "string" ? keyInfo(params.key) : null;
    if (!info) throw makeError("unsupported_key", "key must be one character or one of Enter, Backspace, Delete, Escape, ArrowLeft, ArrowRight, Home, End");
    if (info.refuse) throw makeError("unsupported_key", info.key + "'s default action (focus or line navigation) is not made here");
    const el = keyTarget(run, params, false);
    run.target = el;
    if ((m.ctrl || m.alt || m.meta)) run.defaultAction = "none: a chord's browser shortcut is not made; the page's handlers get the events";
    pressKey(run, el, info, m);
    return null;
  }
  function typeAction(run, params) {
    if (typeof params.text !== "string" || params.text.length === 0 || params.text.length > MAX_TEXT)
      throw makeError("invalid_request", "text must be a string of 1 to " + MAX_TEXT + " characters");
    const keys = [];
    for (let i = 0; i < params.text.length;) {
      const cp = call(codePointAt, params.text, i);
      const ch = fromCodePoint(cp);
      i += ch.length;
      const info = ch === "\n" ? keyInfo("Enter") : ch === "\r" ? null : keyInfo(ch);
      if (ch === "\r") continue;
      if (!info) throw makeError("invalid_request", "text has a control character other than a line break");
      keys[keys.length] = info;
    }
    run.modifiers = modifiersOf({});
    const el = keyTarget(run, params, true);
    run.target = el;
    let i = 0;
    const next = () => {
      if (!hasFocus(el)) throw makeError("focus_lost", "the target lost the focus after " + i + " of " + keys.length + " keys");
      pressKey(run, el, keys[i++], run.modifiers);
      run.typed = i;
      return i < keys.length ? next : null;
    };
    return next();
  }

  // ---- scrolling ----

  function scrollAction(run, params) {
    const to = params.to, by = params.by;
    const pair = v => isArray(v) && v.length === 2 && isFiniteNumber(v[0]) && isFiniteNumber(v[1]);
    if ((to === undefined) === (by === undefined) || !pair(to === undefined ? by : to))
      throw makeError("invalid_request", "give exactly one of to: [x, y] and by: [dx, dy]");
    if (params.target === undefined || params.target === null) {
      const before = [call(on.prim.scrollX, on.win), call(on.prim.scrollY, on.win)];
      const x = to ? to[0] : before[0] + by[0], y = to ? to[1] : before[1] + by[1];
      call(on.prim.windowScrollTo, on.win, { left: x, top: y, behavior: "instant" });
      run.dispatched = true;
      run.scroll = { element: null, before, after: [call(on.prim.scrollX, on.win), call(on.prim.scrollY, on.win)] };
      return null;
    }
    const el = resolveTarget(run, params.target);
    run.target = el;
    const style = on.prim.getComputedStyle ? call(on.prim.getComputedStyle, on.win, el) : null;
    const scrollable = style && test(/(auto|scroll|hidden)/, style.overflowX + " " + style.overflowY) &&
      (call(on.prim.scrollHeight, el) > call(on.prim.clientHeight, el) || call(on.prim.scrollWidth, el) > call(on.prim.clientWidth, el));
    if (!scrollable) throw makeError("target_not_scrollable", nodeName(el) + " is not a scroll container with anything to scroll");
    const before = [call(on.prim.scrollLeft, el), call(on.prim.scrollTop, el)];
    call(on.prim.elementScrollTo, el, { left: to ? to[0] : before[0] + by[0], top: to ? to[1] : before[1] + by[1], behavior: "instant" });
    run.dispatched = true;
    run.scroll = { element: nodeName(el), before, after: [call(on.prim.scrollLeft, el), call(on.prim.scrollTop, el)] };
    return null;
  }

  // ---- files ----

  // Give a file input files, whose bytes the driver holds in pieces of `params.piece`: a step for each
  // piece, then one that sets them. The input may be hidden, as most are behind a page's own button.
  function setFilesAction(run, params) {
    const el = resolveTarget(run, params.target), files = params.files, data = params.data;
    const check = () => {
      if (tag(el) !== "input" || typeOf(el) !== "file") throw makeError("unsupported_target", nodeName(el) + " is not a file input");
      if (disabled(el)) throw makeError("target_disabled", nodeName(el) + " is disabled");
      if (has(el, "webkitdirectory")) throw makeError("unsupported_target", nodeName(el) + " takes a folder, which page.set_files does not give");
      if (files.length > 1 && !has(el, "multiple")) throw makeError("unsupported_target", nodeName(el) + " takes one file, not " + files.length);
    };
    check();
    run.target = el;
    const input = on;
    run.cleanups[0] = () => call(input.filePiece, undefined, data, null);
    let at = 0;
    const next = () => {
      if (at < params.size) {
        const piece = call(driverFilePiece, undefined, data, at);
        if (typeof piece !== "string") throw makeError("execution_unknown", "the files' bytes are no longer there");
        call(input.filePiece, undefined, data, piece);
        at += params.piece;
        return next;
      }
      // (the page may have changed the input meanwhile)
      check();
      run.dispatched = true;
      run.files = { count: files.length, bytes: params.size };
      call(input.filesChosen, undefined, el, files, data, false, true);
      const name = nodeName(el);
      run.log[0] = { type: "input", target: name, cancelled: false };
      run.log[1] = { type: "change", target: name, cancelled: false };
      return null;
    };
    return next();
  }

  // ---- navigation ----

  const position = () => (historyPosition ? call(historyPosition, mrt) : null);
  function navigateAction(run, params) {
    if (!position()) throw makeError("invalid_request", "only the page's own document (frame main) navigates");
    const before = locationHref ? call(locationHref, ownLocation) : null;
    const pos = position();
    run.navigation = { action: params.action, from: before };
    if (params.action === "goto") {
      // (for a blocked port it throws and the load has started all the same: the driver tells how that ends)
      try { call(locationAssign, ownLocation, params.url); } catch (e) { if (!position().pending) throw e; }
    } else if (params.action === "reload") {
      call(locationReload, ownLocation);
    } else if (params.action === "back" || params.action === "forward") {
      const kind = pos[params.action];
      if (!kind) throw makeError("no_history_entry", "there is no session history entry to go " + params.action + " to");
      const target = pos.index + (params.action === "back" ? -1 : 1);
      call(prim.historyGo, ownHistory, params.action === "back" ? -1 : 1);
      if (kind === "same-document") {
        // (go() traverses in a later task: done once the history is there)
        run.dispatched = true;
        const wait = () => {
          const now = position();
          if (now.index === target) { run.navigation.kind = "same_document"; return null; }
          return wait;
        };
        return wait;
      }
    } else throw makeError("invalid_request", "action must be goto, reload, back or forward");
    run.dispatched = true;
    const now = position();
    run.navigation.kind = now.pending ? "new_document" : (call(locationHref, ownLocation) !== before ? "same_document" : "none");
    return null;
  }

  // ---- the action ----

  function pageState() {
    const pos = position();
    let title = "";
    try { title = call(prim.title, ownDocument); } catch (_) {}
    return { url: locationHref ? call(locationHref, ownLocation) : null, title: sliceOf(toStr(title), 0, 1024),
             history: pos ? { index: pos.index, length: pos.length, can_go_back: !!pos.back, can_go_forward: !!pos.forward } : null };
  }
  function describeFocus(el) {
    const out = { element: nodeName(el) };
    if (isTextControl(el)) {
      const v = textValue(el);
      out.value = v.length > 4096 ? sliceOf(v, 0, 4096) : v;
      out.selection = textSelection(el);
    } else if (editingHost(el)) {
      const t = call(on.prim.textContent, editingHost(el));
      out.text = t.length > 4096 ? sliceOf(t, 0, 4096) : t;
    } else if (tag(el) === "input" && (typeOf(el) === "checkbox" || typeOf(el) === "radio")) out.checked = call(on.prim.checked, el);
    return out;
  }
  function actionResult(run) {
    const out = { action: run.action, events: run.log, input: { source: "mcp", trusted_events: true, user_activation: false } };
    if (run.logDropped) out.events_dropped = run.logDropped;
    if (run.target) out.target = describeFocus(run.target);
    const focused = focusedNow();
    out.focused = focused.el ? within(focused.place, () => describeFocus(focused.el)) : null;
    if (run.action === "type") out.typed = run.typed;
    if (run.action === "type" || run.action === "key") out.edits = run.edits;
    if (run.defaultAction) out.default_action = run.defaultAction;
    if (run.scroll) out.scroll = run.scroll;
    if (run.files) out.files = run.files;
    if (run.navigation) out.navigation = run.navigation;
    const pos = position();
    if (pos && pos.pending) out.navigation_pending = pos.pending;
    if (run.stopped) out.stopped = run.stopped;
    out.page = pageState();
    return out;
  }
  const ACTIONS = { click: clickAction, type: typeAction, key: keyAction, scroll: scrollAction, navigate: navigateAction, set_files: setFilesAction };
  // Run one step of `entry`'s action, in its target's place; settles it when the action ends or fails
  function step(id, entry, fn) {
    within(entry.run.place, () => stepHere(id, entry, fn));
  }
  function stepHere(id, entry, fn) {
    const run = entry.run;
    let next;
    try {
      if (!isCurrent(here)) throw makeError("stale_node", "the target's frame left the page or has another document since the action's last step");
      next = fn();
    } catch (e) {
      const code = e && typeof e.code === "string" && e.name === "ControlError" ? e.code : "execution_unknown";
      const message = code === "execution_unknown" ? "the action threw: " + describe(e) : e.message;
      settle(id, entry, errorEnvelope(code, run.dispatched ? "execution" : "admission", message));
      return;
    }
    const pos = position();
    if (next && pos && pos.pending) {
      // (a navigation started: the rest would go to a document about to be replaced)
      run.stopped = "navigation";
      next = null;
    }
    if (next) { entry.next = next; return; }
    settle(id, entry, valueEnvelope(actionResult(run), { maxBytes: MAX_BYTES, maxDepth: MAX_DEPTH }));
  }
  // Start an action. `request`: {id, operation, action, params (JSON text)}.
  function act(request) {
    const id = request.id;
    if (typeof id !== "string" || !hasOwn(ACTIONS, request.action) || typeof request.params !== "string")
      return errorEnvelope("invalid_request", "admission", "malformed action request");
    if (id in pending) return errorEnvelope("invalid_request", "admission", "the action is already running");
    if (pendingCount >= MAX_PENDING) return errorEnvelope("queue_full", "admission", "too many operations are awaiting");
    let params;
    try { params = parse(request.params); } catch (e) { return errorEnvelope("invalid_request", "admission", "params are not JSON"); }
    if (params === null || typeof params !== "object" || isArray(params)) return errorEnvelope("invalid_request", "admission", "params must be an object");
    counts.started++;
    const entry = { settled: false, envelope: null, cleanups: [], controller: null, cancelled: false, next: null,
                    run: { action: request.action, log: [], logDropped: 0, dispatched: false, edits: 0, typed: 0, button: 0,
                           modifiers: { ctrl: false, shift: false, alt: false, meta: false }, target: null, place: home } };
    entry.run.cleanups = entry.cleanups;
    pending[id] = entry;
    pendingCount++;
    step(id, entry, () => ACTIONS[request.action](entry.run, params));
    return entry.settled ? take(id) : '{"s":"pending"}';
  }

  // ---- page.diagnostics: console errors and warnings, uncaught errors and rejections ----
  //
  // Captured from here on, before the page's scripts run: console.error and console.warn are
  // wrapped (the wrapper records, then calls the runtime's own method), and two capture listeners
  // on the window take the error event (reportError, ResizeObserver's loop limit) and
  // unhandledrejection. The runtime's own reports (an uncaught exception of a script, a listener, a
  // timer, a MutationObserver or custom element callback; a failed load) do not pass the page's
  // console object, which the page may replace: the runtime's report observer (__mrt.observeReports)
  // gives them here with their kind, and those of the runtime's other windows (same-origin frames,
  // whose console is wrapped too as each is made), which carry the frame's URL. Records wait here,
  // oldest first, until the driver drains them (drain); past DIAG_MAX records or DIAG_BYTES the
  // oldest is dropped and counted (half the driver's ring, so the ring keeps the record of the
  // drop). Not seen: the "uncaught (in promise)" line (its unhandledrejection event is), and a
  // page's own calls once it replaces console.error with a function that does not call the previous
  // one (Firefox does not show those either).
  const DIAG_MAX = 500, DIAG_BYTES = 512 * 1024, DIAG_TEXT = 4096, DIAG_STACK = 8192;
  const wallNow = Date.now;                // (the wall clock, as the driver's: a page may replace Date)
  const queueMicrotask_ = global.queueMicrotask;
  const startsWith = String.prototype.startsWith;
  const isError = typeof Error.isError === "function" ? Error.isError : v => v instanceof Error;
  const errorStack = getDescriptor(Error.prototype, "stack");
  const SymbolToString = Symbol.prototype.toString;
  const eventGetter = (proto, name) => {
    for (let p = proto; p; p = getPrototype(p)) {
      const d = getDescriptor(p, name);
      if (d && d.get) return d.get;
    }
    return function () { return this[name]; };
  };
  const EventProto = typeof global.Event === "function" ? global.Event.prototype : null;
  const eventTarget = eventGetter(EventProto, "target"), eventPrevented = eventGetter(EventProto, "defaultPrevented");
  const ErrorEventProto = typeof global.ErrorEvent === "function" ? global.ErrorEvent.prototype : EventProto;
  const errorEventField = name => eventGetter(ErrorEventProto, name);
  const errMessage = errorEventField("message"), errFilename = errorEventField("filename"), errLineno = errorEventField("lineno"),
        errColno = errorEventField("colno"), errError = errorEventField("error");
  const RejectionProto = typeof global.PromiseRejectionEvent === "function" ? global.PromiseRejectionEvent.prototype : EventProto;
  const rejectionReason = eventGetter(RejectionProto, "reason");

  const diag = [];                         // records not drained yet, oldest first, from diagHead
  let diagHead = 0, diagBytes = 0, diagCaptured = 0, diagDropped = 0;
  const clip = (s, n) => (s.length > n ? sliceOf(s, 0, n) + "…" : s);
  // A data property along the prototype chain, never a getter (a proxy's traps still run)
  const dataProp = (o, key) => {
    for (let p = o, i = 0; p && i < 32; p = getPrototype(p), i++) {
      const d = getDescriptor(p, key);
      if (d) return hasOwn(d, "value") ? d.value : undefined;
    }
    return undefined;
  };
  const stackOf = v => {
    try {
      const s = isError(v) && errorStack && errorStack.get ? apply(errorStack.get, v, []) : undefined;
      return typeof s === "string" && s ? clip(s, DIAG_STACK) : undefined;
    } catch (_) { return undefined; }
  };
  // One console argument as text, without running page code: strings as they are, an error as
  // "Name: message", plain data as JSON (the strict encoder), other objects as [object Class].
  function formatArg(v) {
    try {
      switch (typeof v) {
        case "string": return v;
        case "symbol": return apply(SymbolToString, v, []);
        case "function": { const n = dataProp(v, "name"); return "function " + (typeof n === "string" ? n : "") + "()"; }
        case "object": break;
        default: return toStr(v);
      }
      if (v === null) return "null";
      if (isError(v)) {
        const name = dataProp(v, "name"), message = dataProp(v, "message");
        return (typeof name === "string" ? name : "Error") + ": " + (typeof message === "string" ? message : "");
      }
      try { return encode(v, DIAG_TEXT, 8); } catch (_) {}
      const ctor = dataProp(v, "constructor"), cname = ctor ? dataProp(ctor, "name") : undefined;
      return "[object " + (typeof cname === "string" && cname ? cname : "Object") + "]";
    } catch (_) {
      return "[value]";
    }
  }
  // A new record (null prototype: no setter of the page's Object.prototype runs)
  const makeRecord = (kind, message) => { const rec = create(null); rec.kind = kind; rec.message = clip(message, DIAG_TEXT); return rec; };
  function record(rec) {
    rec.t = wallNow();
    const keys = ownKeys(rec);
    let size = 64;
    for (let i = 0; i < keys.length; i++) if (typeof rec[keys[i]] === "string") size += rec[keys[i]].length;
    rec.size = size;
    diag[diag.length] = rec;
    diagBytes += size;
    diagCaptured++;
    while (diag.length - diagHead > DIAG_MAX || diagBytes > DIAG_BYTES) {
      diagBytes -= diag[diagHead].size;
      diag[diagHead] = undefined;
      diagHead++;
      diagDropped++;
    }
    if (diagHead > 512) { apply(splice, diag, [0, diagHead]); diagHead = 0; }
  }
  // An error event at the window, waiting for its console line (reportOn writes it just after
  // dispatch unless the event was cancelled): the line is not recorded twice. The runtime's line for
  // an uncaught exception (led by "uncaught exception in a ...:", the error its second argument)
  // gives the record its message.
  let reported = null;
  // A frame window's URL (the getter of its document's class, not a property the page set on it)
  const documentURL = win => {
    try {
      const doc = win.document, get = eventGetter(getPrototype(doc), "URL");
      return toStr(apply(get, doc, []));
    } catch (_) { return ""; }
  };
  // A console call or a runtime report of `win` (the uncaught kind: an uncaught error)
  function consoleRecord(level, args, uncaught, win) {
    try {
      if (level === "error" && reported !== null && typeof args[0] === "string" && apply(startsWith, args[0], [reported.message])) {
        reported.lined = true;
        return;
      }
      const leadOf = uncaught && level === "error" && reported !== null && args.length > 1 && args[1] === reported.error ? reported : null;
      let kind = "console", stack;
      const parts = [];
      for (let i = 0; i < args.length; i++) {
        const a = args[i];
        if (stack === undefined && isError(a)) stack = stackOf(a);
        // (the runtime's uncaught-exception line repeats the error's stack as its last argument)
        if (i > 0 && typeof a === "string" && stack !== undefined && isError(args[i - 1]) && a === apply(errorStack.get, args[i - 1], [])) continue;
        parts[parts.length] = clip(formatArg(a), DIAG_TEXT);
      }
      let message = "";
      for (let i = 0; i < parts.length; i++) message += (i ? " " : "") + parts[i];
      if (leadOf !== null) {
        leadOf.message = message;
        if (leadOf.stack === undefined && stack !== undefined) leadOf.stack = stack;
        leadOf.lined = true;
        return;
      }
      if (uncaught) kind = "uncaught_error";
      const rec = makeRecord(kind, message);
      if (kind === "console") rec.level = level;
      if (stack !== undefined) rec.stack = stack;
      if (win !== undefined && win !== global) rec.url = clip(documentURL(win), DIAG_TEXT);
      record(rec);
    } catch (_) {}
  }
  function wrapConsole(win) {
    const winConsole = win.console;
    for (const level of ["error", "warn"]) {
      const original = winConsole && winConsole[level];
      if (typeof original !== "function") continue;
      // (named as the original; it calls it with the page's `this` and arguments)
      const wrapper = { [level](...args) { consoleRecord(level, args, false, win); return apply(original, this, args); } }[level];
      winConsole[level] = wrapper;
    }
  }
  wrapConsole(global);
  if (mrt && typeof mrt.observeReports === "function") {
    apply(mrt.observeReports, mrt, [
      (kind, level, args, win) => consoleRecord(level, args, kind === "uncaught", win),
      win => { try { wrapConsole(win); } catch (_) {} },
      noteWindow,
    ]);
  }
  const addListener = global.addEventListener;
  if (typeof addListener === "function") {
    apply(addListener, global, ["error", event => {
      try {
        // (an element's error event passes the window in its capture phase: not an uncaught error)
        if (apply(eventTarget, event, []) !== global) return;
        const message = toStr(apply(errMessage, event, []) ?? "");
        const err = apply(errError, event, []);
        const entry = { message, filename: toStr(apply(errFilename, event, []) ?? ""), line: apply(errLineno, event, []) | 0,
                        column: apply(errColno, event, []) | 0, stack: stackOf(err), error: err, lined: false };
        reported = entry;
        // (after the dispatch and its console line: recorded unless the page cancelled the event)
        apply(queueMicrotask_, global, [() => {
          if (reported === entry) reported = null;
          let prevented = false;
          try { prevented = apply(eventPrevented, event, []); } catch (_) {}
          if (prevented && !entry.lined) return;
          const rec = makeRecord("uncaught_error", entry.message);
          if (entry.filename) rec.filename = clip(entry.filename, DIAG_TEXT);
          if (entry.line) { rec.line = entry.line; rec.column = entry.column; }
          if (entry.stack !== undefined) rec.stack = entry.stack;
          record(rec);
        }]);
      } catch (_) {}
    }, true]);
    apply(addListener, global, ["unhandledrejection", event => {
      try {
        if (apply(eventTarget, event, []) !== global) return;
        const reason = apply(rejectionReason, event, []);
        const rec = makeRecord("unhandled_rejection", formatArg(reason));
        const stack = stackOf(reason);
        if (stack !== undefined) rec.stack = stack;
        record(rec);
      } catch (_) {}
    }, true]);
  }
  // The records not drained yet, oldest first, as many as fit in `maxBytes` characters; they leave
  // the buffer. `dropped`: records dropped since the last drain; `captured`: all ever recorded.
  function drain(maxBytes) {
    const budget = typeof maxBytes === "number" && maxBytes > 1024 && maxBytes <= MAX_BYTES ? maxBytes : MAX_BYTES;
    let out = "", size = 0, n = 0;
    while (diagHead < diag.length) {
      const rec = diag[diagHead];
      const copy = create(null), keys = ownKeys(rec);
      for (let i = 0; i < keys.length; i++) if (keys[i] !== "size") copy[keys[i]] = rec[keys[i]];
      const text = stringify(copy);
      if (n && size + text.length + 256 > budget) break;
      out += (n ? "," : "") + text;
      size += text.length + 1;
      n++;
      diagBytes -= rec.size;
      diag[diagHead] = undefined;
      diagHead++;
    }
    if (diagHead === diag.length) { diag.length = 0; diagHead = 0; }
    const dropped = diagDropped;
    diagDropped = 0;
    return '{"s":"done","k":"value","v":{"records":[' + out + '],"dropped":' + dropped + ',"captured":' + diagCaptured +
           ',"more":' + (diagHead < diag.length ? "true" : "false") + "}}";
  }

  // page.clear_history's half in this document: what the runtime keeps of earlier documents
  // (__mrt.forgetEarlierDocuments), and the records above, which no later drain hands over.
  // `cleared` is false while a navigation is about to start; `captured` is as drain's.
  function clear() {
    if (typeof forgetEarlierDocuments !== "function")
      return errorEnvelope("execution_unknown", "execution", "this runtime cannot forget its history");
    let cleared = false;
    try { cleared = call(forgetEarlierDocuments, mrt) === true; } catch (e) {
      return errorEnvelope("execution_unknown", "execution", describe(e));
    }
    diag.length = 0;
    diagHead = diagBytes = diagDropped = 0;
    return '{"s":"done","k":"value","v":{"cleared":' + (cleared ? "true" : "false") + ',"captured":' + diagCaptured + "}}";
  }

  // ---- page.read: the document's content, by this file's own code ----
  //
  // Reads the rendered tree (light children, open shadow roots, slots' assigned nodes) from the top
  // and writes items in page order: text (with its heading level), links, buttons, form fields and
  // child frames. The caller gives data only. Nothing here runs page code or takes its word: every
  // DOM read is a native getter or method captured above, called with apply; form state is the
  // arena's (__mrtFormState) and the edited text the bridge's (__mrt.controlRead), since the form
  // getters look things up on prototypes the page can replace; lists have a null prototype and the
  // JSON is written piece by piece, so no setter or getter on Object.prototype or Array.prototype is
  // reached; no regular expression is used (RegExp.prototype.exec can be replaced). It changes
  // nothing: no event, focus, scroll or attribute; only this file's node references and cursors.
  //
  // One call stops at `maxChars` of items, READ_REFS node references or READ_MS of time, whichever
  // comes first, and leaves a cursor: the walk's stack at the next node to visit. A later call goes
  // on from there if those nodes are still where they were, else it fails with stale_cursor.
  const READ_MS = 300, READ_REFS = 500, READ_CURSORS = 8;
  const READ_NAME = 1000, READ_VALUE = 20000, READ_URL = 4096, READ_OPTIONS = 1000, READ_OPTION_CHARS = 200000;
  const FORM = { __proto__: null, DIRTY: 1, EMPTY: 2, CHECKED_SET: 4, CHECKED: 8, SELECTED_SET: 32, SELECTED: 64, SELECT_NONE: 128, DEFAULT_PICK: 256 };
  const setPrototypeOf = Reflect.setPrototypeOf, charCodeAt = String.prototype.charCodeAt, parseInteger = global.parseInt;
  const frameWindows = global.__mrtWindows, formState = global.__mrtFormState, computed = global.__mrtComputed;
  const NumberFormatCtor = Intl.NumberFormat, numberFormatOf = getDescriptor(NumberFormatCtor.prototype, "format").get;
  const newList = () => { const list = []; setPrototypeOf(list, null); return list; };
  const push = (list, v) => { list[list.length] = v; };
  // (a table's own entry: its prototype is null)
  const tableOf = names => { const t = create(null); for (let i = 0; i < names.length; i++) t[names[i]] = true; return t; };
  const readDom = {
    firstChild: findMember(NodeProto, "firstChild", "get"),
    shadowRoot: findMember(ElementProto, "shadowRoot", "get"),
    host: findMember(protoOf("ShadowRoot"), "host", "get"),
    assignedSlot: findMember(ElementProto, "assignedSlot", "get"), assignedSlotText: findMember(protoOf("Text"), "assignedSlot", "get"),
    shadowById: findMember(protoOf("ShadowRoot"), "getElementById", "value"),
  };
  // What the bridge knows of each of this runtime's windows (__mrt.controlRead), taken as each is
  // made, before its scripts run. A window is noted once, and looked up by the window the C++ layer
  // gives for a frame element, so nothing the page passes to the observer later is ever asked.
  //
  // Its HTML element interfaces are made now too. The window makes each when an element first needs
  // it, in the glue's JS (prelude.js htmlInterfaceMade), which calls built-ins the page may have
  // replaced by then; a read that is the first to touch an element would run those. All 71 take
  // about 2 ms.
  const windowReads = newList();
  function noteWindow(win) {
    for (let i = 0; i < windowReads.length; i++) if (windowReads[i].win === win) return;
    const entry = create(null);
    entry.win = win;
    entry.read = win.__mrt.controlRead;
    entry.input = inputOf(win, win === global ? prim : membersOf(win));
    push(windowReads, entry);
    const names = ownKeys(win);
    for (let i = 0; i < names.length; i++) if (typeof names[i] === "string" && sliceOf(names[i], 0, 4) === "HTML") void win[names[i]];
  }
  noteWindow(global);
  moveTo(home = placeOf(null, null, ownDocument, windowReads[0]));
  // the entry of the window in frame element `el`, or null: none, or another origin's or runtime's
  function windowOfFrame(el) {
    if (!isElement(el) || !frameWindows(1, el)) return null;
    const win = frameWindows(0, el);
    for (let i = 1; i < windowReads.length; i++) if (windowReads[i].win === win) return windowReads[i];
    return null;
  }

  const isSpace = c => c === 32 || (c >= 9 && c <= 13 && c !== 11);
  // `s` without white space at its ends, runs of it inside as one space
  function squeeze(s) {
    let out = "", from = -1;
    for (let i = 0; i <= s.length; i++) {
      const space = i === s.length || isSpace(call(charCodeAt, s, i));
      if (!space) { if (from < 0) from = i; continue; }
      if (from >= 0) { out += (out ? " " : "") + sliceOf(s, from, i); from = -1; }
    }
    return out;
  }
  // `s` in at most `n` characters, a surrogate pair kept whole
  function clipped(s, n) {
    if (s.length <= n) return s;
    const c = call(charCodeAt, s, n - 1);
    return sliceOf(s, 0, c >= 0xd800 && c <= 0xdbff ? n - 1 : n);
  }
  const words = s => {
    const out = newList();
    for (let i = 0, from = -1; i <= s.length; i++) {
      const space = i === s.length || isSpace(call(charCodeAt, s, i));
      if (!space && from < 0) from = i;
      if (space && from >= 0) { push(out, sliceOf(s, from, i)); from = -1; }
    }
    return out;
  };
  // The elements of `root`'s own tree that `test` takes, in tree order, at most `max`: not a selector,
  // whose result list is made with stores a setter on Array.prototype would see
  function elementsOf(root, max, test) {
    const out = newList();
    for (let n = call(readDom.firstChild, root); n && out.length < max;) {
      if (isElement(n) && test(n)) push(out, n);
      let next = call(readDom.firstChild, n);
      for (; !next && n !== root; n = parentOf(n)) next = n === root ? null : call(prim.nextSibling, n);
      n = next;
    }
    return out;
  }

  // JSON members: ,"name":value (nothing for undefined)
  const member = (name, v) => (v === undefined ? "" : ',"' + name + '":' + stringify(v));
  const flag = (name, v) => (v ? ',"' + name + '":true' : "");
  const textMember = (name, s, max) => (s === null || s === undefined ? "" : member(name, clipped(s, max)) + flag(name + "_truncated", s.length > max));

  // elements whose content is not page text: not rendered, or a control's or player's own
  const NO_CONTENT = tableOf(["script", "style", "noscript", "template", "head", "datalist", "audio", "video", "canvas", "object", "embed",
                              "progress", "meter", "textarea", "select", "input", "iframe", "frame", "img", "br"]);
  const NO_CONTENT_SVG = tableOf(["title", "desc", "defs", "metadata", "symbol", "style", "script"]);
  const BUTTON_TYPES = tableOf(["submit", "button", "reset", "image"]);
  const INPUT_TYPES = tableOf(["text", "search", "tel", "url", "email", "password", "date", "month", "week", "time", "datetime-local", "number",
                               "range", "color", "checkbox", "radio", "file"]);
  const BUTTON_ROLES = tableOf(["button", "tab", "menuitem", "menuitemcheckbox", "menuitemradio", "option"]);
  const FIELD_ROLES = tableOf(["checkbox", "radio", "switch"]);
  const HEADINGS = { __proto__: null, h1: 1, h2: 2, h3: 3, h4: 4, h5: 5, h6: 6 };
  const DISABLEABLE = tableOf(["button", "input", "select", "textarea"]);

  const isShadow = n => n !== null && typeof n === "object" && call(prim.nodeType, n) === 11;
  const roleOf = el => { const r = words(lower(attr(el, "role") || "")); return r.length ? r[0] : ""; };
  function headingOf(el, name) {
    if (name in HEADINGS) return HEADINGS[name];
    if (roleOf(el) !== "heading") return 0;
    const level = parseInteger(attr(el, "aria-level"), 10);
    return level > 0 && level < 100 ? level : 2;
  }
  // what an element is to the reader: "link", "button", "field", "frame" or "" (none of them)
  function kindOf(el, name) {
    if (name === "iframe" || name === "frame") return "frame";
    if (name === "input") { const t = typeOf(el); return t === "hidden" ? "" : t in BUTTON_TYPES ? "button" : "field"; }
    if (name === "select" || name === "textarea") return "field";
    if (name === "button" || name === "summary") return "button";
    if ((name === "a" || name === "area") && has(el, "href")) return "link";
    const role = roleOf(el);
    if (role === "link") return "link";
    if (role in BUTTON_ROLES) return "button";
    if (role in FIELD_ROLES) return "field";
    return isEditingHost(el) ? "field" : "";
  }
  // an element made editable itself: isContentEditable's own rule, on the attribute alone
  function isEditingHost(el) {
    const v = attr(el, "contenteditable");
    return v !== null && (v === "" || lower(v) === "true" || lower(v) === "plaintext-only");
  }
  function isDisabled(el) {
    const name = tag(el);
    if (!(name in DISABLEABLE)) return attr(el, "aria-disabled") === "true";
    if (has(el, "disabled")) return true;
    // (a disabled fieldset's, but for what is in its first legend)
    for (let n = el, p = parentOf(el); isElement(p); n = p, p = parentOf(p)) {
      if (tag(p) !== "fieldset" || !has(p, "disabled")) continue;
      if (tag(n) !== "legend") return true;
      for (let c = call(readDom.firstChild, p); c !== n; c = call(prim.nextSibling, c)) if (tag(c) === "legend") return true;
    }
    return false;
  }
  // (the computed value from the C++ layer: a CSSStyleDeclaration's getter asks running animations,
  // whose code the page can reach; none of these properties is one of theirs)
  const css = (el, name) => computed(0, el, "", name);
  const isInline = display => sliceOf(display, 0, 6) === "inline" || display === "contents" || sliceOf(display, 0, 4) === "ruby";

  const slotOf = n => call(isElement(n) ? readDom.assignedSlot : readDom.assignedSlotText, n);
  // a slot's assigned nodes: its host's children that are assigned to it
  function assignedTo(slot) {
    const out = newList(), root = call(prim.getRootNode, slot);
    if (!isShadow(root)) return out;
    for (let c = call(readDom.firstChild, call(readDom.host, root)); c; c = call(prim.nextSibling, c)) {
      const type = call(prim.nodeType, c);
      if ((type === 1 || type === 3) && slotOf(c) === slot) push(out, c);
    }
    return out;
  }
  // The first of `node`'s children in the rendered tree, as a walk's position in them: the open
  // shadow root's, a slot's assigned nodes, else its own
  function enter(node) {
    const at = create(null);
    at.list = null;
    at.index = 0;
    at.parent = node;
    if (isElement(node)) {
      const root = call(readDom.shadowRoot, node);
      if (root) at.parent = root;
      else if (tag(node) === "slot") {
        const assigned = assignedTo(node);
        if (assigned.length) at.list = assigned;
      }
    }
    at.kid = at.list ? at.list[0] : call(readDom.firstChild, at.parent);
    return at;
  }
  function advance(at) {
    if (at.list) at.kid = ++at.index < at.list.length ? at.list[at.index] : null;
    else at.kid = call(prim.nextSibling, at.kid);
  }
  // whether `at` still holds: its node is in the document, at the place it had
  function holds(at) {
    if (at.kid === null) return call(nodeConnected, at.parent);
    if (!call(nodeConnected, at.kid)) return false;
    if (!at.list) return parentOf(at.kid) === at.parent;
    return slotOf(at.kid) === at.parent;
  }
  // a closed <details> shows its first summary alone
  function hiddenByDetails(parent, kid) {
    if (tag(parent) !== "details" || has(parent, "open")) return false;
    if (tag(kid) !== "summary") return true;
    for (let c = call(readDom.firstChild, parent); c !== kid; c = call(prim.nextSibling, c)) if (tag(c) === "summary") return true;
    return false;
  }

  // The text in `el`, white space collapsed, at most about `max` characters: with images' alternative
  // texts, without controls' contents. `visible`: only what is displayed (a link's or button's text;
  // a label may be hidden). `found.heading`: the first heading's level in it.
  function innerTextOf(el, max, visible, found) {
    let text = "", seen = 0;
    const stack = newList();
    const top = enter(el);
    top.shown = !visible || css(el, "visibility") === "visible";
    push(stack, top);
    while (stack.length && text.length < max * 2 && seen < 20000) {
      const at = stack[stack.length - 1], n = at.kid;
      if (n === null) { stack.length--; if (at.block) text += " "; continue; }
      advance(at);
      seen++;
      const type = call(prim.nodeType, n);
      if (type === 3 || type === 4) { if (at.shown) text += clipped(call(prim.data, n), max * 2); continue; }
      if (type !== 1) continue;
      const name = tag(n);
      let shown = true, block = false;
      if (visible) {
        if (hiddenByDetails(at.parent, n)) continue;
        const display = css(n, "display");
        if (display === "none") continue;
        shown = css(n, "visibility") === "visible";
        block = !isInline(display);
      }
      if (name === "br") text += " ";
      if (name === "img" && shown) text += " " + clipped(attr(n, "alt") || "", max) + " ";
      if (name in NO_CONTENT || (name === "" && call(prim.localName, n) in NO_CONTENT_SVG) || (n !== el && isEditingHost(n))) continue;
      if (found && !found.heading) found.heading = headingOf(n, name);
      if (block) text += " ";
      const inner = enter(n);
      inner.shown = shown;
      inner.block = block;
      push(stack, inner);
    }
    return squeeze(text);
  }

  // ---- fields ----

  const rootOf = el => call(prim.getRootNode, el);
  const byId = (root, id) => (id ? call(isShadow(root) ? readDom.shadowById : prim.getElementById, root, id) : null);
  // The labels of `root`'s tree by the id they are for, made once a call
  function labelsOf(run, root) {
    for (let i = 0; i < run.labelRoots.length; i++) if (run.labelRoots[i].root === root) return run.labelRoots[i].byFor;
    const entry = create(null), byFor = create(null), all = elementsOf(root, 1e9, n => tag(n) === "label" && has(n, "for"));
    for (let i = 0; i < all.length; i++) {
      const id = attr(all[i], "for");
      if (!(id in byFor)) byFor[id] = newList();
      push(byFor[id], all[i]);
    }
    entry.root = root;
    entry.byFor = byFor;
    push(run.labelRoots, entry);
    return byFor;
  }
  // A field's (or an unnamed link's or button's) label: aria-labelledby, aria-label, its <label>s, title
  function labelOf(run, el) {
    let text = "";
    const add = s => { if (s) text += (text ? " " : "") + s; };
    const root = rootOf(el), ids = words(attr(el, "aria-labelledby") || "");
    for (let i = 0; i < ids.length && i < 16; i++) { const n = byId(root, ids[i]); if (n) add(innerTextOf(n, READ_NAME, false, null)); }
    if (!text) add(squeeze(attr(el, "aria-label") || ""));
    if (!text) {
      const id = attr(el, "id"), byFor = id ? labelsOf(run, root) : null;
      if (byFor && id in byFor) for (let i = 0; i < byFor[id].length && i < 16; i++) add(innerTextOf(byFor[id][i], READ_NAME, false, null));
      for (let p = parentOf(el); isElement(p); p = parentOf(p)) {
        if (tag(p) !== "label") continue;
        if (!has(p, "for")) add(innerTextOf(p, READ_NAME, false, null));
        break;
      }
    }
    if (!text) add(squeeze(attr(el, "title") || ""));
    return text;
  }
  // An input's value from its value attribute, as its value getter gives it (bridge.js cleanValue). The
  // arena sanitizes it; a number that is none in HTML is read as the language around the input writes
  // numbers, then as its document's does, then as English does ("1,5" in a German page is 1.5). A range's
  // comes from the bridge: it needs exact decimals, and depends on what the value was before min, max or step changed.
  function defaultValue(run, el) {
    if (lower(attr(el, "type") || "") === "range") return run.reads.range(el);
    const v = formState(el, 1);
    if (v !== undefined) return v;
    for (let op = 2; op <= 4; op += 2) {
      const language = formState(el, op);
      // (English comes last anyway, and making a number format takes time)
      const local = language === "en" ? undefined : localNumber(el, language);
      if (local !== undefined) return local;
    }
    return localNumber(el, "en") || "";
  }
  function localNumber(el, language) {
    if (!language) return undefined;
    let sample;
    try { sample = call(call(numberFormatOf, new NumberFormatCtor(language)), undefined, 1.5); } catch (e) { return undefined; } // (not a language tag)
    return formState(el, 1, sample);
  }
  // A text control's value as its value getter gives it (bridge.js forms-input, forms-textarea)
  function controlValue(run, el, name, type) {
    if (name === "textarea") {
      const edited = run.reads.area(el);
      const v = edited === undefined ? call(prim.textContent, el) : edited;
      let out = "", from = 0;
      for (let i = call(indexOf, v, "\r"); i >= 0; i = call(indexOf, v, "\r", from)) {
        out += sliceOf(v, from, i) + "\n";
        from = call(charCodeAt, v, i + 1) === 10 ? i + 2 : i + 1;
      }
      return out + sliceOf(v, from);
    }
    if (type === "checkbox" || type === "radio") { const v = attr(el, "value"); return v === null ? "on" : v; }
    const edited = run.reads.input(el);
    return edited === undefined ? defaultValue(run, el) : edited;
  }
  // Whether a password is there, without reading it when the page or the owner put it there
  function isFilled(run, el) {
    const state = formState(el);
    return state & FORM.DIRTY ? !(state & FORM.EMPTY) : defaultValue(run, el) !== "";
  }
  // A password field: by its type, or by what the page says goes in it (a "show password" button
  // makes the same field a text input)
  function isSecret(el, type) {
    if (type === "password") return true;
    const tokens = words(lower(attr(el, "autocomplete") || ""));
    for (let i = 0; i < tokens.length; i++) if (tokens[i] === "current-password" || tokens[i] === "new-password") return true;
    return false;
  }
  // A select's options in order, each with whether it is selected, by the rules bridge.js's
  // selectedness has, from the arena's bits: nothing is remembered here, where reading
  // select.value records the option picked by default
  function optionsOf(select) {
    const out = newList();
    const walk = (parent, group, depth) => {
      for (let c = call(readDom.firstChild, parent); c; c = call(prim.nextSibling, c)) {
        if (!isElement(c)) continue;
        const name = tag(c);
        if (name === "option") {
          const o = create(null), state = formState(c);
          o.el = c;
          o.group = group;
          o.disabled = has(c, "disabled") || (group !== null && has(group, "disabled"));
          o.raw = state & FORM.SELECTED_SET ? (state & FORM.SELECTED) !== 0 : has(c, "selected");
          o.kept = (state & FORM.DEFAULT_PICK) !== 0;
          push(out, o);
        } else if (name === "optgroup") { if (group === null) walk(c, c, depth + 1); }
        else if (name !== "select" && name !== "hr" && name !== "datalist" && depth < 64) walk(c, group, depth + 1);
      }
    };
    walk(select, null, 0);
    if (has(select, "multiple")) { for (let i = 0; i < out.length; i++) out[i].selected = out[i].raw; return out; }
    let pick = -1;
    for (let i = 0; i < out.length; i++) if (out[i].raw) pick = i;
    const size = parseInteger(attr(select, "size"), 10);
    if (pick < 0 && !(size > 1) && !(formState(select) & FORM.SELECT_NONE)) {
      for (let i = 0; i < out.length && pick < 0; i++) if (out[i].kept && !out[i].disabled) pick = i;
      for (let i = 0; i < out.length && pick < 0; i++) if (!out[i].disabled) pick = i;
    }
    for (let i = 0; i < out.length; i++) out[i].selected = i === pick;
    return out;
  }
  function selectMembers(el) {
    const options = optionsOf(el), multiple = has(el, "multiple");
    let list = "", shown = 0, value = null;
    for (let i = 0; i < options.length; i++) {
      const o = options[i];
      const text = o.selected || shown === i ? innerTextOf(o.el, READ_NAME, false, null) : "";
      const v = o.selected || shown === i ? attr(o.el, "value") : null;
      if (o.selected && !multiple) value = v === null ? text : v;
      if (shown !== i || i >= READ_OPTIONS || list.length > READ_OPTION_CHARS) continue;
      const label = attr(o.el, "label");
      list += (i ? "," : "") + '{"text":' + stringify(clipped(label || text, READ_NAME)) + textMember("value", v === null ? text : v, READ_NAME) +
        (o.group ? member("group", clipped(squeeze(attr(o.group, "label") || ""), READ_NAME)) : "") +
        flag("selected", o.selected) + flag("disabled", o.disabled) + "}";
      shown++;
    }
    return flag("multiple", multiple) + (multiple ? "" : textMember("value", value === null ? "" : value, READ_VALUE)) + ',"options":[' + list + "]" +
      (shown < options.length ? member("options_omitted", options.length - shown) : "");
  }
  function fieldItem(run, el, name) {
    const role = name === "input" || name === "select" || name === "textarea" ? "" : roleOf(el);
    let type = name === "input" ? typeOf(el) : name;
    if (name === "input" && !(type in INPUT_TYPES)) type = "text";
    if (name !== "input" && name !== "select" && name !== "textarea") type = role in FIELD_ROLES ? role : "contenteditable";
    let out = '{"type":"field","field":' + stringify(type) + member("label", clipped(labelOf(run, el), READ_NAME));
    const native = role === "" && type !== "contenteditable";
    if (native) out += textMember("name", attr(el, "name"), READ_NAME);
    const placeholder = attr(el, "placeholder") || attr(el, "aria-placeholder");
    if (placeholder) out += textMember("placeholder", placeholder, READ_NAME);
    if (native && has(el, "autocomplete")) out += textMember("autocomplete", attr(el, "autocomplete"), READ_NAME);
    out += ',"required":' + (native && has(el, "required") || attr(el, "aria-required") === "true" ? "true" : "false");
    out += flag("disabled", isDisabled(el)) + flag("readonly", native && has(el, "readonly") || attr(el, "aria-readonly") === "true");
    if (name === "select") out += selectMembers(el);
    else if (native && isSecret(el, type)) out += ',"filled":' + isFilled(run, el);
    else if (type === "file") {} // (its files are not the page's to say)
    else if (type === "contenteditable") out += textMember("value", innerTextOf(el, READ_VALUE, true, null), READ_VALUE);
    else if (type === "checkbox" || type === "radio" || type === "switch") {
      const state = native ? formState(el) : 0;
      const checked = !native ? attr(el, "aria-checked") === "true" : state & FORM.CHECKED_SET ? (state & FORM.CHECKED) !== 0 : has(el, "checked");
      out += ',"checked":' + checked + (native ? textMember("value", controlValue(run, el, name, type), READ_VALUE) : "");
    } else out += textMember("value", controlValue(run, el, name, type), READ_VALUE);
    return out + refMember(run, el) + "}";
  }

  // ---- links, buttons and frames ----

  const refMember = (run, el) => { run.refs++; return ',"node_ref":"' + addRef(el, run.place) + '"'; };
  function linkItem(run, el, ctx) {
    const found = create(null);
    found.heading = ctx.heading;
    const text = innerTextOf(el, READ_NAME, true, found) || labelOf(run, el) || squeeze(attr(el, "alt") || "");
    // (as written; the driver resolves it against `base`)
    const href = attr(el, "href");
    return '{"type":"link"' + (found.heading ? member("heading", found.heading) : "") + member("text", clipped(text, READ_NAME)) +
      (href === null ? "" : textMember("href", href, READ_URL)) + refMember(run, el) + "}";
  }
  function buttonItem(run, el, name, ctx) {
    const found = create(null);
    found.heading = ctx.heading;
    let text;
    if (name === "input") {
      const type = typeOf(el), v = attr(el, type === "image" ? "alt" : "value");
      text = squeeze(v || "") || labelOf(run, el) || (type === "submit" || type === "image" ? "Submit Query" : type === "reset" ? "Reset" : "");
    } else text = innerTextOf(el, READ_NAME, true, found) || labelOf(run, el);
    return '{"type":"button"' + (found.heading ? member("heading", found.heading) : "") + member("text", clipped(text, READ_NAME)) +
      flag("disabled", isDisabled(el)) + refMember(run, el) + "}";
  }
  function frameItem(run, el) {
    const name = squeeze(attr(el, "title") || attr(el, "aria-label") || attr(el, "name") || "");
    let out = '{"type":"frame"' + (name ? member("name", clipped(name, READ_NAME)) : "");
    const id = run.reads.frame(el);
    if (id !== undefined) return out + member("frame", id) + "}";
    const inner = placeIn(run.place, el);
    if (inner) { run.refs++; return out + textMember("url", inner.reads.url(), READ_URL) + ',"frame_ref":"' + addRef(el, run.place) + '"}'; }
    const src = attr(el, "src");
    return out + (src === null ? "" : textMember("src", src, READ_URL)) + "}";
  }

  // ---- the walk ----

  const cursors = create(null), cursorOrder = newList();
  let cursorNext = 0;
  function saveCursor(run, offset) {
    const saved = create(null), stack = newList();
    for (let i = 0; i < run.stack.length; i++) push(stack, copyPosition(run.stack[i]));
    saved.stack = stack;
    saved.offset = offset;
    saved.place = run.place;
    saved.tail = run.tail;
    saved.heading = run.textHeading;
    const id = "c-" + toStr(++cursorNext);
    cursors[id] = saved;
    push(cursorOrder, id);
    if (cursorOrder.length > READ_CURSORS) {
      delete cursors[cursorOrder[0]];
      for (let i = 1; i < cursorOrder.length; i++) cursorOrder[i - 1] = cursorOrder[i];
      cursorOrder.length--;
    }
    return id;
  }
  const copyPosition = at => {
    const copy = create(null);
    copy.list = at.list; copy.index = at.index; copy.parent = at.parent; copy.kid = at.kid;
    copy.ctx = at.ctx; copy.block = at.block; copy.shown = at.shown; copy.pre = at.pre; copy.element = at.element;
    return copy;
  };

  function emit(run, json) {
    run.items += (run.count ? "," : "") + json;
    run.size += json.length + 1;
    run.count++;
  }
  // the text gathered so far as an item, at a block's edge or before another item. `cut`: the call
  // is full, so the text keeps its end as it is and run.tail holds its last character; a later call
  // that goes on in the same text marks its item "continued", to be appended to that one as it is.
  function flushText(run, cut) {
    const text = run.text, tail = run.tail;
    run.text = "";
    // (a cut before this call gathered anything leaves the earlier cut's tail)
    if (cut) { if (text) run.tail = call(charCodeAt, text, text.length - 1); }
    else run.tail = 0;
    if (!text) return;
    let end = text.length;
    if (!cut) while (end > 0 && isSpace(call(charCodeAt, text, end - 1))) end--;
    if (end === 0) return;
    emit(run, '{"type":"text"' + (run.textHeading ? member("heading", run.textHeading) : "") + member("text", sliceOf(text, 0, end)) +
      flag("continued", tail !== 0) + "}");
  }
  // Characters of a text node from `offset`, as rendered: white space collapsed unless `pre`. Returns
  // the offset it stopped at: the node's end, or where `room` characters were taken.
  function takeText(run, data, offset, pre, room) {
    let i = offset, from = -1, out = "", last = run.text ? call(charCodeAt, run.text, run.text.length - 1) : run.tail || 32;
    while (i < data.length && i - offset < room) {
      const c = call(charCodeAt, data, i);
      if (pre || !isSpace(c)) { if (from < 0) from = i; last = c; i++; continue; }
      if (from >= 0) { out += sliceOf(data, from, i); from = -1; }
      if (!isSpace(last)) { out += " "; last = 32; }
      i++;
    }
    // (a surrogate pair is not split)
    if (i < data.length && from >= 0 && i > from + 1) { const c = call(charCodeAt, data, i - 1); if (c >= 0xd800 && c <= 0xdbff) i--; }
    if (from >= 0) out += sliceOf(data, from, i);
    run.text += out;
    return i;
  }
  const isPre = el => {
    const v = css(el, "white-space-collapse");
    return v !== "" && v !== "collapse";
  };
  // Visit one node; the element to go into, or null
  function visit(run, at, n) {
    const type = call(prim.nodeType, n);
    if (type !== 1) return null;
    const name = tag(n);
    if (hiddenByDetails(at.parent, n)) return null;
    if (name === "br") { if (!at.ctx.quiet && (run.text || run.tail)) run.text += "\n"; return null; }
    const display = css(n, "display");
    if (display === "none") return null;
    const shown = css(n, "visibility") === "visible", inline = isInline(display);
    if (!inline) flushText(run);
    let ctx = at.ctx;
    const heading = headingOf(n, name), kind = shown ? kindOf(n, name) : "";
    if (kind) {
      flushText(run);
      if (kind === "link") emit(run, linkItem(run, n, ctx));
      else if (kind === "button") emit(run, buttonItem(run, n, name, ctx));
      else if (kind === "field") emit(run, fieldItem(run, n, name));
      else emit(run, frameItem(run, n));
    }
    if (name in NO_CONTENT || (name === "" && call(prim.localName, n) in NO_CONTENT_SVG)) return null;
    if (css(n, "content-visibility") === "hidden") return null;
    if (heading !== 0 && heading !== ctx.heading || (kind !== "" && !ctx.quiet)) {
      // (the text of a link, button or field is its item's: only what is in it besides is read)
      const inner = create(null);
      inner.heading = heading || ctx.heading;
      inner.quiet = ctx.quiet || kind !== "";
      ctx = inner;
    }
    const inner = enter(n);
    inner.ctx = ctx;
    inner.block = !inline;
    inner.shown = shown;
    inner.element = n;
    return inner;
  }
  // Walk on from run.stack until the end or a bound; the cursor to go on with, or null at the end
  function walk(run, offset, end) {
    const stack = run.stack;
    for (let steps = 1; stack.length; steps++) {
      const at = stack[stack.length - 1], n = at.kid;
      if (n === null) { if (at.block) flushText(run); stack.length--; continue; }
      const full = run.size + run.text.length >= run.maxChars || run.refs >= READ_REFS || (steps % 16 === 0 && wallNow() > end);
      if (full && (run.count || run.text || steps > 1)) { flushText(run, true); return saveCursor(run, offset); }
      if (call(prim.nodeType, n) === 3 || call(prim.nodeType, n) === 4) {
        if (at.shown && !at.ctx.quiet && !hiddenByDetails(at.parent, n)) {
          if ((run.text || run.tail) && run.textHeading !== at.ctx.heading) flushText(run);
          run.textHeading = at.ctx.heading;
          if (at.pre === undefined) at.pre = at.element !== null && isPre(at.element);
          const data = call(prim.data, n), room = run.maxChars - run.size - run.text.length;
          const next = takeText(run, data, offset, at.pre, room > 64 ? room : 64);
          if (next < data.length) { offset = next; continue; }
        }
        offset = 0;
        advance(at);
        continue;
      }
      const inner = visit(run, at, n);
      advance(at);
      if (inner) push(stack, inner);
    }
    flushText(run);
    return null;
  }

  // page.read. `request`: {cursor, frame_ref (strings or null), maxChars}
  function read(request) {
    const end = wallNow() + READ_MS;
    const run = create(null);
    run.items = ""; run.size = 0; run.count = 0; run.refs = 0; run.text = ""; run.textHeading = 0; run.tail = 0;
    run.labelRoots = newList();
    run.maxChars = request.maxChars;
    try {
      let offset = 0;
      if (request.cursor !== null) {
        const saved = cursors[request.cursor];
        const stale = () => errorEnvelope("stale_cursor", "admission", "the page changed where the cursor stood, or the cursor was dropped; read again from the start");
        if (saved === undefined) return stale();
        if (!isCurrent(saved.place)) return stale();
        run.stack = newList();
        for (let i = 0; i < saved.stack.length; i++) {
          if (!holds(saved.stack[i])) return stale();
          push(run.stack, copyPosition(saved.stack[i]));
        }
        run.place = saved.place;
        offset = saved.offset;
        run.tail = saved.tail;
        // (the heading the cut text had: the walk compares the next text node's against it)
        run.textHeading = saved.heading;
      } else {
        run.place = home;
        if (request.frame_ref !== null) {
          const entry = request.frame_ref in refs ? refs[request.frame_ref] : null;
          if (entry === null || !refHolds(entry))
            return errorEnvelope("stale_node", "admission", "no such frame_ref (unknown, dropped or no longer in the document)");
          run.place = placeIn(entry.place, entry.node);
          if (run.place === null) return errorEnvelope("frame_not_found", "admission", "the frame_ref is not a frame whose document is read this way");
        }
        run.stack = newList();
        const top = enter(run.place.doc);
        top.ctx = create(null);
        top.ctx.heading = 0;
        top.ctx.quiet = false;
        top.block = true;
        top.shown = true;
        top.element = null;
        push(run.stack, top);
      }
      run.reads = run.place.reads;
      const next = walk(run, offset, end);
      const titles = elementsOf(run.place.doc, 1, n => tag(n) === "title"), bases = elementsOf(run.place.doc, 1, n => tag(n) === "base" && has(n, "href"));
      return '{"s":"done","k":"value","v":{"url":' + stringify(run.reads.url()) +
        ',"base":' + (bases.length ? stringify(attr(bases[0], "href")) : "null") +
        ',"title":' + stringify(titles.length ? clipped(squeeze(call(prim.textContent, titles[0])), READ_NAME) : "") +
        ',"items":[' + run.items + '],"next_cursor":' + (next === null ? "null" : '"' + next + '"') + "}}";
    } catch (e) {
      return errorEnvelope("execution_unknown", "execution", "reading the page threw: " + formatArg(e));
    }
  }

  const api = create(null);
  api.start = start;
  api.act = act;
  api.drain = drain;
  api.clear = clear;
  api.read = read;
  // (with the count of diagnostics recorded so far: a replaced document's unread ones are disclosed)
  api.state = () => valueEnvelope(assign(pageState(), { diagnostics: diagCaptured }), { maxBytes: MAX_BYTES, maxDepth: MAX_DEPTH });
  api.poll = take;
  api.cancel = cancel;
  api.stats = stats;
  defineProperty(global, "__mrtControl", { __proto__: null, value: freeze(api), writable: false, enumerable: false, configurable: false });
})(globalThis);
