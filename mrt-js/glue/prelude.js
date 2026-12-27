// The part of the DOM bindings written in JS, run once before the page's scripts: events, timers,
// `element.style`, `classList` and a few helpers. Firefox implements these in C++ (EventTarget and
// EventListenerManager, nsGlobalWindowInner's timeouts, nsDOMCSSAttributeDeclaration); here they hold
// JS values (listeners, callbacks), so keeping them in JS needs no native roots. What they allocate
// is part of the page's JS heap. See DESIGN "Stage 3: JS".
"use strict";
(function (global) {
  // The interface objects this file uses that the C++ layer's made, as they were when it loaded: a page may
  // delete or replace the window's properties (dom/interface-objects.html deletes them all), and
  // Firefox's DOM, in C++, still works (undefined in a worker, which has none of them).
  const { EventTarget, Node, Document, DocumentFragment, ProcessingInstruction, DocumentType, Element, CharacterData, Text, Comment } = global;
  // The built-ins' static functions as the window had them when this file loaded (GAPS B259). Code
  // that runs after the page's scripts calls these, not a replacement the page put in Array.isArray
  // or Object.assign: Firefox's DOM, in C++, never sees such replacements. New code here uses these
  // names too. Still the page's: prototype methods (a.map, s.split), iteration and the global
  // constructors themselves (GAPS B261).
  const objectAssign = Object.assign, objectCreate = Object.create, objectDefineProperty = Object.defineProperty,
    objectEntries = Object.entries,
    objectGetOwnPropertyDescriptor = Object.getOwnPropertyDescriptor, objectGetOwnPropertyNames = Object.getOwnPropertyNames,
    objectGetOwnPropertyDescriptors = Object.getOwnPropertyDescriptors, objectIs = Object.is,
    objectGetPrototypeOf = Object.getPrototypeOf, objectSetPrototypeOf = Object.setPrototypeOf;
  const arrayFrom = Array.from.bind(Array), arrayIsArray = Array.isArray;
  const numberIsNaN = Number.isNaN, numberIsFinite = Number.isFinite, numberIsInteger = Number.isInteger;
  const stringFromCharCode = String.fromCharCode;
  const promiseReject = Promise.reject.bind(Promise), promiseResolve = Promise.resolve.bind(Promise);
  const promiseThen = Promise.prototype.then;
  const reflectApply = Reflect.apply, reflectConstruct = Reflect.construct, reflectDefineProperty = Reflect.defineProperty,
    reflectDeleteProperty = Reflect.deleteProperty, reflectGet = Reflect.get,
    reflectGetOwnPropertyDescriptor = Reflect.getOwnPropertyDescriptor, reflectHas = Reflect.has,
    reflectOwnKeys = Reflect.ownKeys, reflectSet = Reflect.set;
  const jsonParse = JSON.parse;
  const mathAbs = Math.abs, mathCos = Math.cos, mathFloor = Math.floor, mathFround = Math.fround,
    mathMax = Math.max, mathMin = Math.min, mathRound = Math.round, mathSin = Math.sin;
  // Object.defineProperty with a copy of the descriptor's own fields in a null-prototype object, so
  // a descriptor made after the page's scripts does not inherit a get, set or value the page put on
  // Object.prototype (GAPS B256, B259; bridge.js has the same function).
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
  const define = (obj, name, value) =>
    defineOwn(obj, name, { value, writable: true, configurable: true, enumerable: false });

  // What every window of the runtime shares (DESIGN, "Same-origin frames: the build plan", S3): the
  // state Gecko keeps on a node rather than in a window (listeners, an element's style declaration
  // and token lists, a script's started flag) and the event loop (the clock and the timers). The
  // page's window makes it; a frame's window gets it as __mrtShared (the C++ layer's CreateFrameWindow),
  // which is taken here and is not one of the window's names (Firefox has none of the kind; GAPS B345).
  const isFrameWindow = global.__mrtShared !== undefined;
  const shared = isFrameWindow ? global.__mrtShared : {};
  delete global.__mrtShared;
  // A dedicated worker's global (DESIGN, "Workers: the build plan"): the C++ layer's worker scope
  // defines __mrtWorkerScope. What is [Exposed=Window] only is not defined there; the statements that
  // define it are guarded by `if (!isWorker)`.
  const isWorker = typeof __mrtWorkerScope === "object";
  // This file's pieces (lib.rs's split_pieces, as bridge.js's; task c395e): code that a window runs
  // only when it first needs it, compiled once for all windows and made per window by
  // loadPiece(name), whose call the build puts in the piece's place. (bridge.js takes __mrtPiece
  // off the global.)
  const loadPiece = global.__mrtPiece;
  const share = (name, make) => (Object.prototype.hasOwnProperty.call(shared, name) ? shared[name] : (shared[name] = make()));

  // ---- receiver checks (Web IDL #dfn-create-operation-function and #dfn-attribute-getter, GAPS B147) ----
  //
  // A member Firefox writes in C++ first checks that `this` implements its interface, by the object's
  // C++ class, so Object.create(prototype) or {} fails with a TypeError and a changed [[Prototype]]
  // does not matter. Here the members written in JS get that check from guardInterface (below), which
  // wraps each one; the C++ layer's own members check in C++ (ThisNode). What an object implements:
  //   - a node, a window, a worker's global or a new EventTarget(): the C++ layer knows
  //     (__mrtImplements, its reflector's interface and the ones above it);
  //   - an event: the C++ layer knows (native_events.h: its interface and the ones above it, and an
  //     interface the JS added, addInterface);
  //   - an object the JS layer makes (a URL, an XMLHttpRequest, an Attr ...): `brands` holds the
  //     prototype it had when its constructor or factory registered it with brand(), whose chain names
  //     its interfaces (`interfaceOfPrototype`: each guarded interface's prototype, by name, so a
  //     frame's members accept the page's objects, as in Firefox). A class's root constructor
  //     registers `this`, which then has new.target's prototype, so subclasses (the runtime's or a
  //     page's) need nothing more. Both tables are shared by all windows.
  const brands = share("brands", () => new WeakMap());
  const interfaceOfPrototype = share("interfaceOfPrototype", () => new WeakMap());
  const nativeImplements = global.__mrtImplements;
  // (not one of the window's names: Firefox has none of the kind)
  delete global.__mrtImplements;
  // The C++ layer's AbortSignal and AbortController (native_abort.h, task c925a): what the JS that
  // uses signals (addEventListener's signal option here, bridge.js's scheduler and Web Locks) calls.
  const abortNative = global.__mrtAbort;
  delete global.__mrtAbort;
  // The C++ layer's events (native_events.h, task c925a): what the JS that reads or makes events
  // calls (dispatch here, bridge.js's createEvent, the runtime's own events, IndexedDB).
  const eventsNative = global.__mrtEvents;
  delete global.__mrtEvents;
  // ---- realms (Web IDL #internally-create-a-new-object-implementing-the-interface, GAPS B286) ----
  //
  // Each window (and worker) has a realm record, shared by all windows and keyed by the realm's own
  // Object.prototype, which __mrtRealmOf gives for any object: its interface prototypes by name (put
  // there by guardInterface) and the members forwardToReceiverRealm (below) wrapped, by
  // "Interface.key", and its lazy globals' makers by name. `realmCount` is how many windows have one: while it is 1, nothing is forwarded
  // and no native is called.
  const realmOfNative = global.__mrtRealmOf;
  delete global.__mrtRealmOf;
  const realms = share("realms", () => new WeakMap());
  const realmCount = share("realmCount", () => ({ n: 0 }));
  const ownRealm = { prototypes: objectCreate(null), members: objectCreate(null), lazy: objectCreate(null) };
  realms.set(Object.prototype, ownRealm);
  realmCount.n++;
  // the realm record of `o`'s realm, or null for this window's (or an object of no known realm)
  const realmOf = o => {
    if (realmCount.n === 1) return null;
    const p = realmOfNative(o);
    return p === null ? null : realms.get(p) ?? null;
  };
  // The member `id` ("Interface.key") of the realm of `o`, this window's own when `o` is of this
  // window or of no known realm; with `f`, sets this window's own instead (a member bridge.js keeps
  // for the other windows, not one the page can replace: window.focus's "Element.focus")
  const realmMember = (o, id, f) => {
    if (f !== undefined) { ownRealm.members[id] = f; return f; }
    const r = realmOf(o);
    return (r !== null ? r.members[id] : undefined) ?? ownRealm.members[id];
  };
  // Registers `o` (see "receiver checks" below) and, when `C` is given, applies Web IDL's prototype
  // fallback: `o` is new, made by the constructor of class `C`. When NewTarget's "prototype" was not
  // an object, the engine gave `o` NewTarget's realm's Object.prototype (ECMAScript's
  // GetPrototypeFromConstructor); Web IDL wants that realm's prototype of the interface instead, as
  // Firefox's bindings give. A runtime class that extends another and calls brand(this, C) after
  // super() replaces its parent's choice; one that does not is left with its nearest ancestor's.
  // (A NewTarget whose "prototype" is a realm's Object.prototype itself is taken for the fallback too.)
  const fallbackRealms = share("fallbackRealms", () => new WeakMap());
  const brand = (o, C) => {
    if (C !== undefined) {
      const p = objectGetPrototypeOf(o);
      const r = fallbackRealms.get(o) ?? realms.get(p);
      if (r !== undefined && (p === null || interfaceOfPrototype.get(p) !== interfaceOfPrototype.get(C.prototype))) {
        const iface = interfaceOfPrototype.get(C.prototype);
        // (a lazy global of that realm not made yet is made now)
        if (iface !== undefined && r.prototypes[iface] === undefined && r.lazy[iface] !== undefined) r.lazy[iface]();
        const proto = iface !== undefined ? r.prototypes[iface] : undefined;
        if (proto !== undefined) {
          objectSetPrototypeOf(o, proto);
          fallbackRealms.set(o, r);
        }
      }
    }
    brands.set(o, objectGetPrototypeOf(o));
    return o;
  };
  // The objects an operation makes belong to the realm of its receiver's window, as Gecko wraps a
  // result in the global of the object it was called on: Document.prototype.createRange.call(a
  // frame's document) gives a Range of the frame's window, with the frame's Range.prototype, and
  // DOMParser.prototype.parseFromString.call(a frame's parser) parses at the frame's URL. The members
  // written in JS make their objects from this window's closures, so each member named here is
  // wrapped: when `this` belongs to another window, the call goes to that window's same member.
  function forwardToReceiverRealm(proto, iface, keys) {
    for (const key of keys) {
      const d = objectGetOwnPropertyDescriptor(proto, key);
      if (d === undefined || typeof d.value !== "function") continue;
      const f = d.value, id = `${iface}.${key}`;
      ownRealm.members[id] = f;
      const g = { [key](...args) {
        const r = this !== null && (typeof this === "object" || typeof this === "function") ? realmOf(this) : null;
        const h = r !== null ? r.members[id] : undefined;
        return reflectApply(h !== undefined ? h : f, this, args);
      } }[key];
      defineOwn(g, "length", { value: f.length, configurable: true });
      guards.add(g);
      defineOwn(proto, key, { value: g, writable: d.writable, enumerable: d.enumerable, configurable: d.configurable });
    }
  }
  // HTML element interfaces made on first use (task 4c904; DESIGN "Bindings made on first use"). The
  // C++ layer makes each of the 71 interfaces below HTMLElement when script names it, an element of
  // it gets a reflector or a window enumerates its names (EnsureHTMLInterface). What this file and
  // bridge.js write on one waits until then: onHTMLInterface(name, fn) runs fn(C), C the interface
  // object, at once when the window has made it, else when it makes it, in the order given. An
  // interface made after bridge.js has loaded then gets what the end of bridge.js gives the others
  // (its receiver checks and realm forwarding, `htmlFinish`), and is named and shaped.
  const htmlInterfaceMadeNative = isWorker ? null : global.__mrtHTMLInterfaceMade;
  delete global.__mrtHTMLInterfaceMade;
  const htmlPending = objectCreate(null), htmlInterfaces = objectCreate(null);
  let htmlFinish = null;
  const onHTMLInterface = (name, fn) => {
    if (isWorker) return;
    // (one made before the C++ layer could tell this file: while the runtime's scripts load, the
    // global's property is still the interface object)
    if (htmlInterfaces[name] === undefined && htmlInterfaceMadeNative(name)) htmlInterfaces[name] = global[name];
    if (htmlInterfaces[name] !== undefined) fn(htmlInterfaces[name]);
    else (htmlPending[name] ??= []).push(fn);
  };
  const htmlInterfaceMade = (name, C) => {
    htmlInterfaces[name] = C;
    const fns = htmlPending[name];
    delete htmlPending[name];
    if (fns !== undefined) for (const fn of fns) fn(C);
    if (htmlFinish === null) return;
    htmlFinish(name, C);
    if (nameInterface(C) !== C) replaceInterfaceObjects(global);
  };

  // The members the receiver checks and the function names below leave alone: every function the
  // C++ layer or the engine implements (__mrtIsNativeFunction reads its flags), and the few of this
  // file's that check `this` themselves (`selfChecking`). (Until task c395e, a WeakSet of every native
  // member of the window's interfaces, about 40 KB a window.)
  const isNativeFunction = global.__mrtIsNativeFunction;
  delete global.__mrtIsNativeFunction;
  const selfChecking = new WeakSet();
  const nativeMembers = {
    has: f => isNativeFunction(f) || selfChecking.has(f),
    add: f => { if (!isNativeFunction(f)) selfChecking.add(f); },
  };
  // (the removed loop over the native prototypes' members was the first array iteration, which put
  // the engine's lazily resolved Iterator on the global here: kept for the key order the fixture pins)
  if (!isWorker) void Iterator;
  // A node member the C++ layer writes (native_nodes.h, task 13f40), put on its interface's prototype
  // here, at the place the JS member it replaced was defined, so the prototype's key order stays, and
  // recorded as native.
  const nodeMember = global.__mrtNodeMember;
  // (not one of the window's names)
  delete global.__mrtNodeMember;
  const nativeNodeMember = (iface, name) => { for (const f of nodeMember(iface, name)) nativeMembers.add(f); };
  // A reflected content attribute the C++ layer writes (native_html.h, task bd9f6): `spec` is
  // [kind, attr, ...]; put on `proto` here, where bridge.js defined its JS accessors, and recorded as native.
  const reflectNative = !isWorker ? global.__mrtReflect : null;
  if (!isWorker) delete global.__mrtReflect;
  // With `method`, `prop` is a method that returns what the getter would (a link's toString).
  const nativeReflect = (proto, prop, spec, method = false) => { for (const f of reflectNative(proto, prop, spec, method)) nativeMembers.add(f); };
  // A member whose implementation is a bridge.js piece made on first use (native_html.h, task bd9f6):
  // native stand-ins put on `proto` here, recorded as native; `kind` "method" (of length `length`),
  // "getter" or "accessor"; `piece` the index __mrt.pieceMember gets.
  const lazyMemberNative = !isWorker ? global.__mrtLazyMember : null;
  if (!isWorker) delete global.__mrtLazyMember;
  // (task b9d00) a checkpoint's record of a lazy group as made (CheckpointMade in native_checkpoint.h)
  const checkpointMade = !isWorker ? global.__mrtCheckpointMade : null;
  if (!isWorker) delete global.__mrtCheckpointMade;
  const lazyMember = (proto, name, kind, length, piece) => { for (const f of lazyMemberNative(proto, name, kind, length, piece)) nativeMembers.add(f); };

  // CSS animations and transitions (B81, ca52c) run in the style engine on the documents' animation
  // timeline, which moves at each refresh tick (refreshTick); their events come back from the
  // flushes and are dispatched at the tick. A tick is wanted while one is pending or running, and,
  // once a page listens for one of their events, after every DOM change: the flush at the tick
  // starts the transitions and animations the change caused (Gecko's refresh driver ticks for any
  // pending restyle; here only a page that can see the result pays for it).
  const nativeComputed = !isWorker ? __mrtComputed : null;
  // TransitionEvent.prototype and AnimationEvent.prototype by window (bridge.js)
  const animationEventPrototypes = share("animationEventPrototypes", () => new WeakMap());
  const animationEvents = share("animationEvents", () => ({ enabled: false, generation: -1 }));
  function observeTransitions(type) {
    if (isWorker || animationEvents.enabled || !/^(transition(run|start|end|cancel)|animation(start|iteration|end|cancel)|webkit(Transition|Animation)[A-Z][a-z]+)$/i.test(type)) return;
    animationEvents.enabled = true;
  }
  const animationsRunning = () => !isWorker && nativeComputed(7, null, "", "") === "1";

  // Event handler IDL attributes (`onload`, ...) defined as accessors on an interface's prototype or
  // on the window: Gecko keeps the handler in the target's EventListenerManager; here its value is in
  // a table by target, and its place among the listeners is an entry in the target's listener list
  // (see placeHandler below), which dispatch runs in turn.
  // EventHandler is [LegacyTreatNonObjectAsNull]: a value that is not an object is stored as null.
  const eventHandlers = share("eventHandlers", () => new WeakMap());
  // Sets `target`'s handler `name` to `value` (a function or object, a raw handler, or null) and
  // gives it its place in the listener list; `keepPlace` (a compiled raw handler, which may have
  // become null) leaves the list as it is.
  const setEventHandlerOf = (target, name, value, keepPlace = false) => {
    let m = eventHandlers.get(target);
    if (!m) eventHandlers.set(target, (m = objectCreate(null)));
    m[name] = value;
    if (!keepPlace) placeHandler(target, handlerType(name.slice(2)), value !== null && value !== undefined);
  };
  // DOM's legacy event types (#concept-event-listener-invoke step 8; Gecko's GetLegacyEventMessage):
  // a trusted event of the key type that no listener of a target has runs that target's listeners of
  // the value type, with that type. The webkit handlers listen for those types (onwebkittransitionend
  // for webkitTransitionEnd: EventNameList.h's eWebkit* messages).
  const LEGACY_EVENT_TYPES = { __proto__: null, transitionend: "webkitTransitionEnd", animationstart: "webkitAnimationStart",
    animationend: "webkitAnimationEnd", animationiteration: "webkitAnimationIteration" };
  const LEGACY_HANDLER_TYPES = { __proto__: null, webkittransitionend: "webkitTransitionEnd", webkitanimationstart: "webkitAnimationStart",
    webkitanimationend: "webkitAnimationEnd", webkitanimationiteration: "webkitAnimationIteration" };
  const LEGACY_HANDLER_SUFFIXES = { __proto__: null, webkitTransitionEnd: "webkittransitionend", webkitAnimationStart: "webkitanimationstart",
    webkitAnimationEnd: "webkitanimationend", webkitAnimationIteration: "webkitanimationiteration" };
  // the event type of handler `on<suffix>`, and the suffix of the handler of event type `type`
  const handlerType = suffix => LEGACY_HANDLER_TYPES[suffix] ?? suffix;
  const handlerSuffix = type => LEGACY_HANDLER_SUFFIXES[type] ?? type;
  // ---- event handler content attributes (`onclick="..."`, GAPS B40) ----
  //
  // An attribute's text is kept uncompiled in the table, as a raw handler record (HTML's "internal
  // raw uncompiled handler"; Gecko's string listener, JSEventHandler with mHandlerIsString), and
  // compiled when the handler is first read or run (EventListenerManager::CompileEventHandlerInternal).
  // The C++ layer reports each set or removal (__mrt.eventAttrChanged); an attribute the parser or a
  // clone gave, which no hook saw, is found when the target has no entry yet: an element reads its
  // own attribute, a window its document's body. An entry of null (a handler removed or set to null)
  // stops that lookup. The records are in a set all windows share, as the table is.
  const rawHandlers = share("rawHandlers", () => new WeakSet());
  const nativeCompileEventHandler = isWorker ? null : global.__mrtCompileEventHandler;
  delete global.__mrtCompileEventHandler;
  const getAttributeNSNative = isWorker ? null : Element.prototype.getAttributeNS;
  // (the attribute in no namespace, the only one that means anything to an element)
  const readAttribute = (el, name) => reflectApply(getAttributeNSNative, el, [null, name]);
  const SVG_NS = "http://www.w3.org/2000/svg", MATHML_NS = "http://www.w3.org/1998/Math/MathML";
  // The HTML elements whose form owner is on a handler's scope chain (GetScopeChainParent:
  // nsGenericHTMLFormControlElement, HTMLImageElement, and HTMLLegendElement with its fieldset's)
  const FORM_SCOPE_ELEMENTS = new Set(["button", "fieldset", "input", "object", "output", "select", "textarea", "img", "legend"]);
  // (bridge.js takes it from the window)
  const formControlNative = isWorker ? null : global.__mrtFormControl;
  // its form owner (HTML #reset-the-form-owner; the C++ layer's, as bridge.js's formOwner); for a
  // legend, its fieldset's
  function formOwnerForScope(el, local) {
    if (local === "legend") {
      const p = el.parentElement;
      return p && reflectApply(namespaceOf, p, []) === HTML_NS && reflectApply(localNameOf, p, []) === "fieldset" ? formOwnerForScope(p, "fieldset") : null;
    }
    return formControlNative(0, el);
  }
  const rawHandler = (body, element) => { const r = { __proto__: null, body, element }; rawHandlers.add(r); return r; };
  // Where element `el`'s content attribute `name` puts its handler: the element; the window of its
  // document for a name an HTML <body> or <frameset> forwards (null when the document has none:
  // GetEventListenerManagerForAttr); undefined when it is no event handler attribute (only HTML,
  // SVG and MathML elements have them, for nsContentUtils::IsEventAttributeName's names).
  function eventAttributeTarget(el, name) {
    const type = name.slice(2);
    if (!EVENT_ATTRIBUTE_NAMES.has(type)) return undefined;
    const ns = reflectApply(namespaceOf, el, []);
    if (ns === HTML_NS) {
      const local = reflectApply(localNameOf, el, []);
      if ((local === "body" || local === "frameset") && BODY_FORWARDED_EVENT_NAMES.has(type)) {
        return reflectApply(ownerDocumentOf, el, []).defaultView ?? null;
      }
      return el;
    }
    return ns === SVG_NS || ns === MATHML_NS ? el : undefined;
  }
  // The C++ layer's hook: element `el`'s attribute `name` (no namespace, starting with "on") was set
  // to `value`, or removed (null)
  function eventAttrChanged(el, name, value) {
    const target = eventAttributeTarget(el, name);
    if (target) setEventHandlerOf(target, name, value === null ? null : rawHandler(value, el));
  }
  // The raw handler of an attribute no hook saw, for a target with no entry: undefined for none
  function unseenAttributeHandler(target, name) {
    let el = target;
    if (target === global) {
      if (!BODY_FORWARDED_EVENT_NAMES.has(name.slice(2)) || !EVENT_ATTRIBUTE_NAMES.has(name.slice(2))) return undefined;
      el = document.body;
      if (!el) return undefined;
    } else if (!nativeImplements(target, "Element")) {
      return undefined;
    }
    const body = readAttribute(el, name);
    if (body === null || eventAttributeTarget(el, name) !== target) return undefined;
    return rawHandler(body, el);
  }
  // HTML #getting-the-current-value-of-the-event-handler: the function of the raw handler `raw` of
  // `target`'s `name`, compiled in the realm of its element's document's window, or null (no window,
  // or a body that does not parse: the SyntaxError is reported at that window). The scope chain is
  // the element, its form owner and its document, none for a window's handler from <body>; a
  // window's onerror takes the error's parts, an SVG element's handler `evt` (GetEventArgNames).
  function compileEventHandler(target, name, raw) {
    // (a handler an element forwards is the window's)
    const el = raw.element, forWindow = target !== el;
    const doc = reflectApply(ownerDocumentOf, el, []);
    const ns = reflectApply(namespaceOf, el, []);
    const scope = [];
    if (!forWindow) {
      scope.push(el);
      const local = ns === HTML_NS ? reflectApply(localNameOf, el, []) : "";
      // (1: a form-associated custom element)
      if (FORM_SCOPE_ELEMENTS.has(local) || (local !== "" && formControlNative(1, el) === 2)) {
        const form = formOwnerForScope(el, local);
        if (form) scope.push(form);
      }
      scope.push(doc);
    }
    const args = forWindow && name === "onerror" ? ["event", "source", "lineno", "colno", "error"] : ns === SVG_NS ? ["evt"] : ["event"];
    let fn = null;
    try {
      fn = nativeCompileEventHandler(el, scope, name, args, raw.body, doc.URL);
    } catch (e) {
      reportException(e, "uncaught exception in an event handler attribute:", doc.defaultView || global);
    }
    return fn;
  }
  // The current value of `target`'s event handler `name`: a function or object, null, or undefined
  // (never set); a raw handler is compiled, and the result kept
  function eventHandlerOf(target, name) {
    const m = eventHandlers.get(target);
    let h = m ? m[name] : undefined;
    const unseen = h === undefined && !isWorker;
    if (unseen) h = unseenAttributeHandler(target, name);
    if (h === undefined || h === null || !rawHandlers.has(h)) return h;
    const fn = compileEventHandler(target, name, h);
    const now = eventHandlers.get(target);
    // (the compile reported an error, whose handlers may have set this one; a handler unseen until
    // now takes its place at the end of the list)
    const was = now ? now[name] : undefined;
    if (was === h) setEventHandlerOf(target, name, fn, true);
    else if (unseen && was === undefined) setEventHandlerOf(target, name, fn);
    return fn;
  }
  // The refresh tick for the frames (see refreshWanted below): `at` when the next one runs (-1: none
  // queued), the DOM's generation at the last one's layout phase, how many times a frame window was
  // given a `resize` listener or handler, and the cross-origin frames waiting for the layout to give
  // them their size (bridge.js), and the paints waiting for the tick (`paints`: webgl.js's flushes of
  // its command queue, Gecko's OnBeforePaintTransaction).
  const refresh = share("refresh", () => ({ at: -1, generation: -1, watchers: 0, opens: [], paints: new Set(), scrolls: [] }));
  // The windows whose document has ResizeObservers (bridge.js: each entry's observers and its notify(),
  // Gecko's DetermineProximityToViewportAndNotifyResizeObservers), whether an observe() or the loop
  // limit asked for a tick (ScheduleResizeObserversNotification), and the DOM's generation when the
  // last tick looked at them.
  const resizeObservers = share("resizeObservers", () => ({ docs: [], scheduled: false, generation: -1 }));
  // The same for IntersectionObservers (bridge.js: each entry's observers and its update(), Gecko's
  // Document::UpdateIntersections): whether an observe() asked for a tick
  // (EnsureIntersectionObservationsUpdateHappens), and the DOM's generation at the last update.
  const intersectionObservers = share("intersectionObservers", () => ({ docs: [], scheduled: false, generation: -1 }));
  // The windows whose document may have a view transition (bridge.js: each entry's wanted() and run(),
  // Gecko's Document::PerformPendingViewTransitionOperations, and hidden()), and those whose animation
  // frames wait for a transition's update callback (Document::RenderingSuppressedForViewTransitions).
  const viewTransitions = share("viewTransitions", () => ({ docs: [], suppressed: new Set() }));
  // The windows with a document that no animation frame has shown yet (bridge.js: each entry's
  // wanted(), false in a restored page that was shown before and in a closed window, and run(), Gecko's
  // Document::Reveal), and when the tick that reveals them runs (-1: none queued)
  const reveals = share("reveals", () => ({ docs: [], at: -1 }));
  // a frame window's own `resize` listener or handler: its size changes are looked for at each tick;
  // so are they for a media query list's `change` (bridge.js's watchMediaQuery)
  const watchResize = (target, type) => {
    if (type === "resize" && target === global && isFrameWindow) refresh.watchers++;
    if (type === "change" && !isWorker && global.__mrt.watchMediaQuery(target)) refresh.watchers++;
  };
  // On the global, a handler's accessors run on the global when `this` is undefined or null, and
  // throw for anything that is not a window (Web IDL #dfn-attribute-getter step 1.1.2: Object.create(
  // window).onerror throws).
  // With `forwardBody`, an HTML <body> or <frameset> forwards the names it forwards (all of `names`
  // for "all") to its document's window, or to nothing when the document has none: the getter
  // returns null and the setter does nothing (nsGenericHTMLElement's FORWARDED_EVENT accessors,
  // HTMLBodyElement's WindowEventHandlers).
  // The node interfaces' handlers are the C++ layer's (native_html.h, task bd9f6): native accessors
  // over the adapter __mrt.handlerAccess (below); __mrtEventHandlers gives null for any other object.
  const nativeEventHandlers = !isWorker ? global.__mrtEventHandlers : null;
  if (!isWorker) delete global.__mrtEventHandlers;
  function defineEventHandlers(obj, names, forwardBody = false) {
    const onGlobal = obj === global;
    if (nativeEventHandlers && !onGlobal) {
      const fns = nativeEventHandlers(obj, names, forwardBody === "all" ? 2 : forwardBody ? 1 : 0);
      if (fns) { for (const f of fns) nativeMembers.add(f); return; }
    }
    const globalInterface = isWorker ? "WorkerGlobalScope" : "Window";
    const targetOf = (self, label) => {
      if (forwardBody && self !== null && typeof self === "object" && nativeImplements(self, "HTMLElement") &&
          (forwardBody === "all" || BODY_FORWARDED_EVENT_NAMES.has(label.slice(6)))) {
        const local = reflectApply(localNameOf, self, []);
        if (local === "body" || local === "frameset") return reflectApply(ownerDocumentOf, self, []).defaultView ?? null;
      }
      if (!onGlobal) return self;
      const t = self ?? global;
      if (t !== global && !implementsInterface(t, globalInterface)) {
        throw new TypeError(`'${label}' called on an object that does not implement interface ${globalInterface}.`);
      }
      return t;
    };
    for (const name of names) {
      defineOwn(obj, name, {
        get() {
          const target = targetOf(this, "get " + name);
          return target === null ? null : eventHandlerOf(target, name) ?? null;
        },
        set(value) {
          const target = targetOf(this, "set " + name);
          if (target === null) return;
          if (value !== null && value !== undefined) { watchResize(target, name.slice(2)); observeTransitions(name.slice(2)); }
          setEventHandlerOf(target, name, (typeof value === "object" || typeof value === "function") && value !== null ? value : null);
        },
        enumerable: true,
        configurable: true,
      });
    }
  }

  // ---- events ----

  // An event's state (Gecko's WidgetEvent and dom::Event members) is its record, a null-prototype
  // object the event holds in C++ (native_events.h): its members, and the runtime's own `_` members
  // (the stop flags, the path while dispatching, the legacy target override, whether a listener
  // threw, onerror's arguments); `fixed` holds the tab's values of computed members (bridge.js's
  // fireInput). recordOf(e) is the record, or undefined for anything that is not an event.
  const recordOf = eventsNative.record;
  // The record of an event implementing `iface`, else the TypeError a Firefox binding throws for
  // `member` ("get type", "composedPath") called on something else
  const eventState = eventsNative.state;
  // Whether `o` implements interface `iface` (see "receiver checks" above)
  function implementsInterface(o, iface) {
    if (o === null || (typeof o !== "object" && typeof o !== "function")) return false;
    for (let p = brands.get(o); p; p = objectGetPrototypeOf(p)) if (interfaceOfPrototype.get(p) === iface) return true;
    return nativeImplements(o, iface);
  }
  // The operations and promise attributes that return a promise, by interface: their receiver check
  // rejects rather than throws (Web IDL #dfn-create-operation-function step 2, "return a promise
  // rejected with"); async functions are found without this list.
  const PROMISE_MEMBERS = {
    __proto__: null, Blob: "arrayBuffer bytes text", Clipboard: "read readText write writeText", ClipboardItem: "getType", CSSStyleSheet: "replace", CustomElementRegistry: "whenDefined",
    Document: "hasStorageAccess requestStorageAccess exitFullscreen mozCancelFullScreen",
    Element: "mozRequestFullScreen requestFullscreen requestPointerLock", HTMLImageElement: "decode",
    HTMLMediaElement: "play", IDBFactory: "databases", LockManager: "query request", Permissions: "query",
    ReadableStream: "cancel pipeTo", ReadableStreamDefaultReader: "cancel closed read",
    Request: "arrayBuffer blob bytes formData json text", Response: "arrayBuffer blob bytes formData json text",
    Scheduler: "postTask yield", StorageManager: "estimate persist persisted",
    SubtleCrypto: "decrypt deriveBits deriveKey digest encrypt exportKey generateKey importKey sign unwrapKey verify wrapKey",
    WritableStream: "abort close", WritableStreamDefaultWriter: "abort close closed ready write",
    Animation: "ready finished", FontFaceSet: "ready", FontFace: "loaded load",
    NavigationTransition: "committed finished",
    ViewTransition: "finished ready updateCallbackDone",
  };
  // [LegacyLenientThis] attributes, as Firefox 160 has them (Gecko's GlobalEventHandlers.webidl and
  // Document.webidl): for any other `this` the getters named here return undefined and the setters
  // do nothing; by interface, "get <name>" and "set <name>"
  const LENIENT_THIS = {
    __proto__: null,
    Document: " get onmouseenter get onmouseleave get onreadystatechange set onmouseenter set onmouseleave set onreadystatechange ",
    HTMLElement: " get onmouseenter get onmouseleave set onmouseenter set onmouseleave ",
    SVGElement: " get onmouseenter get onmouseleave set onmouseenter set onmouseleave ",
  };
  const arrayMembers = Array.prototype;
  const asyncFunctionProto = objectGetPrototypeOf(async function () {});
  const guards = new WeakSet();
  // Web IDL's TypeError for an operation called with fewer than its `required` arguments, in Gecko's
  // words (Errors.msg MSG_MISSING_ARGUMENTS): "Document.createElement: At least 1 argument required,
  // but only 0 passed". `what` is "Interface.operation".
  const notEnoughArguments = (what, required, passed) =>
    new TypeError(`${what}: At least ${required} argument${required === 1 ? "" : "s"} required, but only ${passed} passed`);
  const isGuardable = (f, key) => typeof f === "function" && !nativeMembers.has(f) && !guards.has(f) && !isGuard(f) &&
    !(typeof key !== "symbol" && f === arrayMembers[key]) && !(key === Symbol.iterator && f === arrayMembers.values);
  // The native receiver check (the C++ layer's __mrtGuard, GuardTrampoline): one function per member,
  // holding the member and a spec array the members of one interface with the same check share, so a
  // member costs one small function per window (task 90b2e). `guardFail` makes the errors in this
  // window's realm.
  const newGuard = global.__mrtGuard, isGuard = global.__mrtIsGuard;
  delete global.__mrtGuard;
  delete global.__mrtIsGuard;
  const GUARD_PROMISE = 1, GUARD_LENIENT = 2, GUARD_ON_GLOBAL = 4;
  const guardFail = (kind, label, iface, required, passed) =>
    kind === 2 ? notEnoughArguments(`${iface}.${label}`, required, passed)
      : kind === 1 ? promiseReject(new TypeError(`'${label}' called on an object that does not implement interface ${iface}.`))
      : new TypeError(`'${label}' called on an object that does not implement interface ${iface}.`);
  // the specs, by `has` and then by "iface flags"
  const guardSpecs = new Map();
  const guardSpec = (iface, flags, has) => {
    let byKey = guardSpecs.get(has);
    if (byKey === undefined) guardSpecs.set(has, byKey = new Map());
    const key = iface + " " + flags;
    let spec = byKey.get(key);
    if (spec === undefined) byKey.set(key, spec = [iface, has, flags, global, guardFail]);
    return spec;
  };
  // f with the receiver check of interface `iface` in front: a native function named `label`, the
  // member's Web IDL name (GAPS B148) and its name in the TypeError: "canPlayType", "get paused",
  // "set src". Its length is f's, or `required` for an operation of DOM_ARITY's, which checks its
  // argument count after `this` (Web IDL #dfn-create-operation-function steps 2 and 5). `mode`:
  // "promise" rejects instead of throwing, "lenient" ([LegacyLenientThis]) returns undefined. A member
  // of EventTarget, which the global implements, called with an undefined or null `this` runs on the
  // global (step 2.1).
  function guardMember(f, iface, label, mode, has, required = 0) {
    const flags = (mode === "promise" ? GUARD_PROMISE : mode === "lenient" ? GUARD_LENIENT : 0) |
      (iface === "EventTarget" ? GUARD_ON_GLOBAL : 0) | (required << 8);
    // (f's length read by the C++ layer, which does not define it on f: task 3a5e8)
    return newGuard(f, guardSpec(iface, flags, has), label, required > 0 ? required : undefined);
  }
  // Puts the receiver check in front of each member written in JS on `proto`, the prototype of
  // interface `iface`, and records the prototype's interface for the brand registry. The runtime's own
  // `_` members, Array.prototype's iterator members (Web IDL gives indexed interfaces those) and the
  // C++ layer's members are left as they are. `has(o, iface)` tells whether `o` implements it: by
  // default implementsInterface, or the interface's own table of its objects. Runs once the
  // interface's members are written (the end of bridge.js; a lazy global's maker); running it again
  // wraps only members added since. Web IDL's aliases, one function under two keys (@@iterator or a
  // setlike's keys after values or entries), stay one function, named for the first key.
  function guardInterface(proto, iface, has = implementsInterface) {
    interfaceOfPrototype.set(proto, iface);
    ownRealm.prototypes[iface] = proto;
    const promises = PROMISE_MEMBERS[iface];
    const wrapped = new Map();
    for (const key of reflectOwnKeys(proto)) {
      if (key === "constructor" || key === Symbol.toStringTag || (typeof key === "string" && key[0] === "_")) continue;
      const d = objectGetOwnPropertyDescriptor(proto, key);
      if (!d.configurable) continue;
      const name = typeof key === "symbol" ? `[${key.description}]` : key;
      const promise = promises !== undefined && typeof key === "string" && (" " + promises + " ").includes(" " + key + " ");
      const lenient = LENIENT_THIS[iface];
      let changed = false;
      if (isGuardable(d.value, key)) {
        const alias = (typeof key === "symbol" || key === "keys") ? wrapped.get(d.value) : undefined;
        const f = d.value;
        d.value = alias !== undefined ? alias
          : guardMember(f, iface, name, promise || objectGetPrototypeOf(f) === asyncFunctionProto ? "promise" : "", has,
            typeof key === "string" ? arityOf(iface, key) ?? 0 : 0);
        if (typeof key === "string") wrapped.set(f, d.value);
        changed = true;
      }
      const lenientGet = lenient !== undefined && lenient.includes(" get " + name + " ");
      const lenientSet = lenient !== undefined && lenient.includes(" set " + name + " ");
      if (isGuardable(d.get, key)) { d.get = guardMember(d.get, iface, "get " + name, promise ? "promise" : lenientGet ? "lenient" : "", has); changed = true; }
      if (isGuardable(d.set, key)) { d.set = guardMember(d.set, iface, "set " + name, lenientSet ? "lenient" : "", has); changed = true; }
      if (changed) defineOwn(proto, key, d);
    }
  }

  // ---- function names (Web IDL #dfn-create-operation-function, #dfn-attribute-getter, GAPS B148) ----
  //
  // An operation's function is named by its identifier, an attribute's getter "get <name>" and its
  // setter "set <name>"; Function.prototype.toString (the C++ layer's) spells a member's native form
  // from that name. nameMembers gives them to the functions on `owner` (an interface object, its
  // prototype, the global) that the runtime wrote with none or another one. An anonymous function or
  // a shorthand accessor's "get" or "set" is renamed; one with another name ("check" for both
  // checkValidity and reportValidity, "scrollBy_", or a member's that another key also holds) is
  // replaced by a copy of the right name and length that calls it, so no member's name changes under
  // it, in this pass or a later one. Left as they are: the runtime's own `_` members, and Web IDL's
  // aliases, which are one function under two keys (@@iterator and @@asyncIterator are entries or
  // values, a setlike's keys is values, Array.prototype's members on an indexed interface).
  //
  // A function's name is read with __mrtFunctionName first, the engine's: a function already named
  // right (most of them) is not touched, as reading its `name` would add that property to it.
  const functionName = global.__mrtFunctionName;
  delete global.__mrtFunctionName;
  function namedMember(owner, key, f, name) {
    if (functionName(f) === name || f.name === name) return f;
    const own = k => { const d = objectGetOwnPropertyDescriptor(owner, k); return d !== undefined ? d.value : undefined; };
    if ((typeof key === "symbol" || key === "keys") && (f === own("values") || f === own("entries"))) return f;
    if ((typeof key !== "symbol" && f === arrayMembers[key]) || (key === Symbol.iterator && f === arrayMembers.values)) return f;
    const was = f.name;
    if (was === "" || was === "get" || was === "set") {
      defineOwn(f, "name", { value: name, configurable: true });
      return f;
    }
    const g = objectGetPrototypeOf(f) === asyncFunctionProto
      ? { async [name](...args) { return reflectApply(f, this, args); } }[name]
      : { [name](...args) { return reflectApply(f, this, args); } }[name];
    defineOwn(g, "length", { value: f.length, configurable: true });
    if (nativeMembers.has(f)) nativeMembers.add(g);
    return g;
  }
  // (the engine's name first: reading an ordinary function's `prototype` would make one)
  const isInterfaceObject = f => typeof f === "function" && /^[A-Z]/.test(functionName(f)) && typeof f.prototype === "object" &&
    f.prototype !== null && f.prototype.constructor === f;
  // Names the functions on `owner`. `operationsOnly`: only those under a lowercase key that are not
  // an interface object (the global's operations; an interface object keeps its own name, and
  // webkitURL is URL)
  function nameMembers(owner, operationsOnly = false) {
    for (const key of reflectOwnKeys(owner)) {
      if (key === "constructor" || key === "prototype" || (typeof key === "string" && key[0] === "_")) continue;
      if (operationsOnly && (typeof key !== "string" || /^[A-Z]/.test(key))) continue;
      const d = objectGetOwnPropertyDescriptor(owner, key);
      if (operationsOnly && (typeof d.value !== "function" || isInterfaceObject(d.value))) continue;
      const id = typeof key === "symbol" ? `[${key.description}]` : key;
      let changed = false;
      for (const [field, name] of [["value", id], ["get", "get " + id], ["set", "set " + id]]) {
        const f = d[field];
        if (typeof f !== "function") continue;
        const g = namedMember(owner, key, f, name);
        if (g !== f) { d[field] = g; changed = true; }
      }
      if (changed && d.configurable) defineOwn(owner, key, d);
    }
  }
  // An interface object `C` and its prototype, named and shaped. Returns the interface object that
  // stands for C from now on: C, or the native that replaced it (nativeInterfaceOf)
  function nameInterface(C) {
    C = standIn(C);
    nameMembers(C);
    if (C.prototype !== null && typeof C.prototype === "object") {
      nameMembers(C.prototype);
      return shapeInterface(C);
    }
    return C;
  }
  // the interface object that stands for C now: the native that replaced it, or the one the glue
  // put in its place (supersedeInterface)
  const standIn = C => { for (let N = nativeInterfaces.get(C); N !== undefined; N = nativeInterfaces.get(C)) C = N; return C; };
  // C is no longer the global's interface object: N is (bridge.js's EventTarget over the C++ one,
  // which prelude.js's classes extend)
  const supersedeInterface = (C, N) => { nativeInterfaces.set(C, N); };
  // Puts the interface object that stands for C (nameInterface's result) wherever `holder` has C as
  // an own data property's value: the global's name and its aliases (webkitURL is URL). An interface
  // object shaped before its parent was replaced gets the parent's native as its [[Prototype]] here.
  function replaceInterfaceObjects(holder) {
    for (const key of reflectOwnKeys(holder)) {
      const d = objectGetOwnPropertyDescriptor(holder, key);
      if (d === undefined || typeof d.value !== "function") continue;
      const N = standIn(d.value);
      if (N !== d.value && d.configurable) { d.value = N; defineOwn(holder, key, d); }
      const above = objectGetPrototypeOf(d.value), aboveNative = standIn(above);
      if (aboveNative !== above) objectSetPrototypeOf(d.value, aboveNative);
    }
  }

  // ---- interface objects (Web IDL #interface-object, #interface-prototype-object, #js-operations) ----
  //
  // What Firefox's bindings give every interface, whether the runtime wrote it in C++ or in JS:
  //   - the interface object's [[Prototype]] is its inherited interface's interface object
  //     (Object.getPrototypeOf(HTMLDocument) === Document), Function.prototype for a root interface;
  //   - its "prototype" is not writable, enumerable or configurable;
  //   - the operations and attributes, regular and static, are enumerable; the constants are
  //     {writable: false, enumerable: true, configurable: false}, on both objects.
  // shapeInterface(C) makes it so for the interface object C, after its members are written (the
  // end of bridge.js; a lazy global's maker), from what C's prototype chain already says: the
  // inherited interface is the first object above C.prototype whose own "constructor" has it as its
  // "prototype" (the named properties object between Window.prototype and EventTarget.prototype has
  // none). An ECMAScript constructor above it (DOMException's Error) is not an interface: such a C
  // keeps Function.prototype. A legacy factory function (Image), whose prototype's constructor is
  // another function, is left alone. The runtime's own `_` members and symbol-keyed ones are not
  // touched; nor is a member already non-configurable.
  // @DOM_ARITY@
  // the required argument count of operation `key` of DOM interface `iface` (undefined if not one)
  const arityOf = (iface, key) => {
    const table = DOM_ARITY[iface];
    if (table === undefined) return undefined;
    const at = table.indexOf(` ${key}:`);
    return at < 0 ? undefined : +table.slice(at + key.length + 2, table.indexOf(" ", at + 1));
  };
  const functionPrototype = Function.prototype, objectPrototype = Object.prototype;
  function inheritedInterfaceObject(proto) {
    for (let p = objectGetPrototypeOf(proto); p !== null && p !== objectPrototype; p = objectGetPrototypeOf(p)) {
      const d = objectGetOwnPropertyDescriptor(p, "constructor");
      if (d === undefined || typeof d.value !== "function") continue;
      const ctor = d.value;
      const pd = objectGetOwnPropertyDescriptor(ctor, "prototype");
      if (pd === undefined || pd.value !== p) continue;
      return ES_CONSTRUCTORS.test(functionName(ctor) ?? "") ? null : ctor;
    }
    return null;
  }
  const isConstantKey = key => typeof key === "string" && /^[A-Z][A-Z0-9_]*$/.test(key);
  function enumerateMembers(owner, skipConstructor) {
    for (const key of reflectOwnKeys(owner)) {
      if (typeof key !== "string" || key[0] === "_" || key === "prototype" || key === "length" || key === "name" ||
          (skipConstructor && key === "constructor")) continue;
      const d = objectGetOwnPropertyDescriptor(owner, key);
      if (!d.configurable) continue;
      if (isConstantKey(key) && typeof d.value === "number") {
        defineOwn(owner, key, { value: d.value, writable: false, enumerable: true, configurable: false });
      } else if (!d.enumerable && (typeof d.value === "function" || d.get !== undefined || d.set !== undefined) &&
                 !(/^[A-Z]/.test(key) && isInterfaceObject(d.value))) {
        defineOwn(owner, key, { enumerable: true });
      }
    }
  }
  function shapeInterface(C) {
    const proto = C.prototype;
    const own = objectGetOwnPropertyDescriptor(proto, "constructor");
    if (own === undefined || own.value !== C) return C;
    const pd = objectGetOwnPropertyDescriptor(C, "prototype");
    if (pd !== undefined && (pd.writable || pd.configurable)) {
      defineOwn(C, "prototype", pd.configurable ? { writable: false, enumerable: false, configurable: false } : { writable: false });
    }
    if (objectGetPrototypeOf(C) === functionPrototype) {
      const parent = inheritedInterfaceObject(proto);
      if (parent !== null) objectSetPrototypeOf(C, parent);
    }
    // (an inherited interface object replaced already is stood for by its native; one replaced later
    // is put in by replaceInterfaceObjects)
    const above = objectGetPrototypeOf(C), aboveNative = standIn(above);
    if (aboveNative !== above) objectSetPrototypeOf(C, aboveNative);
    enumerateMembers(proto, true);
    enumerateMembers(C, false);
    // the lengths of the DOM's operations and constructors (DOM_ARITY), whoever wrote them
    const arity = DOM_ARITY[functionName(C)];
    if (arity !== undefined) {
      for (const entry of arity.split(" ")) {
        if (entry === "") continue;
        const colon = entry.indexOf(":"), key = entry.slice(0, colon), n = +entry.slice(colon + 1);
        const isStatic = key.startsWith("static_");
        const d = key === "constructor" ? { value: C } : objectGetOwnPropertyDescriptor(isStatic ? C : proto, isStatic ? key.slice(7) : key);
        const f = d !== undefined ? d.value : undefined;
        if (typeof f === "function" && f.length !== n) defineOwn(f, "length", { value: n, configurable: true });
      }
    }
    return nativeInterfaceOf(C);
  }
  // The native interface object that replaces interface object `C` (a function the glue wrote, whose
  // own keys do not start length, name, prototype as Gecko's do; mrt_js.cpp's
  // __mrtInterfaceObject), or C itself when its keys are in that order already (the C++ layer's,
  // Blob's). The native gets C's length, name, prototype, then its other own properties in their
  // order, and its [[Prototype]]; C's prototype's constructor becomes the native. The glue keeps C:
  // `new C()` and `instanceof C` see the same prototype, and a construction of the native passes C as
  // NewTarget (GAPS B289).
  const interfaceObject = global.__mrtInterfaceObject;
  delete global.__mrtInterfaceObject;
  const nativeInterfaces = share("nativeInterfaces", () => new WeakMap());
  function nativeInterfaceOf(C) {
    const keys = reflectOwnKeys(C);
    if (keys[0] === "length" && keys[1] === "name" && keys[2] === "prototype") return C;
    const named = objectGetOwnPropertyDescriptor(C, "name");
    const N = interfaceObject(C, named !== undefined && typeof named.value === "string" ? named.value : functionName(C) ?? "", C.length);
    // (the engine makes a function's length and name when first asked for: now, before prototype)
    objectGetOwnPropertyDescriptor(N, "length");
    objectGetOwnPropertyDescriptor(N, "name");
    for (const key of ["prototype", ...keys]) {
      if (key === "length" || key === "name" || (key === "prototype" && N.prototype !== undefined)) continue;
      defineOwn(N, key, objectGetOwnPropertyDescriptor(C, key));
    }
    objectSetPrototypeOf(N, objectGetPrototypeOf(C));
    const own = objectGetOwnPropertyDescriptor(C.prototype, "constructor");
    own.value = N;
    defineOwn(C.prototype, "constructor", own);
    nativeInterfaces.set(C, N);
    return N;
  }
  // Web IDL's conversion of an ArrayBuffer, a SharedArrayBuffer or a view of one, for a type without
  // [AllowResizable] (and without [AllowShared], unless `allowShared`): throws a TypeError for a
  // resizable ArrayBuffer, a growable SharedArrayBuffer, or a shared one where not allowed, and for a
  // view of one; other values pass (GAPS B289). From the engine's own getters, which a page cannot
  // replace. A SharedArrayBuffer is told apart by ArrayBuffer's byteLength getter refusing it.
  const bufferChecks = (() => {
    const getterOf = (o, k) => objectGetOwnPropertyDescriptor(o, k).get;
    const typedArrayProto = objectGetPrototypeOf(Uint8Array.prototype);
    const abByteLength = getterOf(ArrayBuffer.prototype, "byteLength"), abResizable = getterOf(ArrayBuffer.prototype, "resizable");
    const typedArrayBuffer = getterOf(typedArrayProto, "buffer"), dataViewBuffer = getterOf(DataView.prototype, "buffer");
    let sabGrowable = null;
    try {
      const sab = new WebAssembly.Memory({ initial: 0, maximum: 0, shared: true }).buffer;
      sabGrowable = getterOf(objectGetPrototypeOf(sab), "growable");
    } catch (e) {}
    const isShared = b => { try { reflectApply(abByteLength, b, []); return false; } catch (e) { return true; } };
    const check = (v, label, allowShared = false) => {
      if (v === null || typeof v !== "object") return v;
      let buffer;
      if (ArrayBuffer.isView(v)) {
        try { buffer = reflectApply(typedArrayBuffer, v, []); } catch (e) { buffer = reflectApply(dataViewBuffer, v, []); }
      } else {
        buffer = v;
        try { reflectApply(abByteLength, v, []); } catch (e) {
          if (sabGrowable === null) return v;
          try { reflectApply(sabGrowable, v, []); } catch (e2) { return v; }
        }
      }
      const shared = isShared(buffer);
      if (shared && !allowShared) throw new TypeError(`${label} can't be a SharedArrayBuffer or an ArrayBufferView backed by a SharedArrayBuffer`);
      if (shared ? sabGrowable !== null && reflectApply(sabGrowable, buffer, []) : reflectApply(abResizable, buffer, [])) {
        throw new TypeError(`${label} can't be a resizable ArrayBuffer or ArrayBufferView`);
      }
      return v;
    };
    // whether `v` is a SharedArrayBuffer, of any window
    check.isSharedBuffer = v => {
      if (sabGrowable === null) return false;
      try { reflectApply(sabGrowable, v, []); return true; } catch (e) { return false; }
    };
    return check;
  })();
  // TextEncoder's conversion (the C++ layer's): encodeUTF8(text) is a new Uint8Array, encodeUTF8(text, dest)
  // writes what fits into the Uint8Array `dest` and returns {read, written}
  const encodeUTF8 = global.__mrtEncodeUTF8;
  delete global.__mrtEncodeUTF8;
  // TextDecoder's (the C++ layer's): decodeUTF8(bytes, fatal, pending) is the text of a Uint8Array, or
  // null when `fatal` and malformed. An array `pending` gets the bytes of a character unfinished at the end.
  const decodeUTF8 = global.__mrtDecodeUTF8;
  delete global.__mrtDecodeUTF8;
  // ECMAScript's own constructors, whose names and aliases are the language's (String.prototype's
  // trimLeft is its trimStart)
  const ES_CONSTRUCTORS = /^(Aggregate|Eval|Range|Reference|Syntax|Type|URI|Suppressed|Internal)?Error$|^(Big)?(Int|Uint|Float)(8|16|32|64)(Clamped)?Array$|^Big(Int|Uint)64Array$|^(Array|ArrayBuffer|SharedArrayBuffer|AsyncDisposableStack|DisposableStack|BigInt|Boolean|DataView|Date|FinalizationRegistry|Function|Iterator|Map|Number|Object|Promise|Proxy|RegExp|Set|String|Symbol|WeakMap|WeakRef|WeakSet)$/;
  // Names every interface this global has made (not a lazy global's accessor) and the global's
  // operations. Runs at the end of bridge.js, after guardInterface, whose wrappers are named already.
  function nameGlobal() {
    for (const name of objectGetOwnPropertyNames(global)) {
      if (!/^[A-Z]/.test(name) || ES_CONSTRUCTORS.test(name)) continue;
      const d = objectGetOwnPropertyDescriptor(global, name);
      if (d !== undefined && typeof d.value === "function") nameInterface(d.value);
    }
    replaceInterfaceObjects(global);
    nameMembers(global, true);
  }

  // The runtime's own values for an event it made (trusted input from the tab, a transition's,
  // a violation's): a member the record has is set there; one the prototype computes (pageX, which)
  // goes into `fixed`, which its getter returns instead; one the runtime lacks becomes an own data
  // property, as before (a Firefox member the runtime does not have)
  function setEventFields(e, fields) {
    const s = recordOf(e);
    for (const [k, v] of objectEntries(fields)) {
      if (k === "isTrusted") { if (s && v === true) trustEvent(e); }
      else if (s && k[0] !== "_" && k !== "ifaces" && k !== "fixed" && k in s) s[k] = v;
      else if (s && k in e) (s.fixed ??= { __proto__: null })[k] = v;
      else defineOwn(e, k, { value: v, writable: true, enumerable: true, configurable: true });
    }
    return e;
  }
  // Marks an event the runtime fires as the browser's: isTrusted true, kept through the dispatch
  // that comes next (Gecko makes its own events with aIsTrusted). EventTarget.dispatchEvent makes
  // any other dispatch untrusted (DOM "dispatchEvent" step 2: a script's dispatch, a page
  // redispatching a trusted event), so mark an event just before dispatching it. Returns the event.
  function trustEvent(e) {
    const s = recordOf(e);
    if (s !== undefined) s.isTrusted = s._trustedDispatch = true;
    return e;
  }
  // Event and CustomEvent are native (native_events.h, task c925a): their names go on the global
  // here, where its key order has them. The subclasses are bridge.js's to name.
  // (the JS Event this replaced was the first code to name the lazy globals Iterator and Symbol, here:
  // naming them first keeps the global's key order the pinned one)
  void [Iterator, Symbol];
  const Event = global.__mrtNativeInterface("Event");
  const CustomEvent = global.__mrtNativeInterface("CustomEvent");

  // The listeners of a target are a list in C++ (native_listeners.h, task c925a), kept as the target's
  // own property under this symbol (a node's reflector is preserved by it, as a listener keeps a
  // Gecko wrapper alive): per listener its type, callback, flags (CAPTURE, ONCE, HANDLER, PASSIVE),
  // the window whose script added it (its incumbent global, for INCUMBENTS; none in a worker) and its
  // signal's follower. Dispatch takes the listeners of one type at a target as an array (invoke).
  const LISTENERS = eventsNative.listenersKey();
  // The incumbent globals of the listeners being called, innermost last, for all the runtime's
  // windows (Gecko's ScriptSettingsStack entries a CallbackObject's CallSetup pushes): the incumbent
  // of a call the listener makes with no page script in between (a bound postMessage), which
  // JS::GetScriptedCallerGlobal would answer with this dispatch code's window (bridge.js
  // postMessageFrom)
  const INCUMBENTS = share("incumbents", () => []);
  const CAPTURE = 1, ONCE = 2, HANDLER = 4, PASSIVE = 8;
  // (only in a dispatch's copy of the list: the entry was removed after the copy was made)
  const REMOVED = 16;
  // An event handler's place in the list (GAPS B71): an entry with flag HANDLER and no callback,
  // where dispatch runs the handler's current value. As Gecko's EventListenerManager::SetEventHandler,
  // the first non-null value adds it at the end of the list, a new value keeps its place, and null
  // removes it (RemoveEventHandler), so a handler set again after null comes after the listeners added
  // meanwhile (HTML #activate-an-event-handler, #deactivate-an-event-handler). SetEventHandlerInternal
  // marks a new handler passive as a listener without the option.
  function placeHandler(target, type, active) {
    eventsNative.placeHandler(target, type, active, active && defaultPassive(target, type));
  }
  // Before a listener of `type` is added: an event handler content attribute the parser or a clone
  // gave the target, which no hook saw, takes its place first. An element's attributes predate any
  // listener; a window's handler from <body> exists only if the body was parsed before this call
  // (Gecko adds both when the parser sets the attribute).
  function placeUnseenHandler(target, type) {
    type = handlerSuffix(type);
    if (isWorker || !EVENT_ATTRIBUTE_NAMES.has(type)) return;
    const name = "on" + type, m = eventHandlers.get(target);
    if (m && m[name] !== undefined) return;
    const raw = unseenAttributeHandler(target, name);
    if (raw !== undefined) setEventHandlerOf(target, name, raw);
  }
  // window.event (nsGlobalWindowInner::GetEvent): the event a listener of this window's realm is
  // handling, set around each call (DOM #concept-event-listener-inner-invoke) by the C++ layer's
  // dispatch, which keeps it in the window (native_dispatch.h); [Replaceable]: an assignment makes an
  // own data property
  if (!isWorker) defineOwn(global, "event", { get: eventsNative.eventGetter, set: eventsNative.eventSetter, enumerable: true, configurable: true });
  // Gecko's MaybeMarkPassive (IsDefaultPassiveWhenOnRoot, IsRootEventTarget; DOM's "default
  // passive value"): a listener of these types without the passive option, and an event handler,
  // is passive on a window, a document, its root element or its body, as they are when it is added.
  // The touch types only with touch events (bridge.js's shared.touchEvents, as the bridge tab's
  // Firefox has them): without, Gecko's event table has no touchstart (InitializeTouchEventTable)
  // and its listeners are of an unknown type, as on desktop Firefox without a touchscreen.
  // mousewheel too: the pinned DOM Standard lists it (3ac91), though Gecko leaves it out.
  const DEFAULT_PASSIVE_TYPES = new Set(["wheel", "mousewheel", "DOMMouseScroll", "MozMousePixelScroll"]);
  const TOUCH_PASSIVE_TYPES = new Set(["touchstart", "touchmove"]);
  function defaultPassive(target, type) {
    if (isWorker) return false;
    if (!DEFAULT_PASSIVE_TYPES.has(type) && !(TOUCH_PASSIVE_TYPES.has(type) && shared.touchEvents !== false)) return false;
    if (target === global) return true;
    if (!isNode(target)) return false;
    if (target.nodeType === 9) return true;
    const doc = target.ownerDocument;
    return target === doc.documentElement || target === doc.body;
  }
  // addEventListener and removeEventListener are the C++ layer's (native_listeners.h): what they ask
  // of this window. isEventTarget: the receiver check for the targets the JS layer makes (brands).
  // listenerAdding, before a listener of `type` is added to `target`: a content attribute's handler
  // takes its place first (placeUnseenHandler), the animation events start, a window's resize watch
  // counts; returns the default passive value.
  const isEventTarget = o => implementsInterface(o, "EventTarget");
  function listenerAdding(target, type) {
    observeTransitions(type);
    placeUnseenHandler(target, type);
    watchResize(target, type);
    return defaultPassive(target, type);
  }
  const removeEventListener = eventsNative.removeEventListener;
  // An exception a callback threw and nobody caught (a listener's, a timer's). In a window it is
  // reported at the window of `where`'s realm: the callback function, the listener object, or a
  // window (Web IDL's "invoke a callback function" with "report", Gecko's CallSetup with
  // eReportExceptions): its ErrorEvent, then unless cancelled the console line led by `what`
  // (__mrtReportException, bridge.js's reportUncaught). In a worker, bridge.js's worker section
  // reports it as Gecko does (setWorkerErrorReport: an ErrorEvent at the worker's global, then at its
  // Worker in the parent, WorkerErrorReport).
  let workerErrorReport = null;
  const nativeReportException = __mrtReportException;
  // The C++ layer's calls of a page's callback that report what it throws (at the callback's realm's
  // window, with the place of a thrown value that is not an Error, which a JS catch loses): a
  // listener's, in the listener's realm (Web IDL's call a user object's operation), and any other
  // (invoke a callback function). Each returns REPORTED when the callback threw.
  const callListener = __mrtCallListener, nativeInvoke = __mrtInvoke, REPORTED = objectCreate(null);
  const invokeReporting = (where, f, thisArg, args, what) =>
    workerErrorReport ? invokeCatching(where, f, thisArg, args, what) : nativeInvoke(where, f, thisArg, args, what, REPORTED);
  function invokeCatching(where, f, thisArg, args, what) {
    try {
      return reflectApply(f, thisArg, args);
    } catch (e) {
      reportException(e, what, where);
      return REPORTED;
    }
  }
  function reportException(e, what, where = global) {
    if (workerErrorReport) workerErrorReport(e);
    else nativeReportException(where, e, what);
  }
  // The runtime's own console reports (an uncaught exception, a failed load, a navigation not made):
  // written with this window's console methods as the C++ layer made them, not through the page's
  // console object, which a page may replace (Firefox's reports never pass it). The runtime's report
  // observer (__mrt.observeReports, one for all its windows: the driver's helper) is given each,
  // with its kind ("uncaught" or "console"), level, arguments and window (the one whose script it
  // was, when the runtime knows: a timer's, a listener's); it keeps nothing here.
  const nativeConsole = { error: global.console.error, warn: global.console.warn, log: global.console.log }, applyNative = reflectApply;
  function report(kind, level, args, win = global) {
    applyNative(nativeConsole[level], undefined, args);
    notifyReport(kind, level, args, win);
  }
  // Document::WarnOnceAbout(ePreventDefaultFromPassiveListener): the first preventDefault() in a
  // passive listener of this window's document (dom.properties' wording)
  let warnedPassivePreventDefault = false;
  function warnPassivePreventDefault(type) {
    if (warnedPassivePreventDefault || isWorker) return;
    warnedPassivePreventDefault = true;
    report("console", "warn", [`Ignoring \u2018preventDefault()\u2019 call on event of type \u2018${type}\u2019 from a listener registered as \u2018passive\u2019.`]);
  }
  function notifyReport(kind, level, args, win = global) {
    const observer = shared.reportObserver;
    if (typeof observer === "function") try { observer(kind, level, args, win); } catch (_) {}
  }
  // HTML's "clean up after running script" (Gecko's nsAutoMicroTask and CallbackObject::CallSetup,
  // EnterMicroTask and LeaveMicroTask): each call of page code by the runtime (a listener, a timer, a
  // script element, an observer's callback) counts in the C++ layer, and when the outermost one
  // returns there is a microtask checkpoint. So a promise callback queued in one listener of an event
  // the runtime fires runs before the next listener; in an event a script dispatches, it waits for
  // that script. The windows share the count (a script dispatching at a node in a frame is still on
  // the stack).
  const enterCallback = __mrtEnterCallback, leaveCallback = __mrtLeaveCallback;
  // A page callback whose exception goes to the caller, after the checkpoint (CallSetup's
  // eRethrowExceptions). Called by the C++ layer, where a script the slow-script limit ended stops:
  // it skips every JS catch and finally on its way.
  const invokeRethrowing = (f, thisArg, args) => nativeInvoke(undefined, f, thisArg, args, "", undefined, true);
  function callPage(f, thisArg, args) {
    enterCallback();
    try {
      return invokeRethrowing(f, thisArg, args);
    } finally {
      leaveCallback();
    }
  }
  // Calls `handler`, the current value of `target`'s handler for event `event` (record `s`), if it
  // is a function (an object is not called: JSEventHandler needs a callable); `passive`: its entry's
  // flag, under which its returning false cancels nothing either; `shadow`: the target is an item in
  // a shadow tree (no window.event). The C++ layer's dispatch calls it (native_dispatch.h).
  function runHandler(target, event, s, handler, passive, shadow) {
    if (typeof handler !== "function") return;
    s.currentTarget = target;
    // the window of the handler function's realm (a content attribute's handler: the target's;
    // a function of another window assigned to it: that window's)
    const old = eventsNative.swapEventFor(handler, shadow, event);
    enterCallback();
    // an ErrorEvent at a global calls its onerror with the error's parts, and true cancels it
    // (OnErrorEventHandlerNonNull, JSEventHandler::HandleEvent); every other handler gets the event,
    // and false cancels it
    const parts = s._onErrorArgs, onError = parts && s.type === "error";
    // a window's onbeforeunload is an OnBeforeUnloadEventHandler: its result is a DOMString?, converted
    // in the call (window.event still this event); a string cancels a BeforeUnloadEvent and becomes
    // its returnValue unless one was set (JSEventHandler::HandleEvent; another event: nothing)
    const beforeUnload = s.type === "beforeunload" && !isWorker && target === global;
    const f = beforeUnload ? function () { const r = reflectApply(handler, this, arguments); return r === null || r === undefined ? null : `${r}`; } : handler;
    s._inPassiveListener = passive;
    const result = invokeReporting(handler, f, target, onError ? parts : [event], "uncaught exception in a listener:");
    if (result === REPORTED) s._exceptionWasRaised = true;
    else if (beforeUnload) {
      // (undefined: the handler was not called, or was stopped)
      if (result !== null && result !== undefined && s._beforeUnload) {
        event.preventDefault();
        if (event.returnValue === "") event.returnValue = result;
      }
    } else if (onError ? result === true : result === false) event.preventDefault();
    s._inPassiveListener = false;
    leaveCallback();
    eventsNative.swapEventFor(handler, shadow, old);
  }
  // ---- dispatch (the C++ layer's, native_dispatch.h) ----
  // a worker has no nodes
  const isNode = isWorker ? () => false : n => n instanceof Node;
  const dispatchEvent = eventsNative.dispatchEvent;
  eventsNative.setIncumbents(INCUMBENTS);
  // The window's load event: dispatched at the window, its target the document (the legacy target
  // override; nsDocumentViewer::LoadComplete sets the event's mTarget to the document)
  function fireWindowLoad() {
    // A frame's first size is settled before its load event if a frame window listens for `resize`.
    //
    // Gecko has laid the new document out by then, so a size that the frame gets in a load handler is
    // a change, with an event. The refresh tick after the load would take it for the first size.
    if (isFrameWindow && refresh.watchers > 0 && !visibility.background) __mrtRefresh(4);
    const event = new Event("load");
    recordOf(event)._legacyTarget = global.document;
    // (for the navigation entry: bridge.js)
    const { noteLoadTime } = global.__mrt;
    if (noteLoadTime) noteLoadTime("loadEventStart");
    global.dispatchEvent(trustEvent(event));
    if (noteLoadTime) noteLoadTime("loadEventEnd");
  }
  // the window gets them through its prototype chain (Window.prototype, then EventTarget.prototype);
  // the C++ layer's: add and remove check `this` themselves, and addEventListener takes its caller's
  // window (none in a worker)
  define(EventTarget.prototype, "addEventListener", eventsNative.addEventListener);
  define(EventTarget.prototype, "removeEventListener", removeEventListener);
  nativeMembers.add(EventTarget.prototype.addEventListener);
  nativeMembers.add(removeEventListener);
  define(EventTarget.prototype, "dispatchEvent", dispatchEvent);

  // ---- timers, on the real clock (the driver runs them as they come due) ----

  // One clock and one queue of timers for all the runtime's windows (one event loop); each timer
  // knows its window, and a closed window's are dropped (TimeoutManager is per window in Gecko). The
  // clock: the time last read, the next timer id, the nesting level, whether the last timer run was
  // an animation frame callback, the wall-clock time it counts from, and the time spent blocked in
  // bridge requests; and the time the running task started (`taskAt`), which Element.animate's
  // timeline reads, as Gecko's document timeline reads the refresh tick's and stands still in a task.
  // (the wall clock as the runtime found it: a page may replace Date, as the replay's deterministic
  // script does)
  const wallNow = share("wallNow", () => Date.now);
  const clock = share("clock", () => ({ now: 0, next: 1, nesting: 0, ranFrame: false, inFrame: false, realFrom: wallNow(), blocked: 0, taskAt: 0 }));
  // The time now (task 8586b, GAPS B56): the wall clock since the runtime started, less the time its
  // global waited for the bridge's answers (__mrt.bridgeTime). Firefox answers those calls in
  // process, so the bridge's slowness stays out of the page's timing; the wait is reported apart
  // (realsite's bridge_wait_ms). Never goes back.
  const clockNow = () => {
    clock.now = mathMax(clock.now, wallNow() - clock.realFrom - clock.blocked);
    return clock.now;
  };
  const timers = share("timers", () => new Map());
  // Gecko's TimeoutManager: a timeout's nesting level is its creator's plus one, up to
  // dom.clamp.timeout.nesting.level (5); from that level its delay is at least dom.min_timeout_value
  // (4 ms) (CalculateDelay); an interval's level grows with each repetition. A chain of zero-delay
  // timeouts thus moves the clock 4 ms a link from the fifth on. Not for the runtime's own tasks
  // (queueTask) or animation frames.
  const CLAMP_NESTING_LEVEL = 5, MIN_TIMEOUT_MS = 4;
  const clampedDelay = (delay, nesting) => (nesting >= CLAMP_NESTING_LEVEL ? mathMax(delay, MIN_TIMEOUT_MS) : delay);
  // Each task has a priority, Gecko's EventQueuePriority as the scheduler's tasks use it
  // (WebTaskScheduler::GetEventQueuePriority): 2 MediumHigh, 1 Normal (every other task), 0 Low.
  // Among the tasks due at one time the higher priority runs first, then the earlier `order` (the
  // id, unless the task was put back, below).
  const PRIORITY_NORMAL = 1;
  // `nested`: a timeout whose nesting level counts (setTimeout's); AbortSignal.timeout's has none
  function addTimer(callback, ms, args, repeat, timeout = false, priority = PRIORITY_NORMAL, nested = timeout) {
    const id = clock.next++;
    const nesting = nested ? (clock.nesting < CLAMP_NESTING_LEVEL ? clock.nesting + 1 : clock.nesting) : 0;
    const delay = timeout ? clampedDelay(mathMax(0, Number(ms) || 0), nesting) : mathMax(0, Number(ms) || 0);
    const now = clockNow();
    timers.set(id, { callback, args, at: now + delay, delay, every: repeat ? mathMax(delay, 1) : 0, win: global, nesting, timeout, priority, order: id });
    if (timeout && visibility.background) backgroundTimeoutAdded(id, global, now + delay);
    return id;
  }
  // A task of the runtime's own, of no window (the refresh tick; bridge.js's opens and closes of
  // root windows): it stays when the window that queued it closes, as a frame runtime's first window
  // may while the runtime runs others (GAPS B257)
  function runtimeTask(id) {
    timers.get(id).win = null;
    return id;
  }
  // A hibernated page is a background tab (SPEC decision 22, GAPS B79): `background` from
  // __mrt.hide() on, for every window of the runtime (nsDocShell::ActivenessMaybeChanged's
  // SetIsBackground). A background window's TimeoutManager has a minimum scheduling delay of
  // dom.min_background_timeout_value (1000 ms): its executor fires no sooner than 1 s after it was
  // last scheduled, and then runs, as one batch, every timeout of the window due by then that was
  // there when it started (RunTimeout's firing id). The executor is scheduled again at the hide
  // (UpdateBackgroundState), at each batch's start, and when a timeout comes due before every one
  // waiting. `gates`: by window, the earliest time its next batch may start; `batches`: by window,
  // its last batch (the time and the first timer id not in it). Budget throttling starts only 30 s
  // after load (dom.timeout.throttling_delay) and is not modelled (GAPS B120); workers are not
  // throttled on release (dom.workers.throttling.enabled is nightly only).
  const visibility = share("visibility", () => ({ background: false, gates: new WeakMap(), batches: new WeakMap() }));
  const BACKGROUND_TIMEOUT_MS = 1000;
  // this window's document's visibility state, "hidden" once the task of __mrt.windowHidden ran
  let documentHidden = false;
  if (!isWorker) defineOwn(Document.prototype, "hidden", { get() { return documentHidden; }, configurable: true, enumerable: true });
  if (!isWorker) defineOwn(Document.prototype, "visibilityState", { get() { return documentHidden ? "hidden" : "visible"; }, configurable: true, enumerable: true });
  const backgroundTimeout = t => visibility.background && t.timeout;
  // when timer `id` runs: its own time, or for a background timeout its batch's
  function dueAt(id, t) {
    if (!backgroundTimeout(t)) return t.at;
    const batch = visibility.batches.get(t.win);
    if (batch && t.at <= batch.at && id < batch.next) return batch.at;
    return mathMax(t.at, visibility.gates.get(t.win) ?? 0);
  }
  // a timeout of window `win` due at `at` was added: the executor is scheduled again, 1 s on, when
  // the timeout is due before every other one of the window (TimeoutExecutor::MaybeReschedule)
  function backgroundTimeoutAdded(id, win, at) {
    for (const [other, t] of timers) {
      if (other !== id && t.win === win && t.timeout && t.at <= at) return;
    }
    visibility.gates.set(win, clock.now + BACKGROUND_TIMEOUT_MS);
  }
  // (`aAt`, `bAt`: when each runs, dueAt)
  const runsBefore = (aAt, a, bAt, b) => aAt !== bAt ? aAt < bAt : a.priority !== b.priority ? a.priority > b.priority : a.order < b.order;
  // Timeouts wait for the scheduler's user-visible and user-blocking tasks (Gecko's
  // HasScheduledNormalOrHighPriorityWebTasks, kept by bridge.js's scheduler): in a window,
  // TimeoutManager::RunTimeout stops after a timeout while one is queued and queues itself again
  // behind them; in a worker it runs none while one is queued. Here such a timeout goes back behind
  // the tasks queued so far. A run of the executor: the timeouts due when its first ran, queued
  // before it (`run`: when and the queue order then; null once another kind of task ran).
  const webTasks = share("webTasks", () => ({ scheduled: 0, run: null }));
  const inExecutorRun = t => webTasks.run !== null && t.at <= webTasks.run.at && t.order < webTasks.run.order;
  const timeoutWaits = t => t.timeout && webTasks.scheduled > 0 && (isWorker || inExecutorRun(t));
  // after a task ran: a timeout starts a run unless it is part of the one going on
  const ranTask = t => { webTasks.run = !t.timeout ? null : inExecutorRun(t) ? webTasks.run : { at: t.at, order: clock.next }; };
  const windowClosed = win => win !== undefined && typeof __mrtWindows === "function" && __mrtWindows(5, win);

  // The refresh tick for the frames (DESIGN, "The frames' layout (S5)"). Gecko's refresh driver, on
  // each tick, runs the resize steps (a `resize` at each window whose document's size changed since
  // the last tick, PresShell::RunResizeSteps) and then flushes layout, which finds the next changes of
  // the frames' sizes. A layout read finds them too, as the parent's flush sizes the frames. Here a
  // tick is a task at the next animation frame (nextDueTimer) once it is wanted: when a resize is
  // waiting, when a cross-origin frame waits for its size, when the DOM changed since the last tick
  // and a frame window listens for `resize`, when an observe() asked for one, or when the DOM changed
  // and a document has ResizeObservers or IntersectionObservers (the layout phase is only for them: a
  // flush per tick otherwise changes nothing a page sees). The ResizeObserver loop runs after the
  // resize steps, then the view transitions' operations, then the intersection observations are updated. A hibernated page has no tick
  // (its documents have no PresShell, so no refresh driver) but for the cross-origin frames inserted
  // meanwhile, whose runtimes still start.
  function refreshWanted() {
    // a worker has no document to lay out
    if (isWorker || refresh.at >= 0) return false;
    if (visibility.background) return refresh.opens.length > 0;
    if (refresh.opens.length > 0 || refresh.paints.size > 0 || refresh.scrolls.length > 0 || __mrtRefresh(0)) return true;
    // a scrolled page whose DOM changed: the paint's layout flush may move it (bridge.js's scroll
    // anchoring)
    if (refresh.scrollSync && refresh.scrollSync.wanted()) return true;
    if (animationEvents.enabled && __mrtRefresh(1) !== animationEvents.generation) return true;
    if (animationsRunning()) return true;
    if (resizeObservers.scheduled) return true;
    if (resizeObservers.docs.some(d => d.observers.length > 0) && __mrtRefresh(1) !== resizeObservers.generation) return true;
    if (viewTransitions.docs.some(d => d.wanted())) return true;
    if (intersectionObservers.scheduled) return true;
    if (intersectionObservers.docs.some(d => d.observers.length > 0) && __mrtRefresh(1) !== intersectionObservers.generation) return true;
    return refresh.watchers > 0 && __mrtRefresh(1) !== refresh.generation;
  }
  function refreshTick() {
    refresh.at = -1;
    if (visibility.background) {
      for (const open of refresh.opens.splice(0)) open();
      return;
    }
    __mrtRefresh(3);
    // the animation timeline at the tick's time: the documents with animations restyled at it,
    // then the events of their changes of state (HTML's "update animations and send events")
    const animating = animationsRunning();
    if (refresh.watchers > 0 || animationEvents.enabled || animating) {
      if (animationEvents.enabled || animating) nativeComputed(6, null, "", String(clock.now)); else __mrtRefresh(2);
      refresh.generation = __mrtRefresh(1);
      animationEvents.generation = refresh.generation;
      dispatchAnimationEvents();
    }
    for (const d of viewTransitions.docs.slice()) dispatchAnimationEvents(d.animationEvents());
    // the cross-origin frames inserted since the last tick get their size from this layout, and their
    // runtimes
    for (const open of refresh.opens.splice(0)) open();
    // the scroll steps: the scroll events posted since the last tick (PresShell::PostScrollEvent)
    for (const scroll of refresh.scrolls.splice(0)) {
      try { scroll(); } catch (e) { reportException(e, "uncaught exception in a scroll event:"); }
    }
    // the layout phase's ResizeObserver loop, document by document (a closed window's dropped)
    resizeObservers.scheduled = false;
    resizeObservers.docs = resizeObservers.docs.filter(d => !windowClosed(d.win));
    for (const d of resizeObservers.docs.slice()) {
      if (d.observers.length > 0) d.notify();
    }
    resizeObservers.generation = __mrtRefresh(1);
    // the view transition operations, document by document
    if (viewTransitions.docs.length > 0) {
      viewTransitions.docs = viewTransitions.docs.filter(d => !windowClosed(d.win));
      for (const win of [...viewTransitions.suppressed]) if (windowClosed(win)) viewTransitions.suppressed.delete(win);
      for (const d of viewTransitions.docs.slice()) d.run();
    }
    // the update intersection observations steps (step 19, after the layout phase), each document
    // queueing the task that delivers its entries
    intersectionObservers.scheduled = false;
    intersectionObservers.docs = intersectionObservers.docs.filter(d => !windowClosed(d.win));
    for (const d of intersectionObservers.docs.slice()) {
      if (d.observers.length > 0) d.update();
    }
    intersectionObservers.generation = __mrtRefresh(1);
    // the paint's layout flush: in a scrolled page, what scroll anchoring moved after the changes
    // since the last tick (bridge.js's takeScrollAdjustments); its scroll events go to the next tick,
    // as Gecko's do after its paint
    if (refresh.scrollSync) refresh.scrollSync.run();
    // the paint, after the layout phase (WebGL's queued commands sent)
    const paints = [...refresh.paints];
    refresh.paints.clear();
    for (const paint of paints) {
      try { paint(); } catch (e) { reportException(e, "uncaught exception in a paint:"); }
    }
  }
  // The task due first of the runtime's dedicated workers (bridge.js's Worker, worker.rs), as one of
  // this loop's: running it runs the worker's task on the worker's thread, then hands what the worker
  // posted to the Worker object that owns it (shared.workers, by worker id). Not a timer: its id 0 is
  // never in `timers`. A worker's own global has no workers of its own (no nested workers yet).
  const workers = share("workers", () => new Map());
  function runWorkerTask(id) {
    const out = jsonParse(__mrtWorker(3, id));
    // Each item carries the worker's time (`at`), kept no later than now on this clock.
    //
    // A global's clock leaves out its own waits for the bridge, so the worker's can be ahead of this
    // one: an answer already here would wait for the difference. bridge.js's workerReceive does the
    // same for what comes to a worker.
    const now = clockNow();
    for (const item of out) item.at = mathMin(item.at, now);
    const deliver = workers.get(id);
    if (deliver) deliver(out);
  }
  function workerTask() {
    const w = !isWorker && typeof __mrtWorker === "function" ? __mrtWorker(2, clockNow()) : null;
    return w && { callback: runWorkerTask, args: [w[0]], at: w[1], every: 0, nesting: 0, timeout: false };
  }
  // The earliest timer due, as [id, timer, when it runs], a closed window's dropped on the way, and
  // in a hibernated page the animation frame callbacks left waiting (a document without a PresShell
  // runs none; Gecko runs them once the page is shown); a refresh tick queued first if one is
  // wanted; a worker's task when it is due before every timer. The tick is the next animation
  // frame's, after its callbacks, as Gecko's refresh driver runs them before the layout phase: now
  // when the task that just ran was one of them, else with the earliest frame callback waiting, else
  // 16 ms on.
  // The CSS animation and transition events the flushes reported since the last tick, each at its
  // target (the element; a pseudo-element's at its element, with its name as pseudoElement), as a
  // trusted TransitionEvent or AnimationEvent: Event constructed with a new.target whose prototype
  // is the window's interface prototype, its fields in its record (bridge.js), without invoking a
  // page constructor. Legacy webkit types are the dispatch's (LEGACY_EVENT_TYPES).
  // (`rows`: those of the view transitions' pseudo-elements, from bridge.js)
  function dispatchAnimationEvents(rows = nativeComputed(3, null, "", "")) {
    for (const [node, pseudo, type, name, elapsed] of rows) {
      if (!node || !node.isConnected) continue;
      const doc = node.ownerDocument;
      const win = doc.defaultView || (doc === global.document ? global : null);
      if (!win || windowClosed(win)) continue;
      const iface = type.startsWith("transition") ? "TransitionEvent" : "AnimationEvent";
      const proto = animationEventPrototypes.get(win)?.[iface];
      const newTarget = function () {};
      if (proto) newTarget.prototype = proto;
      // (CSS Animations and Transitions: every one bubbles and none is cancelable)
      const event = proto ? reflectConstruct(Event, [type, { bubbles: true }], newTarget) : new Event(type, { bubbles: true });
      const fields = iface === "TransitionEvent" ? { propertyName: name, elapsedTime: elapsed, pseudoElement: pseudo }
        : { animationName: name, elapsedTime: elapsed, pseudoElement: pseudo };
      // (without bridge.js, as in the bindings tests, there are no such interfaces: own fields)
      if (proto) { objectAssign(recordOf(event), fields); eventsNative.addInterface(event, iface); }
      else setEventFields(event, fields);
      trustEvent(event);
      try { node.dispatchEvent(event); } catch (e) { reportException(e, "uncaught exception in an animation event:"); }
    }
  }
  // The reveal phase of a document's first animation frame, before its frame callbacks: a task of its
  // own here, ahead of the callbacks due at its time (its order is below every other's)
  function revealTick() {
    reveals.at = -1;
    if (visibility.background) return;
    for (const d of reveals.docs.splice(0)) if (d.wanted()) d.run();
  }
  function nextDueTimer() {
    if (reveals.at < 0 && !visibility.background && reveals.docs.some(d => d.wanted())) {
      let at = clock.now + 16;
      for (const t of timers.values()) if (t.frame && t.at < at) at = t.at;
      reveals.at = at;
      // (due as early as the first frame callback, also when that is late)
      objectAssign(timers.get(runtimeTask(addTimer(revealTick, 0, [], false))), { at, order: -1 });
    }
    if (refreshWanted()) {
      let at = clock.now + 16;
      if (clock.ranFrame) at = clock.now;
      else if (!visibility.background) for (const t of timers.values()) if (t.frame && t.at < at) at = mathMax(t.at, clock.now);
      refresh.at = at;
      runtimeTask(addTimer(refreshTick, at - clock.now, [], false));
    }
    // a timeout that waits goes behind the others once (twice, the count is wrong: it runs)
    let next = null;
    let idle = null;
    const waited = new Set();
    for (;;) {
      next = null;
      idle = null;
      let nextNonPoll = null;
      let idleTimeoutDue = false;
      for (const [id, t] of timers) {
        if (windowClosed(t.win)) { timers.delete(id); continue; }
        if (t.frame && (visibility.background || viewTransitions.suppressed.has(t.win))) continue;
        const at = dueAt(id, t);
        if (t.idle) {
          if (!idle || at < idle[2]) idle = [id, t, at];
          continue;
        }
        if (!next || runsBefore(at, t, next[2], next[1])) next = [id, t, at];
        if (!t.networkPoll && (!nextNonPoll || runsBefore(at, t, nextNonPoll[2], nextNonPoll[1]))) nextNonPoll = [id, t, at];
        if (t.idleTimeout && at <= clock.now) idleTimeoutDue = true;
      }
      // Poll deadlines say when to check a job, before we know if a response
      // task exists. Let expired idle timeouts and earlier ready work run
      // through the normal queue before catching up these speculative polls.
      if (idleTimeoutDue && next?.[1].networkPoll) next = nextNonPoll;
      if (!next || !timeoutWaits(next[1]) || waited.has(next[0])) break;
      waited.add(next[0]);
      next[1].order = clock.next++;
    }
    // the owner's input goes ahead of a task queued before it came (queueInputTask), but not of the
    // refresh driver's (Gecko's Vsync priority is above InputHigh)
    if (next && next[1].ahead === undefined && !next[1].frame && next[1].callback !== refreshTick && next[1].callback !== revealTick) {
      for (const [id, t] of timers) if (t.ahead !== undefined && next[1].order < t.ahead) { next = [id, t, t.at]; break; }
    }
    const w = workerTask();
    if (w && (!next || w.at < next[2])) next = [0, w, w.at];
    // Idle work uses the gap before the next task. An expired idle timeout
    // is an ordinary timer and has already been considered above.
    if (idle) {
      const at = mathMax(idle[2], clockNow());
      if (!next || at < next[2]) {
        idle[1].args[0] = next ? mathMin(50, next[2] - at) : 50;
        return idle;
      }
    }
    return next;
  }
  // A handler that is not a function is a string (or a TrustedScript), compiled when the timer runs
  // (nsGlobalWindowInner::SetTimeoutOrInterval's string handler): checked against the document's
  // Trusted Types when it is set, evaluated in the global scope, with no second check. In a window it
  // is named after the place that set the timer, the first frame outside the glue
  // (WindowScriptTimeoutHandler::Call: its mCaller's file and line); a worker's still runs in an
  // eval.
  // (a window's string handler keeps its source on the timer, [code, file, line], which a checkpoint
  // saves: stringTimer)
  const stringTimer = (code, file, line) =>
    () => __mrtClassicScript(code, file, line, 0, undefined, undefined, "uncaught exception in a timer:");
  const timerHandler = (callback, sink) => {
    if (typeof callback === "function") return [callback];
    const scope = isWorker ? "WorkerGlobalScope" : "Window";
    const code = global.__mrt.trustedTypes.compliant(callback, "TrustedScript", `${scope} ${sink}`, `${scope}.${sink}`);
    if (!isWorker) {
      const caller = String(new Error().stack).split("\n").map(f => /@(.*):(\d+):\d+$/.exec(f))
        .find(at => at && at[1] !== "bridge.js" && at[1] !== "prelude.js");
      const source = [code, caller ? caller[1] : "", caller ? +caller[2] : 1];
      return [stringTimer(...source), source];
    }
    return [() => { global.__mrt.trustedTypes.exemptNextEval(); (0, eval)(code); }];
  };
  // setTimeout and setInterval: a page timer over the handler, with a string's source
  const setTimer = (callback, ms, args, repeat, sink) => {
    const [handler, source] = timerHandler(callback, sink);
    const id = pageTimer(addTimer(handler, ms, args, repeat, true));
    if (source) timers.get(id).source = source;
    return id;
  };
  // Where a timer's uncaught exception is reported: a page's callback at its realm's window (an
  // animation frame's: the callback its task calls, `reportAt`), a string's or the runtime's own
  // task at the timer's window
  const timerRealm = t => t.reportAt ?? (t.page && typeof t.callback === "function" ? t.callback : t.win || global);
  // a timer that calls page code (runTimers and runNextTimer count it as a callback)
  const pageTimer = id => {
    timers.get(id).page = true;
    return id;
  };
  const clearTimer = id => {
    const timer = timers.get(id);
    if (timer && !timer.idle && !timer.idleTimeout) timers.delete(id);
  };
  define(global, "setTimeout", (callback, ms, ...args) => setTimer(callback, ms, args, false, "setTimeout"));
  define(global, "setInterval", (callback, ms, ...args) => setTimer(callback, ms, args, true, "setInterval"));
  define(global, "clearTimeout", id => clearTimer(id));
  define(global, "clearInterval", id => clearTimer(id));
  // an animation frame callback: a timer 16 ms on, marked as a frame's (the refresh tick follows it)
  // (the page's callback is kept as `frameCallback`, which a checkpoint saves: frameTimer)
  // (a binding name of its own, which the checkpoint's runtime rules name: RUNTIME_RULES "timers")
  const frameTimer = timerFrameCallback => () => timerFrameCallback(clock.now);
  define(global, "requestAnimationFrame", callback => {
    const id = pageTimer(addTimer(frameTimer(callback), 16, [], false));
    const t = timers.get(id);
    t.frame = true;
    t.frameCallback = callback;
    if (callback !== null && (typeof callback === "object" || typeof callback === "function")) t.reportAt = callback;
    return id;
  });
  // A persistent checkpoint's timers (task e39c6, src/checkpoint/restore.js), put back on a restored
  // page before any page code runs: each [id, saved] keeps its id, due time on the page's clock (moved
  // to the saved time), delay, interval, nesting level and queue order; `next` is the saved clock's
  // next id. The callback is made again from what was saved: a page function ("function"), a string
  // handler's source ("string"), an animation frame's callback ("frame"), or a native callback of the
  // browser's own timeout (AbortSignal.timeout's, "native"). Throws on anything else.
  const restoreTimers = (next, list) => {
    // (a worker's own timers too, task 355af)
    if (!numberIsInteger(next) || next < 1) throw new TypeError("checkpoint timers");
    for (const [id, saved] of list) {
      const { kind, callback, args, source } = saved;
      if (!numberIsInteger(id) || id < 1 || id >= next || timers.has(id) || !arrayIsArray(args)) throw new TypeError("checkpoint timer");
      const fields = ["at", "delay", "every", "nesting", "priority", "order"];
      if (fields.some(f => typeof saved[f] !== "number" || !numberIsFinite(saved[f]) || saved[f] < 0)) throw new TypeError("checkpoint timer");
      const t = { args, at: saved.at, delay: saved.delay, every: saved.every, win: global, nesting: saved.nesting,
        timeout: !!saved.timeout, priority: saved.priority, order: saved.order };
      if (kind === "function" && typeof callback === "function") t.callback = callback;
      else if (kind === "string" && arrayIsArray(source) && source.length === 3) { t.callback = stringTimer(...source); t.source = source; }
      else if (kind === "frame") {
        t.callback = frameTimer(callback);
        t.frame = true;
        t.frameCallback = callback;
        if (callback !== null && (typeof callback === "object" || typeof callback === "function")) t.reportAt = callback;
      } else if ((kind === "native" || kind === "runtime") && typeof callback === "function") t.callback = callback;
      else throw new TypeError("checkpoint timer");
      // ("runtime": a task of the runtime's own the loader made again, as a message between the page
      // and a worker, task 355af, or an idle request's task, task 80601: `idle` its idle task,
      // `idleTimeout` its timeout's)
      if (kind !== "native" && kind !== "runtime") t.page = true;
      if (kind === "runtime" && saved.idle === true) t.idle = true;
      if (kind === "runtime" && saved.idleTimeout === true) t.idleTimeout = true;
      timers.set(id, t);
    }
    if (next > clock.next) clock.next = next;
  };
  define(global, "cancelAnimationFrame", id => clearTimer(id));
  define(global, "queueMicrotask", callback => { promiseResolve().then(callback); });
  define(global, "performance", { now: clockNow });

  // An interval's next run, counted from now, the time its callback runs (its nesting level up by
  // one, to the clamp level, and its delay clamped as a timeout's: TimeoutManager::RescheduleTimeout),
  // or the timer gone.
  function rescheduleOrDelete(id, t) {
    if (!t.every) {
      timers.delete(id);
      return;
    }
    if (t.timeout && t.nesting < CLAMP_NESTING_LEVEL) t.nesting += 1;
    t.at = clock.now + (t.timeout ? clampedDelay(t.every, t.nesting) : t.every);
  }

  // Timer `id`, due at `at` (nextDueTimer's), is about to run: the clock is read, and a background
  // timeout outside its window's last batch starts a new one, which schedules the window's
  // executor again 1 s on (RunTimeout's MaybeSchedule at its start).
  function startTimer(id, t, at) {
    clock.taskAt = clockNow();
    if (!backgroundTimeout(t)) return;
    const batch = visibility.batches.get(t.win);
    if (batch && t.at <= batch.at && id < batch.next) return;
    visibility.batches.set(t.win, { at, next: clock.next });
    visibility.gates.set(t.win, at + BACKGROUND_TIMEOUT_MS);
  }

  // Runs due timers in time order, then priority and queue order, until none is left due by now
  // and before `limit` ms. Returns how many callbacks ran.
  function runTimers(limit) {
    let ran = 0;
    for (;;) {
      const next = nextDueTimer();
      if (!next || next[2] > limit || next[2] > clockNow()) return ran;
      const [id, t, at] = next;
      startTimer(id, t, at);
      const nesting = t.nesting;
      rescheduleOrDelete(id, t);
      ranTask(t);
      clock.ranFrame = !!t.frame;
      // (an animation frame callback or the refresh tick is running, up to the frame's paint)
      clock.inFrame = clock.ranFrame || t.callback === refreshTick;
      ran++;
      const outer = clock.nesting;
      clock.nesting = t.timeout ? nesting : 0;
      if (t.page) enterCallback();
      if (typeof t.callback === "function") invokeReporting(timerRealm(t), t.callback, undefined, t.args, "uncaught exception in a timer:");
      if (t.page) leaveCallback();
      clock.nesting = outer;
      clock.inFrame = false;
    }
  }

  // One due timer (the earliest), for the driver's stepwise loop (Page::run_timers_stepwise): 1 if
  // one ran, 0 if none is left before `limit`. The driver waits until it is due on the clock; one run
  // sooner (a worker's, whose clock lags its page's a little) starts late on neither.
  function runNextTimer(limit) {
    const next = nextDueTimer();
    if (!next || next[2] > limit) return 0;
    const [id, t, at] = next;
    if (clock.profile) { clock.lastRun = t; clock.lastLate = clockNow() - at; }
    startTimer(id, t, at);
    const nesting = t.nesting;
    rescheduleOrDelete(id, t);
    ranTask(t);
    clock.ranFrame = !!t.frame;
    clock.inFrame = clock.ranFrame || t.callback === refreshTick;
    const outer = clock.nesting;
    clock.nesting = t.timeout ? nesting : 0;
    // A page's timer is a callback of its own; the runtime's own tasks are not, the page code they
    // call counts itself. Its microtasks run at the timer's nesting level (the handler's Call ends
    // with the checkpoint, before nsGlobalWindowInner::RunTimeoutHandler puts the level back), so
    // a timeout set in one is nested one deeper.
    if (t.page) enterCallback();
    if (typeof t.callback === "function") invokeReporting(timerRealm(t), t.callback, undefined, t.args, "uncaught exception in a timer:");
    if (t.page) leaveCallback();
    clock.nesting = outer;
    clock.inFrame = false;
    return 1;
  }

  // ---- CSSStyleDeclaration, CSSStyleProperties: element.style and getComputedStyle ----

  // CSSStyleDeclaration and CSSStyleProperties are the C++ layer's (native_style.h, task bd9f6):
  // registry interfaces whose objects are native legacy platform objects over a backend (an element's
  // style attribute, its computed values, or a CSS rule's declarations through the CSSOM piece's
  // backend object, __mrt.makeDeclaration), with one native accessor pair per property name of
  // release Firefox. element.style (HTMLElement, SVGElement) and getComputedStyle are native too.
  // The names go on the global here, where its key order has them: CSSStyleProperties as an accessor
  // that makes the interface, and its 1,159 accessor pairs, on first read, as Gecko makes an
  // interface's prototype on first use. A computed declaration takes an Element.animate() animation's
  // value through the adapter __mrt.animatedStyle (below).
  const nativeMakeDeclaration = !isWorker ? global.__mrtMakeDeclaration : null;
  // (and bridge.js's AbstractRange, StaticRange and Range, native_ranges.h)
  const lazyInterfaceName = !isWorker ? global.__mrtLazyInterfaceName : null;
  if (!isWorker) delete global.__mrtLazyInterfaceName;
  if (!isWorker) {
    delete global.__mrtMakeDeclaration;
    global.__mrtNativeInterface("CSSStyleDeclaration");
    lazyInterfaceName("CSSStyleProperties");
    nativeNodeMember("HTMLElement", "style");
    nativeNodeMember("SVGElement", "style");
    define(global, "getComputedStyle", global.__mrtGetComputedStyle);
    delete global.__mrtGetComputedStyle;
  }

  // ---- classList, and the ChildNode and ParentNode helpers ----

  // DOMException and QuotaExceededError are native (mrt_js.cpp's native_interfaces.h, task 8cf71):
  // their names are put on the global here, where the global's key order has them, and the prelude
  // keeps its own reference for what it throws.
  const nativeInterface = global.__mrtNativeInterface;
  delete global.__mrtNativeInterface;
  const DOMException = nativeInterface("DOMException");
  nativeInterface("QuotaExceededError");

  // DOMTokenList is the C++ layer's (native_lists.h, task e9dce): a list over its element's attribute,
  // one per element and attribute ([SameObject]), named on the global here, where its key order has
  // it. The HTML elements' token-list attributes (relList, sizes, htmlFor, sandbox) are native too
  // (native_html.h's "tokens" reflected kind, task bd9f6).
  // (the JS lists made WeakMaps here, which put the engine's lazily resolved class on a frame's global
  // at this place: kept for the key order the fixture pins, until stage 8)
  void WeakMap;
  nativeInterface("DOMTokenList");
  if (!isWorker) nativeNodeMember("Element", "classList");
  // DOMImplementation and document.implementation are the C++ layer's (native_nodes.h, task 13f40);
  // the interface's name goes on the global here, where the global's key order has it
  if (!isWorker) {
    nativeInterface("DOMImplementation");
    nativeNodeMember("Document", "implementation");
  }
  // DOMParser is the C++ layer's (native_nodes.h, task 13f40); its name goes on the global here
  if (!isWorker) nativeInterface("DOMParser");

  // Interfaces made on first use, as a Firefox window makes its interface objects (its resolve hook,
  // WebIDLGlobalNameHash): a page that never names them pays nothing for them (GAPS D9). The names
  // are on the global from the start (`in` and `typeof` see them); reading one runs `make`, which
  // defines the whole group.
  // the lazy globals whose constructors register their objects (brand), for their receiver checks
  const GUARDED_LAZY_INTERFACES = {
    __proto__: null, Animation: true, KeyframeEffect: true, ByteLengthQueuingStrategy: true, CountQueuingStrategy: true,
    ReadableStream: true, ReadableStreamDefaultController: true, ReadableStreamDefaultReader: true, TextDecoder: true,
    TextEncoder: true, TransformStreamDefaultController: true, WritableStream: true, WritableStreamDefaultController: true,
    WritableStreamDefaultWriter: true,
  };
  // `guarded`: more names whose members are guarded once made (bridge.js's GUARDED_INTERFACES).
  // Returns the maker, which a caller runs itself when something other than a name needs the group.
  // (task d1db6) the names of __mrt.madeOnce (below), as checkpoint bootstrap.js MADE_ONCE lists them
  const MADE_ONCE_NAMES = ["trustedTypes", "crypto.subtle", "scheduler", "navigator.locks", "navigator.clipboard", "navigator.permissions",
    "navigator.storage", "navigator.userActivation", "cssRuleListHandler", "adoptedHandler"];
  // The object the window made once under `key`, or null when it is not made yet. The table is read
  // through __mrt, its only path: a binding of it here would be a second one, which a checkpoint's
  // walk of the runtime's state (runtime.js) would name differently at the baseline and at a save.
  const madeOnceObject = key => {
    const mrt = objectGetOwnPropertyDescriptor(global, "__mrt");
    const table = mrt && mrt.value ? objectGetOwnPropertyDescriptor(mrt.value, "madeOnce") : undefined;
    const entry = table && table.value ? objectGetOwnPropertyDescriptor(table.value, key) : undefined;
    const object = entry && entry.value && typeof entry.value[0] === "function" ? entry.value[0]() : null;
    return object !== null && typeof object === "object" ? object : null;
  };
  const lazyGlobals = (names, make, guarded = []) => {
    let made = false;
    // the members of those whose objects are registered (GUARDED_LAZY_INTERFACES) are guarded once made
    const ensure = () => {
      if (made) return;
      made = true;
      // (task d1db6) the objects the window makes once (__mrt.madeOnce) not made yet: those `make`
      // makes are recorded with the group (plain loops: the page may have changed Array's methods)
      const madeOnceBefore = [];
      for (let k = 0; checkpointMade && k < MADE_ONCE_NAMES.length; k++) {
        if (!madeOnceObject(MADE_ONCE_NAMES[k])) madeOnceBefore[madeOnceBefore.length] = MADE_ONCE_NAMES[k];
      }
      make();
      for (const name of names) {
        const C = GUARDED_LAZY_INTERFACES[name] === true || guarded.includes(name) ? global[name] : undefined;
        if (typeof C === "function" && C.prototype) guardInterface(C.prototype, name);
        const d = objectGetOwnPropertyDescriptor(global, name);
        if (d !== undefined && typeof d.value === "function" && nameInterface(d.value) !== d.value) replaceInterfaceObjects(global);
      }
      // (task b9d00) the group as made, for a checkpoint of a window that made it after its baseline,
      // and (task d1db6) the objects made once it made, by their checkpoint names
      if (checkpointMade) {
        checkpointMade(names);
        for (let k = 0; k < madeOnceBefore.length; k++) {
          const object = madeOnceObject(madeOnceBefore[k]);
          if (object) checkpointMade(["%made." + madeOnceBefore[k] + "%"], object);
        }
      }
    };
    for (const name of names) {
      ownRealm.lazy[name] = ensure;
      defineOwn(global, name, {
        configurable: true,
        enumerable: false,
        get() { ensure(); return global[name]; },
        set(v) { ensure(); define(global, name, v); },
      });
    }
    return ensure;
  };

  // (task 80601) what the streams piece gives a persistent checkpoint: `state`, a CompressionStream's
  // or DecompressionStream's state, or its TransformStream's codec (null for any other object);
  // `make`, which makes one again; (task 11b1a) `over`, which puts one made bare over its saved stream
  const compressionHooks = { __proto__: null, state: null, make: null, over: null };
  // (task 3ccb9) and for the streams: `bytes`, a closed stream of one chunk; `is`, whether a value is
  // one of the stream objects; (task 11b1a) `step`, a runtime closure of a stream's [kind, args] (null
  // for any other function); `makeStep`, which makes one again, and `fill`, which gives it its args;
  // `readAll`, a stream's bytes read to its end (a Response body)
  const streamHooks = { __proto__: null, bytes: null, is: null, step: null, makeStep: null, fill: null, readAll: null };
  const makeStreams = lazyGlobals(["ReadableStream", "ReadableStreamDefaultReader", "ReadableStreamDefaultController", "WritableStream",
    "WritableStreamDefaultWriter", "WritableStreamDefaultController", "TransformStream", "TransformStreamDefaultController",
    "CountQueuingStrategy", "ByteLengthQueuingStrategy", "TextEncoder", "TextDecoder", "TextDecoderStream", "TextEncoderStream",
    "CompressionStream", "DecompressionStream"], () => {
    // @PIECE streams
    // ---- streams (dom/streams, the WHATWG Streams standard) ----
    //
    // ReadableStream with its default controller and reader, WritableStream, TransformStream, pipes,
    // tee and async iteration, by the standard's algorithms (Gecko's dom/streams follows them with
    // the same names). Not built (GAPS B27): byte streams and BYOB readers, abort signals on pipes,
    // and backpressure between a transform's two sides (a write goes straight to the transform).
    //
    // A stream's algorithms are data (task 3ccb9), so a persistent checkpoint saves a stream as its
    // objects' own properties: the page's source, sink or transformer object, which the algorithms
    // call; a size algorithm as the page's function or the name of the runtime's ("one",
    // "byteLength"); a TransformStream's own algorithms as the stream itself on its controllers
    // (`_transform`), run by its kind (the page's transformer, or the runtime's text and compression
    // codecs); a read or write request as the resolving functions of its promise.
    //
    // The closures still made for a stream are steps (task 11b1a): an algorithm's reaction in flight,
    // a tee's, an async iterator's, ReadableStream.from's and a pipe's steps, a body being read. A
    // step is a function made by `step(kind, ...args)`, which runs STEPS[kind] over its args (the
    // objects it works on, the state of a tee, pipe or iterator as a plain object) and its call's
    // arguments. A save keeps a step as its kind and args, and the restored runtime makes it again
    // (`makeStep`), so a reaction in flight on a page promise and a tee or pipe go on after a restore.
    const streamError = msg => new TypeError(msg);
    const newPromise = () => { let onResolve, onReject; const promise = new Promise((a, b) => { onResolve = a; onReject = b; }); return { promise, resolve: onResolve, reject: onReject }; };
    // (task 11b1a) a step -> [kind, args]
    const streamSteps = new WeakMap();
    // (filled below, once the classes exist)
    const STEPS = { __proto__: null };
    const step = (kind, ...args) => {
      // (anonymous, as the closures it stands for were)
      const fn = [(...more) => STEPS[kind](...args, ...more)][0];
      streamSteps.set(fn, [kind, args]);
      return fn;
    };
    streamHooks.step = fn => streamSteps.get(fn) || null;
    // (made with no args, which a restore gives it once every object exists: `fill`)
    streamHooks.makeStep = kind => {
      if (typeof kind !== "string" || !(kind in STEPS)) throw new TypeError("checkpoint stream step");
      return step(kind);
    };
    streamHooks.fill = (fn, args) => {
      const made = streamSteps.get(fn);
      if (!made || made[1].length || !arrayIsArray(args)) throw new TypeError("checkpoint stream step");
      for (const arg of args) made[1].push(arg);
    };
    // A reaction on `p` (a step or none). Its promise is always made: a `then` whose result the
    // caller drops would make none, and a save cannot make such a reaction again.
    const react = (p, onFulfilled, onRejected) => reflectApply(promiseThen, p, [onFulfilled, onRejected]);
    // a promise whose rejection the runtime handles by ignoring it
    const settled = p => { react(p, undefined, step("ignore")); return p; };
    // The queuing strategies' size functions, one per realm (the spec's "count queuing strategy size
    // function" and "byte length queuing strategy size function"), and a strategy's size algorithm:
    // the page's function, or the name of one of these (also for no size: every chunk counts one)
    const countSize = { size() { return 1; } }.size;
    const byteLengthSize = { size(chunk) { return chunk.byteLength; } }.size;
    const sizeOf = strategy => {
      const size = strategy ? strategy.size : undefined;
      return typeof size !== "function" || size === countSize ? "one" : size === byteLengthSize ? "byteLength" : size;
    };
    const chunkSize = (size, chunk) => (size === "one" ? 1 : size === "byteLength" ? chunk.byteLength : size(chunk));
    const highWaterMark = (strategy, d) => {
      const h = strategy && strategy.highWaterMark !== undefined ? Number(strategy.highWaterMark) : d;
      if (numberIsNaN(h) || h < 0) throw new RangeError("Invalid highWaterMark");
      return h;
    };
    // a read request (ReadableStreamDefaultReader's read()): its promise's resolving functions
    const readChunk = (request, value) => request.resolve({ done: false, value });
    const readClose = request => request.resolve({ done: true, value: undefined });

    // ReadableStreamClose, ReadableStreamError
    function readableStreamClose(stream) {
      stream._state = "closed";
      const reader = stream._reader;
      if (!reader) return;
      reader._closed.resolve(undefined);
      for (const r of reader._readRequests.splice(0)) readClose(r);
    }
    function readableStreamError(stream, e) {
      stream._state = "errored";
      stream._storedError = e;
      const reader = stream._reader;
      if (!reader) return;
      reader._closed.reject(e);
      settled(reader._closed.promise);
      for (const r of reader._readRequests.splice(0)) r.reject(e);
    }
    // ReadableStreamCancel
    function readableStreamCancel(stream, reason) {
      stream._disturbed = true;
      if (stream._state === "closed") return promiseResolve(undefined);
      if (stream._state === "errored") return promiseReject(stream._storedError);
      readableStreamClose(stream);
      return react(stream._controller._cancelSteps(reason), step("undefined"));
    }

    class ReadableStreamDefaultController {
      constructor(stream, source, strategy) {
        brand(this, ReadableStreamDefaultController);
        this._stream = stream;
        this._source = source;
        // (the TransformStream whose readable side this is: its cancel algorithm)
        this._transform = null;
        this._queue = [];
        this._queueTotalSize = 0;
        this._strategySize = sizeOf(strategy);
        this._strategyHWM = highWaterMark(strategy, 1);
        this._started = this._pulling = this._pullAgain = this._closeRequested = false;
      }
      get desiredSize() {
        const state = this._stream._state;
        return state === "errored" ? null : state === "closed" ? 0 : this._strategyHWM - this._queueTotalSize;
      }
      _canCloseOrEnqueue() { return !this._closeRequested && this._stream._state === "readable"; }
      close() {
        if (!this._canCloseOrEnqueue()) throw streamError("ReadableStreamDefaultController.close: The stream is not in a state that permits close");
        this._closeRequested = true;
        if (this._queue.length === 0) { this._clearAlgorithms(); readableStreamClose(this._stream); }
      }
      enqueue(chunk) {
        if (!this._canCloseOrEnqueue()) throw streamError("ReadableStreamDefaultController.enqueue: Enqueue is not permitted");
        const reader = this._stream._reader;
        if (reader && reader._readRequests.length > 0) {
          readChunk(reader._readRequests.shift(), chunk);
        } else {
          let size;
          try { size = chunkSize(this._strategySize, chunk); } catch (e) { this._error(e); throw e; }
          this._queue.push({ value: chunk, size });
          this._queueTotalSize += size;
        }
        this._callPullIfNeeded();
      }
      error(e) { this._error(e); }
      _error(e) {
        if (this._stream._state !== "readable") return;
        this._queue = [];
        this._queueTotalSize = 0;
        this._clearAlgorithms();
        readableStreamError(this._stream, e);
      }
      _clearAlgorithms() { this._source = {}; this._transform = null; }
      _shouldCallPull() {
        if (!this._canCloseOrEnqueue() || !this._started) return false;
        const reader = this._stream._reader;
        if (reader && reader._readRequests.length > 0) return true;
        return this.desiredSize > 0;
      }
      _callPullIfNeeded() {
        if (!this._shouldCallPull()) return;
        if (this._pulling) { this._pullAgain = true; return; }
        this._pulling = true;
        const source = this._source;
        let result;
        try { result = typeof source.pull === "function" ? source.pull.call(source, this) : undefined; } catch (e) { this._error(e); return; }
        react(promiseResolve(result), step("pulled", this), step("readableError", this));
      }
      _start() {
        const source = this._source;
        let result;
        try { result = typeof source.start === "function" ? source.start.call(source, this) : undefined; } catch (e) { this._error(e); throw e; }
        react(promiseResolve(result), step("readableStarted", this), step("readableError", this));
      }
      _cancelSteps(reason) {
        this._queue = [];
        this._queueTotalSize = 0;
        const source = this._source, transform = this._transform;
        let result;
        try {
          // (a TransformStream's readable side: its transformer's cancel, or its writable side errored)
          if (transform) {
            const transformer = transform._transformer;
            result = transformer && typeof transformer.cancel === "function" ? transformer.cancel.call(transformer, reason) :
              writableStreamError(transform.writable, reason);
          } else {
            result = typeof source.cancel === "function" ? source.cancel.call(source, reason) : undefined;
          }
        } catch (e) { return promiseReject(e); }
        this._clearAlgorithms();
        return promiseResolve(result);
      }
      _pullSteps(readRequest) {
        if (this._queue.length > 0) {
          const { value, size } = this._queue.shift();
          this._queueTotalSize = mathMax(0, this._queueTotalSize - size);
          if (this._closeRequested && this._queue.length === 0) { this._clearAlgorithms(); readableStreamClose(this._stream); }
          else this._callPullIfNeeded();
          readChunk(readRequest, value);
        } else {
          this._stream._reader._readRequests.push(readRequest);
          this._callPullIfNeeded();
        }
      }
    }

    class ReadableStreamDefaultReader {
      constructor(stream) {
        brand(this, ReadableStreamDefaultReader);
        if (!(stream instanceof ReadableStream)) throw streamError("ReadableStreamDefaultReader constructor: Argument 1 does not implement interface ReadableStream.");
        if (stream._reader) throw streamError("ReadableStreamDefaultReader constructor: Cannot create a new reader for a readable stream already locked by another reader.");
        this._stream = stream;
        this._readRequests = [];
        stream._reader = this;
        this._closed = newPromise();
        if (stream._state === "closed") this._closed.resolve(undefined);
        else if (stream._state === "errored") { this._closed.reject(stream._storedError); settled(this._closed.promise); }
      }
      get closed() { return this._closed.promise; }
      read() {
        const stream = this._stream;
        if (!stream) return promiseReject(streamError("ReadableStreamDefaultReader.read: Reader is released"));
        stream._disturbed = true;
        if (stream._state === "closed") return promiseResolve({ done: true, value: undefined });
        if (stream._state === "errored") return promiseReject(stream._storedError);
        const { promise, resolve, reject } = newPromise();
        stream._controller._pullSteps({ resolve, reject });
        return promise;
      }
      cancel(reason) {
        if (!this._stream) return promiseReject(streamError("ReadableStreamDefaultReader.cancel: Reader is released"));
        return readableStreamCancel(this._stream, reason);
      }
      releaseLock() {
        const stream = this._stream;
        if (!stream) return;
        const e = streamError("Releasing lock");
        if (stream._state === "readable") this._closed.reject(e);
        else this._closed = { promise: promiseReject(e) };
        settled(this._closed.promise);
        for (const r of this._readRequests.splice(0)) r.reject(e);
        stream._reader = null;
        this._stream = null;
      }
    }

    class ReadableStream {
      constructor(source = undefined, strategy = {}) {
        brand(this, ReadableStream);
        if (source === null) throw streamError("ReadableStream constructor: Value can't be converted to a dictionary.");
        source = source === undefined ? {} : source;
        if (source.type !== undefined && String(source.type) === "bytes") global.__mrt.stub("ReadableStream(bytes)");
        this._state = "readable";
        this._reader = null;
        this._storedError = undefined;
        this._disturbed = false;
        this._controller = new ReadableStreamDefaultController(this, source, strategy);
        this._controller._start();
      }
      get locked() { return !!this._reader; }
      getReader(options = {}) {
        if (options && options.mode !== undefined) {
          if (String(options.mode) !== "byob") throw streamError("ReadableStream.getReader: 'mode' member of ReadableStreamGetReaderOptions is not a valid value.");
          throw streamError("ReadableStream.getReader: Cannot get a BYOB reader for a stream that is not a byte stream.");
        }
        return new ReadableStreamDefaultReader(this);
      }
      cancel(reason) {
        if (this._reader) return promiseReject(streamError("ReadableStream.cancel: Cannot cancel a stream locked by a reader."));
        return readableStreamCancel(this, reason);
      }
      pipeThrough(transform, options = {}) {
        if (this._reader) throw streamError("ReadableStream.pipeThrough: Cannot pipe from a locked stream.");
        if (transform.writable._writer) throw streamError("ReadableStream.pipeThrough: Cannot pipe to a locked stream.");
        settled(readableStreamPipeTo(this, transform.writable, options));
        return transform.readable;
      }
      pipeTo(dest, options = {}) {
        if (this._reader) return promiseReject(streamError("ReadableStream.pipeTo: Cannot pipe from a locked stream."));
        if (!(dest instanceof WritableStream)) return promiseReject(streamError("ReadableStream.pipeTo: Argument 1 does not implement interface WritableStream."));
        if (dest._writer) return promiseReject(streamError("ReadableStream.pipeTo: Cannot pipe to a locked stream."));
        return readableStreamPipeTo(this, dest, options);
      }
      // ReadableStreamDefaultTee: both branches get every chunk; a branch's pull reads from the source.
      // Its state is a plain object its steps share (task 11b1a).
      tee() { return readableStreamTee(this); }
      // The async iterator: its methods are steps over its reader (task 11b1a)
      values(options = {}) { return readableStreamValues(this, options); }
      [Symbol.asyncIterator](options) { return this.values(options); }
      // a stream over the page's iterator, which its source's steps take (task 11b1a)
      static from(iterable) {
        const it = iterable[Symbol.asyncIterator] ? iterable[Symbol.asyncIterator]() : iterable[Symbol.iterator]();
        return new ReadableStream({ pull: step("fromPull", it), cancel: step("fromCancel", it) }, { highWaterMark: 0 });
      }
    }

    function readableStreamTee(stream) {
      const reader = new ReadableStreamDefaultReader(stream);
      const tee = { stream, reader, reading: false, canceled1: false, canceled2: false, reason1: undefined, reason2: undefined,
        branch1: null, branch2: null, cancelDone: newPromise() };
      const pull = step("teePull", tee);
      tee.branch1 = new ReadableStream({ pull, cancel: step("teeCancel", tee, 1) });
      tee.branch2 = new ReadableStream({ pull, cancel: step("teeCancel", tee, 2) });
      react(reader.closed, undefined, step("teeClosed", tee));
      return [tee.branch1, tee.branch2];
    }
    function readableStreamValues(stream, options) {
      const iteration = { reader: new ReadableStreamDefaultReader(stream), preventCancel: !!(options && options.preventCancel) };
      const iterator = { next: step("iteratorNext", iteration), return: step("iteratorReturn", iteration) };
      iterator[Symbol.asyncIterator] = step("self", iterator);
      return iterator;
    }

    // ReadableStreamPipeTo, one chunk at a time: its state is a plain object its steps share (task 11b1a)
    function readableStreamPipeTo(source, dest, options) {
      const pipe = { reader: source.getReader(), writer: dest.getWriter(), preventClose: !!options.preventClose,
        preventAbort: !!options.preventAbort, preventCancel: !!options.preventCancel };
      source._disturbed = true;
      return react(STEPS.pipeStep(pipe), step("pipeDone", pipe), step("pipeFailed", pipe));
    }

    class WritableStreamDefaultController {
      constructor(stream, sink, strategy) {
        brand(this, WritableStreamDefaultController);
        this._stream = stream;
        this._sink = sink;
        // (the TransformStream whose writable side this is: its write, close and abort algorithms)
        this._transform = null;
        this._queue = [];
        this._queueTotalSize = 0;
        this._strategySize = sizeOf(strategy);
        this._strategyHWM = highWaterMark(strategy, 1);
        this._started = false;
        this._abortController = global.AbortController ? new global.AbortController() : null;
      }
      get signal() { return this._abortController ? this._abortController.signal : undefined; }
      error(e) { if (this._stream._state === "writable") writableStreamError(this._stream, e); }
      get _desiredSize() { return this._strategyHWM - this._queueTotalSize; }
      // WritableStreamDefaultControllerAdvanceQueueIfNeeded: one write or the close at a time
      _advance() {
        const stream = this._stream;
        if (!this._started || stream._inFlight || stream._state === "errored" || this._queue.length === 0) return;
        const item = this._queue.shift();
        const sink = this._sink, transform = this._transform;
        stream._inFlight = item;
        let result;
        try {
          if (transform) result = item.close ? transformClose(transform) : transformWrite(transform, item.chunk);
          else {
            result = item.close ? (typeof sink.close === "function" ? sink.close.call(sink) : undefined)
              : (typeof sink.write === "function" ? sink.write.call(sink, item.chunk, this) : undefined);
          }
        } catch (e) { result = promiseReject(e); }
        react(promiseResolve(result), step("written", this, item), step("writeFailed", this, item));
      }
    }
    function writableStreamError(stream, e) {
      if (stream._state === "errored") return;
      stream._state = "errored";
      stream._storedError = e;
      const c = stream._controller;
      for (const item of c._queue.splice(0)) { item.promise.reject(e); settled(item.promise.promise); }
      if (stream._writer) { stream._writer._closed.reject(e); settled(stream._writer._closed.promise); }
    }

    class WritableStreamDefaultWriter {
      constructor(stream) {
        brand(this, WritableStreamDefaultWriter);
        if (stream._writer) throw streamError("WritableStreamDefaultWriter constructor: Cannot create a new writer for a writable stream already locked by another writer.");
        this._stream = stream;
        stream._writer = this;
        this._closed = newPromise();
        if (stream._state === "closed") this._closed.resolve(undefined);
        else if (stream._state === "errored") { this._closed.reject(stream._storedError); settled(this._closed.promise); }
      }
      get closed() { return this._closed.promise; }
      get ready() { return this._stream && this._stream._state === "errored" ? promiseReject(this._stream._storedError) : promiseResolve(undefined); }
      get desiredSize() {
        if (!this._stream) throw streamError("WritableStreamDefaultWriter.desiredSize: Writer is released");
        const s = this._stream;
        return s._state === "errored" ? null : s._state === "closed" ? 0 : s._controller._desiredSize;
      }
      write(chunk) {
        const stream = this._stream;
        if (!stream) return promiseReject(streamError("WritableStreamDefaultWriter.write: Writer is released"));
        if (stream._state === "errored") return promiseReject(stream._storedError);
        if (stream._state !== "writable" || stream._closeRequested) return promiseReject(streamError("WritableStreamDefaultWriter.write: Cannot write to a closing or closed stream"));
        const c = stream._controller;
        let size;
        try { size = chunkSize(c._strategySize, chunk); } catch (e) { writableStreamError(stream, e); return promiseReject(e); }
        const promise = newPromise();
        c._queue.push({ chunk, size, promise });
        c._queueTotalSize += size;
        c._advance();
        return promise.promise;
      }
      close() {
        const stream = this._stream;
        if (!stream) return promiseReject(streamError("WritableStreamDefaultWriter.close: Writer is released"));
        return writableStreamClose(stream);
      }
      abort(reason) {
        if (!this._stream) return promiseReject(streamError("WritableStreamDefaultWriter.abort: Writer is released"));
        return writableStreamAbort(this._stream, reason);
      }
      releaseLock() {
        const stream = this._stream;
        if (!stream) return;
        const e = streamError("Releasing lock");
        this._closed = { promise: promiseReject(e) };
        settled(this._closed.promise);
        stream._writer = null;
        this._stream = null;
      }
    }
    function writableStreamClose(stream) {
      if (stream._state !== "writable" || stream._closeRequested) return promiseReject(streamError("Cannot close a stream that is closing, closed or errored"));
      stream._closeRequested = true;
      const promise = newPromise();
      stream._controller._queue.push({ close: true, size: 0, promise });
      stream._controller._advance();
      return promise.promise;
    }
    function writableStreamAbort(stream, reason) {
      if (stream._state === "closed" || stream._state === "errored") return promiseResolve(undefined);
      const c = stream._controller;
      if (c._abortController) c._abortController.abort(reason);
      const sink = c._sink, transform = c._transform;
      writableStreamError(stream, reason);
      // (a TransformStream's writable side: its readable side errored)
      if (transform) { transform._controller._rc._error(reason); return promiseResolve(undefined); }
      let result;
      try { result = typeof sink.abort === "function" ? sink.abort.call(sink, reason) : undefined; } catch (e) { return promiseReject(e); }
      return react(promiseResolve(result), step("undefined"));
    }
    // SetUpWritableStreamDefaultController: `transform` for a TransformStream's writable side, whose
    // start waits for the transformer's (`started`)
    function setUpWritable(stream, sink, strategy, transform, started) {
      stream._state = "writable";
      stream._writer = null;
      stream._inFlight = null;
      stream._closeRequested = false;
      stream._storedError = undefined;
      const c = stream._controller = new WritableStreamDefaultController(stream, sink, strategy);
      c._transform = transform;
      let result = started;
      if (!transform) {
        try { result = typeof sink.start === "function" ? sink.start.call(sink, c) : undefined; } catch (e) { writableStreamError(stream, e); throw e; }
      }
      react(promiseResolve(result), step("writableStarted", c), step("writableError", stream));
    }

    class WritableStream {
      constructor(sink = undefined, strategy = {}) {
        brand(this, WritableStream);
        if (sink === null) throw streamError("WritableStream constructor: Value can't be converted to a dictionary.");
        sink = sink === undefined ? {} : sink;
        setUpWritable(this, sink, strategy, null, undefined);
      }
      get locked() { return !!this._writer; }
      getWriter() { return new WritableStreamDefaultWriter(this); }
      close() {
        if (this._writer) return promiseReject(streamError("WritableStream.close: Cannot close a stream locked by a writer."));
        return writableStreamClose(this);
      }
      abort(reason) {
        if (this._writer) return promiseReject(streamError("WritableStream.abort: Cannot abort a stream locked by a writer."));
        return writableStreamAbort(this, reason);
      }
    }

    class TransformStreamDefaultController {
      constructor(readableController, stream) { brand(this, TransformStreamDefaultController); this._rc = readableController; this._stream = stream; }
      get desiredSize() { return this._rc.desiredSize; }
      enqueue(chunk) { this._rc.enqueue(chunk); }
      error(e) { this._rc._error(e); writableStreamError(this._stream.writable, e); }
      terminate() {
        if (this._rc._canCloseOrEnqueue()) this._rc.close();
        writableStreamError(this._stream.writable, streamError("The transform stream was terminated"));
      }
    }
    // A TransformStream's transform and flush algorithms, by its kind: the page's transformer (kind
    // null), or the runtime's TextDecoderStream ("textDecoder": its TextDecoder, `_decoder`) and
    // TextEncoderStream ("textEncoder": a high surrogate kept for the next chunk, `_high`, its code
    // unit or 0: a number, since an image's JSON cannot hold a lone surrogate), and (task 11b1a)
    // CompressionStream's and DecompressionStream's ("compression": `_format`, `_decompress`, and
    // `_codec`, whether its codec took input: "fresh", "used", or "done" once flushed)
    function transformStep(t, chunk) {
      const c = t._controller;
      if (t._kind === "textDecoder") {
        const s = t._decoder.decode(chunk, { stream: true });
        if (s) c.enqueue(s);
        return undefined;
      }
      if (t._kind === "textEncoder") {
        let s = (t._high ? stringFromCharCode(t._high) : "") + String(chunk);
        t._high = 0;
        const last = s.charCodeAt(s.length - 1);
        if (last >= 0xd800 && last <= 0xdbff) { t._high = last; s = s.slice(0, -1); }
        if (s) c.enqueue(encodeUTF8(s));
        return undefined;
      }
      // (CompressionStream's and DecompressionStream's TransformCallbackImpl)
      if (t._kind === "compression") {
        const [chunks, fullyConsumed, observedStreamEnd] = codecStep(t, bufferSourceBytes(chunk), false);
        for (const out of chunks) c.enqueue(out);
        if (t._decompress && observedStreamEnd && !fullyConsumed) throw new TypeError("Unexpected input after the end of stream");
        return undefined;
      }
      const transformer = t._transformer;
      return typeof transformer.transform === "function" ? transformer.transform.call(transformer, chunk, c) : c.enqueue(chunk);
    }
    function transformFlush(t) {
      const c = t._controller;
      if (t._kind === "textDecoder") {
        const s = t._decoder.decode();
        if (s) c.enqueue(s);
        return undefined;
      }
      if (t._kind === "textEncoder") {
        if (t._high) c.enqueue(encodeUTF8("�"));
        return undefined;
      }
      // (FlushCallbackImpl)
      if (t._kind === "compression") {
        const [chunks, , observedStreamEnd] = codecStep(t, undefined, true);
        for (const out of chunks) c.enqueue(out);
        if (t._decompress && !observedStreamEnd) throw new TypeError("The input is ended without reaching the stream end");
        return undefined;
      }
      const transformer = t._transformer;
      return typeof transformer.flush === "function" ? transformer.flush.call(transformer, c) : undefined;
    }
    // a transform that throws or rejects errors both sides (PerformTransform's TransformStreamError)
    function transformWrite(t, chunk) {
      let result;
      try { result = promiseResolve(transformStep(t, chunk)); } catch (e) { result = promiseReject(e); }
      return react(result, undefined, step("transformFailed", t));
    }
    function transformClose(t) {
      const rc = t._controller._rc;
      let result;
      try { result = promiseResolve(transformFlush(t)); } catch (e) { result = promiseReject(e); }
      return react(result, step("flushed", rc), step("flushFailed", rc));
    }
    // SetUpTransformStreamDefaultController and the two sides: `transformer` the page's (null for a
    // kind of the runtime's)
    function setUpTransform(t, transformer, kind, writableStrategy, readableStrategy) {
      t._transformer = transformer;
      t._kind = kind;
      t.readable = new ReadableStream(undefined, readableStrategy);
      const rc = t.readable._controller;
      rc._transform = t;
      const controller = t._controller = new TransformStreamDefaultController(rc, t);
      let started;
      if (transformer) {
        try { started = typeof transformer.start === "function" ? transformer.start.call(transformer, controller) : undefined; } catch (e) { started = promiseReject(e); }
      }
      const writable = objectCreate(WritableStream.prototype);
      brand(writable, WritableStream);
      setUpWritable(writable, {}, writableStrategy, t, started);
      t.writable = writable;
    }
    class TransformStream {
      constructor(transformer = undefined, writableStrategy = {}, readableStrategy = { highWaterMark: 0 }) {
        if (transformer === null) throw streamError("TransformStream constructor: Value can't be converted to a dictionary.");
        setUpTransform(this, transformer === undefined ? {} : transformer, null, writableStrategy, readableStrategy);
      }
    }
    class CountQueuingStrategy {
      constructor({ highWaterMark: h }) { brand(this, CountQueuingStrategy); this.highWaterMark = Number(h); }
      get size() { return countSize; }
    }
    class ByteLengthQueuingStrategy {
      constructor({ highWaterMark: h }) { brand(this, ByteLengthQueuingStrategy); this.highWaterMark = Number(h); }
      get size() { return byteLengthSize; }
    }
    // for bridge.js's Response, which takes a stream as its body (no stream exists before this runs)
    global.__mrt.isReadableStream = v => v instanceof ReadableStream;
    // (task 3ccb9) for bridge.js's Response.body and Blob.stream(): a closed stream of one chunk, the
    // bytes (none for no bytes), with no source of its own
    streamHooks.bytes = bytes => {
      const stream = new ReadableStream();
      if (bytes.length) stream._controller.enqueue(bytes);
      stream._controller.close();
      stream._overBytes = true;
      return stream;
    };
    // (task 99bc6) for bridge.js's Request: the bytes of a stream made by `bytes` that nothing has
    // read or locked, as a copy; null for any other stream
    streamHooks.unread = stream => {
      if (!stream._overBytes || stream._disturbed || stream._reader) return null;
      const chunk = stream._controller._queue[0];
      return chunk ? chunk.value.slice() : new Uint8Array(0);
    };
    // (task 99bc6) for bridge.js's Request: a stream that reads `stream`, which is then locked and
    // used, one chunk ahead of its own reader (as the pipe of Gecko's Request::Constructor)
    streamHooks.proxy = stream => {
      const iterator = readableStreamValues(stream, {});
      stream._disturbed = true;
      return new ReadableStream({ pull: step("fromPull", iterator), cancel: step("fromCancel", iterator) }, { highWaterMark: 1 });
    };
    // (task 99bc6) for bridge.js's fetch: locks `stream` for good, for an upload that will fail.
    // Returned: a function that reads its first chunk, and one that cancels it.
    streamHooks.startUpload = stream => {
      const reader = new ReadableStreamDefaultReader(stream);
      return [() => { settled(reader.read()); }, reason => { settled(readableStreamCancel(stream, reason)); }];
    };
    streamHooks.tee = stream => readableStreamTee(stream);
    // (task d7bae) for bridge.js's Response: a stream whose bytes were read another way, locked for good
    streamHooks.lock = stream => { new ReadableStreamDefaultReader(stream); };
    // (task 11b1a) for bridge.js's Response: a stream body read to its end (BodyConsumer), its bytes
    // as one Uint8Array (its state a plain object its steps share), then as `method` gives them
    // (bridge.js's __mrt.bodyAs, by a step: the body's MIME type for a Blob or a FormData)
    streamHooks.readAll = (stream, method, mimeType) =>
      react(STEPS.bodyRead({ reader: stream.getReader(), chunks: [] }), step("bodyAs", method, mimeType));
    // (task 33941) for bridge.js's WebAssembly streaming: a stream body's bytes taken at once, or
    // null. Only when the source has closed the stream and every chunk is queued as a Uint8Array
    // (a stream still being filled cannot be waited for there: mrt_js.cpp's ConsumeStream); the
    // stream is then disturbed and closed, as reading it to its end leaves it.
    streamHooks.takeQueued = stream => {
      const c = stream._controller;
      if (stream._reader || !(stream._state === "closed" || (stream._state === "readable" && c._closeRequested))) return null;
      if (!c._queue.every(q => q.value instanceof Uint8Array)) return null;
      const out = new Uint8Array(c._queue.reduce((n, q) => n + q.value.length, 0));
      let at = 0;
      for (const q of c._queue) { out.set(q.value, at); at += q.value.length; }
      c._queue = [];
      c._queueTotalSize = 0;
      c._clearAlgorithms();
      stream._disturbed = true;
      readableStreamClose(stream);
      return out;
    };
    // (task 3ccb9) whether a value is a stream object, which the structured clone refuses as the
    // platform object it is in Gecko (its state is data now, which the codec would copy)
    const streamClasses = [ReadableStream, ReadableStreamDefaultReader, ReadableStreamDefaultController, WritableStream,
      WritableStreamDefaultWriter, WritableStreamDefaultController, TransformStream, TransformStreamDefaultController];
    streamHooks.is = v => v !== null && typeof v === "object" && streamClasses.some(C => v instanceof C);

    // The steps (task 11b1a), by kind: each takes its step's args, then its call's arguments.
    objectAssign(STEPS, {
      undefined() { return undefined; },
      ignore() {},
      self(o) { return o; },
      // an algorithm's reaction: a readable's start and pull, a writable's start, write and close,
      // a transform's transform and flush
      readableStarted(c) { c._started = true; c._callPullIfNeeded(); },
      readableError(c, e) { c._error(e); },
      pulled(c) {
        c._pulling = false;
        if (c._pullAgain) { c._pullAgain = false; c._callPullIfNeeded(); }
      },
      writableStarted(c) { c._started = true; c._advance(); },
      writableError(stream, e) { writableStreamError(stream, e); },
      written(c, item) {
        const stream = c._stream;
        stream._inFlight = null;
        if (!item.close) c._queueTotalSize = mathMax(0, c._queueTotalSize - item.size);
        item.promise.resolve(undefined);
        if (item.close) {
          stream._state = "closed";
          if (stream._writer) stream._writer._closed.resolve(undefined);
          return;
        }
        c._advance();
      },
      writeFailed(c, item, e) {
        c._stream._inFlight = null;
        item.promise.reject(e);
        writableStreamError(c._stream, e);
      },
      transformFailed(t, e) { t._controller._rc._error(e); throw e; },
      flushed(rc) { if (rc._canCloseOrEnqueue()) rc.close(); },
      flushFailed(rc, e) { rc._error(e); throw e; },
      // ReadableStreamDefaultTee's: a branch's pull reads one chunk for both
      teePull(tee) {
        if (tee.reading) return promiseResolve();
        tee.reading = true;
        react(tee.reader.read(), step("teeChunk", tee), step("teeReadFailed", tee));
        return promiseResolve();
      },
      teeChunk(tee, { value, done }) {
        tee.reading = false;
        if (done) {
          if (!tee.canceled1) tee.branch1._controller.close();
          if (!tee.canceled2) tee.branch2._controller.close();
          tee.cancelDone.resolve(undefined);
          return;
        }
        if (!tee.canceled1) tee.branch1._controller.enqueue(value);
        if (!tee.canceled2) tee.branch2._controller.enqueue(value);
      },
      teeReadFailed(tee) { tee.reading = false; },
      teeCancel(tee, which, reason) {
        if (which === 1) { tee.canceled1 = true; tee.reason1 = reason; } else { tee.canceled2 = true; tee.reason2 = reason; }
        if (tee.canceled1 && tee.canceled2) tee.cancelDone.resolve(readableStreamCancel(tee.stream, [tee.reason1, tee.reason2]));
        return tee.cancelDone.promise;
      },
      teeClosed(tee, e) {
        tee.branch1._controller._error(e);
        tee.branch2._controller._error(e);
        tee.cancelDone.resolve(undefined);
      },
      // the async iterator's next and return
      iteratorNext(iteration) {
        const reader = iteration.reader;
        if (!reader._stream) return promiseResolve({ value: undefined, done: true });
        return react(reader.read(), step("iteratorRead", iteration), step("iteratorFailed", iteration));
      },
      iteratorRead(iteration, r) { if (r.done) iteration.reader.releaseLock(); return r; },
      iteratorFailed(iteration, e) { iteration.reader.releaseLock(); throw e; },
      iteratorReturn(iteration, value) {
        const reader = iteration.reader;
        if (!reader._stream) return promiseResolve({ value, done: true });
        if (!iteration.preventCancel) {
          const p = reader.cancel(value);
          reader.releaseLock();
          return react(p, step("iteratorReturned", value));
        }
        reader.releaseLock();
        return promiseResolve({ value, done: true });
      },
      iteratorReturned(value) { return { value, done: true }; },
      // ReadableStream.from's source over the page's iterator
      fromPull(it, c) { return react(promiseResolve(it.next()), step("fromNext", c)); },
      fromNext(c, r) { return r.done ? c.close() : c.enqueue(r.value); },
      fromCancel(it, reason) { return typeof it.return === "function" ? react(promiseResolve(it.return(reason)), step("undefined")) : undefined; },
      // a pipe: read a chunk, write it, read the next
      pipeStep(pipe) { return react(pipe.reader.read(), step("pipeChunk", pipe), step("pipeReadFailed", pipe)); },
      pipeChunk(pipe, { value, done }) {
        if (done) return pipe.preventClose ? undefined : pipe.writer.close();
        return react(pipe.writer.write(value), step("pipeStep", pipe), step("pipeWriteFailed", pipe));
      },
      pipeWriteFailed(pipe, e) { if (!pipe.preventCancel) settled(pipe.reader.cancel(e)); throw e; },
      pipeReadFailed(pipe, e) { if (!pipe.preventAbort) settled(pipe.writer.abort(e)); throw e; },
      pipeDone(pipe) { pipe.writer.releaseLock(); pipe.reader.releaseLock(); },
      pipeFailed(pipe, e) { pipe.writer.releaseLock(); pipe.reader.releaseLock(); throw e; },
      // a Response body read to its end
      bodyRead(body) { return react(body.reader.read(), step("bodyChunk", body), step("bodyAborted")); },
      bodyChunk(body, { value, done }) {
        if (done) {
          const out = new Uint8Array(body.chunks.reduce((n, c) => n + c.length, 0));
          let at = 0;
          for (const c of body.chunks) { out.set(c, at); at += c.length; }
          return out;
        }
        if (!(value instanceof Uint8Array)) {
          const e = new TypeError("Can't convert value to Uint8Array while consuming Body");
          body.reader.cancel(e);
          throw e;
        }
        body.chunks.push(value.slice());
        return STEPS.bodyRead(body);
      },
      bodyAborted() { throw new DOMException("The operation was aborted. ", "AbortError"); },
      bodyAs(method, mimeType, bytes) { return global.__mrt.bodyAs(method, bytes, mimeType); },
    });
    for (const c of [ReadableStream, ReadableStreamDefaultReader, ReadableStreamDefaultController, WritableStream,
      WritableStreamDefaultWriter, WritableStreamDefaultController, TransformStream, TransformStreamDefaultController,
      CountQueuingStrategy, ByteLengthQueuingStrategy]) {
      define(global, c.name, c);
    }

    // ---- TextEncoder, TextDecoder and their streams (dom/encoding), UTF-8 only ----
    //
    // Firefox decodes every label encoding_rs knows; here every label decodes as UTF-8 (GAPS B27).
    // The decoder follows the Encoding standard's UTF-8 decoder: U+FFFD for each maximal invalid
    // subpart (or a TypeError when `fatal`), the BOM dropped unless `ignoreBOM`, and with `stream` an
    // incomplete sequence at the end kept for the next call. Both conversions are the C++ layer's:
    // encodeUTF8 (the engine's, as Gecko's TextEncoder) and decodeUTF8 (encoding_rs, as Gecko's
    // TextDecoder). What a decoder keeps between calls is data here, which a checkpoint saves.
    class TextEncoder {
      constructor() { brand(this, TextEncoder); }
      get encoding() { return "utf-8"; }
      encode(s = "") { return encodeUTF8(s); }
      encodeInto(s, dest) {
        s = `${s}`;
        if (!ArrayBuffer.isView(dest) || dest[Symbol.toStringTag] !== "Uint8Array") throw new TypeError("TextEncoder.encodeInto: Argument 2 does not implement interface Uint8Array.");
        bufferChecks(dest, "TextEncoder.encodeInto: Argument 2");
        return encodeUTF8(s, dest);
      }
    }
    const toBytes = input => {
      if (input === undefined) return new Uint8Array(0);
      // (a detached buffer, or a view of one, has no bytes)
      if (input instanceof ArrayBuffer) {
        bufferChecks(input, "TextDecoder.decode: ArrayBuffer branch of (ArrayBufferView or ArrayBuffer)");
        return input.detached ? new Uint8Array(0) : new Uint8Array(input);
      }
      if (ArrayBuffer.isView(input)) {
        bufferChecks(input, "TextDecoder.decode: ArrayBufferView branch of (ArrayBufferView or ArrayBuffer)");
        return input.buffer.detached ? new Uint8Array(0) : new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
      }
      throw new TypeError("TextDecoder.decode: Argument 1 could not be converted to any of: ArrayBufferView, ArrayBuffer.");
    };
    class TextDecoder {
      constructor(label = "utf-8", options = {}) {
        brand(this, TextDecoder);
        this._label = String(label).trim().toLowerCase();
        this.fatal = !!(options && options.fatal);
        this.ignoreBOM = !!(options && options.ignoreBOM);
        this._pending = [];
        this._bomSeen = false;
      }
      get encoding() { return "utf-8"; }
      decode(input, options = {}) {
        const stream = !!(options && options.stream);
        let bytes = toBytes(input);
        const before = this._pending;
        if (before.length) {
          const joined = new Uint8Array(before.length + bytes.length);
          joined.set(before);
          joined.set(bytes, before.length);
          bytes = joined;
        }
        const pending = [];
        let out = decodeUTF8(bytes, this.fatal, stream ? pending : undefined);
        this._pending = pending;
        if (out === null) {
          // (a stream goes on after its error, past the place of a BOM)
          this._bomSeen = stream;
          throw new TypeError("TextDecoder.decode: Decoding failed.");
        }
        if (!this._bomSeen && out.length > 0) {
          this._bomSeen = true;
          if (!this.ignoreBOM && out.charCodeAt(0) === 0xfeff) out = out.slice(1);
        }
        if (!stream) this._bomSeen = false;
        return out;
      }
    }
    define(global, "TextEncoder", TextEncoder);
    define(global, "TextDecoder", TextDecoder);
    // (task 3ccb9) the TransformStream of a TextDecoderStream or TextEncoderStream: a kind of the
    // runtime's, its state data on the stream (transformStep)
    const textTransform = kind => {
      const t = objectCreate(TransformStream.prototype);
      t._decoder = null;
      t._high = 0;
      setUpTransform(t, null, kind, {}, { highWaterMark: 0 });
      return t;
    };
    class TextDecoderStream {
      constructor(label = "utf-8", options = {}) {
        const decoder = new TextDecoder(label, options);
        const t = textTransform("textDecoder");
        t._decoder = decoder;
        objectAssign(this, { encoding: decoder.encoding, fatal: decoder.fatal, ignoreBOM: decoder.ignoreBOM, readable: t.readable, writable: t.writable });
      }
    }
    class TextEncoderStream {
      constructor() {
        const t = textTransform("textEncoder");
        objectAssign(this, { encoding: "utf-8", readable: t.readable, writable: t.writable });
      }
    }
    define(global, "TextDecoderStream", TextDecoderStream);
    define(global, "TextEncoderStream", TextEncoderStream);

    // ---- CompressionStream and DecompressionStream (dom/compression) ----
    //
    // CompressionStream::Constructor and DecompressionStream::Constructor: a TransformStream over
    // the format's algorithms (__mrtCompression, the C++ layer's translation of FormatZlib.cpp and
    // FormatBrotli.cpp), with BaseAlgorithms.cpp's transform and flush around them. "zstd" is in
    // the WebIDL enumeration but refused, as release Firefox refuses it with its pref off.
    const COMPRESSION_FORMATS = ["deflate", "deflate-raw", "gzip", "brotli"];
    // a chunk as WebIDL's BufferSource (OwningBufferSource::Init): the bytes of a view or a buffer
    const bufferSourceBytes = chunk => {
      if (chunk instanceof ArrayBuffer) return new Uint8Array(chunk);
      if (ArrayBuffer.isView(chunk)) return new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
      throw new TypeError("Value could not be converted to any of: ArrayBufferView, ArrayBuffer.");
    };
    // (task 11b1a) a compression stream's codec (__mrtCompression's handle, a native object), by its
    // TransformStream. It is made on the first chunk, so a codec that took no input is no object (a
    // restored one makes it then), and dropped once flushed. The algorithm's Compress or Decompress:
    // [chunks, fullyConsumed, observedStreamEnd].
    const codecHandles = new WeakMap();
    const codecStep = (t, bytes, flush) => {
      let handle = codecHandles.get(t);
      if (handle === undefined) {
        if (t._codec !== "fresh") throw new TypeError("The compression stream's codec is gone");
        handle = __mrtCompression(0, t._format, t._decompress);
        codecHandles.set(t, handle);
      }
      t._codec = flush ? "done" : "used";
      if (flush) codecHandles.delete(t);
      const r = __mrtCompression(1, handle, bytes, flush);
      if (typeof r === "string") throw new TypeError(r);
      return r;
    };
    // (task 80601) each CompressionStream's and DecompressionStream's [format index, decompress, whether
    // its readable or writable was read, its TransformStream]: one never read was used by nothing, so
    // its constructor makes it again; (task 11b1a) one read is made again over its saved stream
    const compressionStates = new WeakMap();
    // (per interface: an object's [format index, its TransformStream] put in its tables)
    const compressionRegisters = [];
    const compressionInterface = (name, decompress) => {
      const compressionStreams = new WeakMap();
      const register = (object, format, stream) => {
        compressionStates.set(object, [format, decompress, false, stream]);
        compressionStreams.set(object, stream);
      };
      compressionRegisters.push(register);
      const C = { [name]: function (format) {
        if (!new.target) throw new TypeError(`${name} constructor: 'new' is required`);
        if (arguments.length < 1) throw new TypeError(`${name} constructor: At least 1 argument required, but only 0 passed`);
        const f = String(format);
        if (!COMPRESSION_FORMATS.includes(f)) throw new TypeError(`${name} constructor: '${f}' (value of argument 1) is not a valid value for enumeration CompressionFormat.`);
        // (a TransformStream of the runtime's kind "compression": its codec's algorithms by kind)
        const t = objectCreate(TransformStream.prototype);
        t._format = COMPRESSION_FORMATS.indexOf(f);
        t._decompress = decompress;
        t._codec = "fresh";
        setUpTransform(t, null, "compression", {}, { highWaterMark: 0 });
        register(this, t._format, t);
      } }[name];
      // GenericTransformStream's attributes
      for (const member of ["readable", "writable"]) {
        const { get } = objectGetOwnPropertyDescriptor({
          get [member]() {
            const stream = this !== null && typeof this === "object" ? compressionStreams.get(this) : undefined;
            if (!stream) throw new TypeError(`'get ${member}' called on an object that does not implement interface ${name}.`);
            compressionStates.get(this)[2] = true;
            return stream[member];
          },
        }, member);
        defineOwn(C.prototype, member, { get, configurable: true, enumerable: true });
      }
      defineOwn(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
      define(global, name, C);
      return C;
    };
    const compressionClasses = [compressionInterface("CompressionStream", false), compressionInterface("DecompressionStream", true)];
    // A CompressionStream's or DecompressionStream's [format, decompress, whether its streams were
    // read, the AbortController its writable made, its TransformStream]; (task 11b1a) a compression
    // TransformStream's ["codec", whether its codec holds input not flushed (a native object no save
    // can make again), whether that codec is still in use (its writable open)]; null for any other
    compressionHooks.state = object => {
      const st = compressionStates.get(object);
      if (st) return [st[0], st[1], st[2], st[3].writable._controller._abortController, st[3]];
      if (object instanceof TransformStream && object._kind === "compression") {
        return ["codec", codecHandles.has(object), object.writable._state === "writable"];
      }
      return null;
    };
    // a new one (by its constructor), or (`bare`) one to be put over its saved stream (`over`)
    compressionHooks.make = (format, decompress, bare) => {
      if (!numberIsInteger(format) || format < 0 || format >= COMPRESSION_FORMATS.length || typeof decompress !== "boolean") {
        throw new TypeError("checkpoint compression stream");
      }
      const C = compressionClasses[decompress ? 1 : 0];
      return bare ? objectCreate(C.prototype) : new C(COMPRESSION_FORMATS[format]);
    };
    compressionHooks.over = (object, format, decompress, stream) => {
      if (!(stream instanceof TransformStream) || stream._kind !== "compression" || stream._format !== format || stream._decompress !== decompress) {
        throw new TypeError("checkpoint compression stream");
      }
      compressionRegisters[decompress ? 1 : 0](object, format, stream);
      compressionStates.get(object)[2] = true;
    };
    // @END streams
  });

  // The runtime's own KeyframeEffect and Animation, for Element.animate: a page may replace the
  // globals (YouTube's web-animations polyfill does, and its Animation calls animate), and Gecko's
  // animate never looks them up (task c5403)
  // (set by the group's maker, a piece, which cannot assign this file's bindings)
  const nativeAnimationClasses = { __proto__: null, KeyframeEffect: null, Animation: null };
  // (and the tasks a persistent checkpoint makes again, task 7858b)
  const animationHooks = { __proto__: null, finishTask: null, eventTask: null };
  const ensureAnimations = lazyGlobals(["KeyframeEffect", "Animation", "CSSAnimation", "CSSTransition"], () => {
    // @PIECE animations
    // ---- Element.animate (dom/animation): the timing, and some properties' values ----
    //
    // What a page can see of an animation's timing is kept: playState, currentTime on the runtime's
    // clock, the finished promise and the finish and cancel events, for an animation of finite
    // length. Nothing is rendered; getComputedStyle reads the values of color, opacity and transform
    // as the animation has them at its current time (animatedStyle, below), other properties keep
    // their style (GAPS B27).
    const timingOf = options => {
      const o = typeof options === "number" ? { duration: options } : Object(options || {});
      const n = (v, d) => (v === undefined ? d : Number(v));
      return { delay: n(o.delay, 0), endDelay: n(o.endDelay, 0), duration: o.duration === undefined || o.duration === "auto" ? 0 : Number(o.duration),
        iterations: n(o.iterations, 1), fill: o.fill || "auto", easing: o.easing || "linear", direction: o.direction || "normal", iterationStart: n(o.iterationStart, 0) };
    };
    // An effect's and an animation's state, in records of their own: Web Animations' members are
    // accessors and operations on the prototypes, and the objects have no own properties, as in
    // Gecko (B289, task c957d)
    const effectOf = e => effectStates.get(e);
    const animationOf = a => animationStates.get(a);
    class KeyframeEffect {
      constructor(target, keyframes, options) {
        brand(this, KeyframeEffect);
        effectStates.set(this, { target, keyframes, timing: timingOf(options),
          composite: (options && options.composite) || "replace", pseudoElement: (options && options.pseudoElement) || null, css: null });
      }
      get target() { return effectOf(this).target; }
      set target(t) { effectOf(this).target = t; }
      get pseudoElement() { return effectOf(this).pseudoElement; }
      set pseudoElement(p) { effectOf(this).pseudoElement = p === null ? null : String(p); }
      get composite() { return effectOf(this).composite; }
      set composite(c) { effectOf(this).composite = String(c); }
      getTiming() { return objectAssign({}, effectOf(this).timing); }
      getComputedTiming() {
        const t = effectOf(this).timing;
        const activeDuration = t.duration * t.iterations;
        return objectAssign({}, t, { activeDuration, endTime: mathMax(0, t.delay + activeDuration + t.endDelay) });
      }
      updateTiming(timing) { const s = effectOf(this); objectAssign(s.timing, timingOf(objectAssign({}, s.timing, timing))); }
      getKeyframes() {
        const s = effectOf(this), k = s.keyframes;
        if (s.css !== null) return cssKeyframes(s);
        return arrayIsArray(k) ? k.map(f => objectAssign({}, f)) : [];
      }
      setKeyframes(k) { const s = effectOf(this); s.keyframes = k; s.css = null; }
    }
    // The keyframes of a CSS animation or transition, whose effect state has {name, rows} as `css` until a
    // page sets others. An animation's are the rows the style engine gives now, or the last ones once the
    // element's style has the animation no more. A transition's never change, and it has no name.
    const cssKeyframes = ({ target, pseudoElement, css }) => {
      const text = target && css.name !== null ? nativeComputed(18, target, pseudoElement ?? "", css.name) : "";
      if (text !== "") css.rows = jsonParse(text);
      return css.rows.map(([offset, easing, composite, ...values]) => {
        const frame = { composite, easing, offset, computedOffset: offset };
        for (const [name, value] of values) {
          // (Gecko's nsCSSProps::PropertyIDLName: WebKit's names start with a small letter)
          const key = name === "float" ? "cssFloat" : name.startsWith("--") ? name : camelOf(name.replace(/^-webkit-/, "webkit-"));
          defineOwn(frame, key, { value, writable: true, enumerable: true, configurable: true });
        }
        return frame;
      });
    };
    // the end time of animation state `s`'s effect
    const endOf = s => (s.effect ? s.effect.getComputedTiming().endTime : 0);
    const currentTimeOf = s => {
      if (s.state === "idle") return null;
      if (s.held !== null) return s.held;
      return (clock.taskAt - s.start) * s.playbackRate;
    };
    const newFinished = s => {
      s.finished = new Promise((resolve, reject) => { s.resolve = resolve; s.reject = reject; });
    };
    // The finished promise rejected, and marked handled, as Gecko's Animation::ResetFinishedPromise
    // does after MaybeReject (SetSettledPromiseIsHandled): the reaction is added only once the promise
    // is rejected, so a pending finished promise has only the page's reactions, which a persistent
    // checkpoint saves (task 7858b)
    const rejectFinished = (s, error) => {
      s.reject(error);
      s.finished.catch(() => {});
    };
    // A running animation's finish task, and the task that fires its finish or cancel event: closures
    // over bindings of their own, which a persistent checkpoint's writer finds (capture.js
    // animationTask) and the loader makes again through __mrt.animationTask and animationEventTask
    // (task 7858b)
    const finishTask = finishingAnimation => () => {
      animationOf(finishingAnimation).timer = null;
      finishingAnimation.finish();
    };
    // (the event's type and init kept beside it, which the writer saves: the closure reads only the
    // event)
    const playbackEventTask = (eventAnimation, type, init) => {
      const event = init === null ? new Event(type) :
        global.AnimationPlaybackEvent ? new global.AnimationPlaybackEvent(type, init) : setEventFields(new Event(type), init);
      const eventTask = { type, init, event };
      return () => eventAnimation.dispatchEvent(trustEvent(eventTask.event));
    };
    const schedule = (a, s) => {
      if (s.timer !== null) timers.delete(s.timer);
      s.timer = null;
      const end = endOf(s);
      if (!isFinite(end) || s.playbackRate <= 0) return;
      const left = mathMax(0, (end - currentTimeOf(s)) / s.playbackRate);
      s.timer = addTimer(finishTask(a), left, [], false);
    };
    // an AnimationEffect? argument (only the runtime's KeyframeEffect is one)
    const effectArgument = (e, label) => {
      if (e === undefined || e === null) return null;
      if (!effectStates.has(e)) throw new TypeError(`${label} does not implement interface AnimationEffect.`);
      return e;
    };
    const finiteDouble = (v, label) => {
      const n = Number(v);
      if (!isFinite(n)) throw new TypeError(`Animation.${label}: Value being assigned is not a finite floating-point value.`);
      return n;
    };
    class Animation extends EventTarget {
      constructor(effect = null) {
        super();
        brand(this, Animation);
        const s = { effect: effectArgument(effect, "Animation constructor: Argument 1"), id: "", playbackRate: 1, replaceState: "active", state: "idle", start: null, held: null, timer: null,
          finished: null, resolve: null, reject: null, ready: null };
        animationStates.set(this, s);
        newFinished(s);
        s.ready = promiseResolve(this);
      }
      get id() { return animationOf(this).id; }
      set id(v) { animationOf(this).id = String(v); }
      get effect() { return animationOf(this).effect; }
      set effect(e) { animationOf(this).effect = effectArgument(e, "Animation.effect setter: Value being assigned"); }
      get playbackRate() { return animationOf(this).playbackRate; }
      set playbackRate(r) { const s = animationOf(this); s.playbackRate = finiteDouble(r, "playbackRate"); if (s.state === "running") schedule(this, s); }
      get playState() { return animationOf(this).state; }
      get replaceState() { return animationOf(this).replaceState; }
      get pending() { animationOf(this); return false; }
      get ready() { return animationOf(this).ready; }
      get finished() { return animationOf(this).finished; }
      get startTime() { const s = animationOf(this); return s.state === "running" ? s.start : null; }
      get currentTime() { return currentTimeOf(animationOf(this)); }
      set currentTime(t) {
        const s = animationOf(this);
        s.held = Number(t);
        if (s.state === "running") { s.start = clock.taskAt - s.held; s.held = null; schedule(this, s); }
      }
      play() {
        const s = animationOf(this);
        if (s.state === "finished") { s.held = 0; newFinished(s); }
        const from = s.held !== null ? s.held : 0;
        s.state = "running";
        s.held = null;
        s.start = clock.taskAt - from;
        animations.add(this);
        schedule(this, s);
      }
      pause() {
        const s = animationOf(this);
        if (s.state === "idle" || s.state === "running") {
          s.held = s.state === "idle" ? 0 : currentTimeOf(s);
          s.state = "paused";
          if (s.timer !== null) { timers.delete(s.timer); s.timer = null; }
        }
      }
      finish() {
        const s = animationOf(this);
        if (s.timer !== null) { timers.delete(s.timer); s.timer = null; }
        s.held = endOf(s);
        s.state = "finished";
        // a finished animation is no longer in effect unless it fills forwards, so getAnimations()
        // leaves it out
        const effect = s.effect !== null ? effectOf(s.effect) : undefined;
        const fill = effect !== undefined ? effect.timing.fill : "auto";
        if (fill !== "forwards" && fill !== "both") animations.delete(this);
        s.resolve(this);
        // the finish event is a task of its own (Animation::QueuePlaybackEvent), after the promise's
        // reactions
        addTimer(playbackEventTask(this, "finish", { currentTime: s.held, timelineTime: clock.taskAt }), 0, [], false);
      }
      cancel() {
        const s = animationOf(this);
        if (s.state === "idle") return;
        if (s.timer !== null) { timers.delete(s.timer); s.timer = null; }
        if (s.state !== "finished") {
          const message = "The operation was aborted. ";
          rejectFinished(s, new DOMException(message, "AbortError"));
        }
        s.state = "idle";
        s.held = null;
        s.start = null;
        animations.delete(this);
        newFinished(s);
        addTimer(playbackEventTask(this, "cancel", null), 0, [], false);
      }
      reverse() { const s = animationOf(this); s.playbackRate = -s.playbackRate; }
      updatePlaybackRate(r) { animationOf(this).playbackRate = Number(r); }
      persist() { animationOf(this).replaceState = "persisted"; }
      commitStyles() { animationOf(this); }
    }
    defineEventHandlers(Animation.prototype, ["onfinish", "oncancel", "onremove"]);
    nativeAnimationClasses.KeyframeEffect = KeyframeEffect;
    nativeAnimationClasses.Animation = Animation;
    animationHooks.finishTask = finishTask;
    animationHooks.eventTask = playbackEventTask;
    define(global, "KeyframeEffect", KeyframeEffect);
    define(global, "Animation", Animation);

    // ---- CSSAnimation and CSSTransition (B81, ca52c): the style engine's animations ----
    //
    // getAnimations() makes one object per running CSS animation or transition (cssAnimationOf),
    // over its row from the style engine (`__mrtComputed` op 8): timing as of the last refresh
    // tick, its element and pseudo-element as its effect's target. An animation that the element's
    // style dropped is idle for good, also when a new one has its name. cancel() cancels it in the
    // style engine; commitStyles() writes its properties' current values into the element's style
    // attribute. Playback control (pause, play, playbackRate, currentTime's setter) is not built.
    const cssRow = a => cssAnimationRows.get(a);
    // The number of `a`'s animation in the style engine. A restored checkpoint's objects have none until
    // getAnimations() finds their animations; undefined when it finds none.
    const cssNumber = (a, node) => {
      if (!cssAnimationNumbers.has(a)) cssAnimations(n => n === node);
      return cssAnimationNumbers.get(a);
    };
    // The playState of a CSS animation now; one that is gone counts as canceled from then on.
    // (a transition's is that of the last getAnimations(): the engine forgets a finished one)
    const cssPlayState = (a, entry) => {
      const [node, , isAnimation] = entry.row;
      if (entry.canceled) return "idle";
      if (!isAnimation) return entry.row[6];
      const number = cssNumber(a, node), state = number === undefined ? "idle" : nativeComputed(22, node, "", `${number}`);
      if (state === "idle") entry.canceled = true;
      return state;
    };
    const illegal = () => { throw new TypeError("Illegal constructor."); };
    const cssMembers = C => {
      for (const name of ["playState", "currentTime", "startTime"]) {
        const get = function () {
          const row = cssRow(this);
          if (!row) return objectGetOwnPropertyDescriptor(Animation.prototype, name).get.call(this);
          const state = cssPlayState(this, row);
          if (name === "playState") return state;
          return state === "idle" ? null : row.row[name === "currentTime" ? 5 : 4];
        };
        defineOwn(C.prototype, name, { get, configurable: true, enumerable: true });
      }
      define(C.prototype, "cancel", function cancel() {
        const row = cssRow(this);
        if (!row) { reflectApply(Animation.prototype.cancel, this, []); return; }
        if (row.canceled) return;
        const node = row.row[0], number = cssNumber(this, node);
        if (number !== undefined) nativeComputed(21, node, "", `${number}`);
        row.canceled = true;
        rejectFinished(animationOf(this), new DOMException("The operation was aborted. ", "AbortError"));
      });
      define(C.prototype, "commitStyles", function commitStyles() {
        const row = cssRow(this);
        const [node, pseudo] = row ? row.row : [null, true];
        if (pseudo) throw new DOMException("Animation.commitStyles: Target is not capable of having a style attribute", "NoModificationAllowedError");
        const style = global.getComputedStyle(node);
        for (const property of row.row[7]) node.style.setProperty(property, style.getPropertyValue(property));
      });
    };
    class CSSAnimation extends Animation {
      constructor() { illegal(); super(); }
      get animationName() { const row = cssRow(this); return row ? row.row[3] : animationOf(this).cssName; }
    }
    class CSSTransition extends Animation {
      constructor() { illegal(); super(); }
      get transitionProperty() { return cssRow(this).row[3]; }
    }
    cssMembers(CSSAnimation);
    cssMembers(CSSTransition);
    define(global, "CSSAnimation", CSSAnimation);
    define(global, "CSSTransition", CSSTransition);
    cssAnimationClasses.CSSAnimation = CSSAnimation;
    cssAnimationClasses.CSSTransition = CSSTransition;
    // A CSS animation of a view transition's pseudo-element (bridge.js, view transitions), playing or
    // paused: the style engine has no such element, so it has no row and runs as a script animation.
    cssAnimationClasses.startOnPseudo = (target, pseudoElement, name, timing, paused) => {
      const a = reflectConstruct(Animation, [new KeyframeEffect(target, [], { ...timing, pseudoElement })], CSSAnimation);
      animationOf(a).cssName = name;
      effectOf(animationOf(a).effect).css = { name, rows: [] };
      a.play();
      if (paused) reflectApply(Animation.prototype.pause, a, []);
      return a;
    };
    // Its style changed: its timing, and whether it is paused (undefined when that did not change)
    cssAnimationClasses.updateOnPseudo = (a, timing, paused) => {
      const s = animationOf(a);
      objectAssign(effectOf(s.effect).timing, timing);
      if (paused === true) reflectApply(Animation.prototype.pause, a, []);
      else if (paused === false && s.state === "paused") a.play();
      else if (s.state === "running") schedule(a, s);
    };
    // Its element is gone: it is idle, with no cancel event (Gecko's CancelFromStyle)
    cssAnimationClasses.dropFromPseudo = a => {
      const s = animationOf(a);
      if (s.timer !== null) { timers.delete(s.timer); s.timer = null; }
      if (s.state !== "finished" && s.state !== "idle") rejectFinished(s, new DOMException("The operation was aborted. ", "AbortError"));
      s.state = "idle";
      s.held = s.start = null;
      animations.delete(a);
    };
    // @END animations
  });
  const animations = share("animations", () => new Set());
  // getAnimations()'s CSS animation and transition objects: their rows, and by element the object
  // of each (pseudo-element, kind, name), so a second call gives the same object
  const cssAnimationRows = share("cssAnimationRows", () => new WeakMap());
  const cssAnimationObjects = share("cssAnimationObjects", () => new WeakMap());
  // which of the style engine's animations each stands for: the number its row ends with. Not saved in a
  // checkpoint, since the restored engine numbers its animations anew.
  const cssAnimationNumbers = share("cssAnimationNumbers", () => new WeakMap());
  const cssAnimationClasses = objectCreate(null);
  // (for bridge.js's view transitions)
  shared.cssAnimationClasses = () => { ensureAnimations(); return cssAnimationClasses; };
  // The CSS animations and transitions running now whose element passes `keep`, as CSSAnimation
  // and CSSTransition objects in Web Animations' composite order: the transitions, then the
  // animations, each by element in node order (the style engine's order), an element's own
  // before its pseudo-elements'.
  function cssAnimations(keep) {
    const out = [];
    if (isWorker) return out;
    ensureAnimations();
    for (const [, rows] of nativeComputed(8, null, "", "")) {
      for (const row of rows) {
        const [node, pseudo, isAnimation, name] = row;
        if (!node || !keep(node)) continue;
        let objects = cssAnimationObjects.get(node);
        if (!objects) cssAnimationObjects.set(node, (objects = new Map()));
        const key = `${pseudo}|${isAnimation}|${name}`;
        let a = objects.get(key);
        // (a new animation with the name of the last one is another one; after a restored checkpoint,
        // which has no numbers, the CSS animation with the name is taken for the saved object's)
        const last = a ? cssAnimationRows.get(a) : null, values = row[8], number = row[9];
        const known = last ? cssAnimationNumbers.get(a) : undefined;
        if (!last || last.canceled || (known === undefined ? !isAnimation : known !== number)) {
          if (last && isAnimation) last.canceled = true;
          const C = cssAnimationClasses[isAnimation ? "CSSAnimation" : "CSSTransition"];
          // (an object of the class without running its constructor, which pages cannot call)
          a = reflectConstruct(nativeAnimationClasses.Animation, [new nativeAnimationClasses.KeyframeEffect(node, [], {})], C);
          effectStates.get(a.effect).pseudoElement = pseudo || null;
          effectStates.get(a.effect).css = isAnimation ? { name, rows: [] }
            : { name: null, rows: [[0, "linear", "auto", [name, values[0]]], [1, "linear", "auto", [name, values[1]]]] };
          objects.set(key, a);
          cssAnimationRows.set(a, { row, canceled: false });
        }
        cssAnimationRows.get(a).row = row;
        cssAnimationNumbers.set(a, number);
        out.push(a);
      }
    }
    return [...out.filter(a => !cssAnimationRows.get(a).row[2]), ...out.filter(a => cssAnimationRows.get(a).row[2])];
  }
  const effectStates = share("effectStates", () => new WeakMap());
  const animationStates = share("animationStates", () => new WeakMap());

  // An animation's value of a property at its current time, as Gecko's KeyframeEffect composes it
  // (dom/animation: the active phase and the fill, iterations, direction, the effect's easing, then
  // the keyframe segment and its easing), for the properties built here: colors, opacity and a
  // transform whose two ends have the same functions (rotate, translate, scale and their axes),
  // serialized as Gecko's getComputedStyle does (rgb()/rgba(), matrix() to 6 significant digits).
  // null when no animation of the element changes the property, or its values are not built here.
  // X's search needs it: its x-client-transaction-id hashes the color and transform of a paused
  // animation (task 0e92).
  const ANIMATED = new Set(["color", "background-color", "border-color", "opacity", "transform"]);
  const camelOf = name => name.replace(/-([a-z])/g, (m, c) => c.toUpperCase());
  const bezier = (x1, y1, x2, y2) => {
    // Servo's style::bezier: Newton's method on x, bisection when it does not converge
    const cx = 3 * x1, bx = 3 * (x2 - x1) - cx, ax = 1 - cx - bx;
    const cy = 3 * y1, by = 3 * (y2 - y1) - cy, ay = 1 - cy - by;
    const X = t => ((ax * t + bx) * t + cx) * t, Y = t => ((ay * t + by) * t + cy) * t;
    const dX = t => (3 * ax * t + 2 * bx) * t + cx;
    return x => {
      // (outside 0..1, where Servo extrapolates along the end tangents, the ends are kept)
      if (x <= 0 || x >= 1) return x <= 0 ? 0 : 1;
      let t = x;
      for (let i = 0; i < 8; i++) {
        const e = X(t) - x;
        if (mathAbs(e) < 1e-7) return Y(t);
        const d = dX(t);
        if (mathAbs(d) < 1e-6) break;
        t -= e / d;
      }
      let lo = 0, hi = 1;
      t = x;
      while (lo < hi) {
        const v = X(t);
        if (mathAbs(v - x) < 1e-7) break;
        if (x > v) lo = t; else hi = t;
        const mid = (hi - lo) / 2 + lo;
        if (mid === t) break;
        t = mid;
      }
      return Y(t);
    };
  };
  const EASINGS = { linear: x => x, ease: bezier(0.25, 0.1, 0.25, 1), "ease-in": bezier(0.42, 0, 1, 1),
    "ease-out": bezier(0, 0, 0.58, 1), "ease-in-out": bezier(0.42, 0, 0.58, 1) };
  const easingOf = text => {
    text = String(text || "linear").trim();
    if (EASINGS[text]) return EASINGS[text];
    let m = /^cubic-bezier\(([^)]*)\)$/.exec(text);
    if (m) { const [a, b, c, d] = m[1].split(",").map(Number); return bezier(a, b, c, d); }
    m = /^steps\(\s*(\d+)\s*(?:,\s*([a-z-]+))?\s*\)$/.exec(text);
    if (m) {
      const n = Number(m[1]), pos = m[2] || "end";
      return x => {
        let step = mathFloor(x * n);
        if (pos === "start" || pos === "jump-start" || pos === "jump-both") step++;
        const jumps = pos === "jump-both" ? n + 1 : pos === "jump-none" ? n - 1 : n;
        return mathMax(0, mathMin(1, step / jumps));
      };
    }
    return EASINGS.linear;
  };
  // the keyframes as a list of {offset, easing, values by CSS name}, offsets filled in evenly
  const keyframeList = keyframes => {
    let list = [];
    if (arrayIsArray(keyframes)) {
      list = keyframes.map(k => ({ offset: k.offset == null ? null : Number(k.offset), easing: k.easing, values: k }));
    } else if (keyframes && typeof keyframes === "object") {
      let n = 0;
      for (const [k, v] of objectEntries(keyframes)) if (k !== "offset" && k !== "easing" && k !== "composite") n = mathMax(n, arrayIsArray(v) ? v.length : 1);
      for (let i = 0; i < n; i++) list.push({ offset: null, easing: null, values: {} });
      for (const [k, v] of objectEntries(keyframes)) {
        const values = arrayIsArray(v) ? v : [v];
        values.forEach((value, i) => {
          if (k === "offset") list[i] && (list[i].offset = value == null ? null : Number(value));
          else if (k === "easing") list[i] && (list[i].easing = value);
          else if (k !== "composite" && values.length > 1) list[mathRound(i * (n - 1) / (values.length - 1))].values[k] = value;
          else if (k !== "composite") list[n - 1].values[k] = value;
        });
      }
      // a property-indexed easing given once is every keyframe's
      if (typeof keyframes.easing === "string") for (const k of list) k.easing = keyframes.easing;
    }
    if (list.length && list[0].offset == null) list[0].offset = list.length > 1 ? 0 : 1;
    if (list.length > 1 && list[list.length - 1].offset == null) list[list.length - 1].offset = 1;
    for (let i = 1; i < list.length - 1; i++) {
      if (list[i].offset != null) continue;
      let j = i;
      while (list[j].offset == null) j++;
      const from = list[i - 1].offset, to = list[j].offset, span = j - i + 1;
      for (let k = i; k < j; k++) list[k].offset = from + (to - from) * (k - i + 1) / span;
    }
    return list;
  };
  // the iteration progress after the effect's easing (Gecko's GetComputedTimingAt), or null outside
  // the effect's active interval without a fill
  const progressOf = (effect, localTime) => {
    const t = effectStates.get(effect).timing;
    const duration = mathMax(0, t.duration), iterations = mathMax(0, t.iterations);
    const active = duration * iterations;
    const end = mathMax(0, t.delay + active + t.endDelay);
    const beforeEnd = mathMax(mathMin(t.delay, end), 0), activeEnd = mathMax(mathMin(t.delay + active, end), 0);
    const phase = localTime < beforeEnd ? "before" : localTime >= activeEnd ? "after" : "active";
    let activeTime;
    if (phase === "before") {
      if (t.fill !== "backwards" && t.fill !== "both") return null;
      activeTime = mathMax(localTime - t.delay, 0);
    } else if (phase === "after") {
      if (t.fill !== "forwards" && t.fill !== "both") return null;
      activeTime = mathMax(mathMin(localTime - t.delay, active), 0);
    } else activeTime = localTime - t.delay;
    const overall = (duration === 0 ? (phase === "before" ? 0 : iterations) : activeTime / duration) + t.iterationStart;
    let simple = isFinite(overall) ? overall % 1 : t.iterationStart % 1;
    if (simple === 0 && phase !== "before" && activeTime === active && iterations !== 0) simple = 1;
    const current = simple === 1 ? mathFloor(overall) - 1 : mathFloor(overall);
    const odd = mathAbs(current % 2) === 1;
    const forwards = t.direction === "normal" || (t.direction === "alternate" && !odd) || (t.direction === "alternate-reverse" && odd);
    return easingOf(t.easing)(forwards ? simple : 1 - simple);
  };
  // colors: #hex, rgb()/rgba() and a few names, as [r, g, b, a] in 0..1
  const NAMED = { black: "#000", white: "#fff", red: "#f00", green: "#008000", blue: "#00f", transparent: "#0000" };
  const parseColor = text => {
    text = NAMED[String(text).trim().toLowerCase()] || String(text).trim().toLowerCase();
    let m = /^#([0-9a-f]{3,8})$/.exec(text);
    if (m && [3, 4, 6, 8].includes(m[1].length)) {
      const h = m[1].length < 5 ? m[1].replace(/./g, c => c + c) : m[1];
      return [0, 2, 4, 6].map(i => (i < h.length ? parseInt(h.slice(i, i + 2), 16) / 255 : 1));
    }
    m = /^rgba?\(([^)]*)\)$/.exec(text);
    if (m) {
      const parts = m[1].split(/\s*[,/]\s*|\s+/).filter(Boolean);
      if (parts.length < 3) return null;
      const c = parts.slice(0, 3).map(v => (v.endsWith("%") ? parseFloat(v) / 100 : parseFloat(v) / 255));
      const a = parts[3] === undefined ? 1 : parts[3].endsWith("%") ? parseFloat(parts[3]) / 100 : parseFloat(parts[3]);
      return [...c, a].some(isNaN) ? null : [...c, a];
    }
    return null;
  };
  const clamp01 = x => mathMax(0, mathMin(1, x));
  const showNumber = x => { const v = Number(x.toPrecision(6)); return objectIs(v, -0) ? "0" : String(v); };
  const showColor = ([r, g, b, a]) => {
    const [R, G, B] = [r, g, b].map(c => mathRound(clamp01(c) * 255));
    a = clamp01(a);
    return a === 1 ? `rgb(${R}, ${G}, ${B})` : `rgba(${R}, ${G}, ${B}, ${showNumber(mathRound(a * 1000) / 1000)})`;
  };
  // premultiplied, as CSS Color 4 interpolates
  const mixColor = (a, b, p) => {
    const alpha = a[3] + (b[3] - a[3]) * p;
    if (alpha <= 0) return [0, 0, 0, 0];
    return [0, 1, 2].map(i => (a[i] * a[3] + (b[i] * b[3] - a[i] * a[3]) * p) / alpha).concat(alpha);
  };
  // transform functions: [name, numbers in px, deg or plain]
  const parseTransform = text => {
    text = String(text).trim();
    if (text === "none") return [];
    const out = [];
    const re = /([a-zA-Z0-9]+)\(([^)]*)\)\s*/y;
    let m, at = 0;
    while ((m = re.exec(text))) {
      at = re.lastIndex;
      const name = m[1].toLowerCase();
      const args = m[2].split(/\s*,\s*|\s+/).filter(Boolean).map(v => {
        const n = parseFloat(v);
        if (/deg$/.test(v)) return n;
        if (/grad$/.test(v)) return n * 0.9;
        if (/rad$/.test(v)) return n * 180 / Math.PI;
        if (/turn$/.test(v)) return n * 360;
        return n;
      });
      if (!["rotate", "rotatez", "translate", "translatex", "translatey", "scale", "scalex", "scaley"].includes(name) || args.some(isNaN)) return null;
      out.push([name, args]);
    }
    return at === text.length ? out : null;
  };
  const matrixOf = list => {
    let [a, b, c, d, e, f] = [1, 0, 0, 1, 0, 0];
    for (const [name, args] of list) {
      let m;
      if (name === "rotate" || name === "rotatez") {
        // Gecko: the angle a float in degrees, its radians a double, the sine and cosine floats
        // (StyleAngle, Matrix4x4::RotateZ)
        const r = mathFround(args[0]) * Math.PI / 180, cos = mathFround(mathCos(r)), sin = mathFround(mathSin(r));
        m = [cos, sin, -sin, cos, 0, 0];
      } else if (name === "translate") m = [1, 0, 0, 1, args[0], args[1] || 0];
      else if (name === "translatex") m = [1, 0, 0, 1, args[0], 0];
      else if (name === "translatey") m = [1, 0, 0, 1, 0, args[0]];
      else if (name === "scale") m = [args[0], 0, 0, args.length > 1 ? args[1] : args[0], 0, 0];
      else if (name === "scalex") m = [args[0], 0, 0, 1, 0, 0];
      else m = [1, 0, 0, args[0], 0, 0];
      [a, b, c, d, e, f] = [a * m[0] + c * m[1], b * m[0] + d * m[1], a * m[2] + c * m[3], b * m[2] + d * m[3],
        a * m[4] + c * m[5] + e, b * m[4] + d * m[5] + f];
    }
    return `matrix(${[a, b, c, d, e, f].map(showNumber).join(", ")})`;
  };
  const interpolate = (prop, from, to, p) => {
    if (prop === "opacity") {
      const a = parseFloat(from), b = parseFloat(to);
      return isNaN(a) || isNaN(b) ? null : showNumber(clamp01(a + (b - a) * p));
    }
    if (prop === "transform") {
      const a = parseTransform(from), b = parseTransform(to);
      if (!a || !b) return null;
      if (!a.length && !b.length) return "none";
      // none against a list: the list's identity functions
      const ends = [a.length ? a : b.map(([n, args]) => [n, args.map(() => (n.startsWith("scale") ? 1 : 0))]),
        b.length ? b : a.map(([n, args]) => [n, args.map(() => (n.startsWith("scale") ? 1 : 0))])];
      if (ends[0].length !== ends[1].length || ends[0].some(([n], i) => n !== ends[1][i][0])) return null;
      return matrixOf(ends[0].map(([n, args], i) => [n, args.map((v, j) => v + ((ends[1][i][1][j] ?? v) - v) * p)]));
    }
    const a = parseColor(from), b = parseColor(to);
    return a && b ? showColor(mixColor(a, b, p)) : null;
  };
  // The animations in effect among `list`, for the style engine to give their values: each its
  // pseudo-element, a CSS animation's name or "", its progress, its composite and, for a script's, the
  // keyframes (`__mrtComputed` op 19)
  shared.animationProgress = list => {
    const fields = [];
    for (const animation of list) {
      const { effect } = animationStates.get(animation), time = animation.currentTime;
      const progress = effect && time !== null ? progressOf(effect, time) : null;
      if (progress === null) continue;
      const { pseudoElement, composite, css, keyframes } = effectStates.get(effect);
      const frames = css === null ? keyframeList(keyframes) : [];
      fields.push(pseudoElement, css === null ? "" : css.name, `${progress}`, composite, `${frames.length}`);
      for (const { offset, easing, values } of frames) {
        const declarations = objectEntries(values).filter(([key]) => !["offset", "easing", "composite", "computedOffset"].includes(key));
        const nameOf = key => key === "cssFloat" ? "float" : key.startsWith("--") ? key : key.replace(/^webkit(?=[A-Z])/, "-webkit").replace(/[A-Z]/g, c => `-${c.toLowerCase()}`);
        fields.push(`${offset}`, `${easing ?? "linear"}`, `${values.composite ?? "auto"}`, declarations.map(([key, value]) => `${nameOf(key)}: ${value}`).join("; "));
      }
    }
    return fields.map(s => s + "\0").join("");
  };
  function animatedStyle(elt, pseudo, name) {
    // (the style engine has the values of a view transition's pseudo-elements)
    if (pseudo !== "" && /^::view-transition/i.test(pseudo) && viewTransitions.docs.some(d => d.tellAnimations(elt))) return null;
    if (!ANIMATED.has(name) || !animations.size) return null;
    let value = null;
    // the last animation of the element that changes it wins (composite: replace)
    for (const animation of animations) {
      const effect = animationStates.get(animation).effect;
      if (!effect || effect.target !== elt || (effect.pseudoElement || "") !== pseudo || animation.playState === "idle") continue;
      const time = animation.currentTime;
      if (time === null) continue;
      const progress = progressOf(effect, time);
      if (progress === null) continue;
      const frames = keyframeList(effectStates.get(effect).keyframes).filter(k => k.values[name] !== undefined || k.values[camelOf(name)] !== undefined);
      if (frames.length < 2) continue;
      const valueOf = k => String(k.values[name] !== undefined ? k.values[name] : k.values[camelOf(name)]);
      // the segment the progress falls in (before the first or after the last: the end one)
      let i = 0;
      while (i < frames.length - 2 && progress >= frames[i + 1].offset) i++;
      const from = frames[i], to = frames[i + 1];
      const span = to.offset - from.offset;
      const local = span === 0 ? 0 : (progress - from.offset) / span;
      const v = interpolate(name, valueOf(from), valueOf(to), easingOf(from.easing)(local));
      if (v !== null) value = v;
    }
    return value;
  }
  if (!isWorker) define(Element.prototype, "animate", function (keyframes, options) {
    ensureAnimations();
    const animation = new nativeAnimationClasses.Animation(new nativeAnimationClasses.KeyframeEffect(this, keyframes, options));
    if (options && typeof options === "object" && options.id !== undefined) animation.id = String(options.id);
    animation.play();
    return animation;
  });
  // The animations this file runs: those of a view transition's pseudo-elements, which are CSS
  // animations, then the script's
  function runtimeAnimations() {
    for (const d of viewTransitions.docs) d.followStyle();
    const all = [...animations], css = a => animationStates.get(a).cssName !== undefined;
    return [...all.filter(css), ...all.filter(a => !css(a))];
  }
  // CSS transitions and animations come before script animations (Web Animations' composite
  // order, as Gecko's getAnimations sorts them)
  if (!isWorker) define(Element.prototype, "getAnimations", function (options) {
    const given = options !== null && typeof options === "object" ? options : {};
    const subtree = !!given.subtree, pseudo = given.pseudoElement ?? null;
    const keep = node => node === this || (subtree && this.contains(node));
    // (an element's own do not include its pseudo-elements', but its subtree's do)
    const wanted = a => {
      const { target, pseudoElement } = effectStates.get(a.effect);
      return pseudo !== null ? target === this && pseudoElement === `${pseudo}` : pseudoElement === null || subtree;
    };
    return [...cssAnimations(keep), ...runtimeAnimations().filter(a => a.effect && keep(a.effect.target))].filter(wanted);
  });
  if (!isWorker) define(Document.prototype, "getAnimations", function () {
    return [...cssAnimations(node => node.isConnected && node.ownerDocument === this), ...runtimeAnimations()];
  });

  // The element names the code above reads (formOwner, the event handlers' windows)
  const HTML_NS = "http://www.w3.org/1999/xhtml";
  const elementGetter = name => isWorker ? null : reflectGetOwnPropertyDescriptor(Element.prototype, name).get;
  const localNameOf = elementGetter("localName"), namespaceOf = elementGetter("namespaceURI");
  const ownerDocumentOf = isWorker ? null : reflectGetOwnPropertyDescriptor(Node.prototype, "ownerDocument").get;
  // getElementsByTagName and getElementsByClassName are the C++ layer's live HTMLCollections
  // (native_lists.h, task e9dce), put here, where the prototypes' key order has them
  if (!isWorker) for (const iface of ["Element", "Document", "DocumentFragment"]) {
    nativeNodeMember(iface, "getElementsByTagName");
    nativeNodeMember(iface, "getElementsByClassName");
  }
  // ChildNode.remove, CharacterData's editing methods, Text.splitText and wholeText, Node.normalize and
  // DocumentFragment.getElementById are the C++ layer's (native_nodes.h)
  if (!isWorker) {
    for (const iface of ["Element", "CharacterData", "DocumentType"]) nativeNodeMember(iface, "remove");
    for (const name of ["substringData", "appendData", "insertData", "deleteData", "replaceData"]) nativeNodeMember("CharacterData", name);
    nativeNodeMember("Text", "splitText");
    nativeNodeMember("Text", "wholeText");
    nativeNodeMember("Node", "normalize");
    nativeNodeMember("DocumentFragment", "getElementById");
  }
  define(global, "CSS", { escape: s => String(s).replace(/[^a-zA-Z0-9_ -￿-]/g, c => "\\" + c) });

  // ---- URLs (the native parser, src/url.rs; bridge.js's URL class is built on these) ----

  const urlNative = global.__mrtURL;
  delete global.__mrtURL;
  // The parts a URL's setters change, in the native's order
  const URL_PARTS = { protocol: 0, username: 1, password: 2, host: 3, hostname: 4, port: 5, pathname: 6, search: 7, hash: 8 };
  // The URL string `spec` parsed, against the URL string `base` if given: its record, a plain object
  // with the values URL's getters give (URL_PARTS' names, origin, href). Throws a TypeError when
  // either is not a valid URL.
  //
  // The runtime's own code reads URLs with this and not with the URL class, whose accessors the page
  // can replace.
  function parseURL(spec, base) {
    const record = urlNative(0, spec, base);
    if (record === null) throw new TypeError("Invalid URL: " + spec);
    return record;
  }
  // The record of the URL `record` with `part` set to `value` as URL's setter does, or null when that
  // changes nothing (a host in a mailto: URL)
  const withURLPart = (record, part, value) => urlNative(1, record.href, URL_PARTS[part], value);
  const resolve = (spec, base) => parseURL(spec, base).href;

  // ---- module scripts: the script element's side (Gecko's ScriptLoader for type=module) ----
  //
  // The C++ layer fetches, links and evaluates a module graph (__mrtModuleScript, Gecko's
  // ModuleLoaderBase). It asks __mrt.fetchModule for each module's source and __mrt.resolveURL for
  // each specifier; here a fetch answers data: URLs only, bridge.js forwards the others to Firefox.

  // nsContentUtils::IsJavascriptMIMEType and IsJsonMimeType, on the type's essence
  const JS_MIME_TYPES = new Set(["text/javascript", "text/ecmascript", "application/javascript", "application/ecmascript",
    "application/x-javascript", "application/x-ecmascript", "text/javascript1.0", "text/javascript1.1",
    "text/javascript1.2", "text/javascript1.3", "text/javascript1.4", "text/javascript1.5", "text/jscript",
    "text/livescript", "text/x-ecmascript", "text/x-javascript"]);
  // MimeTypeMatchesExpectedModuleType: the response's type against the import's (javascript, json)
  function mimeTypeMatches(contentType, moduleType) {
    const essence = String(contentType || "").split(";")[0].trim().toLowerCase();
    if (moduleType === "json") return essence === "application/json" || essence === "text/json" || /\/[^/]*\+json$/.test(essence);
    return JS_MIME_TYPES.has(essence);
  }
  // A data: URL's MIME type and text (fetch's data: URL processor; the bytes read as UTF-8), or
  // null when it is not one. Base64 needs atob (bridge.js).
  function readDataURL(url) {
    const m = /^data:([^,]*),([\s\S]*)$/i.exec(url);
    if (!m) return null;
    let type = m[1].trim(), bytes = m[2].replace(/%([0-9a-fA-F]{2})/g, (_, h) => stringFromCharCode(parseInt(h, 16)));
    if (/;\s*base64$/i.test(type)) {
      if (!global.atob) return null;
      type = type.replace(/;\s*base64$/i, "");
      try { bytes = global.atob(bytes); } catch (e) { return null; }
    }
    let text = bytes;
    try { text = decodeURIComponent(escape(bytes)); } catch (e) {}
    return { type: type || "text/plain;charset=US-ASCII", text };
  }
  // The document's base URL for module scripts (bridge.js: the page's URL)
  let documentBaseURL = "http://localhost/";
  // A <script type=module>: its graph fetched, linked and evaluated, then load at an external one, or
  // error when its graph could not be fetched (ScriptLoader::ProcessRequest and FireScriptAvailable).
  // Returns __mrtModuleScript's result: 0 evaluated, 1 not fetched, 2 threw; -1 when the element
  // had already started (ScriptElement's mAlreadyStarted). `loaded`: the URL its graph was loaded from
  // before (bridge.js startModuleScript), used instead of its src; `withCredentials`: its credentials mode then;
  // `failures`: the modules that did not load in it.
  const alreadyStarted = share("alreadyStarted", () => new WeakSet());
  // The scripts the fragment parser (innerHTML, outerHTML, insertAdjacentHTML) or DOMParser made
  // never run, wherever they are inserted later: they are marked already started
  // (nsHtml5TreeOperation's PreventExecution). bridge.js's classic scripts keep their own mark ("ran").
  // A classic or module script's "already started" (`ran`, bridge.js) is the element's flag in the
  // arena (EL_SCRIPT_STARTED, __mrtScriptStarted), not a set of reflectors: the arena's clones copy
  // it whatever clones them (cloneNode, importNode, a range's contents, a document's copy), as HTML's
  // script cloning steps say, and it is saved with the node (task 3ac91). A worker has no nodes.
  const ranScripts = share("ran", () => isWorker ? new WeakSet() : objectAssign(objectCreate(null), {
    has: el => __mrtScriptStarted(el, false),
    add(el) { __mrtScriptStarted(el, true); return this; },
  }));
  function preventExecution(root) {
    for (const el of root.querySelectorAll("script")) {
      alreadyStarted.add(el);
      ranScripts.add(el);
    }
  }
  // The URL of an external module script; null when its src is empty or does not parse
  const moduleScriptURL = el => {
    const src = readAttribute(el, "src") ?? "";
    return src.trim() === "" ? null : global.__mrt.resolveURL(global.__mrt.documentSpec(src), global.__mrt.baseURL());
  };
  // Whether a module script and its imports are fetched with credentials also from another origin
  // (its element's GetCORSMode: use-credentials)
  const moduleWithCredentials = el => (readAttribute(el, "crossorigin") || "").toLowerCase() === "use-credentials";
  const moduleRunTask = moduleRunElement => () => runModuleScript(moduleRunElement);
  function runModuleScript(el, loaded, withCredentials = moduleWithCredentials(el), failures = undefined) {
    if (alreadyStarted.has(el)) return -1;
    alreadyStarted.add(el);
    const inline = loaded === undefined && readAttribute(el, "src") === null;
    let result;
    // the module's evaluation is page code (ScriptLoader::EvaluateScript's nsAutoMicroTask)
    if (inline) {
      result = callPage(__mrtModuleScript, undefined, [global.__mrt.baseURL(), global.__mrt.scriptText ? global.__mrt.scriptText(el) : el.textContent, withCredentials, failures]);
    } else {
      // an empty or unparsable src: the error event, nothing fetched
      const url = loaded ?? moduleScriptURL(el);
      result = url === null ? 1 : callPage(__mrtModuleScript, undefined, [url, null, withCredentials, failures]);
    }
    if (result === 1) el.dispatchEvent(trustEvent(new Event("error")));
    else if (!inline) el.dispatchEvent(trustEvent(new Event("load")));
    return result;
  }
  // HTML's insertion steps (a link's sheet, a script's preparation, a frame's window), a script's
  // children changed steps, and appendChild, insertBefore and the textContent setter around them are
  // the C++ layer's (native_nodes.h's WithInsertionSteps); they call __mrt.insertedLink and
  // __mrt.insertedScript below.
  const isModuleScript = el => (readAttribute(el, "type") || "").trim().toLowerCase() === "module";

  // ---- windows and frames (DESIGN, "Same-origin frames: the build plan") ----
  //
  // The relations between the runtime's windows come from the C++ layer (__mrtWindows), which keeps
  // each frame element's window (Gecko: the BrowsingContext tree, WindowProxy's indexed getter is
  // the C++ resolve hook's). A frame's window is its WindowProxy (the C++ layer's FrameWindowProxy,
  // GAPS B260): contentWindow, frames and this window's own window/self/globalThis are that one
  // object; the page's own window is its global.
  const WINDOWS = { contentWindow: 0, contentDocument: 1, parent: 2, frameElement: 3, frames: 4, closed: 5, navigate: 6, top: 7 };
  const winGetter = (name, get) => defineOwn(global, name, { get, set(v) { define(global, name, v); }, configurable: true, enumerable: true });
  winGetter("parent", () => __mrtWindows(WINDOWS.parent));
  winGetter("top", () => __mrtWindows(WINDOWS.top));
  winGetter("frameElement", () => __mrtWindows(WINDOWS.frameElement));
  winGetter("frames", () => global);
  winGetter("length", () => __mrtWindows(WINDOWS.frames).length);
  winGetter("closed", () => __mrtWindows(WINDOWS.closed, global));
  define(global, "opener", null);
  // (an iframe's and a legacy frame's: both have a browsing context, nsGenericHTMLFrameElement)
  for (const iface of ["HTMLIFrameElement", "HTMLFrameElement"]) onHTMLInterface(iface, ({ prototype: frameProto }) => {
    defineOwn(frameProto, "contentWindow", { get() { if (policyFramesPending > 0 || global.__mrt.frameAdExpanded || global.__mrt.framePolicyDecide) noteFrameAccess(this, "contentWindow"); return __mrtWindows(WINDOWS.contentWindow, this); }, configurable: true, enumerable: true });
    defineOwn(frameProto, "contentDocument", { get() { if (policyFramesPending > 0 || global.__mrt.frameAdExpanded || global.__mrt.framePolicyDecide) noteFrameAccess(this, "contentDocument"); return __mrtWindows(WINDOWS.contentDocument, this); }, configurable: true, enumerable: true });
  });

  // document.open, write and close (HTML #dynamic-markup-insertion; Gecko's Document::Open,
  // WriteCommon and Close). A document's active parser is the C++ layer's (__mrtWriteParser): the
  // page's load parser until the page is parsed, or the script-created parser document.open made,
  // until document.close's end of input is parsed. The insertion point is defined in a
  // script-created parser, and in the load's parser while it runs a parser-blocking script (its
  // script nesting level, which bridge.js's parserScript counts). There a write inserts its text and
  // parses it at once, up to the end of that text, as nsHtml5Parser::Parse does: the nodes are in
  // the document when write returns, and each script in it runs where it is, through the
  // document's window's bridge.js (no script runs in a document without a window); an external
  // classic one blocks the parser until it has loaded and run (bridge.js's blockParser). Elsewhere a
  // write is ignored while an external or module script runs (Gecko's ignore-destructive-writes
  // counter, which bridge.js's runScriptElement counts), else it stops that parser and opens the
  // document.
  // They are the C++ layer's (native_nodes.h, task 13f40), with the write state of each document;
  // bridge.js's script runner moves its counters through __mrt.scriptNesting and ignoreWrites below,
  // and a closed written document's window side is __mrt.writtenDocumentClosed.
  const writeParser = !isWorker ? __mrtWriteParser : null;
  if (!isWorker) for (const name of ["open", "write", "writeln", "close"]) nativeNodeMember("Document", name);
  // a written document's end (Document::Close after its parser is done): its deferred scripts, then
  // its load events in a task, once what it loads has loaded (bridge.js's writtenParsingDone)
  function writtenDocumentClosed(doc) {
    const win = doc.defaultView;
    const mrt = win && win.__mrt;
    if (mrt && mrt.writtenParsingDone) mrt.writtenParsingDone(doc);
    else global.__mrt.queueTask(writtenLoadTask(doc));
  }
  // (the task of those load events: task 30f05, a maker whose scope capture.js savedTask knows, kind
  // "writtenLoad"; it does nothing once another document is the window's)
  const writtenLoadTask = writtenLoadDocument => () => {
    if (writtenLoadDocument !== global.document) return;
    if (global.__mrt.writtenLoadStarts && !global.__mrt.writtenLoadStarts()) return;
    global.__mrt.setReadyState("complete");
    fireWindowLoad();
    if (global.__mrt.writtenLoadTold && global.__mrt.writtenLoadTold()) return;
    const own = global.__mrt.ownFrame, frame = own ? own() : global.frameElement;
    if (!frame) return;
    // (the event is made in the frame element's window, which can be of another origin)
    if (own) frame.ownerDocument.defaultView.__mrt.frameLoadEvent(frame);
    else frame.dispatchEvent(trustEvent(new Event("load")));
  };

  // A src that leaves a frame at its initial about:blank: about:blank (with a query or fragment) and
  // a javascript: URL, whose script runFrameJavascriptURL runs
  const isInitialBlank = src => /^\s*(about:blank([?#].*)?|javascript:.*)\s*$/is.test(src);
  const isJavascriptURL = src => /^\s*javascript:/i.test(src);
  // A frame's javascript: src (DESIGN "javascript: URLs", B296): checked in this window (Trusted
  // Types), then run in a task in the frame's window; a string result is loaded as the frame's new
  // document at its document's URL, which fires the frame's load. Otherwise the document stays and,
  // at the frame's insertion (`initial`), its about:blank's load fires, once, now. The parent's load
  // waits for it.
  //
  // Another navigation of the frame that starts meanwhile ends this one (frameTurn); this one ends
  // another only when it has a string to load.
  function runFrameJavascriptURL(el, src, initial) {
    let href;
    try { href = global.__mrt.javascriptURLChecked(resolve(src)); } catch (e) { href = null; }
    const unblock = global.__mrt.blockOnload("frame " + src);
    const turn = frameTurn(el);
    queueFrameScript(el, () => {
      if (frameTurn(el) !== turn) { unblock(); return; }
      const win = el.contentWindow;
      const doc = el.contentDocument;
      const html = href !== null && win && doc && win.__mrt ? win.__mrt.evaluateJavascriptURL(href) : null;
      // (the script may have submitted a form into the frame: that navigation stands)
      if (frameTurn(el) !== turn) { unblock(); return; }
      if (html !== null && el.contentDocument === doc) {
        loadScriptResult(el, html, doc.URL, unblock, turn);
        return;
      }
      if (initial) el.dispatchEvent(trustEvent(new Event("load")));
      unblock();
    });
  }

  // Loads the string a javascript: URL gave as the frame's document, unless another navigation takes
  // the turn after the script's, `turn`, first. It takes the current history entry's place.
  function loadScriptResult(el, html, url, unblock, turn, type = 0) {
    const load = () => {
      if (frameTurn(el) !== turn) { unblock(); return; }
      if (frameLinks.has(el)) { queueFrameScript(el, load); return; }
      takeFrameTurn(el);
      global.__mrt.loadFrame(el, html, url, unblock, undefined, null, type, false, true);
    };
    load();
  }

  // ---- which of a frame's navigations loads (DESIGN "Several navigations of one frame", GAPS B507) ----
  //
  // Each frame element's count of the navigations that started, from its attributes and from its
  // window (bridge.js's navigateTo). The latest one loads: its queued task has the count it started
  // with (its turn), and does nothing when the count has moved on, as Gecko's nsDocShell::InternalLoad
  // stops the load before it.
  //
  // A src change, a Location member and a form take their turn when they are made, a link in a task of
  // its own (nsDocShell's OnLinkClickEvent): so a link wins over what follows it in the same task. A
  // javascript: URL takes none until its script has given a string, and is dropped when another
  // navigation starts before it runs.
  const frameTurns = new WeakMap();
  const frameTurn = el => frameTurns.get(el) || 0;
  function takeFrameTurn(el) {
    const turn = frameTurn(el) + 1;
    frameTurns.set(el, turn);
    // (bridge.js) a document still fetched for it is dropped too
    global.__mrt.frameReplaced(el);
    return turn;
  }
  // How many links clicked for each frame element, and javascript: URLs of it, wait for their task. A
  // load whose task comes before a link's goes behind it (behindFrameLinks): Gecko's is not finished
  // when the link's event runs, while a srcdoc's or another window's here would be.
  const frameLinks = new WeakMap(), frameScripts = new WeakMap();
  const frameTasksWait = el => frameLinks.has(el) || frameScripts.has(el);
  // Queues `run` as a task counted in `waiting` until it starts
  function queueCounted(waiting, el, run) {
    waiting.set(el, (waiting.get(el) || 0) + 1);
    global.__mrt.queueTask(() => {
      const left = waiting.get(el) - 1;
      if (left > 0) waiting.set(el, left); else waiting.delete(el);
      run();
    });
  }
  // A link's navigation of the frame, in a task of its own; a javascript: URL's script
  const queueFrameLink = (el, start) => queueCounted(frameLinks, el, start);
  const queueFrameScript = (el, run) => queueCounted(frameScripts, el, run);
  // Queues `task` again when such links wait; returns whether it did
  function behindFrameLinks(el, task) {
    if (!frameLinks.has(el)) return false;
    global.__mrt.queueTask(task);
    return true;
  }

  // ---- frame navigation scheduling (DESIGN "Frame lazy-loading policy") ----
  //
  // A frame element's navigations from its attributes all start here: at its insertion into a
  // document with a window (the C++ layer's FramesInserted, after it made the frame's window and
  // initial about:blank) and when its src or srcdoc changes while it has a window (LoadSrc from
  // AfterSetAttr). Each resolves the frame's navigation, asks decideFrameNavigation whether it starts
  // now, and starts it through __mrt.loadFrame, which bridge.js routes: this origin's document
  // fetched, a window of this runtime's site, another site's runtime, or a data: window.
  // Explicit navigation of a frame's window (location, javascript: URLs it runs) does not come here.

  // The navigation a frame element's attributes ask for (HTML's "process the iframe attributes";
  // Gecko's nsGenericHTMLFrameElement::LoadSrc): srcdoc first, else its src, as one of
  //   srcdoc      `html` loaded at about:srcdoc
  //   url         `url` (the attribute as written) fetched, or opened in another window or runtime
  //   javascript  `url`, a javascript: URL, run in the frame's window (runFrameJavascriptURL)
  //   blank       `url`, about:blank with or without a query or fragment
  //   none        no src, or an empty one: about:blank (startFrameNavigation gives a URL that does
  //               not parse the same)
  // `label` names the parent's load blocker.
  const NO_FRAME_SRC = { __proto__: null, kind: "none", url: "about:blank", label: "frame" };
  function resolveFrameNavigation(el) {
    // (srcdoc is an iframe's: a legacy frame has none, HTMLFrameElement)
    const srcdoc = el.localName === "iframe" ? readAttribute(el, "srcdoc") : null;
    if (srcdoc !== null) return { kind: "srcdoc", html: srcdoc, url: "about:srcdoc", label: "frame srcdoc" };
    const src = readAttribute(el, "src");
    if (src === null || src.trim() === "") return NO_FRAME_SRC;
    if (!isInitialBlank(src)) return { kind: "url", url: src, label: "frame " + src };
    if (isJavascriptURL(src)) return { kind: "javascript", url: src };
    return { kind: "blank", url: src, label: "frame " + src };
  }

  // Whether a frame's navigation starts now or waits: { load: "now" | "defer", reason }. `trigger` is
  // what asked: "insert" or "attribute". An iframe whose
  // loading attribute is lazy waits for the viewport (Gecko's HTMLIFrameElement::SetLazyLoading, then
  // nsGenericHTMLFrameElement::LoadSrc doing nothing while mLazyLoading): every navigation of its
  // attributes, srcdoc and no src included, as Gecko; not in a document whose scripting is disabled
  // (Element::MaybeStartLazyLoading). Then the standalone viewer's opt-in ad pilot (task ded77):
  // with the launch's rules (bridge.js's __mrt.frameAdRule, absent when the pilot is off), a URL
  // navigation of an iframe or legacy frame to another site's HTTP(S) URL that a rule matches waits
  // for the viewport too, or for a trusted load request (frameLoadRequest); an iframe whose loading
  // attribute is eager is left out. Everything else loads now. With the pilot on, a decision also
  // carries the rule (`rule`) or why none applied (`fallback`), for the frame-policy log lines.
  const isLazyFrame = el => el.localName === "iframe" && el.namespaceURI === "http://www.w3.org/1999/xhtml" &&
    (readAttribute(el, "loading") || "").trim().toLowerCase() === "lazy" && !scriptingDisabled();
  // Whether this window's document has scripting disabled (Document::IsScriptEnabled): a frame
  // sandboxed without allow-scripts, or inside one, as the sandboxing flags are inherited. The
  // runtime does not enforce this flag (the scripts still run; of sandboxing it has only the opaque
  // origin, bridge.js's sandboxesOrigin); this is only the lazy-loading rule's input. The attribute is read now, where Gecko took the flags at the navigation. A frame
  // whose embedder is in another runtime has no frameElement here: not disabled.
  function scriptingDisabled() {
    try {
      for (let w = global, depth = 0; w && depth < 64; depth++) {
        const frame = w.__mrt.ownFrame ? w.__mrt.ownFrame() : w.frameElement;
        if (!frame) return false;
        const sandbox = readAttribute(frame, "sandbox");
        if (sandbox !== null && !/(^|[\t\n\f\r ])allow-scripts([\t\n\f\r ]|$)/i.test(sandbox)) return true;
        w = frame.ownerDocument.defaultView;
      }
    } catch (e) {}
    return false;
  }
  // With the expanded pilot (task f07c5, __mrt.frameAdExpanded) a window of an ad's runtime holds its
  // frames' HTTP(S) URL navigations too (reason "ad-runtime", carrying the inherited rule), and a
  // decision records the rule that identified the frame as an ad (`adRule`, held or not), which its
  // runtime inherits (frameAdIdentity, bridge.js's frameOpen).
  //
  // The scripted policy (task 85de4, bridge.js's __mrt.framePolicyDecide, absent without a script)
  // decides next, after lazy loading and loading=eager, for HTTP(S) URL navigations only: its
  // "defer" holds the frame as "script" (released as an ad is), its "load" starts it now and keeps
  // it from the geometry check (`scriptLoad`); for "pass" and every failure the built-in decision
  // stands, with `script` saying why, for the log.
  const isEagerFrame = el => el.localName === "iframe" && (readAttribute(el, "loading") || "").trim().toLowerCase() === "eager";
  // the author's loading mode of a frame, as the script's facts give it
  const loadingMode = el => {
    if (el.localName !== "iframe") return "auto";
    const v = (readAttribute(el, "loading") || "").trim().toLowerCase();
    return v === "lazy" || v === "eager" ? v : "auto";
  };
  function decideFrameNavigation(el, nav, trigger) {
    if (isLazyFrame(el)) return { load: "defer", reason: "lazy" };
    const adRule = global.__mrt.frameAdRule;
    if (!adRule || nav.kind === "none") return { load: "now", reason: "eager" };
    if (el.namespaceURI !== "http://www.w3.org/1999/xhtml" || (el.localName !== "iframe" && el.localName !== "frame"))
      return { load: "now", reason: "eager", fallback: "not-frame" };
    if (nav.kind !== "url") return { load: "now", reason: "eager", fallback: nav.kind };
    const eager = isEagerFrame(el);
    let url;
    try { url = frameURL(nav.url, frameStates.get(el)?.base); } catch (e) { return { load: "now", reason: "eager", fallback: eager ? "loading-eager" : "bad-url" }; }
    const match = adRule(url);
    const http = /^https?:/i.test(url);
    const inherited = !match.rule && global.__mrt.frameAdProvenance && http ? inheritedAdRule() : null;
    const identity = match.rule || inherited;
    if (eager) return { load: "now", reason: "eager", fallback: "loading-eager", adRule: identity };
    const builtin = match.rule ? { load: "defer", reason: "ad", rule: match.rule, adRule: identity }
      : inherited && global.__mrt.frameAdExpanded ? { load: "defer", reason: "ad-runtime", rule: inherited, adRule: identity }
      : { load: "now", reason: "eager", fallback: match.fallback, adRule: identity };
    if (!global.__mrt.framePolicyDecide || !http) return builtin;
    const asked = askFramePolicy(el, {
      phase: "navigate", trigger, url, element: el.localName, loading: loadingMode(el), geometry: null,
      contentRead: !!frameStates.get(el)?.used,
      adRule: match.rule || null, adRuntime: inherited,
      builtin: builtin.load === "defer" ? { decision: "defer", reason: builtin.reason } : { decision: "load", reason: builtin.fallback },
    });
    if (asked.decision === "defer") return { load: "defer", reason: "script", rule: asked.label, adRule: identity };
    if (asked.decision === "load") return { load: "now", reason: "eager", fallback: "script", rule: asked.label, adRule: identity, scriptLoad: true };
    builtin.script = asked.fallback;
    return builtin;
  }
  // The scripted policy's answer for `facts` (bridge.js's framePolicyDecide). Its failures are
  // logged once per kind and runtime with the script's message: "error", and "off" with why.
  const framePolicyFailures = new Set();
  function askFramePolicy(el, facts) {
    const asked = global.__mrt.framePolicyDecide(facts);
    if ((asked.fallback === "error" || asked.fallback === "off") && !framePolicyFailures.has(asked.fallback)) {
      framePolicyFailures.add(asked.fallback);
      logFramePolicy("script-" + asked.fallback, el, { message: `"${String(asked.message || "").replace(/\s+/g, " ")}"` });
    }
    return asked;
  }
  // The ad rule this window's frames inherit (expanded pilot), or null: the rule its runtime was
  // opened for (bridge.js's __mrt.adRuntimeRule, from the embedder's frameOpen across runtimes),
  // else, for a window of this runtime inside a frame, the rule its frame element was identified by
  // in its parent's window, or the one the parent window inherits.
  function inheritedAdRule() {
    if (global.__mrt.adRuntimeRule) return global.__mrt.adRuntimeRule;
    let frame = null;
    try { frame = global.__mrt.ownFrame ? global.__mrt.ownFrame() : __mrtWindows(WINDOWS.frameElement); } catch (e) {}
    const parent = frame && frame.ownerDocument && frame.ownerDocument.defaultView;
    if (!parent || parent === global || !parent.__mrt || !parent.__mrt.frameAdIdentity) return null;
    return parent.__mrt.frameAdIdentity(frame) || parent.__mrt.inheritedAdRule();
  }
  // the rule a frame element of this window was identified by at its latest decision, or null
  const frameAdIdentity = el => frameStates.get(el)?.adRule || null;
  // the ad pilot's diagnostics (task ded77): one line per decision, release, drop and first content
  // read while pending, with the frame's kind and destination, in the runtime's log (the native
  // console.log, not the page's console object); only with the pilot on
  function logFramePolicy(what, el, fields) {
    if (!global.__mrt.frameAdRule) return;
    const nav = resolveFrameNavigation(el);
    const parts = ["frame-policy", what];
    for (const k in fields) if (fields[k] !== undefined && fields[k] !== null) parts.push(`${k}=${fields[k]}`);
    parts.push(`frame=${el.localName}`, `id=${el.id || "-"}`, `url=${nav.url || nav.kind}`);
    applyNative(nativeConsole.log, undefined, [parts.join(" ")]);
  }
  // the reasons the ad pilot holds a frame for: a rule ("ad"), the ad runtime it is in
  // ("ad-runtime") and its geometry ("hidden"), the latter two with the expanded pilot (task f07c5)
  const POLICY_REASONS = ["ad", "ad-runtime", "hidden", "script"];
  // whether a held frame waits for its geometry, as "hidden" does: one the script held at the
  // geometry check while it was hidden (`cond`); a script hold of any other frame waits as an ad
  const heldForGeometry = state => state.reason === "hidden" || (state.reason === "script" && !!state.cond);
  const isPolicyReason = reason => POLICY_REASONS.includes(reason);
  // how many frames the ad pilot holds in this window: the content getters look only while some are
  let policyFramesPending = 0;
  // A read of a held frame's contentWindow or contentDocument; the reader gets the initial
  // about:blank as before. For an ad it is recorded (counted and logged the first time), never a
  // reason to load. A frame held for its geometry loads at once: the page uses it, so it is not a
  // forgotten cookie-sync frame (a hidden helper the page talks to, the expanded pilot's protection).
  // With the expanded pilot a read before any hold marks the frame `used`: frameHiddenHold then
  // never holds it (a page that reads it at once and waits for its load).
  function noteFrameAccess(el, via) {
    const state = frameStates.get(el);
    if (state && !state.pending && (global.__mrt.frameAdExpanded || global.__mrt.framePolicyDecide)) state.used = true;
    if (!state || !state.pending || !isPolicyReason(state.reason)) return;
    if (state.accesses++ === 0) logFramePolicy("access", el, { reason: state.reason, cond: state.cond, rule: state.rule, via });
    if (heldForGeometry(state)) releaseFrameNavigation(el, state.pending, "access");
  }

  // A frame's navigation, started: srcdoc and URLs in a task (bridge.js fetches a URL), a URL resolved
  // against `base`, else the document's base URL now (nsFrameLoader::LoadFrame: the lazy-load
  // state's base URI first, then the element's); a javascript: URL's script in a task of the frame's
  // window. At insertion, a frame left at its initial about:blank fires that document's load at once,
  // as Gecko does, after the document took the src's query and fragment (nsDocShell's
  // CompleteInitialAboutBlankLoad; GAPS B627). On an attribute change,
  // about:blank loads a new, empty about:blank document of this window's origin and fires load,
  // whatever the frame had (a cross-origin document in another runtime, which ends, a same-origin
  // one, or about:blank itself; GAPS B258), as Firefox navigates to it. An about:blank that only
  // changes the fragment of the frame's about:blank is a fragment navigation of the frame's window: the
  // document stays, and no load fires (GAPS B52, B627).
  // A removed or empty src, and a URL that does not parse, are about:blank (LoadFrame; GAPS B541).
  // A frame that loads blocks its parent document's load event from now until its own load (the
  // frame's docshell blocks it when its load starts, nsDocShell); loadFrame is handed the unblocking.
  // The task loads the document a frame had when the page was left, if there is one (bridge.js's
  // loadAttributeFrame); a later navigation of the attributes or of the frame's window drops that one.
  function startFrameNavigation(el, nav, trigger, base) {
    if (global.__mrt.readFrameSandbox) global.__mrt.readFrameSandbox(el);
    if (global.__mrt.frameNavigationStarts) global.__mrt.frameNavigationStarts(el);
    const initial = trigger === "insert";
    let url = nav.url;
    if (nav.kind === "url") {
      try { url = frameURL(url, base); } catch (e) { nav = NO_FRAME_SRC; url = nav.url; }
    }
    // (bridge.js) a form's submission still loading in it ends now, not when this load starts
    if (!initial) global.__mrt.frameSubmission(el);
    // (the page was gone back to: the frame loads the document it had, whatever its attributes say)
    if (initial && nav.kind !== "srcdoc" && nav.kind !== "url" && global.__mrt.hasKeptFrame(el)) {
      global.__mrt.queueTask(frameLoadTask(el, "", "about:blank", global.__mrt.blockOnload("frame"), takeFrameTurn(el)));
      return;
    }
    if (nav.kind === "srcdoc" || nav.kind === "url") {
      const unblock = global.__mrt.blockOnload(nav.label);
      const html = nav.kind === "srcdoc" ? nav.html : null;
      if (nav.kind === "url") {
        // (what frameHiddenHold may hold: this navigation of the attributes, no other of the frame)
        const state = frameStates.get(el);
        if (state) state.attrURL = url;
      }
      global.__mrt.queueTask(frameLoadTask(el, html, url, unblock, takeFrameTurn(el)));
    } else if (nav.kind === "javascript") {
      runFrameJavascriptURL(el, nav.url, initial);
    } else if (initial) {
      if (nav.kind === "blank") global.__mrt.setInitialURL(el, url.trim());
      el.dispatchEvent(trustEvent(new Event("load")));
    } else if (blankFragmentOnly(el, url.trim())) {
      el.contentWindow.__mrt.navigateByName(url.trim(), { replace: global.__mrt.frameLoadReplaces(el) });
    } else {
      const unblock = global.__mrt.blockOnload(nav.label);
      global.__mrt.queueTask(frameLoadTask(el, "", url.trim(), unblock, takeFrameTurn(el)));
    }
  }
  // A frame's load, started in a task, unless another navigation took its turn meanwhile. (task 9f3f1:
  // a maker whose scope capture.js savedTask knows, kind "frameLoad"; saved when its parent's load has
  // fired, so its unblocking does nothing)
  const frameLoadTask = (frameTaskElement, frameTaskHTML, frameTaskURL, frameTaskUnblock, frameTaskTurn) => () => {
    if (frameTurn(frameTaskElement) !== frameTaskTurn) { frameTaskUnblock(); return; }
    if (behindFrameLinks(frameTaskElement, frameLoadTask(frameTaskElement, frameTaskHTML, frameTaskURL, frameTaskUnblock, frameTaskTurn))) return;
    global.__mrt.loadAttributeFrame(frameTaskElement, frameTaskHTML, frameTaskURL, frameTaskUnblock);
  };

  // Each frame element's scheduling state in this window, from its insertion until its removal:
  // `started`, whether a navigation started since the insertion (a deferred one then starts as an
  // attribute change, else as the insertion's, with its initial about:blank load event), and
  // `pending`, the token of its deferred navigation or null, its `reason` and `rule` (and `cond`,
  // the geometry of a hidden one), `adRule`, the rule its latest decision identified it by (kept
  // when it is released), `released`, whether its current navigation came from a release (not held
  // again for its geometry), `attrURL`, the URL its attributes' latest navigation started with,
  // `used`, whether page script read its content (never held for its geometry, expanded pilot),
  // and `base`, the base URL when it was
  // deferred (HTMLIFrameElement::UpdateLazyLoadState, at SetLazyLoading and BindToTree: a src
  // changed while pending keeps it), which its URL resolves against when released. A frame has at
  // most one pending navigation: a new decision replaces it, and the release checks the token.
  const frameStates = new WeakMap();
  // The frames whose navigation waits for the viewport, in deferral order: this document's lazy-load
  // observer (Document::EnsureLazyLoadObserver), registered with the refresh tick as an
  // IntersectionObserver's document is, so a DOM change, a scroll of the document or of an element,
  // and a new pending frame make the next tick look at them.
  const lazyFrames = [];
  const lazyEntry = { win: global, observers: lazyFrames, update: () => updateLazyFrames() };
  // DOMIntersectionObserver::CreateLazyLoadObserver: threshold 0, the dom.lazy-loading.margin.*
  // prefs (600 px on each side) as the scroll margin (dom.lazy-loading.margin.is-scroll), which the
  // implicit root takes too; __mrtIntersections's margins: the root margin, then the scroll margin
  const LAZY_MARGINS = [0, 0, 0, 0, 0, 0, 0, 0, 600, 0, 600, 0, 600, 0, 600, 0];
  function deferFrameNavigation(el, state, decision) {
    if (!state.pending) state.base = frameBaseURL();
    const token = {};
    state.pending = token;
    if (isPolicyReason(decision.reason) && !isPolicyReason(state.reason)) policyFramesPending++;
    else if (!isPolicyReason(decision.reason) && isPolicyReason(state.reason)) policyFramesPending--;
    state.reason = decision.reason;
    state.rule = decision.rule || null;
    state.cond = decision.cond || null;
    if (!lazyFrames.includes(el)) lazyFrames.push(el);
    if (!isWorker && !intersectionObservers.docs.includes(lazyEntry)) intersectionObservers.docs.push(lazyEntry);
    intersectionObservers.scheduled = true;
  }
  // a frame's pending navigation dropped (released, removed, or no longer deferred)
  function dropPendingFrame(el, state) {
    if (state) {
      if (state.pending && isPolicyReason(state.reason)) policyFramesPending--;
      state.pending = null; state.base = null; state.reason = null; state.rule = null; state.cond = null; state.accesses = 0;
    }
    const i = lazyFrames.indexOf(el);
    if (i >= 0) lazyFrames.splice(i, 1);
  }
  // The lazy-load observer's update, at a refresh tick (Document::UpdateIntersections): the pending
  // frames near the viewport, through the frames' viewports and clips up to the top document as an
  // IntersectionObserver with the implicit root sees them; a frame with no box (display: none) is
  // not near. Each is released in a task (NotifyIntersectionObservers, then LazyLoadCallback's
  // StopLazyLoading(TriggerLoad::Yes)) if it is still the same pending navigation then. A frame held
  // for its geometry (expanded pilot) is released, as "visible", once hiddenCondition no longer holds.
  function updateLazyFrames() {
    if (lazyFrames.length === 0) return;
    const frames = lazyFrames.slice();
    const g = __mrtIntersections(global.document, null, LAZY_MARGINS, frames);
    const near = [];
    frames.forEach((el, i) => {
      const state = frameStates.get(el);
      if (!state || !state.pending) return;
      if (heldForGeometry(state)) {
        if (hiddenCondition(g, i * 14) === null) near.push([el, state.pending, "visible"]);
      } else if (g[i * 14 + 9] === 1) near.push([el, state.pending, "viewport"]);
    });
    if (near.length === 0) return;
    global.__mrt.queueTask(() => {
      for (const [el, token, by] of near) releaseFrameNavigation(el, token, by);
    });
  }
  // Whether a frame's geometry, its 14 numbers at `at` of an __mrtIntersections result with the
  // lazy-load margins, lets the expanded pilot hold it: "display-none" when it has no box (it or an
  // ancestor is display: none), "tiny" when its box is at most 1 x 1 CSS px (60 app units) and not
  // within the margins of the viewport; else null.
  function hiddenCondition(g, at) {
    if (g[at] === 0) return "display-none";
    if (g[at + 7] <= 60 && g[at + 8] <= 60 && g[at + 9] !== 1) return "tiny";
    return null;
  }
  // (bridge.js, at the refresh tick that would open a frame of another site's runtime, after layout)
  // The expanded pilot (task f07c5): hold that frame instead, as "hidden", when hiddenCondition
  // says so; returns whether it did. Only the navigation of the frame's attributes, to the HTTP(S)
  // `url`, is held, and not again after a release, nor an iframe whose loading is eager, nor in a
  // hibernated page (no layout: it loads as before).
  //
  // The scripted policy (task 85de4) is asked here too, with the geometry ("geometry" phase), for a
  // frame whose navigation it passed on: its "defer" holds the frame as "script" (with `cond`
  // when it is hidden: then it is released as a hidden one is, else as an ad), its "load" lets it
  // open; on "pass" or a failure the expansion's rule stands, if it is on.
  function frameHiddenHold(el, url) {
    const expanded = !!global.__mrt.frameAdExpanded, scripted = !!global.__mrt.framePolicyDecide;
    if ((!expanded && !scripted) || visibility.background || !/^https?:/i.test(url)) return false;
    const state = frameStates.get(el);
    if (!state || state.pending || state.released || state.scriptLoad || state.attrURL !== url) return false;
    // (a frame whose content page script read: the expansion never holds it; the script is told)
    if (state.used && !scripted) return false;
    if (el.ownerDocument !== global.document || isEagerFrame(el)) return false;
    const g = __mrtIntersections(global.document, null, LAZY_MARGINS, [el]);
    const cond = hiddenCondition(g, 0);
    let script;
    if (scripted) {
      const hold = expanded && cond !== null && !state.used;
      const asked = askFramePolicy(el, {
        phase: "geometry", trigger: "geometry", url, element: el.localName, loading: loadingMode(el),
        geometry: { box: g[0] !== 0, width: g[0] !== 0 ? g[7] / 60 : 0, height: g[0] !== 0 ? g[8] / 60 : 0, nearViewport: g[9] === 1 },
        contentRead: state.used,
        adRule: null, adRuntime: state.adRule,
        builtin: hold ? { decision: "defer", reason: "hidden", cond } : { decision: "load", reason: expanded ? "visible" : "eager" },
      });
      if (asked.decision === "defer") {
        deferFrameNavigation(el, state, { reason: "script", rule: asked.label, cond });
        logFramePolicy("defer", el, { reason: "script", cond, rule: asked.label, trigger: "geometry" });
        return true;
      }
      if (asked.decision === "load") {
        logFramePolicy("eager", el, { reason: "script", rule: asked.label, trigger: "geometry" });
        return false;
      }
      script = asked.fallback;
      if (!hold) {
        logFramePolicy("eager", el, { reason: expanded ? "visible" : "eager", script, trigger: "geometry" });
        return false;
      }
    }
    if (cond === null || state.used) return false;
    deferFrameNavigation(el, state, { reason: "hidden", cond });
    logFramePolicy("defer", el, { reason: "hidden", cond, script, trigger: "geometry" });
    return true;
  }
  // A deferred navigation starts: the frame's attributes resolved again, so the latest source is the
  // one that loads, once; nothing if the frame left the document or a newer decision replaced it.
  // `by` says what released it (the ad pilot's log): "viewport", "loading" (the attribute changed),
  // or "request" (frameLoadRequest).
  function releaseFrameNavigation(el, token, by) {
    const state = frameStates.get(el);
    if (!state || state.pending !== token) return;
    const base = state.base, reason = state.reason, rule = state.rule, cond = state.cond;
    dropPendingFrame(el, state);
    const live = el.isConnected && el.ownerDocument === global.document && el.contentWindow !== null;
    logFramePolicy("release", el, { reason, cond, rule, by, outcome: live ? "started" : "dropped" });
    if (!live) return;
    const trigger = state.started ? "attribute" : "insert";
    state.started = true;
    state.released = true;
    startFrameNavigation(el, resolveFrameNavigation(el), trigger, base);
  }
  // the base URL of this window's document, which its frames' src resolve against (bridge.js's
  // documentBase: its first <base href>, else its URL)
  const frameBaseURL = () => (global.__mrt.documentBase ? global.__mrt.documentBase() : global.document.URL);
  // a frame's src against `base`, else that URL, its query in the document's encoding
  const frameURL = (src, base) => resolve(global.__mrt.documentSpec(src, base || frameBaseURL()), base || frameBaseURL());
  // The one scheduling point for a frame element's attribute navigations (see above).
  function scheduleFrameNavigation(el, trigger) {
    if (trigger === "attribute") global.__mrt.dropKeptFrame(el);
    let state = frameStates.get(el);
    if (trigger === "insert" || !state) {
      if (state) dropPendingFrame(el, state);
      frameStates.set(el, state = { started: false, pending: null, base: null, reason: null, rule: null, cond: null, accesses: 0,
                                    adRule: null, released: false, attrURL: null, used: false, scriptLoad: false });
    }
    const nav = resolveFrameNavigation(el);
    const decision = decideFrameNavigation(el, nav, trigger);
    state.adRule = decision.adRule || null;
    state.released = false;
    state.attrURL = null;
    state.scriptLoad = !!decision.scriptLoad;
    if (decision.load === "defer") {
      deferFrameNavigation(el, state, decision);
      if (isPolicyReason(decision.reason)) logFramePolicy("defer", el, { reason: decision.reason, rule: decision.rule, script: decision.script, trigger });
      return;
    }
    if (decision.fallback) logFramePolicy("eager", el, { reason: decision.fallback, rule: decision.rule, script: decision.script, trigger });
    dropPendingFrame(el, state);
    state.started = true;
    startFrameNavigation(el, nav, trigger);
  }
  // the C++ layer's hooks (FramesInserted and FrameAttributeChanged)
  const frameInserted = el => {
    if (global.__mrt.frameMade) global.__mrt.frameMade(el);
    scheduleFrameNavigation(el, "insert");
  };
  const frameSrcChanged = el => scheduleFrameNavigation(el, "attribute");
  // An iframe's loading attribute changed while it has a window. Leaving lazy releases its pending
  // navigation now (HTMLIFrameElement::AfterSetAttr's StopLazyLoading(TriggerLoad::Yes)), unless
  // the ad pilot still holds it (it then waits as an ad frame); an ad frame made eager starts now.
  // Becoming lazy only defers its next navigation: Gecko also marks the loaded frame lazy and loads
  // its src again when it nears the viewport, which is not done here.
  function frameLoadingChanged(el) {
    const state = frameStates.get(el);
    if (!state || !state.pending) return;
    const decision = decideFrameNavigation(el, resolveFrameNavigation(el), "attribute");
    // (a frame held for its geometry stays held unless it is made eager; its geometry decides)
    if (heldForGeometry(state) && decision.load !== "defer" && decision.fallback !== "loading-eager") return;
    if (decision.load !== "defer") { releaseFrameNavigation(el, state.pending, "loading"); return; }
    if (decision.reason !== state.reason) {
      const pending = state.pending;
      deferFrameNavigation(el, state, decision);
      // (the same navigation, held for another reason: its queued release stays good)
      state.pending = pending;
      if (isPolicyReason(decision.reason)) logFramePolicy("defer", el, { reason: decision.reason, rule: decision.rule, trigger: "loading" });
    }
  }
  // (bridge.js: the viewer's click on the frame or its placeholder, the control service's click)
  // A trusted request to load a frame the ad pilot holds (for any of its reasons): it starts now.
  // Nothing for any other frame: a lazy one keeps waiting for the viewport or its loading
  // attribute, as in Firefox.
  // Returns whether it started one.
  function frameLoadRequest(el) {
    const state = frameStates.get(el);
    if (!state || !state.pending || !isPolicyReason(state.reason)) return false;
    releaseFrameNavigation(el, state.pending, "request");
    return true;
  }
  // (bridge.js's navigateTo, in the frame's window) the frame's own window navigates, other than a
  // reload: a pending navigation of its attributes is dropped, not started (nsDocShell::InternalLoad's
  // StopLazyLoading(TriggerLoad::No), before its same-document navigations too)
  function frameWindowNavigates(el) {
    global.__mrt.dropKeptFrame(el);
    const state = frameStates.get(el);
    if (state && state.pending && isPolicyReason(state.reason)) logFramePolicy("drop", el, { reason: state.reason, cond: state.cond, rule: state.rule, by: "navigated" });
    dropPendingFrame(el, state);
  }
  // (bridge.js's frameRemoved) the frame left this window's document: its pending navigation goes
  // with it (UnbindFromTree's LazyLoadingElementUnbindFromTree); an insertion decides again
  function frameDetached(el) {
    global.__mrt.dropKeptFrame(el);
    const state = frameStates.get(el);
    if (state && state.pending && isPolicyReason(state.reason)) logFramePolicy("drop", el, { reason: state.reason, cond: state.cond, rule: state.rule, by: "removed" });
    dropPendingFrame(el, state);
    frameStates.delete(el);
    takeFrameTurn(el);
  }
  // the page woke (show): the frames still pending are looked at by the next tick, as the viewport
  // or the layout may have changed while the page had no tick
  const lazyFramesWake = () => { if (lazyFrames.length > 0) intersectionObservers.scheduled = true; };
  // whether an about:blank URL with a fragment differs from the frame's about:blank document's URL
  // only in its fragment (a frame in another runtime has no document here)
  function blankFragmentOnly(el, url) {
    const hash = url.indexOf("#");
    if (hash < 0) return false;
    const doc = el.contentDocument;
    if (!doc) return false;
    const current = doc.URL, at = current.indexOf("#");
    return (at < 0 ? current : current.slice(0, at)) === url.slice(0, hash);
  }
  // A frame's document from its HTML (srcdoc) or its URL (bridge.js fetches it): the frame's window
  // takes the new document, sets its URL and runs its scripts; once the frame's window has its load
  // event, the frame element gets its own, and the parent document's load is unblocked.
  // `html`: srcdoc's or about:blank's text, or a fetched response's bytes (a Uint8Array), which the
  // runtime decodes and makes into the document its type makes (B282).
  // `type`: the response's Content-Type (an XML MIME type makes an XML document); none for srcdoc.
  // `sameOrigin`: the response is same-origin with the frame's parent document.
  // `noStore`: the response had Cache-Control: no-store.
  // `answer`: the id of a form's kept answer, when the document is one (bridge.js's documentAnswer).
  // `language`: the response's Content-Language.
  // `base`: an about:blank document's base URL (bridge.js's blankBase), null for this document's.
  function loadFrame(el, html, url, unblock = () => {}, type = "", sameOrigin = false, referrer = "", noStore = false, answer = null, language = "", base = null) {
    if (html === null) { unblock(); return; }
    const doc = __mrtWindows(WINDOWS.navigate, el, html, type, url, sameOrigin, language);
    const win = el.contentWindow;
    if (!doc || !win) { unblock(); return; }
    win.__mrt.frameNavigated(url, referrer, noStore, global.__mrt.frameSource(el, html, url), answer, base, global.__mrt.frameFacts(el, url));
    // (`stopped`: another navigation cancelled this load, bridge.js cancelLoads)
    win.__mrt.runDocument(stopped => {
      if (!stopped) {
        imageDocumentSized(doc);
        global.__mrt.frameLoadEvent(el);
      }
      unblock();
    }, global.__mrt.frameStatesFor ? global.__mrt.frameStatesFor(el, url) : undefined);
  }
  // An image document's title once its image has a size (ImageDocument::UpdateTitleAndCharset with
  // the image's width and height): "t.png (PNG Image, 1 × 1 pixels)"; at the image's load when it
  // has none yet (ImageDocument listens for its image's load)
  function imageDocumentSized(doc) {
    const type = doc.contentType;
    if (!type.startsWith("image/") || type === "image/svg+xml") return;
    const img = doc.body && doc.body.firstElementChild;
    const title = doc.head && doc.head.querySelector("title");
    if (!img || img.localName !== "img" || !title) return;
    const sized = () => {
      if (!(img.naturalWidth > 0 && img.naturalHeight > 0)) return false;
      title.textContent = title.textContent.replace(/ Image\)$/, ` Image, ${img.naturalWidth}\u00a0\u00d7\u00a0${img.naturalHeight} pixels)`);
      return true;
    };
    if (!sized()) img.addEventListener("load", sized, { once: true });
  }

  // ---- Trusted Types (Gecko's dom/security/trusted-types) ----
  //
  // The three types, policies and the factory, in windows and workers ([Exposed=(Window,Worker)]).
  // Each Trusted object's type and string are in `trustedData` (Gecko's mData), so the sinks and the
  // eval hooks can read them before the interfaces are made, in any window of the runtime. The document's CSP (bridge.js gives it,
  // as Firefox parsed it: `setPolicies`) decides which policy names may be made (`trusted-types`) and
  // whether the sinks take strings (`require-trusted-types-for 'script'`); bridge.js wraps the sinks
  // in a window that requires Trusted objects. Not built (GAPS B91): a worker's CSP, the violation
  // reports sent to a report-uri.
  // (shared by the runtime's windows: a frame's sink takes the parent's Trusted objects, as Gecko
  // unwraps them across realms)
  const trustedData = share("trustedData", () => new WeakMap());
  const TRUSTED_TYPE_NAMES = ["TrustedHTML", "TrustedScript", "TrustedScriptURL"];
  // the document's policies with a Trusted Types directive: [{ reportOnly, require, names }] (`names`:
  // the `trusted-types` values, null without that directive)
  // the page's policies and the window's TrustedTypePolicyFactory (a box: the group's maker is a
  // piece, which cannot assign this file's bindings)
  const tt = { __proto__: null, policies: [], factory: null };
  // The policies the window's factory made, in order (Gecko keeps their names, mCreatedPolicyNames:
  // these are the policies' names, ttPolicyNames), the [StoreInSlot] emptyHTML and emptyScript by
  // type, and the factory's default policy, the made policy named "default". (Kept here, not in the
  // piece, so a checkpoint's walk of the runtime's state finds them as tables: task cdad1.)
  const ttPolicies = new Set();
  const ttPolicyNames = new WeakMap();
  const ttEmpty = new Map();
  const ttDefaultPolicy = () => {
    for (const p of ttPolicies) if (ttPolicyNames.get(p) === "default") return p;
    return null;
  };
  // a script the runtime runs itself (a page's <script>, a string timer): the next eval is not checked
  let ttEvalExempt = false;
  const ttRequireState = () => {
    let state = 0; // 0 none, 1 report only, 2 enforce (RequireTrustedTypesForDirectiveState)
    for (const p of tt.policies) if (p.require) state = mathMax(state, p.reportOnly ? 1 : 2);
    return state;
  };
  // the securitypolicyviolation event at the document, in a task (Gecko's CSP queues it)
  const ttViolation = (policy, directive, blockedURI, sample) => {
    if (isWorker || !global.document) return;
    const doc = global.document;
    const init = { bubbles: true, composed: true, cancelable: false };
    const fields = { documentURI: doc.URL, referrer: "", blockedURI, effectiveDirective: directive, violatedDirective: directive,
      originalPolicy: policy.text || "", sourceFile: "", sample, disposition: policy.reportOnly ? "report" : "enforce",
      statusCode: 200, lineNumber: 0, columnNumber: 0 };
    addTimer(() => {
      const C = global.SecurityPolicyViolationEvent;
      const e = C ? new C("securitypolicyviolation", { ...init, ...fields }) : setEventFields(new Event("securitypolicyviolation", init), fields);
      trustEvent(e);
      doc.dispatchEvent(e);
    }, 0, [], false);
    report("console", "error", [`Content-Security-Policy: The page's settings blocked the ${directive === "trusted-types" ? "creation of a Trusted Types policy" : "use of a string at a Trusted Types sink"} (${sample}).`]);
  };
  // CSPViolationData::MaybeTruncateSample: 40 UTF-16 units, without splitting a surrogate pair
  const ttTruncateSample = text => {
    if (text.length <= 40) return text;
    const code = text.charCodeAt(39);
    return text.slice(0, code >= 0xd800 && code <= 0xdbff ? 41 : 40);
  };
  // ReportSinkTypeMismatchViolations' sample: the sink, "|", and the input (a Function's without the
  // source text's prefix), truncated
  const FUNCTION_PREFIXES = ["function anonymous", "async function anonymous", "function* anonymous", "async function* anonymous"];
  const ttSinkSample = (sink, input) => {
    const prefix = sink === "Function" ? FUNCTION_PREFIXES.find(p => input.startsWith(p)) : undefined;
    return sink + "|" + ttTruncateSample(prefix ? input.slice(prefix.length) : input);
  };
  // nsCSPPolicy::ShouldCreateViolationForNewTrustedTypesPolicy
  const ttPolicyNameViolates = (names, name) => {
    if (names.includes("'none'")) return true;
    let made = false;
    for (const p of ttPolicies) if (ttPolicyNames.get(p) === name) made = true;
    if (made && !names.includes("'allow-duplicates'")) return true;
    return !(names.includes("*") || names.includes(name));
  };
  // TrustedTypePolicy::DetermineTrustedPolicyValue: the callback's string, or null (void)
  const ttDetermineValue = (callback, input, args, throwIfMissing, context) => {
    if (typeof callback !== "function") {
      if (throwIfMissing) throw new TypeError(`${context}: Function missing.`);
      return null;
    }
    const r = callback.call(undefined, input, ...args);
    return r === null || r === undefined ? null : String(r);
  };
  const ttMake = (type, data) => {
    const o = objectCreate(global[type].prototype);
    trustedData.set(o, [type, data]);
    return o;
  };
  const ttPolicyOptions = new WeakMap();
  // TrustedTypeUtils::GetTrustedTypesCompliantString: the string sink `sink` of `type` gets for
  // `input`: a Trusted object's of that type; any other value as a string, through the default
  // policy when the document requires Trusted objects, and refused (a violation, and a TypeError
  // unless report only) when the default policy gives none
  function trustedTypesCompliantString(input, type, sink, context) {
    const d = input !== null && typeof input === "object" ? trustedData.get(input) : undefined;
    if (d && d[0] === type) return d[1];
    const string = String(input);
    const state = ttRequireState();
    if (state === 0) return string;
    const def = tt.factory && tt.factory.defaultPolicy;
    if (def) {
      const options = ttPolicyOptions.get(def);
      const value = ttDetermineValue(options["create" + type.slice("Trusted".length)], string, [type, sink], false);
      if (value !== null) return value;
    }
    for (const p of tt.policies) if (p.require) ttViolation(p, "require-trusted-types-for", "trusted-types-sink", ttSinkSample(sink, string));
    if (state === 1) return string;
    throw new TypeError(`${context}: Sink type mismatch violation blocked by CSP`);
  }

  const ensureTrustedTypes = lazyGlobals([...TRUSTED_TYPE_NAMES, "TrustedTypePolicy", "TrustedTypePolicyFactory"], () => {
    // @PIECE trusted-types
    const brand = (o, name, member) => {
      const d = o !== null && typeof o === "object" ? trustedData.get(o) : undefined;
      if (!d || d[0] !== name) throw new TypeError(`'${member}' called on an object that does not implement interface ${name}.`);
      return d[1];
    };
    for (const name of TRUSTED_TYPE_NAMES) {
      const C = { [name]: function () { throw new TypeError("Illegal constructor."); } }[name];
      const methods = {
        toString() { return brand(this, name, "toString"); },
        toJSON() { return brand(this, name, "toJSON"); },
      };
      for (const m of ["toString", "toJSON"]) defineOwn(C.prototype, m, { value: methods[m], writable: true, enumerable: true, configurable: true });
      defineOwn(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
      define(global, name, C);
    }

    const policyNames = ttPolicyNames;
    const TrustedTypePolicy = { TrustedTypePolicy: function () { throw new TypeError("Illegal constructor."); } }.TrustedTypePolicy;
    const policyOf = (o, member) => {
      if (o === null || typeof o !== "object" || !policyNames.has(o)) throw new TypeError(`'${member}' called on an object that does not implement interface TrustedTypePolicy.`);
      return o;
    };
    defineOwn(TrustedTypePolicy.prototype, "name", {
      get: objectGetOwnPropertyDescriptor({ get name() { return policyNames.get(policyOf(this, "get name")); } }, "name").get,
      enumerable: true, configurable: true,
    });
    for (const type of TRUSTED_TYPE_NAMES) {
      const member = "create" + type.slice("Trusted".length);
      const f = { [member](input, ...args) {
        policyOf(this, member);
        if (arguments.length < 1) throw new TypeError(`TrustedTypePolicy.${member}: At least 1 argument required, but only 0 passed`);
        // TrustedTypePolicy::CreateTrustedType: void is the empty string
        const value = ttDetermineValue(ttPolicyOptions.get(this)[member], String(input), args, true, `TrustedTypePolicy.${member}`);
        return ttMake(type, value === null ? "" : value);
      } }[member];
      defineOwn(TrustedTypePolicy.prototype, member, { value: f, writable: true, enumerable: true, configurable: true });
    }
    defineOwn(TrustedTypePolicy.prototype, Symbol.toStringTag, { value: "TrustedTypePolicy", configurable: true });
    define(global, "TrustedTypePolicy", TrustedTypePolicy);

    // TrustedTypePolicyFactory, one per global (nsGlobalWindowInner::TrustedTypes)
    const TrustedTypePolicyFactory = { TrustedTypePolicyFactory: function () { throw new TypeError("Illegal constructor."); } }.TrustedTypePolicyFactory;
    const P = TrustedTypePolicyFactory.prototype;
    const factoryOf = (o, member) => {
      if (o !== tt.factory) throw new TypeError(`'${member}' called on an object that does not implement interface TrustedTypePolicyFactory.`);
    };
    const methods = {
      createPolicy(policyName, policyOptions) {
        factoryOf(this, "createPolicy");
        if (arguments.length < 1) throw new TypeError("TrustedTypePolicyFactory.createPolicy: At least 1 argument required, but only 0 passed");
        const name = String(policyName);
        // the TrustedTypePolicyOptions dictionary: each member a callback or undefined
        if (policyOptions !== undefined && policyOptions !== null && typeof policyOptions !== "object" && typeof policyOptions !== "function") {
          throw new TypeError("TrustedTypePolicyFactory.createPolicy: Argument 2 can't be converted to a dictionary.");
        }
        const options = {};
        for (const m of ["createHTML", "createScript", "createScriptURL"]) {
          const v = policyOptions == null ? undefined : policyOptions[m];
          if (v === undefined) continue;
          if (typeof v !== "function") throw new TypeError(`TrustedTypePolicyFactory.createPolicy: '${m}' member of TrustedTypePolicyOptions is not ${v !== null && typeof v === "object" ? "callable" : "an object"}.`);
          options[m] = v;
        }
        // ShouldTrustedTypePolicyCreationBeBlockedByCSP: a violation for each policy whose
        // trusted-types directive does not allow the name; blocked if one of them is enforced
        let blocked = false;
        for (const p of tt.policies) {
          if (!p.names || !ttPolicyNameViolates(p.names, name)) continue;
          ttViolation(p, "trusted-types", "trusted-types-policy", ttTruncateSample(name));
          if (!p.reportOnly) blocked = true;
        }
        if (blocked) throw new TypeError(`TrustedTypePolicyFactory.createPolicy: Content-Security-Policy blocked creating policy named '${name}'`);
        if (name === "default" && ttDefaultPolicy()) throw new TypeError("TrustedTypePolicyFactory.createPolicy: Tried to create a second default policy");
        const policy = objectCreate(TrustedTypePolicy.prototype);
        policyNames.set(policy, name);
        ttPolicyOptions.set(policy, options);
        ttPolicies.add(policy);
        return policy;
      },
      isHTML(value) { factoryOf(this, "isHTML"); return !!(value && typeof value === "object" && trustedData.get(value)?.[0] === "TrustedHTML"); },
      isScript(value) { factoryOf(this, "isScript"); return !!(value && typeof value === "object" && trustedData.get(value)?.[0] === "TrustedScript"); },
      isScriptURL(value) { factoryOf(this, "isScriptURL"); return !!(value && typeof value === "object" && trustedData.get(value)?.[0] === "TrustedScriptURL"); },
      // TrustedTypePolicyFactory::GetAttributeType and GetTrustedTypeDataForAttribute
      getAttributeType(tagName, attribute, elementNs = "", attrNs = "") {
        factoryOf(this, "getAttributeType");
        const attrNsId = attrNs == null || attrNs === "" ? "none" : String(attrNs) === "http://www.w3.org/1999/xlink" ? "xlink" : null;
        if (!attrNsId) return null;
        const ns = elementNs == null || elementNs === "" || String(elementNs) === "http://www.w3.org/1999/xhtml" ? "html"
          : String(elementNs) === "http://www.w3.org/2000/svg" ? "svg" : String(elementNs) === "http://www.w3.org/1998/Math/MathML" ? "mathml" : null;
        if (!ns) return null;
        const data = trustedTypeDataForAttribute(String(tagName).toLowerCase(), ns, String(attribute).toLowerCase(), attrNsId);
        return data ? data[0] : null;
      },
      // TrustedTypePolicyFactory::GetPropertyType
      getPropertyType(tagName, property, elementNs = "") {
        factoryOf(this, "getPropertyType");
        const tag = String(tagName).toLowerCase(), prop = String(property);
        if (elementNs == null || elementNs === "" || String(elementNs) === "http://www.w3.org/1999/xhtml") {
          if (tag === "iframe" && prop === "srcdoc") return "TrustedHTML";
          if (tag === "script" && (prop === "innerText" || prop === "text" || prop === "textContent")) return "TrustedScript";
          if (tag === "script" && prop === "src") return "TrustedScriptURL";
        }
        return prop === "innerHTML" || prop === "outerHTML" ? "TrustedHTML" : null;
      },
    };
    for (const [m, f] of objectEntries(methods)) defineOwn(P, m, { value: f, writable: true, enumerable: true, configurable: true });
    const accessor = (name, get) => defineOwn(P, name, {
      get: objectGetOwnPropertyDescriptor({ get [name]() { factoryOf(this, "get " + name); return get(); } }, name).get,
      enumerable: true, configurable: true,
    });
    // [StoreInSlot]: the same object at each read
    const empty = type => { if (!ttEmpty.has(type)) ttEmpty.set(type, ttMake(type, "")); return ttEmpty.get(type); };
    accessor("emptyHTML", () => empty("TrustedHTML"));
    accessor("emptyScript", () => empty("TrustedScript"));
    accessor("defaultPolicy", () => ttDefaultPolicy());
    defineOwn(P, Symbol.toStringTag, { value: "TrustedTypePolicyFactory", configurable: true });
    define(global, "TrustedTypePolicyFactory", TrustedTypePolicyFactory);
    tt.factory = objectCreate(P);
    // @END trusted-types
  });
  // window.trustedTypes and self.trustedTypes (WindowOrWorkerGlobalScope): made on first read
  defineOwn(global, "trustedTypes", {
    get: objectGetOwnPropertyDescriptor({ get trustedTypes() { ensureTrustedTypes(); return tt.factory; } }, "trustedTypes").get,
    enumerable: true, configurable: true,
  });
  // the event handler content attribute names (Gecko's EventNameList.inc without the XUL-only ones,
  // nsContentUtils::IsEventAttributeName): tools/gen_event_attribute_names.py
  // @EVENT_ATTRIBUTE_NAMES@
  // TrustedTypeUtils::GetTrustedTypeDataForAttribute: [type, sink] or null; ns "html", "svg", "mathml";
  // attrNs "none" or "xlink"
  function trustedTypeDataForAttribute(localName, ns, name, attrNs) {
    if (attrNs === "none" && name.startsWith("on") && EVENT_ATTRIBUTE_NAMES.has(name.slice(2))) return ["TrustedScript", "Element " + name];
    if (ns === "html" && localName === "iframe" && attrNs === "none" && name === "srcdoc") return ["TrustedHTML", "HTMLIFrameElement srcdoc"];
    if (ns === "html" && localName === "script" && attrNs === "none" && name === "src") return ["TrustedScriptURL", "HTMLScriptElement src"];
    if (ns === "svg" && localName === "script" && name === "href") return ["TrustedScriptURL", "SVGScriptElement href"];
    return null;
  }
  const trustedTypes = {
    compliant: trustedTypesCompliantString,
    dataForAttribute: trustedTypeDataForAttribute,
    requireState: ttRequireState,
    // the document's CSP as Firefox parsed it (Document.cspJSON's policies)
    setPolicies(policies) { tt.policies = policies; },
    get policies() { return tt.policies; },
    // the C++ layer's eval hooks (JSSecurityCallbacks): a TrustedScript's string, for eval
    // (TrustedTypeUtils::HostGetCodeForEval), or undefined
    scriptData(o) { const d = trustedData.get(o); return d && d[0] === "TrustedScript" ? d[1] : undefined; },
    // a Trusted object's string when it is of `type`, else undefined
    dataOf(o, type) { const d = o !== null && typeof o === "object" ? trustedData.get(o) : undefined; return d && d[0] === type ? d[1] : undefined; },
    // AreArgumentsTrustedForEnsureCSPDoesNotBlockStringCompilation: whether eval or Function may
    // compile `code` (`isFunction`: the Function constructor, its body and parameters with the
    // arguments they came from)
    evalAllowed(code, isFunction, bodyString, bodyArg, parameterStrings, parameterArgs) {
      if (ttEvalExempt) { ttEvalExempt = false; return true; }
      if (ttRequireState() === 0) return true;
      const trusted = (arg, string) => arg !== null && typeof arg === "object" && trustedData.get(arg)?.[0] === "TrustedScript" && trustedData.get(arg)[1] === string;
      let isTrusted;
      if (!isFunction) isTrusted = bodyArg !== null && typeof bodyArg === "object";
      else {
        isTrusted = bodyString === null || trusted(bodyArg, bodyString);
        for (let i = 0; isTrusted && i < parameterArgs.length; i++) isTrusted = trusted(parameterArgs[i], parameterStrings[i]);
      }
      if (isTrusted) return true;
      try {
        return trustedTypesCompliantString(code, "TrustedScript", isFunction ? "Function" : "eval", "eval") === code;
      } catch (e) {
        return false;
      }
    },
    exemptNextEval() { ttEvalExempt = true; },
  };

  // ---- what the driver calls ----

  define(global, "__mrt", {
    // (task cdad1) The objects a window makes once and keeps, by name: [read, make]. read() gives the
    // object or null without making it; make() makes it (and its group) if it is not made yet. A
    // checkpoint saves a page's reference to one as a path the restored window makes again
    // (checkpoint bootstrap.js MADE_ONCE lists the names, as MADE_ONCE_NAMES does; task d1db6
    // records each as made, lazyGlobals). bridge.js adds its own.
    madeOnce: { __proto__: null, trustedTypes: [() => tt.factory, () => { ensureTrustedTypes(); }] },
    // a document's parser's script nesting level, and its ignore-destructive-writes counter, as
    // bridge.js runs scripts (document.write above)
    scriptNesting(doc, delta) { writeParser(6, doc, delta); },
    ignoreWrites(doc, delta) { writeParser(7, doc, delta); },
    // the script a document's parser is blocked at: set (null: no longer), read, and the parser going on
    // after it; whether the parser is one document.open made
    setBlockedScript(doc, el) { writeParser(8, doc, el); },
    blockedScript: doc => writeParser(9, doc),
    resumeParser(doc) { writeParser(10, doc); },
    // stops a document's parser before its end (native_nodes.h's StopParser)
    stopParser(doc) { writeParser(5, doc); writeParser(8, doc, null); },
    scriptCreatedParser: doc => writeParser(0, doc) === 2,
    writtenDocumentClosed,
    // the receiver checks (bridge.js registers its objects and guards its interfaces), and the
    // interfaces made on first use (bridge.js's pieces, task 4c904)
    brands: { brand, isBranded: o => brands.has(o), implementsInterface, guardInterface, nameMembers, nameGlobal, forwardToReceiverRealm, realmMember, supersedeInterface,
              lazyGlobals, onHTMLInterface, nativeNodeMember, nativeReflect, lazyMember, lazyInterfaceName },
    // the C++ layer's call once it has made an HTML element interface, and bridge.js's finish for one
    // made after it has loaded
    htmlInterfaceMade,
    setHTMLFinish(f) { htmlFinish = f; },
    makeDeclaration: nativeMakeDeclaration,
    // the value an Element.animate() animation gives `name` of `elt` now, or null (native_style.h's
    // computed declarations)
    animatedStyle,
    // Web IDL's buffer source conversion checks ([AllowResizable], [AllowShared])
    bufferChecks,
    setAnimationEventPrototype(name, proto) {
      let protos = animationEventPrototypes.get(global);
      if (!protos) animationEventPrototypes.set(global, (protos = objectCreate(null)));
      protos[name] = proto;
    },
    // an event's record and the helpers over it (bridge.js's event interfaces)
    events: { state: eventState, recordOf, notEnoughArguments, setFields: setEventFields, trust: trustEvent,
      implements: eventsNative.implements, addInterface: eventsNative.addInterface, defineAttributes: eventsNative.defineAttributes,
      create: eventsNative.create, trustedDispatch: e => recordOf(e)?._trustedDispatch === true,
      // whether `target` has a listener (or handler) of `type` that is not passive: the WebDriver
      // executor's cancelability of a trusted wheel or touch event (bridge.js, task df66f)
      hasActiveListener: eventsNative.hasActiveListener, hasListener: eventsNative.hasListener },
    // slotchange at a slot of the signal slot list (the C++ layer's FireSlotChangeEvents)
    slotChange(slot) { return slot.dispatchEvent(trustEvent(new Event("slotchange", { bubbles: true }))); },
    // Before hibernation drops the style data: a flush, so the transitions and animations the
    // page's last changes start exist and are kept with the sheets through it (Host::hibernate);
    // their events wait for the first tick after the wake.
    prepareTransitions() {
      if ((animationEvents.enabled || animationsRunning()) && !visibility.background) nativeComputed(5, null, "", "");
    },
    url: { parseURL, withURLPart, resolve },
    trustedTypes,
    // an approximated API was used (bridge.js counts them in its report)
    stub() {},
    // a paint wanted at the next refresh tick (webgl.js: its queue flushed)
    requestPaint(paint) { refresh.paints.add(paint); },
    // a scroll event posted for the next refresh tick's scroll steps (bridge.js's root scroll)
    requestScroll(scroll) { refresh.scrolls.push(scroll); },
    // whether a value is a ReadableStream; replaced when the streams are made (until then none exists)
    isReadableStream: () => false,
    // for the C++ layer's module loader: a specifier parsed against a base (base null: as an
    // absolute URL only), or null when it does not parse
    resolveURL(spec, base) {
      try { return resolve(spec, base === null ? undefined : base); } catch (e) { return null; }
    },
    baseURL: () => documentBaseURL,
    // a URL string with its query in the document's encoding (bridge.js's)
    documentSpec: spec => spec,
    // a module's source: {url, text} or null (a data: URL only; bridge.js fetches the others)
    fetchModule(url, moduleType) {
      const d = url.startsWith("data:") ? readDataURL(url) : null;
      return d && mimeTypeMatches(d.type, moduleType) ? { url, text: d.text } : null;
    },
    // the imports one module asked for, [[url, type, withCredentials], ...], before they are fetched one by one
    // (mrt_js.cpp LoadImportGroup): bridge.js starts their fetches together; nothing here
    prefetchModules() {},
    // an import() (mrt_js.cpp HostLoadImportedModule): `task`(closure) fetches what is missing of the
    // module's graph and settles the import's promise; bridge.js loads the graph first
    startImport(url, moduleType, task, closure) { addTimer(task, 0, [closure], false); },
    // the scripts and stylesheets the document's source asks for, before it is parsed (realsite.rs):
    // bridge.js starts their fetches together; nothing here
    prefetchParsed() {},
    readDataURL,
    mimeTypeMatches,
    runModuleScript,
    moduleScriptURL,
    moduleWithCredentials,
    isModuleScript,
    frameLoadTask,
    // page code the runtime calls (bridge.js): a callback with its microtask checkpoint
    enterCallback,
    leaveCallback,
    callPage,
    // the same with no checkpoint of its own: the caller counts the callback
    invokeRethrowing,
    invokeReporting,
    // (on a page without the bridge, whose bridge.js replaces it: an inserted module script runs in a
    // task, made by moduleRunTask, whose scope capture.js savedTask knows, kind "moduleRun": task 30f05)
    insertedScript(el) {
      if (isModuleScript(el) && !alreadyStarted.has(el)) addTimer(moduleRunTask(el), 0, [], false);
    },
    // (task 30f05) the restore's makers of those two tasks
    moduleRunTask: el => moduleRunTask(el),
    writtenLoadTask: doc => writtenLoadTask(doc),
    insertedLink(el) {},
    // (the C++ layer, when this window gets another document) Ends what the page set to run later in this
    // window: its timeouts, intervals and AbortSignal.timeout()s, animation frame and idle callbacks, and
    // scheduler tasks. The runtime's own tasks stay.
    dropPageTimers() {
      for (const [id, t] of timers) if ((t.page || t.timeout) && t.win === global) timers.delete(id);
      global.__mrt.dropPageTasks();
    },
    // (bridge.js: the idle requests and the scheduler's tasks)
    dropPageTasks() {},
    runTimers,
    // for the driver's loops (and one that merges runtimes' event loops, DESIGN "Cross-origin frames
    // in runtimes of their own"): the time of the next task, -1 when none is left; the clock set to
    // `ms` from now on (a frame runtime starts at its parent's time, a worker at its parent's when it
    // was made), never back; a task queued at a time on the clock
    nextTimerTime() { const next = nextDueTimer(); return next ? next[2] : -1; },
    setClock(ms) {
      const to = Number(ms) || 0;
      if (to > clockNow()) { clock.realFrom -= to - clock.now; clock.now = to; }
      // (a restored page's running animations started before `to`: their timeline is never behind them)
      clock.taskAt = mathMax(clock.taskAt, to);
    },
    // the bridge request just answered kept the global waiting `ms` (bridge.js bridge): not the page's time
    bridgeTime(ms) { clock.blocked += mathMax(0, ms); },
    bridgeWaitMs() { return clock.blocked; },
    // (task 5f15f: from the time now, not the clock as last read, which a runtime that waited for its
    // turn in the merged loop has not read since: the message first queued after the wait was due
    // that much later, after one its sender sent later)
    // Returns the task's id in `timers`.
    queueAt(fn, at) { return addTimer(fn, mathMax(0, (Number(at) || 0) - clockNow()), [], false); },
    // as queueAt, but a time already past is kept: the task runs among those due by now in its
    // place by due time, not after them (bridge.js receiveResponse's polls, task 79471)
    queueNetworkPoll(fn, at) {
      const id = addTimer(fn, mathMax(0, (Number(at) || 0) - clockNow()), [], false), t = timers.get(id);
      if (Number(at) < t.at) t.at = Number(at);
      t.networkPoll = true;
    },
    // the same, a task of the runtime's own (runtimeTask)
    queueRuntimeAt(fn, at) { runtimeTask(addTimer(fn, mathMax(0, (Number(at) || 0) - clockNow()), [], false)); },
    runNextTimer,
    // once profileTimers was called, what the timer runNextTimer ran last was, for the interactive
    // loop's profile (realsite's MRT_TIMER_PROFILE, GAPS A22): its kind, delay and the start of its
    // callback's source
    profileTimers() { clock.profile = true; },
    // how late on the clock the timer runNextTimer ran last started (realsite's MRT_LOOP_TRACE)
    lastTimerLate() { return clock.lastLate || 0; },
    lastTimerKey() {
      const t = clock.lastRun;
      if (!t) return "";
      const kind = t.frame ? "frame" : t.every ? "interval" : t.timeout ? "timeout" : t.page ? "page" : "runtime";
      const f = t.callback;
      const src = typeof f === "function" ? (f.name || "") + " " + Function.prototype.toString.call(f).replace(/\s+/g, " ").slice(0, 100) : "";
      return `${kind} ${t.delay} ${src}`;
    },
    // a task of the C++ layer's (the rejection events) as a 0 ms timer, behind those already due;
    // the prelude's own queue, so a page that replaces setTimeout does not see it
    queueTask(fn, arg) { addTimer(fn, 0, [arg], false); },
    // A task of the owner's input (bridge.js inputEvents), ahead of every task queued before the
    // input came (`ahead`: taskOrder() then), as Gecko's InputTaskManager runs input events before
    // the normal-priority tasks waiting (TaskController, EventQueuePriority::InputHigh), not before
    // the refresh driver's animation frames and tick (EventQueuePriority::Vsync). The other
    // tasks keep their order, so one queued since (a 0 ms timer set by the input's previous task)
    // runs before it only when no older task is due (task 0f15b: during YouTube's playback each of
    // a click's or key's tasks waited behind seconds of overdue frames and media tasks).
    queueInputTask(fn, ahead) { const id = addTimer(fn, 0, [], false); timers.get(id).ahead = ahead; },
    // the queue order the next task gets (queueInputTask's `ahead`)
    taskOrder() { return clock.next; },
    // the scheduler's (bridge.js): a task at a priority (PRIORITY_NORMAL's scale), after `ms`; the
    // count of queued user-visible and user-blocking tasks the timeouts wait for
    queuePriorityTask(fn, priority, ms = 0) { addTimer(fn, ms, [], false, false, priority); },
    // a timeout of the browser's own (Timeout::Reason::eAbortSignalTimeout): in the window's
    // timeouts, so it waits for the scheduler's tasks as they do, but at nesting level 0, unclamped
    queueTimeout(fn, ms, idleTimeout = false) {
      const id = addTimer(fn, ms, [], false, true, PRIORITY_NORMAL, false);
      if (idleTimeout) timers.get(id).idleTimeout = true;
      return id;
    },
    queueIdleTask(fn, ms) {
      const id = addTimer(fn, ms, [0], false, true, PRIORITY_NORMAL, false);
      timers.get(id).idle = true;
      return id;
    },
    cancelTask(id) { timers.delete(id); },
    restoreTimers,
    // A persistent checkpoint's compression streams (task 80601, src/checkpoint/capture.js and
    // restore.js): an object's state (compressionHooks.state) or null; a new one, or (task 11b1a) one
    // made bare and put over its saved TransformStream
    compressionState(object) { return compressionHooks.state ? compressionHooks.state(object) : null; },
    makeCompression(format, decompress, bare = false) { makeStreams(); return compressionHooks.make(format, decompress, bare); },
    setCompressionStream(object, format, decompress, stream) { makeStreams(); compressionHooks.over(object, format, decompress, stream); },
    // (task 11b1a) a stream's step: its [kind, args] or null for any other function; one made again,
    // and its args given to it
    streamStep(fn) { return streamHooks.step ? streamHooks.step(fn) : null; },
    makeStreamStep(kind) { makeStreams(); return streamHooks.makeStep(kind); },
    fillStreamStep(fn, args) { streamHooks.fill(fn, args); },
    // (task 3ccb9) for bridge.js's structured clone: whether a value is a stream object, never cloned;
    // its one-chunk body streams (Response.body, Blob.stream()); (task 11b1a) a stream body read to its end
    isStreamObject(v) { return streamHooks.is ? streamHooks.is(v) : false; },
    bytesStream(bytes) { makeStreams(); return streamHooks.bytes(bytes); },
    lockStream(stream) { makeStreams(); streamHooks.lock(stream); },
    unreadBytes(stream) { makeStreams(); return streamHooks.unread(stream); },
    proxyStream(stream) { makeStreams(); return streamHooks.proxy(stream); },
    startUpload(stream) { makeStreams(); return streamHooks.startUpload(stream); },
    teeStream(stream) { makeStreams(); return streamHooks.tee(stream); },
    readAllBytes(stream, method, mimeType) { makeStreams(); return streamHooks.readAll(stream, method, mimeType); },
    takeQueuedBytes(stream) { makeStreams(); return streamHooks.takeQueued(stream); },
    // A persistent checkpoint's animations (task 7858b, src/checkpoint/capture.js and restore.js): a
    // running animation's finish task and the task of its finish or cancel event, made again before
    // the animations' states are put back (the tasks read them when they run), and the animations in
    // effect, in their order (getAnimations' and the composite order)
    animationTask(animation) {
      ensureAnimations();
      if (animation === null || typeof animation !== "object") throw new TypeError("checkpoint animation task");
      return animationHooks.finishTask(animation);
    },
    animationEventTask(animation, type, init) {
      ensureAnimations();
      const finish = type === "finish" && init !== null && typeof init === "object" && objectEntries(init).length === 2 &&
        [init.currentTime, init.timelineTime].every(t => t === null || (typeof t === "number" && numberIsFinite(t)));
      if (animation === null || typeof animation !== "object" || !(finish || (type === "cancel" && init === null))) {
        throw new TypeError("checkpoint animation event");
      }
      return animationHooks.eventTask(animation, type, finish ? { currentTime: init.currentTime, timelineTime: init.timelineTime } : null);
    },
    restoreAnimations(list) {
      if (!arrayIsArray(list) || animations.size) throw new TypeError("checkpoint animations");
      for (const animation of list) {
        if (animation === null || typeof animation !== "object" || animations.has(animation)) throw new TypeError("checkpoint animations");
        animations.add(animation);
      }
    },
    // The JS adapters of the C++ layer's AbortSignal (native_abort.h, task c925a) until dispatch and
    // listener storage are native: its trusted abort event, through this window's dispatch; an event
    // handler attribute of a native interface (onabort), as defineEventHandlers' accessors on a
    // target other than the global; and the signals' natives, for bridge.js
    fireAbort(target) { reflectApply(dispatchEvent, target, [trustEvent(new Event("abort"))]); },
    // what the C++ layer's events ask of this window (native_events.h): the clock of an event's
    // timeStamp, and the console warning of a preventDefault() in a passive listener
    now: clockNow,
    warnPassive: warnPassivePreventDefault,
    // whether `v` is a CSSAnimation or a CSSTransition, as `iface` names: one of a style sheet's has a
    // row, whose third member tells which, and one of a view transition's pseudo-element only a name
    isStyleAnimation(v, iface) {
      const styled = cssAnimationRows.get(v);
      if (styled !== undefined) return !!styled.row[2] === (iface === "CSSAnimation");
      return iface === "CSSAnimation" && animationStates.get(v)?.cssName !== undefined;
    },
    // and what the C++ layer's addEventListener asks of it (native_listeners.h)
    isEventTarget,
    listenerAdding,
    // and what its dispatch asks: a content attribute's handler no one read takes its place before a
    // target's bubbling listeners; a handler's place in the list runs the handler's current value; a
    // handler the runtime's own objects keep as an own data property (TextTrack's oncuechange) runs
    placeUnseen: placeUnseenHandler,
    runHandlerEntry(target, event, passive, shadow) {
      const s = recordOf(event);
      runHandler(target, event, s, eventHandlerOf(target, "on" + handlerSuffix(s.type)), passive, shadow);
    },
    runHandler(target, event, handler, passive, shadow) { runHandler(target, event, recordOf(event), handler, passive, shadow); },
    handlerGet(target, name) { return eventHandlerOf(target, name) ?? null; },
    // the node interfaces' native handler accessors (native_html.h): `self` checked already; with
    // mode 1 (the forwarded names) or 2 (all), an HTML <body> or <frameset> forwards to its document's
    // window, or to nothing when it has none (the getter gives null, the setter does nothing)
    handlerAccess(self, name, mode, value, set) {
      let target = self;
      if (mode === 2 || (mode === 1 && BODY_FORWARDED_EVENT_NAMES.has(name.slice(2)))) {
        const local = reflectApply(localNameOf, self, []);
        if (local === "body" || local === "frameset") target = reflectApply(ownerDocumentOf, self, []).defaultView ?? null;
      }
      if (!set) return target === null ? null : eventHandlerOf(target, name) ?? null;
      if (target === null) return;
      if (value !== null && value !== undefined) { watchResize(target, name.slice(2)); observeTransitions(name.slice(2)); }
      setEventHandlerOf(target, name, (typeof value === "object" || typeof value === "function") && value !== null ? value : null);
    },
    handlerSet(target, name, value) {
      if (value !== null && value !== undefined) { watchResize(target, name.slice(2)); observeTransitions(name.slice(2)); }
      setEventHandlerOf(target, name, (typeof value === "object" || typeof value === "function") && value !== null ? value : null);
    },
    abort: abortNative,
    nativeInterface,
    webTasks,
    // a worker's global: how its uncaught exceptions are reported (bridge.js's worker section)
    setWorkerErrorReport(fn) { workerErrorReport = fn; },
    // the runtime's own console report (reportException above): bridge.js's
    report,
    // an exception the C++ layer wrote to the console itself (a MutationObserver or custom element
    // callback's, a module script's): the report observer is told
    reported(what, e) { notifyReport("uncaught", "error", [what, e, e && e.stack]); },
    // The runtime's report observer, and its window observer, which is given each window the
    // runtime makes from now on (a same-origin frame's) before the window's scripts run: the
    // driver's helper (bench/runtime_control.js), for page.diagnostics. `onLoaded` is given such a
    // window once bridge.js has loaded in it, still before its scripts (for page.read). One of each
    // per runtime.
    observeReports(onReport, onWindow, onLoaded) {
      shared.reportObserver = onReport;
      shared.windowObserver = onWindow;
      shared.loadedObserver = onLoaded;
    },
    // unhandledrejection (cancelable) and rejectionhandled at the window, from the C++ layer's
    // rejection tracking (Gecko's NotifyUnhandledRejections and PromiseRejectionTrackerCallback)
    rejectionEvent(type, promise, reason) {
      const init = { cancelable: type === "unhandledrejection", promise, reason };
      const event = global.PromiseRejectionEvent ? new global.PromiseRejectionEvent(type, init) : objectAssign(new Event(type, init), { promise, reason });
      global.dispatchEvent(trustEvent(event));
    },
    shared,
    // whether this window is a frame's (it got the page's shared state)
    isFrameWindow,
    clockNow,
    fireWindowLoad,
    defineEventHandlers,
    eventAttrChanged,
    preventExecution,
    frameInserted,
    frameSrcChanged,
    frameLoadingChanged,
    frameLoadRequest,
    frameHiddenHold,
    frameAdIdentity,
    inheritedAdRule,
    frameDetached,
    frameWindowNavigates,
    loadFrame,
    frameTurn,
    takeFrameTurn,
    queueFrameLink,
    queueFrameScript,
    frameTasksWait,
    behindFrameLinks,
    loadScriptResult,
    frameReplaced() {},
    // (bridge.js: the documents a page gone back to had in its frames)
    // the load event of frame element `el` of this window, for a document in it that ends its load itself
    frameLoadEvent: el => { el.dispatchEvent(trustEvent(new Event("load"))); },
    loadAttributeFrame: (el, html, url, unblock) => global.__mrt.loadFrame(el, html, url, unblock),
    hasKeptFrame: () => false,
    dropKeptFrame() {},
    frameSource: () => null,
    // a frame's window, after its document changed: its URL (bridge.js knows URLs)
    frameNavigated(url) {},
    // the resize steps reached this window (__mrtRefresh): Gecko's resize event, at the window
    fireResize() { dispatchEvent.call(global, trustEvent(new Event("resize"))); },
    // the document's size or the color scheme it prefers changed (bridge.js's media query lists)
    mediaChanged() {},
    // whether the frame's layout is to be watched for `target`, which gets a `change` listener
    watchMediaQuery: target => false,
    // The page hibernates (Page::hibernate) as its tab goes to the background: every window of the
    // runtime is in the background at once, and each document is told in a task of its own, in tree
    // order (nsDocShell::ActivenessMaybeChanged on each docshell: SetIsBackground, then
    // PostVisibilityUpdateEvent).
    hide() {
      if (visibility.background) return;
      visibility.background = true;
      __mrtEachWindow("windowHidden");
    },
    // The page wakes (Page::wake) as its tab is shown again: every window leaves the background at
    // once (SetIsBackground(false)), and each document is told in a task of its own, in the same
    // order. What waited is due: the timeouts the 1 s gate held at once (UpdateBackgroundState
    // schedules the executor again), and the animation frame callbacks at the new PresShell's refresh
    // driver's first tick, a frame on, so after each document's visibilitychange.
    show() {
      if (!visibility.background) return;
      visibility.background = false;
      for (const t of timers.values()) {
        if (t.frame && t.at < clock.now + 16) t.at = clock.now + 16;
        else if (t.at < clock.now) t.at = clock.now;
      }
      __mrtEachWindow("windowShown");
    },
    windowShown() {
      lazyFramesWake();
      visibility.batches.delete(global);
      visibility.gates.delete(global);
      addTimer(() => {
        documentHidden = false;
        dispatchEvent.call(document, trustEvent(new Event("visibilitychange", { bubbles: true })));
      }, 0, [], false);
    },
    // this window went to the background: its timeouts' executor is scheduled again, 1 s on
    // (TimeoutManager::UpdateBackgroundState), and a task makes its document hidden and fires
    // visibilitychange at it, bubbling, not cancelable (Document::UpdateVisibilityState)
    windowHidden() {
      visibility.gates.set(global, clock.now + BACKGROUND_TIMEOUT_MS);
      addTimer(() => {
        documentHidden = true;
        dispatchEvent.call(document, trustEvent(new Event("visibilitychange", { bubbles: true })));
        for (const d of viewTransitions.docs) if (d.win === global) d.hidden();
      }, 0, [], false);
    },
    // a frame's document's scripts, then its load events, then `loaded` (bridge.js loads them in
    // order, and waits for what blocks the load)
    runDocument(loaded) {
      for (const el of document.querySelectorAll("script")) global.__mrt.insertedScript(el);
      global.__mrt.fireLoadEvents();
      loaded();
    },
    // what blocks the document's load event (bridge.js counts it): here nothing does
    blockOnload() { return () => {}; },
    setReadyState() {},
    // DOMContentLoaded on the document, then load on the window, as after a page's last script
    fireLoadEvents() {
      document.dispatchEvent(trustEvent(new Event("DOMContentLoaded", { bubbles: true })));
      fireWindowLoad();
    },
  });
  // (a frame's window: its parent's helper sees its console before its scripts run)
  if (isFrameWindow && typeof shared.windowObserver === "function") {
    try { shared.windowObserver(global); } catch (_) {}
  }
})(this);
