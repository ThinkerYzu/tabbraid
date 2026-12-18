// The runtime-control helper (bench/runtime_control.py): page.evaluate's in-page half.
//
// The driver injects this before the page's own scripts in every runtime process of a control-mode
// service (MRT_EVAL_BEFORE), so each document, and each child-frame runtime's document, has its own
// copy, whose tables die with that document. It defines one global, `__mrtControl`, which the
// driver's control records (bridge.js runControl) call:
//
//   start(request)       compile `request.script` (a function expression), call it once as
//                        fn(args, context) and answer with an envelope string
//   act(request)         a basic action (click, type, key, scroll, navigate; below), its first step
//   poll(id)             the envelope of a pending evaluation once it has settled, or an action's
//                        next step
//   state()              the document's URL, title and session-history position, and how many
//                        diagnostics it has recorded
//   drain(maxBytes)      page.diagnostics: hand over the console, error and rejection records made
//                        since the last drain (below)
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
  const trustEvent = mrt && mrt.events && mrt.events.trust ? mrt.events.trust : e => e;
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
  const refs = create(null);      // reference -> node; strong (see refFor)
  const refOrder = [];            // references, oldest first
  let refHead = 0, refCount = 0, refNext = 0;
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
    for (let i = refHead; i < refOrder.length; i++) {
      const r = refOrder[i];
      if (r !== undefined && refs[r] === node) return r;
    }
    const ref = "n-" + toStr(++refNext);
    refs[ref] = node;
    refOrder[refOrder.length] = ref;
    refCount++;
    while (refCount > MAX_REFS) {
      const old = refOrder[refHead];
      refOrder[refHead++] = undefined;
      if (old !== undefined && old in refs) { delete refs[old]; refCount--; counts.refsEvicted++; }
    }
    if (refHead > 4096) { apply(splice, refOrder, [0, refHead]); refHead = 0; }
    return ref;
  }

  // The node of `ref`; a dropped, unknown or disconnected one throws a stale_node error.
  function nodeFor(ref) {
    const node = typeof ref === "string" ? refs[ref] : undefined;
    if (node === undefined) throw makeError("stale_node", "no such node reference (unknown, dropped or of another document)");
    if (!apply(nodeConnected, node, [])) throw makeError("stale_node", "the referenced node is not in the document");
    return node;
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
    defineProperty(context, "node", { __proto__: null, value: ref => nodeFor(ref), enumerable: true });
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

  const W = global;
  const findMember = (obj, name, kind) => {
    for (let p = obj; p; p = getPrototype(p)) {
      const d = getDescriptor(p, name);
      if (d) return d[kind];
    }
    return undefined;
  };
  const protoOf = name => (typeof W[name] === "function" ? W[name].prototype : null);
  const NodeProto = protoOf("Node"), ElementProto = protoOf("Element"), HTMLElementProto = protoOf("HTMLElement");
  const DocumentProto = protoOf("Document"), InputProto = protoOf("HTMLInputElement"), TextAreaProto = protoOf("HTMLTextAreaElement");
  const prim = {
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
    data: findMember(protoOf("CharacterData"), "data", "get"),
    setData: findMember(protoOf("CharacterData"), "data", "set"),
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
    focus: findMember(ElementProto, "focus", "value") || findMember(HTMLElementProto, "focus", "value"),
    blur: findMember(ElementProto, "blur", "value") || findMember(HTMLElementProto, "blur", "value"),
    isContentEditable: findMember(HTMLElementProto, "isContentEditable", "get"),
    dispatch: findMember(protoOf("EventTarget"), "dispatchEvent", "value"),
    addListener: findMember(protoOf("EventTarget"), "addEventListener", "value"),
    removeListener: findMember(protoOf("EventTarget"), "removeEventListener", "value"),
    inputValue: findMember(InputProto, "value", "get"), setInputValue: findMember(InputProto, "value", "set"),
    areaValue: findMember(TextAreaProto, "value", "get"), setAreaValue: findMember(TextAreaProto, "value", "set"),
    inputType: findMember(InputProto, "type", "get"),
    checked: findMember(InputProto, "checked", "get"),
    selStart: findMember(InputProto, "selectionStart", "get"), selEnd: findMember(InputProto, "selectionEnd", "get"),
    setRange: findMember(InputProto, "setSelectionRange", "value"),
    areaSelStart: findMember(TextAreaProto, "selectionStart", "get"), areaSelEnd: findMember(TextAreaProto, "selectionEnd", "get"),
    areaSetRange: findMember(TextAreaProto, "setSelectionRange", "value"),
    selAnchor: findMember(protoOf("Selection"), "anchorNode", "get"), selAnchorOffset: findMember(protoOf("Selection"), "anchorOffset", "get"),
    selFocus: findMember(protoOf("Selection"), "focusNode", "get"), selFocusOffset: findMember(protoOf("Selection"), "focusOffset", "get"),
    selCollapse: findMember(protoOf("Selection"), "collapse", "value"),
    historyGo: findMember(protoOf("History"), "go", "value"),
    setTimeout: W.setTimeout,
    getComputedStyle: W.getComputedStyle,
    windowScrollTo: W.scrollTo,
    scrollX: findMember(W, "scrollX", "get"), scrollY: findMember(W, "scrollY", "get"),
  };
  const ownHistory = W.history, ownLocation = W.location;
  const locationAssign = ownLocation && findMember(ownLocation, "assign", "value");
  const locationReload = ownLocation && findMember(ownLocation, "reload", "value");
  const locationHref = ownLocation && findMember(ownLocation, "href", "get");
  const controlDefault = mrt && mrt.controlDefault, historyPosition = mrt && mrt.historyPosition;
  const EventCtors = { Event: W.Event, MouseEvent: W.MouseEvent, PointerEvent: W.PointerEvent || W.MouseEvent,
                       KeyboardEvent: W.KeyboardEvent, InputEvent: W.InputEvent || W.Event, FocusEvent: W.FocusEvent };
  const XHTML = "http://www.w3.org/1999/xhtml";
  const MAX_TEXT = 1024, MAX_LOG = 256;
  const call = (fn, self, ...args) => apply(fn, self, args);
  const toLower = String.prototype.toLowerCase, toUpper = String.prototype.toUpperCase, indexOf = String.prototype.indexOf;
  const lastIndexOf = String.prototype.lastIndexOf, regexpTest = RegExp.prototype.test;
  const lower = s => apply(toLower, s, []);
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
  // (an element named for a result: tag, id and the caller's reference, never its content)
  function nodeName(n) {
    if (!isElement(n)) return n === ownDocument ? "#document" : n ? "#node" : null;
    const id = attr(n, "id");
    return call(prim.localName, n) + (id ? "#" + id : "");
  }
  const activeElement = () => call(prim.activeElement, ownDocument);
  const TEXT_TYPES = { "": 1, text: 1, search: 1, url: 1, tel: 1, email: 1, password: 1, number: 1 };
  const isTextInput = el => tag(el) === "input" && hasOwn(TEXT_TYPES, typeOf(el));
  const isTextControl = el => isTextInput(el) || tag(el) === "textarea";
  const editingHost = el => {
    if (!isElement(el) || !prim.isContentEditable || !call(prim.isContentEditable, el)) return null;
    let host = el;
    for (let p = parentOf(host); isElement(p) && call(prim.isContentEditable, p); p = parentOf(p)) host = p;
    return host;
  };
  const disabled = el => {
    if (!isElement(el)) return false;
    if (inList(["button", "input", "select", "textarea", "optgroup", "option", "fieldset"], tag(el)) && has(el, "disabled")) return true;
    const set = parentOf(el) && isElement(parentOf(el)) ? call(prim.closest, parentOf(el), "fieldset[disabled]") : null;
    if (!set || !inList(["button", "input", "select", "textarea"], tag(el))) return false;
    const legend = call(prim.qsaElement, set, ":scope > legend")[0];
    return !(legend && call(prim.contains, legend, el));
  };

  // ---- targets ----

  // The one element `target` names: {selector} (in this document; not into frames or shadow trees)
  // or {node_ref} (a reference context.ref gave).
  function resolveTarget(target) {
    if (target === null || typeof target !== "object") throw makeError("invalid_request", "target must be {selector} or {node_ref}");
    const hasSel = typeof target.selector === "string", hasRef = typeof target.node_ref === "string";
    if (hasSel === hasRef) throw makeError("invalid_request", "target needs exactly one of selector and node_ref");
    if (hasRef) {
      const node = nodeFor(target.node_ref);
      if (!isElement(node)) throw makeError("invalid_request", "the referenced node is not an element");
      return node;
    }
    let list;
    try { list = call(prim.qsa, ownDocument, target.selector); }
    catch (e) { throw makeError("invalid_request", "the selector is not valid: " + describe(e)); }
    if (list.length === 0) throw makeError("target_not_found", "no element matches the selector");
    if (list.length > 1) throw makeError("ambiguous_target", list.length + " elements match the selector; it must match one");
    return list[0];
  }
  // (a getter, or a value the driver's resize sets)
  const windowNumber = name => { const d = getDescriptor(W, name); return d ? (d.get ? call(d.get, W) : d.value) : 0; };
  const viewport = () => ({ width: windowNumber("innerWidth"), height: windowNumber("innerHeight") });
  // The target's box, visible and in the viewport (scrolled there if not, as Firefox's WebDriver
  // does), and the point at its centre
  function pointOf(el) {
    let r = call(prim.rect, el);
    const style = prim.getComputedStyle ? call(prim.getComputedStyle, W, el) : null;
    if (!(r.width > 0 && r.height > 0) || (style && (style.visibility !== "visible" || style.display === "none")))
      throw makeError("target_not_visible", nodeName(el) + " is not rendered or not visible");
    const v = viewport();
    const inside = r => r.left + r.width / 2 >= 0 && r.top + r.height / 2 >= 0 && r.left + r.width / 2 < v.width && r.top + r.height / 2 < v.height;
    if (!inside(r)) {
      call(prim.scrollIntoView, el, { block: "center", inline: "center", behavior: "instant" });
      r = call(prim.rect, el);
      if (!inside(r)) throw makeError("target_not_visible", nodeName(el) + "'s centre cannot be scrolled into the viewport");
    }
    return { x: r.left + r.width / 2, y: r.top + r.height / 2 };
  }
  // what is at the point: the target or a node inside it, else the target is covered
  function hitAt(el, p) {
    if (!prim.elementFromPoint) return el;
    const hit = call(prim.elementFromPoint, ownDocument, p.x, p.y);
    if (hit === el || (hit && call(prim.contains, el, hit))) return hit;
    throw makeError("target_obscured", nodeName(el) + " is covered at its centre by " + (nodeName(hit) || "nothing"));
  }

  // ---- events ----

  // Dispatch a trusted `type` event of interface `iface` at `target`, with `fields` as its own
  // values (as fireInput sets the browser's); logged. Returns whether it was cancelled.
  function fire(run, target, iface, type, init, fields) {
    const C = EventCtors[iface] || EventCtors.Event;
    const e = new C(type, init);
    if (fields) {
      const keys = ownKeys(fields);
      for (let i = 0; i < keys.length; i++) defineProperty(e, keys[i], { __proto__: null, value: fields[keys[i]], writable: true, enumerable: true, configurable: true });
    }
    // (isTrusted is the event's own unforgeable accessor: the runtime marks it, just before the
    // dispatch, as it does its own events)
    const cancelled = !call(prim.dispatch, target, trustEvent(e));
    if (run.log.length < MAX_LOG) run.log[run.log.length] = { type, target: nodeName(target), cancelled };
    else run.logDropped++;
    run.dispatched = true;
    run.lastEvent = e;
    return cancelled;
  }
  const modifierFields = m => ({ ctrlKey: !!m.ctrl, shiftKey: !!m.shift, altKey: !!m.alt, metaKey: !!m.meta });
  function mouse(run, target, type, p, extra) {
    const pointer = sliceOf(type, 0, 7) === "pointer";
    const bubbles = !test(/(enter|leave)$/, type);
    const fields = assign(modifierFields(run.modifiers), {
      clientX: p.x, clientY: p.y, screenX: p.x, screenY: p.y, x: p.x, y: p.y,
      pageX: p.x + call(prim.scrollX, W), pageY: p.y + call(prim.scrollY, W),
      button: run.button, buttons: 0, detail: 0, view: W,
    }, extra || {});
    if (pointer) assign(fields, { pointerId: 1, pointerType: "mouse", isPrimary: true, width: 1, height: 1, pressure: fields.buttons ? 0.5 : 0 });
    return fire(run, target, pointer ? "PointerEvent" : "MouseEvent", type, { bubbles, cancelable: bubbles, composed: true, view: W }, fields);
  }

  // ---- pointer: hover, press, release, click ----

  let hovered = null;   // the element the last action's pointer was over, in this document
  const ancestry = el => { const out = []; for (let n = el; isElement(n); n = parentOf(n)) out[out.length] = n; return out; };
  function moveTo(run, el, p) {
    if (hovered !== el) {
      const from = hovered && call(prim.contains, ownDocument, hovered) ? hovered : null;
      const fromChain = from ? ancestry(from) : [], toChain = ancestry(el);
      const inTo = n => inList(toChain, n), inFrom = n => inList(fromChain, n);
      if (from) {
        mouse(run, from, "pointerout", p, { relatedTarget: el });
        for (let i = 0; i < fromChain.length; i++) if (!inTo(fromChain[i])) mouse(run, fromChain[i], "pointerleave", p, { relatedTarget: el });
        mouse(run, from, "mouseout", p, { relatedTarget: el });
        for (let i = 0; i < fromChain.length; i++) if (!inTo(fromChain[i])) mouse(run, fromChain[i], "mouseleave", p, { relatedTarget: el });
      }
      mouse(run, el, "pointerover", p, { relatedTarget: from });
      for (let i = toChain.length - 1; i >= 0; i--) if (!inFrom(toChain[i])) mouse(run, toChain[i], "pointerenter", p, { relatedTarget: from });
      mouse(run, el, "mouseover", p, { relatedTarget: from });
      for (let i = toChain.length - 1; i >= 0; i--) if (!inFrom(toChain[i])) mouse(run, toChain[i], "mouseenter", p, { relatedTarget: from });
      hovered = el;
    }
    mouse(run, el, "pointermove", p);
    mouse(run, el, "mousemove", p);
  }
  // nsFocusManager on mousedown: the nearest focusable element from the target up takes the focus;
  // with none, the focused element loses it
  function focusFrom(el) {
    for (let n = el; isElement(n); n = parentOf(n)) {
      call(prim.focus, n, { preventScroll: true });
      if (activeElement() === n) return n;
    }
    const old = activeElement();
    if (old && old !== call(prim.body, ownDocument)) call(prim.blur, old);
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
    const sel = call(prim.getSelection, ownDocument);
    const last = lastText(host);
    if (last) call(prim.selCollapse, sel, last, call(prim.data, last).length);
    else call(prim.selCollapse, sel, host, call(prim.childNodes, host).length);
  }
  const lastText = n => {
    const kids = call(prim.childNodes, n);
    for (let i = kids.length - 1; i >= 0; i--) {
      const k = kids[i];
      if (call(prim.nodeType, k) === 3) return k;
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
    if (controlDefault) call(controlDefault, mrt, el, run.lastEvent);
  }
  const BUTTONS = { left: 0, middle: 1, right: 2 };
  function clickAction(run, params) {
    const el = resolveTarget(params.target);
    if (disabled(el)) throw makeError("target_disabled", nodeName(el) + " is disabled");
    if (tag(el) === "select" || (tag(el) === "input" && inList(["file", "color", "date", "time", "datetime-local", "month", "week"], typeOf(el))))
      throw makeError("unsupported_target", nodeName(el) + " opens a browser picker, which actions do not drive; set it with page.evaluate");
    const button = params.button === undefined ? "left" : params.button;
    if (!hasOwn(BUTTONS, button)) throw makeError("invalid_request", "button must be left, middle or right");
    run.button = BUTTONS[button];
    const p = pointOf(el);
    const hit = hitAt(el, p);
    const bit = [1, 4, 2][run.button];
    run.target = hit;
    // press: one task (pointerdown, mousedown and the focus they move)
    moveTo(run, hit, p);
    const downCancelled = mouse(run, hit, "pointerdown", p, { buttons: bit, detail: 1 });
    // (a cancelled pointerdown suppresses the compatibility mouse events)
    const mouseDownCancelled = downCancelled ? true : mouse(run, hit, "mousedown", p, { buttons: bit, detail: 1 });
    if (!mouseDownCancelled) {
      const was = activeElement();
      const focused = focusFrom(hit);
      if (focused && focused !== was && (isTextControl(focused) || editingHost(focused))) caretToEnd(focused);
    }
    // release, in the next task
    return () => {
      if (!call(prim.contains, ownDocument, hit)) throw makeError("stale_node", "the target left the document between press and release");
      mouse(run, hit, "pointerup", p, { detail: 1 });
      if (!downCancelled) mouse(run, hit, "mouseup", p, { detail: 1 });
      if (run.button === 0) activateClick(run, hit, () => mouse(run, hit, "click", p, { detail: 1 }));
      else {
        mouse(run, hit, "auxclick", p, { detail: 1 });
        if (run.button === 2) mouse(run, hit, "contextmenu", p, { detail: 1 });
      }
      return null;
    };
  }

  // ---- keys and editing ----

  const textValue = el => call(tag(el) === "textarea" ? prim.areaValue : prim.inputValue, el);
  const setTextValue = (el, v) => call(tag(el) === "textarea" ? prim.setAreaValue : prim.setInputValue, el, v);
  const textSelection = el => tag(el) === "textarea" ? [call(prim.areaSelStart, el), call(prim.areaSelEnd, el)] : [call(prim.selStart, el), call(prim.selEnd, el)];
  const setTextSelection = (el, s, e) => call(tag(el) === "textarea" ? prim.areaSetRange : prim.setRange, el, s, e);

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
    const sel = call(prim.getSelection, ownDocument);
    const a = call(prim.selAnchor, sel), ao = call(prim.selAnchorOffset, sel), f = call(prim.selFocus, sel), fo = call(prim.selFocusOffset, sel);
    if (!a || !call(prim.contains, host, a)) throw makeError("unsupported_edit", "the selection is not inside the editing host");
    if (a !== f) throw makeError("unsupported_edit", "the selection spans nodes; only a caret or a selection in one text node is edited");
    const isText = call(prim.nodeType, a) === 3;
    const start = ao < fo ? ao : fo, end = ao < fo ? fo : ao;
    if (!isText) {
      if (start !== end || edit.inputType !== "insertText" && edit.inputType !== "insertLineBreak")
        throw makeError("unsupported_edit", "the caret is not in a text node");
      return withRange(() => {
        const node = edit.inputType === "insertText" ? call(prim.createTextNode, ownDocument, edit.data) : call(prim.createElement, ownDocument, "br");
        call(prim.insertBefore, a, node, call(prim.childNodes, a)[start] || null);
        if (edit.inputType === "insertText") call(prim.selCollapse, sel, node, edit.data.length);
        else call(prim.selCollapse, sel, a, start + 1);
      }, a, start, start);
    }
    const data = call(prim.data, a);
    let from = start, to = end;
    if (start === end && edit.inputType === "deleteContentBackward") { if (start === 0) throw makeError("unsupported_edit", "deleting across nodes is not in the basic subset"); from = start - 1; }
    if (start === end && edit.inputType === "deleteContentForward") { if (end >= data.length) throw makeError("unsupported_edit", "deleting across nodes is not in the basic subset"); to = end + 1; }
    return withRange(() => {
      const text = edit.inputType === "insertText" ? edit.data : "";
      call(prim.setData, a, sliceOf(data, 0, from) + text + sliceOf(data, to));
      if (edit.inputType === "insertLineBreak") {
        // (Text.splitText: the rest of the text in a new node after it)
        const whole = call(prim.data, a);
        const rest = call(prim.createTextNode, ownDocument, sliceOf(whole, from));
        call(prim.setData, a, sliceOf(whole, 0, from));
        call(prim.insertBefore, parentOf(a), rest, call(prim.nextSibling, a));
        const br = call(prim.createElement, ownDocument, "br");
        call(prim.insertBefore, parentOf(a), br, rest);
        call(prim.selCollapse, sel, rest, 0);
      } else call(prim.selCollapse, sel, a, from + text.length);
    }, a, from, to);
  }
  // (the edit's target range in `node`, from..to: its beforeinput's getTargetRanges, B423)
  function withRange(doEdit, node, from, to) {
    doEdit.range = { __proto__: null, node, from, to };
    return doEdit;
  }
  let StaticRangeCtor = null;
  const staticRange = r => {
    StaticRangeCtor = StaticRangeCtor || (mrt && mrt.nativeInterface ? call(mrt.nativeInterface, mrt, "StaticRange") : W.StaticRange);
    return new StaticRangeCtor({ startContainer: r.node, startOffset: r.from, endContainer: r.node, endOffset: r.to });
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
                                                    location: 0, repeat: false, isComposing: false, view: W });
    const init = { bubbles: true, cancelable: true, composed: true, view: W };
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
        if (isTextInput(el) && controlDefault) call(controlDefault, mrt, el, run.lastEvent);
        else if (tag(el) === "button" || (tag(el) === "a" && has(el, "href")) || (tag(el) === "input" && inList(["submit", "button", "reset", "image"], typeOf(el))))
          activateClick(run, el, () => fire(run, el, "MouseEvent", "click", init, assign(modifierFields(m), { button: 0, detail: 0 })));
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
          if (!fire(run, el, "InputEvent", "beforeinput", { bubbles: true, cancelable: true, composed: true, view: W, targetRanges }, fields)) {
            if (typeof doEdit === "function") doEdit();
            else { setTextValue(el, doEdit.value); setTextSelection(el, doEdit.caret, doEdit.caret); }
            run.edits++;
            fire(run, el, "InputEvent", "input", { bubbles: true, cancelable: false, composed: true, view: W }, fields);
          }
        }
      }
    }
    fire(run, el, "KeyboardEvent", "keyup", init, base);
    if (info.key === " " && !chord && !cancelled && (tag(el) === "button" || (tag(el) === "input" && inList(["checkbox", "radio", "submit", "button", "reset"], typeOf(el)))))
      activateClick(run, el, () => fire(run, el, "MouseEvent", "click", init, assign(modifierFields(m), { button: 0, detail: 0 })));
  }
  // The element keys go to: `target` focused first (its caret at the end when the action moved
  // the focus to it), else the focused element, else the body
  function keyTarget(run, params, needEditable) {
    if (params.target === undefined || params.target === null) {
      const el = activeElement() || call(prim.body, ownDocument);
      if (!el) throw makeError("target_not_found", "nothing is focused and the document has no body");
      if (needEditable && !isTextControl(el) && !editingHost(el)) throw makeError("target_not_editable", nodeName(el) + " is not a text control or editing host");
      return el;
    }
    const el = resolveTarget(params.target);
    if (disabled(el)) throw makeError("target_disabled", nodeName(el) + " is disabled");
    if (needEditable) {
      if (tag(el) === "input" && !isTextInput(el)) throw makeError("unsupported_target", nodeName(el) + " is an input of type " + typeOf(el) + ", which typing does not edit");
      if (!isTextControl(el) && !editingHost(el)) throw makeError("target_not_editable", nodeName(el) + " is not a text control or editing host");
      if (isTextControl(el) && has(el, "readonly")) throw makeError("target_not_editable", nodeName(el) + " is read-only");
    }
    if (activeElement() !== el && !(editingHost(el) && activeElement() === editingHost(el))) {
      pointOf(el);
      call(prim.focus, editingHost(el) || el, { preventScroll: true });
      const now = activeElement();
      if (now !== el && now !== editingHost(el)) throw makeError("target_not_focusable", nodeName(el) + " cannot take the focus");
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
      if (activeElement() !== el && activeElement() !== editingHost(el)) throw makeError("focus_lost", "the target lost the focus after " + i + " of " + keys.length + " keys");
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
      const before = [call(prim.scrollX, W), call(prim.scrollY, W)];
      const x = to ? to[0] : before[0] + by[0], y = to ? to[1] : before[1] + by[1];
      call(prim.windowScrollTo, W, { left: x, top: y, behavior: "instant" });
      run.dispatched = true;
      run.scroll = { element: null, before, after: [call(prim.scrollX, W), call(prim.scrollY, W)] };
      return null;
    }
    const el = resolveTarget(params.target);
    run.target = el;
    const style = prim.getComputedStyle ? call(prim.getComputedStyle, W, el) : null;
    const scrollable = style && test(/(auto|scroll|hidden)/, style.overflowX + " " + style.overflowY) &&
      (call(prim.scrollHeight, el) > call(prim.clientHeight, el) || call(prim.scrollWidth, el) > call(prim.clientWidth, el));
    if (!scrollable) throw makeError("target_not_scrollable", nodeName(el) + " is not a scroll container with anything to scroll");
    const before = [call(prim.scrollLeft, el), call(prim.scrollTop, el)];
    call(prim.elementScrollTo, el, { left: to ? to[0] : before[0] + by[0], top: to ? to[1] : before[1] + by[1], behavior: "instant" });
    run.dispatched = true;
    run.scroll = { element: nodeName(el), before, after: [call(prim.scrollLeft, el), call(prim.scrollTop, el)] };
    return null;
  }

  // ---- navigation ----

  const position = () => (historyPosition ? call(historyPosition, mrt) : null);
  function navigateAction(run, params) {
    if (!position()) throw makeError("invalid_request", "only the page's own document (frame main) navigates");
    const before = locationHref ? call(locationHref, ownLocation) : null;
    const pos = position();
    run.navigation = { action: params.action, from: before };
    if (params.action === "goto") {
      call(locationAssign, ownLocation, params.url);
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
      const t = call(prim.textContent, editingHost(el));
      out.text = t.length > 4096 ? sliceOf(t, 0, 4096) : t;
    } else if (tag(el) === "input" && (typeOf(el) === "checkbox" || typeOf(el) === "radio")) out.checked = call(prim.checked, el);
    return out;
  }
  function actionResult(run) {
    const out = { action: run.action, events: run.log, input: { source: "mcp", trusted_events: true, user_activation: false } };
    if (run.logDropped) out.events_dropped = run.logDropped;
    if (run.target) out.target = describeFocus(run.target);
    const active = activeElement();
    out.focused = active ? describeFocus(active) : null;
    if (run.action === "type") out.typed = run.typed;
    if (run.action === "type" || run.action === "key") out.edits = run.edits;
    if (run.defaultAction) out.default_action = run.defaultAction;
    if (run.scroll) out.scroll = run.scroll;
    if (run.navigation) out.navigation = run.navigation;
    const pos = position();
    if (pos && pos.pending) out.navigation_pending = pos.pending;
    if (run.stopped) out.stopped = run.stopped;
    out.page = pageState();
    return out;
  }
  const ACTIONS = { click: clickAction, type: typeAction, key: keyAction, scroll: scrollAction, navigate: navigateAction };
  // Run one step of `entry`'s action; settles it when the action ends or fails
  function step(id, entry, fn) {
    const run = entry.run;
    let next;
    try {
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
                           modifiers: { ctrl: false, shift: false, alt: false, meta: false }, target: null } };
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

  const api = create(null);
  api.start = start;
  api.act = act;
  api.drain = drain;
  // (with the count of diagnostics recorded so far: a replaced document's unread ones are disclosed)
  api.state = () => valueEnvelope(assign(pageState(), { diagnostics: diagCaptured }), { maxBytes: MAX_BYTES, maxDepth: MAX_DEPTH });
  api.poll = take;
  api.cancel = cancel;
  api.stats = stats;
  defineProperty(global, "__mrtControl", { __proto__: null, value: freeze(api), writable: false, enumerable: false, configurable: false });
})(globalThis);
