// The persistent checkpoint's native records (src/checkpoint, tasks 4d3d8, 0f662 and 67c73). Included once, by
// mrt_js.cpp, before the debugger global, after every class it reads; not a header of its own.
//
// The writer (capture.js) runs in a debugger realm and reads JS state through the Debugger API,
// which cannot see reserved slots, private C++ records or the runtime's side tables. nativeState
// describes those for one page object, without running page code. The loader (restore.js) runs in
// the fresh page's realm before any page code, with `checkpointNatives`, a set of makers that put
// the same state back through the paths the runtime itself uses (the wrapper cache, the Attr and
// DOMImplementation caches, the event, exception and listener constructors), so identity and
// [SameObject] lookups find the restored objects.

static bool CheckpointFail(JSContext* cx, const char* what) {
  JS_ReportErrorASCII(cx, "checkpoint: invalid %s", what);
  return false;
}

// ---- the writer's side: nativeState(object) in the debugger global ----

// The page object behind a debugger-realm value (a wrapper of it), or null.
static JSObject* CheckpointPageObject(JS::HandleValue v) {
  if (!v.isObject()) return nullptr;
  JSObject* obj = js::CheckedUnwrapStatic(&v.toObject());
  return obj ? js::ToWindowIfWindowProxy(obj) : nullptr;
}

// Defines `key` on `out` (of the current compartment) as `value` of the page's, wrapped.
static bool CheckpointPut(JSContext* cx, JS::HandleObject out, const char* key, JS::HandleValue value) {
  JS::RootedValue v(cx, value);
  return JS_WrapValue(cx, &v) && JS_DefineProperty(cx, out, key, v, JSPROP_ENUMERATE);
}
static bool CheckpointPutInt(JSContext* cx, JS::HandleObject out, const char* key, double n) {
  JS::RootedValue v(cx, JS::NumberValue(n));
  return JS_DefineProperty(cx, out, key, v, JSPROP_ENUMERATE);
}
static bool CheckpointPutString(JSContext* cx, JS::HandleObject out, const char* key, const char* s) {
  JS::RootedString str(cx, JS_NewStringCopyZ(cx, s));
  if (!str) return false;
  JS::RootedValue v(cx, JS::StringValue(str));
  return JS_DefineProperty(cx, out, key, v, JSPROP_ENUMERATE);
}

// (task 5da5c) The checkpoint realm of window global `global`: 0 for the page's window, i + 1 for frame window i;
// -1 for any other object.
static int CheckpointRealmOfWindow(JSObject* global) {
  MrtJs* js = tJs;
  if (global == js->global->get()) return 0;
  for (size_t i = 0; i < js->windows.size(); i++)
    if (*js->windows[i].global == global) return int(i + 1);
  return -1;
}

// The listener list of `target` (a page object) as `out.listeners`: {nextId, object, entries: [[type,
// callback, flags, id, incumbent, signal]]}, incumbent the realm of the window it was added from (0
// for the page's, i + 1 for frame window i; task 5da5c), "none" or "other",
// signal the AbortSignal it was added with (task e39c6) or false; object the list object.
// Also `out.listenersKey`, the symbol the list is kept under. Nothing when it has no list.
static bool CheckpointListeners(JSContext* cx, JS::HandleObject target, JS::HandleObject out) {
  JS::RootedObject listObj(cx);
  {
    JSAutoRealm ar(cx, target);
    if (!ListObjectOf(cx, target, false, &listObj)) return false;
  }
  if (!listObj) return true;
  const ListenerList* l = ListOf(listObj);
  JS::RootedObject entries(cx, JS::NewArrayObject(cx, 0));
  if (!entries) return false;
  JS::RootedValue v(cx);
  uint32_t n = 0;
  for (const ListenerEntry& e : l->entries) {
    JS::RootedValueArray<6> item(cx);
    JS::RootedId type(cx, e.type.get());
    if (!JS_IdToValue(cx, type, item[0])) return false;
    JSString* typeString = JS::ToString(cx, item[0]);
    if (!typeString) return false;
    item[0].setString(typeString);
    item[1].set(e.callback.get());
    if (!JS_WrapValue(cx, item[0]) || !JS_WrapValue(cx, item[1])) return false;
    item[2].setNumber(e.flags);
    item[3].setNumber(e.id);
    // (task 5da5c) the incumbent's realm: a number, 0 for the page's window
    int realm = e.incumbent ? CheckpointRealmOfWindow(js::ToWindowIfWindowProxy(e.incumbent.get())) : -1;
    if (realm >= 0) {
      item[4].setNumber(realm);
    } else {
      JS::RootedString s(cx, JS_NewStringCopyZ(cx, e.incumbent ? "other" : "none"));
      if (!s) return false;
      item[4].setString(s);
    }
    // (task e39c6) the signal it was added with, or null; a follower without one is not expected
    if (e.signal) {
      item[5].setObject(*e.signal);
      if (!JS_WrapValue(cx, item[5])) return false;
    } else {
      item[5].setBoolean(!!e.follower);
    }
    JS::RootedObject pair(cx, JS::NewArrayObject(cx, item));
    if (!pair) return false;
    v.setObject(*pair);
    if (!JS_SetElement(cx, entries, n++, v)) return false;
  }
  JS::RootedObject desc(cx, JS_NewPlainObject(cx));
  if (!desc || !CheckpointPutInt(cx, desc, "nextId", l->nextId)) return false;
  // (the list object itself, which an abort follower names: task e39c6)
  v.setObject(*listObj);
  if (!CheckpointPut(cx, desc, "object", v)) return false;
  v.setObject(*entries);
  if (!JS_DefineProperty(cx, desc, "entries", v, JSPROP_ENUMERATE)) return false;
  v.setObject(*desc);
  if (!JS_DefineProperty(cx, out, "listeners", v, JSPROP_ENUMERATE)) return false;
  JS::Symbol* sym = ListenersKey(cx);
  if (!sym) return false;
  v.setSymbol(sym);
  return JS_DefineProperty(cx, out, "listenersKey", v, JSPROP_ENUMERATE);
}

static bool NativeStateOf(JSContext* cx, JS::HandleObject obj, JS::MutableHandleObject result);

// ---- collections and declarations (task 0f662) ----
//
// The ten list classes and CSSStyleProperties are proxies whose target holds the expandos and the
// prototype. A list the runtime finds again by node and key (MrtJs::lists: [SameObject] lists,
// getElementsBy*, dataset, document.all, attributes, element.style) is made again on restore through
// the runtime's own path for that node and key, so the cache and the getters find it; its members
// are read from the restored DOM. A static list keeps its members. A bridge query list (form.elements,
// select.options, labels, styleSheets, a table's rows) is made again by its getter on the node.

// Whether `obj` is a list or a declaration the checkpoint has a record for.
static bool CheckpointListLike(const JSClass* clasp) {
  return IsNativeListClass(clasp) || clasp == &kDOMStringMapClass || clasp == &kNativeAllCollectionClass ||
         clasp == &kNamedNodeMapClass || clasp == &kDeclarationClass;
}

// The list table entry `obj` is: its node and key, and whether it is preserved; node 0 for none.
static uint32_t CheckpointListEntry(JSObject* obj, std::string& key, bool& preserved) {
  const JSClass* clasp = JS::GetClass(obj);
  std::string full;
  if (clasp == &kNamedNodeMapClass) {
    full = ListCacheKey(MapElement(obj), "attributes");
  } else if (clasp == &kDeclarationClass) {
    if (DeclKindOf(obj) != DK_INLINE) return 0;
    full = ListCacheKey(DeclElement(obj), "style");
  } else {
    full = ListState(obj)->cacheKey;
  }
  if (full.size() < sizeof(uint32_t)) return 0;
  auto it = tJs->lists.find(full);
  if (it == tJs->lists.end() || it->second.list.unbarrieredGet() != obj) return 0;
  uint32_t node;
  memcpy(&node, full.data(), sizeof(node));
  key = full.substr(sizeof(node));
  preserved = it->second.preserved;
  return node;
}

// nativeState's description of a list or declaration (CheckpointListLike), in `out`: class; make,
// how the loader makes it again ("keyed": the node's key through the runtime's path, "query": the
// getter named by the key on the node, "arena": a new list over the node, "static": its members,
// "computed": a computed declaration, "rule": a CSS rule's declaration, made again for its rule (task
// cdad1; owner is its backend object, whose parentRule the writer reads), "unkeyed-query": refused by
// the writer); node, key,
// preserved; the list's state (listKind, iface, a, html, ns, supported) or its members (items), a
// computed declaration's pseudo; and target, the proxy's expando holder.
static bool CheckpointListState(JSContext* cx, JS::HandleObject obj, JS::HandleObject out) {
  const JSClass* clasp = JS::GetClass(obj);
  JS::RootedValue v(cx);
  std::string key;
  bool preserved = false;
  uint32_t node = CheckpointListEntry(obj, key, preserved);
  const char* make = nullptr;
  if (!CheckpointPutString(cx, out, "kind", "list") || !CheckpointPutString(cx, out, "class", clasp->name)) return false;
  v.setObject(*js::GetProxyTargetObject(obj));
  if (!CheckpointPut(cx, out, "target", v)) return false;
  if (clasp == &kDeclarationClass) {
    DeclKind kind = DeclKindOf(obj);
    make = kind == DK_INLINE ? (node ? "keyed" : nullptr) : kind == DK_COMPUTED ? "computed" : "rule";
    if (!CheckpointPut(cx, out, "owner", (v = js::GetProxyReservedSlot(obj, DS_OWNER)))) return false;
    if (kind == DK_COMPUTED && !CheckpointPut(cx, out, "pseudo", (v = js::GetProxyReservedSlot(obj, DS_PSEUDO)))) return false;
  } else if (clasp == &kNamedNodeMapClass || clasp == &kDOMStringMapClass || clasp == &kNativeAllCollectionClass) {
    make = node ? "keyed" : nullptr;
  } else {
    NativeList* st = ListState(obj);
    switch (st->kind) {
      case LK_QUERY: make = node && key.find('\0') == std::string::npos ? "query" : "unkeyed-query"; break;
      case LK_STATIC: make = node ? nullptr : "static"; break;
      default: make = node ? "keyed" : "arena"; break;
    }
    if (!CheckpointPutInt(cx, out, "listKind", st->kind) || !CheckpointPutInt(cx, out, "iface", st->iface) ||
        !CheckpointPutString(cx, out, "a", st->a.c_str()) || !CheckpointPutString(cx, out, "ns", st->ns ? st->ns->c_str() : "")) {
      return false;
    }
    v.setBoolean(st->html);
    if (!JS_DefineProperty(cx, out, "html", v, JSPROP_ENUMERATE)) return false;
    v.setBoolean(bool(st->ns));
    if (!JS_DefineProperty(cx, out, "hasNs", v, JSPROP_ENUMERATE)) return false;
    if (st->supported) {
      JS::RootedObject supported(cx, JS::NewArrayObject(cx, 0));
      if (!supported) return false;
      for (size_t i = 0; i < st->supported->size(); i++) {
        if (!NewString(cx, (*st->supported)[i].data(), (*st->supported)[i].size(), &v) || !JS_SetElement(cx, supported, uint32_t(i), v)) {
          return false;
        }
      }
      v.setObject(*supported);
      if (!JS_DefineProperty(cx, out, "supported", v, JSPROP_ENUMERATE)) return false;
    }
    if (st->kind == LK_STATIC && !CheckpointPut(cx, out, "items", (v = js::GetProxyReservedSlot(obj, LS_ITEMS)))) return false;
    // (an unkeyed arena list's node is its root)
    if (!node && st->kind != LK_STATIC && st->kind != LK_QUERY) {
      if (!CheckpointPut(cx, out, "root", (v = js::GetProxyReservedSlot(obj, LS_ROOT)))) return false;
    }
  }
  if (!make) return CheckpointPutString(cx, out, "make", "unknown");
  if (!CheckpointPutString(cx, out, "make", make)) return false;
  if (node) {
    if (!Wrap(cx, node, &v) || !CheckpointPut(cx, out, "node", v)) return false;
    if (!NewString(cx, key.data(), key.size(), &v) || !JS_DefineProperty(cx, out, "key", v, JSPROP_ENUMERATE)) return false;
  }
  v.setBoolean(preserved);
  return JS_DefineProperty(cx, out, "preserved", v, JSPROP_ENUMERATE);
}

// The interface a list-like object's maker gives it, or -1 (a bridge list of a JS interface).
static int CheckpointListIface(JSObject* obj) {
  const JSClass* clasp = JS::GetClass(obj);
  if (clasp == &kDeclarationClass) return IFACE_CSS_STYLE_PROPERTIES;
  if (clasp == &kNamedNodeMapClass) return IFACE_NAMED_NODE_MAP;
  if (clasp == &kDOMStringMapClass) return IFACE_DOM_STRING_MAP;
  if (clasp == &kNativeAllCollectionClass) return IFACE_HTML_ALL_COLLECTION;
  return ListState(obj)->iface;
}

// The prototype a native object of `clasp` gets when the runtime makes it, in the current window:
// `iface` is the registry interface (an event's leaf, a device part's kind, -1 for a class that has
// one interface) and `node` a reflector's node. Interfaces some of these belong to have no global
// name on a page without the bridge (DOMImplementation) or none at all (DeviceAcceleration), so the
// bootstrap has no path to them: a record saves ["d"] for this prototype and the maker uses it.
static bool CheckpointDefaultProto(JSContext* cx, const JSClass* clasp, int iface, uint32_t node, JS::MutableHandleObject proto) {
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx)), ctor(cx);
  if (clasp == &kReflectorClass || clasp == &kLegacyReflectorClass) {
    int slot = ProtoSlotOf(node);
    if (slot >= SLOT_HTML_INTERFACES && !EnsureHTMLInterface(cx, global, slot - SLOT_HTML_INTERFACES)) return false;
    proto.set(&JS::GetReservedSlot(global, slot).toObject());
    return true;
  }
  if (clasp == &kEventTargetClass) {
    proto.set(&JS::GetReservedSlot(global, SLOT_EVENT_TARGET).toObject());
    return true;
  }
  if (iface < 0) {
    iface = clasp == &kAttrClass                    ? IFACE_ATTR
            : clasp == &kDOMImplementationClass     ? IFACE_DOM_IMPLEMENTATION
            : clasp == &kDOMParserClass             ? IFACE_DOM_PARSER
            : clasp == &kXMLSerializerClass         ? IFACE_XML_SERIALIZER
            : clasp == &kValidityStateClass         ? IFACE_VALIDITY_STATE
            : clasp == &kRangeClass                 ? IFACE_RANGE
            : clasp == &kStaticRangeClass           ? IFACE_STATIC_RANGE
            : clasp == &kNodeIteratorClass          ? IFACE_NODE_ITERATOR
            : clasp == &kTreeWalkerClass            ? IFACE_TREE_WALKER
            : clasp == &kSelectionClass             ? IFACE_SELECTION
            : clasp == &kXPathEvaluatorClass        ? IFACE_XPATH_EVALUATOR
            : clasp == &kNativeXPathExpressionClass ? IFACE_XPATH_EXPRESSION
            : clasp == &kXPathResultClass           ? IFACE_XPATH_RESULT
            : clasp == &kXSLTProcessorClass         ? IFACE_XSLT_PROCESSOR
            : clasp == &kAbortSignalClass           ? IFACE_ABORT_SIGNAL
            : clasp == &kAbortControllerClass       ? IFACE_ABORT_CONTROLLER
                                                    : -1;
  }
  if (iface < 0 && (clasp == &kMutationObserverClass || clasp == &kMutationRecordClass)) {
    proto.set(&JS::GetReservedSlot(global, clasp == &kMutationObserverClass ? SLOT_MUTATION_OBSERVER : SLOT_MUTATION_RECORD).toObject());
    return true;
  }
  if (iface < 0) return CheckpointFail(cx, "native class");
  return EnsureInterface(cx, global, iface, proto, &ctor);
}

// nativeState(object) in the debugger global: the native state of a page object (given through the
// debugger realm's wrapper), as a new object of this realm whose object values are wrapped page
// objects; null for an object the checkpoint has no native record for. `kind` says which:
//   "window": the page's window; listeners
//   "node": a reflector; node, legacy, preserved, target (a legacy one's expando holder),
//           implementation (a document's DOMImplementation, when made), listeners
//   "attr": element, document, ns, prefix, local, value, order, childNodes, preserved
//   "implementation": document
//   "platform": a DOMParser, XMLSerializer or EventTarget; class; listeners (an EventTarget's)
//   "validity": element
//   "event": record, iface
//   "part": part (its kind), values
//   "exception": name, message, quota, requested (a DOMException: an Error with a state)
//   "listeners": a ListenerList object, reached otherwise than through its target
//   "object": a plain object with a listener list (an EventTarget written in JS); listeners
//   "list": a list, element map or declaration (CheckpointListState): class, make, node, key, ...
//   "range": a live Range (task 67c73): startNode/endNode (node IDs, 0 for an Attr boundary),
//            startAttr/endAttr (the Attr, or null), startOffset, endOffset
//   "staticRange": start, startOffset, end, endOffset (as the constructor stored them)
//   "iterator": root, whatToShow, filter, active, reference (a node ID; 0 for an Attr root, whose
//               reference is current) and before, current
//   "walker": root, whatToShow, filter, active, current
//   "selection": type, text, anchor, anchorOffset, focus, focusOffset, range (the slots as stored)
//   "expression": source, document (a node ID, 0 for a constructed evaluator's), namespaces
//   "result": resultType, value, nodes, position, watch ([document, context node, invalid], when it
//             observes a document)
//   "xslt": document, root, params (the Map of [namespace, local name, kind, value]), state, imports
//           (whether its stylesheet's tree has an xsl:import or xsl:include, which a compile loads)
//   "signal": an AbortSignal (task e39c6): aborted, lazy, reason, dependent, sources, dependents,
//             followers, running (CheckpointAbortSignalState); listeners
//   "controller": an AbortController: signal
//   "abortTimeout": AbortSignal.timeout's timer callback: signal
//   "mutationObserver": callback, id, receivers, pending (CheckpointMutationObserverState)
//   "mutationRecord": type, target, added, removed, previous, next, name, namespace, oldValue (slots)
// Reads only; runs no page code.
static bool DebuggerGlobal_nativeState(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  MrtJs* js = tJs;
  JS::RootedObject obj(cx, CheckpointPageObject(args.get(0)));
  args.rval().setNull();
  // (an object of a window of another origin, in a compartment of its own, task 64af4)
  JS::Realm* realm = obj ? JS::GetObjectRealmOrNull(obj) : nullptr;
  JSObject* global = realm ? JS::GetRealmGlobalOrNull(realm) : nullptr;
  if (!obj || !js || !global || CheckpointRealmOfWindow(global) < 0) return true;
  // (built in the page's realm, its values the page's; wrapped into the caller's at the end)
  JS::RootedObject out(cx);
  {
    JSAutoRealm ar(cx, obj);
    if (!NativeStateOf(cx, obj, &out)) return false;
  }
  if (!out) return true;
  args.rval().setObject(*out);
  return JS_WrapValue(cx, args.rval());
}

// nativeClass(object) in the debugger global: the class name of a page object's JSClass, which the
// Debugger does not give for a native proxy (a list reports its target's class, "Object"); null for
// anything else. Reads only.
static bool DebuggerGlobal_nativeClass(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* obj = CheckpointPageObject(args.get(0));
  args.rval().setNull();
  if (!obj) return true;
  JSString* name = JS_NewStringCopyZ(cx, JS::GetClass(obj)->name);
  if (!name) return false;
  args.rval().setString(name);
  return true;
}

// plainObjectData(object) in the debugger global (task 1868e): a page's plain object (class Object)
// or array, not a proxy, whose own properties are all string-keyed data properties, read in one call:
// [prototype, extensible, then for each own property in the order the Debugger lists them: name,
// flags (1 writable, 2 enumerable, 4 configurable), value], wrapped into the caller's compartment.
// Null for any other object, or one with a symbol key, a private name or an accessor: the writer reads
// those through the Debugger (src/checkpoint/capture.js). Only an ordinary object's own descriptors
// are read: no page code runs. Saves a large page's records the dozen Debugger calls each takes.
static bool DebuggerGlobal_plainObjectData(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setNull();
  JS::RootedObject obj(cx, args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr);
  if (!obj || js::IsProxy(obj)) return true;
  JS::RootedVector<JS::Value> out(cx);
  {
    JSAutoRealm ar(cx, obj);
    bool isArray = false;
    if (JS::GetClass(obj) != js::ObjectClassPtr) {
      if (!JS::IsArrayObject(cx, obj, &isArray)) return false;
      if (!isArray) return true;
    }
    JS::RootedObject proto(cx);
    bool extensible = false;
    if (!JS_GetPrototype(cx, obj, &proto) || !JS_IsExtensible(cx, obj, &extensible)) return false;
    JS::RootedIdVector ids(cx);
    if (!js::GetPropertyKeys(cx, obj, JSITER_OWNONLY | JSITER_HIDDEN | JSITER_SYMBOLS | JSITER_PRIVATE, &ids)) return false;
    if (!out.reserve(2 + 3 * ids.length())) return false;
    out.infallibleAppend(proto ? JS::ObjectValue(*proto) : JS::NullValue());
    out.infallibleAppend(JS::BooleanValue(extensible));
    JS::Rooted<mozilla::Maybe<JS::PropertyDescriptor>> desc(cx);
    JS::RootedValue key(cx);
    for (size_t k = 0; k < ids.length(); k++) {
      JS::RootedId id(cx, ids[k]);
      if (id.isSymbol()) return true;
      if (!JS_GetOwnPropertyDescriptorById(cx, obj, id, &desc)) return false;
      if (desc.isNothing() || desc->isAccessorDescriptor()) return true;
      if (!JS_IdToValue(cx, id, &key)) return false;
      if (!key.isString()) {
        // (an index: its name, as the Debugger gives it)
        JSString* name = JS::ToString(cx, key);
        if (!name) return false;
        key.setString(name);
      }
      int flags = (desc->writable() ? 1 : 0) | (desc->enumerable() ? 2 : 0) | (desc->configurable() ? 4 : 0);
      out.infallibleAppend(key);
      out.infallibleAppend(JS::Int32Value(flags));
      out.infallibleAppend(desc->value());
    }
  }
  JS::RootedValue v(cx);
  for (size_t i = 0; i < out.length(); i++) {
    v = out[i];
    if (!JS_WrapValue(cx, &v)) return false;
    out[i].set(v);
  }
  JSObject* list = JS::NewArrayObject(cx, out);
  if (!list) return false;
  args.rval().setObject(*list);
  return true;
}

// sessionStorageState() in the debugger global: the tab's sessionStorage (task 0f662), page state
// the runtime keeps per origin (MrtJs::sessionStorage), as [[origin, [[key, value]...]]...] in
// insertion order. Origins with no items are left out. Reads only.
static bool DebuggerGlobal_sessionStorageState(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  MrtJs* js = tJs;
  JS::RootedObject out(cx, JS::NewArrayObject(cx, 0)), items(cx), pair(cx), origin(cx);
  if (!out) return false;
  JS::RootedValue v(cx), key(cx), value(cx);
  uint32_t n = 0;
  for (auto& [name, cache] : js->sessionStorage) {
    if (!cache.Length()) continue;
    if (!(items = JS::NewArrayObject(cx, 0))) return false;
    std::u16string k, val;
    for (uint32_t i = 0; i < cache.Length(); i++) {
      if (!cache.Key(i, k) || !cache.GetItem(k, val)) return CheckpointFail(cx, "sessionStorage");
      if (!NewUTF16(cx, k, &key) || !NewUTF16(cx, val, &value)) return false;
      JS::RootedValueArray<2> kv(cx);
      kv[0].set(key);
      kv[1].set(value);
      if (!(pair = JS::NewArrayObject(cx, kv))) return false;
      v.setObject(*pair);
      if (!JS_SetElement(cx, items, i, v)) return false;
    }
    JS::RootedValueArray<2> entry(cx);
    if (!NewString(cx, name.data(), name.size(), entry[0])) return false;
    entry[1].setObject(*items);
    if (!(origin = JS::NewArrayObject(cx, entry))) return false;
    v.setObject(*origin);
    if (!JS_SetElement(cx, out, n++, v)) return false;
  }
  args.rval().setObject(*out);
  return true;
}

// ---- ranges, traversal, selection and XML queries (task 67c73) ----
//
// A live Range and a NodeIterator over nodes own a record in the boundary table (tJs->ranges), which
// the native mutations move; their boundaries are node IDs there, so a boundary node needs no
// reflector (a detached text node a range alone reaches). An Attr boundary is the Attr object, kept in
// a slot. The makers register a new record for the restored arena. An XPathExpression is compiled
// again from its source with the resolver's saved answers (no page code runs); an iterator
// XPathResult observes its document again through a new watch record, invalid as it was. An
// XSLTProcessor keeps its stylesheet node and parameters; its compiled stylesheet is not saved and is
// compiled at the next transform, as after a change of its document.

// nativeState's description of a live Range, in `out`.
static bool CheckpointRangeState(JSContext* cx, JS::HandleObject range, JS::HandleObject out) {
  LiveBoundary* r = RangeRecord(range);
  JS::RootedValue startAttr(cx, JS::GetReservedSlot(range, RANGE_START_ATTR)), endAttr(cx, JS::GetReservedSlot(range, RANGE_END_ATTR));
  return CheckpointPutString(cx, out, "kind", "range") && CheckpointPutInt(cx, out, "startNode", startAttr.isObject() ? 0 : r->node1) &&
         CheckpointPut(cx, out, "startAttr", startAttr) && CheckpointPutInt(cx, out, "startOffset", r->offset1) &&
         CheckpointPutInt(cx, out, "endNode", endAttr.isObject() ? 0 : r->node2) && CheckpointPut(cx, out, "endAttr", endAttr) &&
         CheckpointPutInt(cx, out, "endOffset", r->offset2);
}

// Whether the tree of `style` (a stylesheet's element or document) has an xsl:import or xsl:include,
// which a compile of the stylesheet loads.
static bool CheckpointXSLTImports(uint32_t style) {
  static const char kXSLT[] = "http://www.w3.org/1999/XSL/Transform";
  for (uint32_t n = style; n;) {
    const char* ns;
    size_t len;
    if (mrt_dom_kind(tJs->host, n) == KIND_ELEMENT && mrt_dom_element_part(tJs->host, n, 0, &ns, &len) &&
        std::string_view(ns, len) == kXSLT) {
      std::string local = LocalName(n);
      if (local == "import" || local == "include") return true;
    }
    if (uint32_t child = FirstChild(n)) {
      n = child;
      continue;
    }
    while (n != style && !NextSibling(n)) n = ParentNode(n);
    n = n == style ? 0 : NextSibling(n);
  }
  return false;
}

// ---- abort graphs (task e39c6) ----
//
// A signal saves its abort state and reason (an aborted signal whose reason was never read has none:
// the AbortError is made on first read), whether it is dependent, its sources and dependents, and
// its followers in order. The only follower a checkpoint can make again is a listener's
// (ListenerAbortFollower: the list object and the entry's id); the scheduler's and Web Locks'
// followers are runtime closures, and a signal with one is refused by the writer.

// An array (of the current realm) of the objects in `list`.
static bool CheckpointObjectArray(JSContext* cx, const std::vector<JS::Heap<JSObject*>>& list, JS::MutableHandleValue out) {
  JS::RootedValueVector items(cx);
  for (auto& o : list) {
    if (!items.append(JS::ObjectValue(*o))) return false;
  }
  JSObject* array = JS::NewArrayObject(cx, items);
  if (!array) return false;
  out.setObject(*array);
  return true;
}

// nativeState's description of an AbortSignal, in `out`: aborted, lazy (aborted without a reason
// made yet), reason, dependent, sources, dependents, followers ([list object, entry id] for a
// listener's, ["other", function] for anything else), running (followers its abort steps are running).
static bool CheckpointAbortSignalState(JSContext* cx, JS::HandleObject signal, JS::HandleObject out) {
  AbortSignalState* st = AbortStateOf(signal);
  JS::RootedValue v(cx);
  if (!CheckpointPutString(cx, out, "kind", "signal")) return false;
  const std::pair<const char*, bool> flags[] = {
      {"aborted", st->aborted}, {"lazy", st->aborted && st->reason.get().isUndefined()}, {"dependent", st->dependent}};
  for (const auto& [key, flag] : flags) {
    v.setBoolean(flag);
    if (!JS_DefineProperty(cx, out, key, v, JSPROP_ENUMERATE)) return false;
  }
  v = st->reason;
  if (!CheckpointPut(cx, out, "reason", v)) return false;
  if (!CheckpointObjectArray(cx, st->sources, &v) || !CheckpointPut(cx, out, "sources", v)) return false;
  if (!CheckpointObjectArray(cx, st->dependents, &v) || !CheckpointPut(cx, out, "dependents", v)) return false;
  if (!CheckpointPutInt(cx, out, "running", double(st->running.size()))) return false;
  JS::RootedValueVector followers(cx);
  JS::RootedValueArray<2> pair(cx);
  for (const AbortFollower& f : st->followers) {
    if (!f.active) continue;
    JSObject* fn = f.fn;
    if (JS_IsNativeFunction(fn, ListenerAbortFollower)) {
      pair[0].set(js::GetFunctionNativeReserved(fn, 0));
      pair[1].set(js::GetFunctionNativeReserved(fn, 1));
    } else {
      JSString* other = JS_NewStringCopyZ(cx, "other");
      if (!other) return false;
      pair[0].setString(other);
      // (the follower's function, which the writer may know: a postTask task's abort algorithm,
      // task 80601)
      pair[1].setObject(*fn);
    }
    JSObject* item = JS::NewArrayObject(cx, pair);
    if (!item || !followers.append(JS::ObjectValue(*item))) return false;
  }
  JSObject* array = JS::NewArrayObject(cx, followers);
  if (!array) return false;
  v.setObject(*array);
  return CheckpointPut(cx, out, "followers", v);
}

// ---- mutation observers (task e39c6) ----
//
// An observer saves its callback, its creation order (delivery follows it) and its registrations in
// order: each a target node ID and the options observe() gave. Records waiting for delivery,
// transient receivers and a scheduled run refuse the page in the census; at a task boundary the
// microtask checkpoint has delivered them. An observer that observes is held by the runtime, not only
// by the page: mutationObservers() gives the writer those as roots. A MutationRecord saves its slots
// (node lists as the arrays or static NodeLists they hold).

// nativeState's description of a MutationObserver, in `out`: callback, id, receivers ([target node ID,
// childList, attributes, characterData, subtree, attributeOldValue, characterDataOldValue,
// allAttributes, attributeFilter]), pending (records, transient receivers or a run waiting).
static bool CheckpointMutationObserverState(JSContext* cx, JS::HandleObject obj, JS::HandleObject out) {
  auto* o = JS::GetMaybePtrFromReservedSlot<nsDOMMutationObserver>(obj, 0);
  JS::RootedValue v(cx);
  if (!o || !CheckpointPutString(cx, out, "kind", "mutationObserver")) return false;
  v.setObject(*o->mCallback);
  if (!CheckpointPut(cx, out, "callback", v) || !CheckpointPutInt(cx, out, "id", double(o->mId))) return false;
  v.setBoolean(o->mWaitingForRun || !o->mPendingMutations.empty() || !o->mTransientReceivers.empty() || !o->mCurrentMutations.empty());
  if (!JS_DefineProperty(cx, out, "pending", v, JSPROP_ENUMERATE)) return false;
  JS::RootedValueVector receivers(cx);
  for (auto& r : o->mReceivers) {
    JS::RootedValueVector filter(cx);
    for (const std::string& name : r->mAttributeFilter) {
      if (!NewString(cx, name.data(), name.size(), &v) || !filter.append(v)) return false;
    }
    JS::RootedObject filterArray(cx, JS::NewArrayObject(cx, filter));
    if (!filterArray) return false;
    JS::RootedValueArray<9> item(cx);
    item[0].setNumber(r->mTarget);
    const bool flags[] = {r->mChildList, r->mAttributes, r->mCharacterData, r->mSubtree,
                          r->mAttributeOldValue, r->mCharacterDataOldValue, r->mAllAttributes};
    for (int k = 0; k < 7; k++) item[1 + k].setBoolean(flags[k]);
    item[8].setObject(*filterArray);
    JSObject* array = JS::NewArrayObject(cx, item);
    if (!array || !receivers.append(JS::ObjectValue(*array))) return false;
  }
  JSObject* array = JS::NewArrayObject(cx, receivers);
  if (!array) return false;
  v.setObject(*array);
  return CheckpointPut(cx, out, "receivers", v);
}

// mutationObservers() in the debugger global: the reflectors of the page's observers the runtime
// holds (they observe a node), in creation order: the writer's roots. Reads only.
static bool DebuggerGlobal_mutationObservers(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  MrtJs* js = tJs;
  JS::RootedValueVector held(cx);
  JS::RootedValue v(cx);
  if (js && !js->worker) {
    std::vector<nsDOMMutationObserver*> list;
    for (auto& o : js->mo.mObservers) {
      if (o->Held()) list.push_back(o.get());
    }
    std::sort(list.begin(), list.end(), [](auto* a, auto* b) { return a->mId < b->mId; });
    for (auto* o : list) {
      v.setObject(*o->mReflector);
      if (!JS_WrapValue(cx, &v) || !held.append(v)) return false;
    }
  }
  JSObject* array = JS::NewArrayObject(cx, held);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}

// ---- custom element definitions (task e39c6) ----
//
// The page window's registry: its definitions in order, each with the name, the constructor, the
// lifecycle callbacks define() read from its prototype, the observed attributes and the flags; and
// the definition of each element that has one (upgraded; an element's state is in the arena). The loader defines them again without reading the constructor or its prototype. Reactions
// waiting and a definition or upgrade under way refuse the page in the census. A whenDefined promise
// (task 06b7b) is saved as a pending promise the loader asks whenDefined for again.

// customElementState() in the debugger global: {definitions: [[name, constructor, adopted,
// attributeChanged, connected, connectedMove, disconnected, observedAttributes, formAssociated,
// disableInternals, disableShadow, and when formAssociated: formAssociated, formDisabled, formReset and
// formStateRestore callbacks]...], elements: [[node, definition index, and a control's state key if it
// has one]...] (by node), keyed: [[node, state key, KEYED_* flags]...] the page's other controls and frame
// elements whose state is kept (by node), promises:
// [[name, promise]...] the whenDefined promises waiting, by name}, values wrapped for the caller. Reads only.
static bool DebuggerGlobal_customElementState(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  MrtJs* js = tJs;
  args.rval().setNull();
  // (a worker's has none: its lists are empty, task 355af)
  if (!js) return true;
  auto it = js->ce.mRegistries.find(1);
  CustomElementRegistryData* registry = it == js->ce.mRegistries.end() ? nullptr : it->second.get();
  JS::RootedValueVector definitions(cx), elements(cx);
  JS::RootedValue v(cx);
  std::unordered_map<const CustomElementDefinition*, uint32_t> index;
  if (registry) {
    for (auto& def : registry->mDefinitions) {
      index[def.get()] = uint32_t(index.size());
      JS::RootedValueArray<15> item(cx);
      const int fields = def->mFormAssociated ? 15 : 11;
      if (!NewString(cx, def->mType.data(), def->mType.size(), item[0])) return false;
      item[1].setObject(*def->mConstructor);
      JSObject* callbacks[] = {def->mAdoptedCallback, def->mAttributeChangedCallback, def->mConnectedCallback,
                               def->mConnectedMoveCallback, def->mDisconnectedCallback};
      for (int k = 0; k < 5; k++) item[2 + k].set(callbacks[k] ? JS::ObjectValue(*callbacks[k]) : JS::NullValue());
      JS::RootedValueVector observed(cx);
      for (const std::string& name : def->mObservedAttributes) {
        if (!NewString(cx, name.data(), name.size(), &v) || !observed.append(v)) return false;
      }
      JSObject* observedArray = JS::NewArrayObject(cx, observed);
      if (!observedArray) return false;
      item[7].setObject(*observedArray);
      item[8].setBoolean(def->mFormAssociated);
      item[9].setBoolean(def->mDisableInternals);
      item[10].setBoolean(def->mDisableShadow);
      JSObject* formCallbacks[] = {def->mFormAssociatedCallback, def->mFormDisabledCallback, def->mFormResetCallback,
                                   def->mFormStateRestoreCallback};
      for (int k = 0; k < 4; k++) item[11 + k].set(formCallbacks[k] ? JS::ObjectValue(*formCallbacks[k]) : JS::NullValue());
      for (int k = 0; k < fields; k++) {
        if (!JS_WrapValue(cx, item[k])) return false;
      }
      JSObject* array = JS::NewArrayObject(cx, JS::HandleValueArray::subarray(item, 0, fields));
      if (!array || !definitions.append(JS::ObjectValue(*array))) return false;
    }
  }
  std::vector<std::pair<uint32_t, uint32_t>> list;
  for (auto& [node, def] : js->ce.mElementDefinition) {
    auto found = index.find(def);
    // (a definition of no registry this page has: another window's, refused in the census)
    list.emplace_back(node, found == index.end() ? UINT32_MAX : found->second);
  }
  std::sort(list.begin(), list.end());
  for (auto [node, i] : list) {
    JS::RootedValueArray<3> item(cx);
    item[0].setNumber(node);
    item[1].setNumber(i);
    auto control = js->ce.mControls.find(node);
    const bool keyed = control != js->ce.mControls.end() && !control->second.mStateKey.empty();
    if (keyed && !NewString(cx, control->second.mStateKey.data(), control->second.mStateKey.size(), item[2])) return false;
    JSObject* array = JS::NewArrayObject(cx, JS::HandleValueArray::subarray(item, 0, keyed ? 3 : 2));
    if (!array || !elements.append(JS::ObjectValue(*array))) return false;
  }
  JS::RootedValueVector keyedList(cx);
  for (auto& [node, keyed] : js->ce.mKeyed) {
    if (keyed.mDocument != 1) continue;
    JS::RootedValueArray<3> item(cx);
    item[0].setNumber(node);
    if (!NewString(cx, keyed.mStateKey.data(), keyed.mStateKey.size(), item[1])) return false;
    item[2].setNumber(keyed.mFlags);
    JSObject* array = JS::NewArrayObject(cx, item);
    if (!array || !keyedList.append(JS::ObjectValue(*array))) return false;
  }
  JS::RootedObject out(cx, JS_NewPlainObject(cx));
  JS::RootedObject defsArray(cx, JS::NewArrayObject(cx, definitions)), elementsArray(cx, JS::NewArrayObject(cx, elements)),
      keyedArray(cx, JS::NewArrayObject(cx, keyedList));
  if (!out || !defsArray || !elementsArray || !keyedArray) return false;
  v.setObject(*keyedArray);
  if (!JS_DefineProperty(cx, out, "keyed", v, JSPROP_ENUMERATE)) return false;
  v.setObject(*defsArray);
  if (!JS_DefineProperty(cx, out, "definitions", v, JSPROP_ENUMERATE)) return false;
  v.setObject(*elementsArray);
  if (!JS_DefineProperty(cx, out, "elements", v, JSPROP_ENUMERATE)) return false;
  // (task 06b7b) the whenDefined promises waiting, [name, promise], by name
  JS::RootedValueVector promises(cx);
  if (registry) {
    std::vector<std::string> names;
    for (auto& [name, promise] : registry->mWhenDefinedPromiseMap) names.push_back(name);
    std::sort(names.begin(), names.end());
    for (const std::string& name : names) {
      JS::RootedValueArray<2> pair(cx);
      if (!NewString(cx, name.data(), name.size(), pair[0])) return false;
      pair[1].setObject(*registry->mWhenDefinedPromiseMap[name].get());
      if (!JS_WrapValue(cx, pair[1])) return false;
      JSObject* array = JS::NewArrayObject(cx, pair);
      if (!array || !promises.append(JS::ObjectValue(*array))) return false;
    }
  }
  JS::RootedObject promisesArray(cx, JS::NewArrayObject(cx, promises));
  if (!promisesArray) return false;
  v.setObject(*promisesArray);
  if (!JS_DefineProperty(cx, out, "promises", v, JSPROP_ENUMERATE)) return false;
  args.rval().setObject(*out);
  return true;
}

// ---- frame windows (task 5da5c) ----

// checkpointRealmOf(object) in the debugger global (task 5da5c): the checkpoint realm of the window
// whose realm made a page object (0 the page's window, i + 1 frame window i), or -1 for an object of
// no window (the debugger's own, a worker's, a window's of another origin). Reads only.
static bool DebuggerGlobal_checkpointRealmOf(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* obj = args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr;
  int realm = -1;
  if (obj) {
    if (JSObject* window = js::ToWindowIfWindowProxy(obj); window != obj) {
      realm = CheckpointRealmOfWindow(window);
    } else if (JS::Realm* r = JS::GetObjectRealmOrNull(obj)) {
      if (JSObject* global = JS::GetRealmGlobalOrNull(r)) realm = CheckpointRealmOfWindow(global);
    }
  }
  args.rval().setInt32(realm);
  return true;
}

// checkpointStore(global, create) in the debugger global (task 15e1b): the array the checkpoint
// baseline keeps in a window's or worker's global, `global` (a wrapper of it), wrapped into the
// debugger's compartment; undefined when it has none. With `create`, a new empty array of the
// global's own compartment replaces it first. The baseline fills it with the bootstrap's objects, its
// paths and property lines (src/checkpoint/baseline.js); only primitives and objects of that
// compartment go in, so it holds nothing of the debugger realm's. It is kept in a reserved slot of the
// global, out of the page's reach, for the life of the global.
static bool DebuggerGlobal_checkpointStore(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* global = args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr;
  if (global) global = js::ToWindowIfWindowProxy(global);
  if (!global || (JS::GetClass(global) != &kGlobalClass && !IsWorkerGlobalObject(global))) {
    JS_ReportErrorASCII(cx, "checkpointStore: not a window or worker global");
    return false;
  }
  JS::RootedObject g(cx, global);
  if (JS::ToBoolean(args.get(1))) {
    JS::RootedObject array(cx);
    {
      JSAutoRealm ar(cx, g);
      array = JS::NewArrayObject(cx, 0);
      if (!array) return false;
    }
    JS::SetReservedSlot(g, SLOT_CHECKPOINT_BASELINE, JS::ObjectValue(*array));
    // (task d1db6) a window's registry interfaces the bootstrap made through an object but did not
    // name: the baseline does not see them, and the page may name one after changing it, so they are
    // recorded as made now (CheckpointMade), as the restored window's bootstrap makes them
    JS::Value bindings = JS::GetClass(g) == &kGlobalClass ? JS::GetReservedSlot(g, SLOT_NATIVE_BINDINGS) : JS::UndefinedValue();
    RealmBindings* r = bindings.isObject() ? JS::GetMaybePtrFromReservedSlot<RealmBindings>(&bindings.toObject(), 0) : nullptr;
    for (int i = 0; r && i < kNativeInterfaceCount; i++) {
      if (!r->ctors[i] || r->named[i] || (kNativeInterfaces[i].flags & NI_NO_INTERFACE_OBJECT)) continue;
      JS::RootedObject ctor(cx, r->ctors[i]);
      CheckpointMade(cx, g, {kNativeInterfaces[i].name}, ctor);
    }
  }
  JS::RootedValue v(cx, JS::GetReservedSlot(g, SLOT_CHECKPOINT_BASELINE));
  if (!JS_WrapValue(cx, &v)) return false;
  args.rval().set(v);
  return true;
}

// (task b9d00) Window `global` just made the built-in globals `names` after its checkpoint baseline: an
// interface or a standard class, a lazy group or an object the window makes once, from the places that
// make one (an interface when EnsureInterfaceMade or EnsureHTMLInterface makes it, through its name or
// through an object of it; a standard class when it is put on the global, Global_addProperty, which
// sees the engine's own too; prelude.js's lazyGlobals, with the objects its group's make made). Each
// name not recorded yet gets a record of its objects as made, which is how a fresh window makes
// them: a save compares the page's objects against it to find what the page changed (capture.js),
// as it compares the baseline's built-ins against the baseline's store, and the loader's check
// compares the fresh window's own record against the source's. The seed of a name is its global's
// value, or `seed` (one name only): an interface object not named on the global yet, an object made
// once ("%made.<name>%", bootstrap.js MADE_ONCE).
//
// The records are kept, out of the page's reach, in an array in the global's SLOT_CHECKPOINT_MADE
// (checkpointMade in the debugger global), one array per name: [name, then one record per object,
// in bootstrapTable's walk order from that seed]. A record is [object, parent (the index of the
// record its path extends, -1 for the seed), segment kind (0 a property, 1 its getter, 2 its setter,
// 3 a value under a well-known symbol, 4 and 5 such a getter and setter), segment (a key, or the
// symbol's name), prototype, extensible, count (-1 for a proxy), then for each own property: key,
// flags (1 writable, 2 enumerable, 4 configurable, 8 an accessor), value or getter, setter]. The walk
// is bootstrapTable's: the seed, its own values, and its `prototype`'s (with Intl's and Temporal's
// constructors and their prototypes); and, for each of those, values under well-known symbol keys,
// as baseline.js adds them. An object may come again; the reader takes its first record. Only
// property descriptors are read: no page code runs.
//
// Nothing when the window has no checkpoint store (no baseline yet, or the page is not opted in),
// with an exception pending, or while a record is being made.
static thread_local bool sCheckpointMadeRunning = false;
static bool CheckpointMadeRecord(JSContext* cx, JS::HandleObject global, const std::string& name, JS::HandleObject seed,
                                 JS::MutableHandleObject out) {
  JS::RootedObject list(cx, JS::NewArrayObject(cx, 0));
  if (!list) return false;
  uint32_t at = 0;
  auto push = [&](JS::HandleValue v) { return JS_SetElement(cx, list, at++, v); };
  JS::RootedValue v(cx);
  if (!NewString(cx, name.data(), name.size(), &v) || !push(v)) return false;
  // the walk's queue: each object with its record's parent, segment, path length and whether its own
  // values are walked; `symbols`: whether its values under well-known symbols are added
  struct Item { int parent; int kind; int length; bool expand; bool symbols; };
  JS::RootedVector<JSObject*> objects(cx);
  JS::RootedVector<JS::Value> segments(cx);
  std::vector<Item> items;
  if (!objects.append(seed) || !segments.append(v)) return false;
  items.push_back({-1, 0, 1, true, true});
  bool namespaced = name == "Intl" || name == "Temporal";
  JS::RootedObject obj(cx), proto(cx), fn(cx);
  JS::RootedIdVector ids(cx);
  JS::Rooted<mozilla::Maybe<JS::PropertyDescriptor>> desc(cx);
  JS::RootedValue key(cx), a(cx), b(cx), segment(cx);
  for (size_t i = 0; i < items.size(); i++) {
    if (i > 20000) return true;  // (bounded: an interface has far fewer)
    Item item = items[i];
    obj = objects[i];
    segment = segments[i];
    v.setObject(*obj);
    if (!push(v)) return false;
    JS::RootedValue n(cx, JS::Int32Value(item.parent));
    if (!push(n)) return false;
    n.setInt32(item.kind);
    if (!push(n) || !push(segment)) return false;
    if (js::IsProxy(obj)) {
      a.setNull();
      n.setInt32(-1);
      if (!push(a) || !push(a) || !push(n)) return false;
      continue;
    }
    bool extensible = false;
    if (!JS_GetPrototype(cx, obj, &proto) || !JS_IsExtensible(cx, obj, &extensible)) return false;
    a = proto ? JS::ObjectValue(*proto) : JS::NullValue();
    b.setBoolean(extensible);
    ids.clear();
    if (!push(a) || !push(b) || !js::GetPropertyKeys(cx, obj, JSITER_OWNONLY | JSITER_HIDDEN | JSITER_SYMBOLS, &ids)) return false;
    n.setInt32(int32_t(ids.length()));
    if (!push(n)) return false;
    for (size_t k = 0; k < ids.length(); k++) {
      JS::RootedId id(cx, ids[k]);
      if (!JS_GetOwnPropertyDescriptorById(cx, obj, id, &desc)) return false;
      key = id.isSymbol() ? JS::SymbolValue(id.toSymbol()) : JS::UndefinedValue();
      if (!id.isSymbol() && !JS_IdToValue(cx, id, &key)) return false;
      if (desc.isNothing()) {
        // (gone while read: recorded as an undefined data property, which no fresh one is)
        a.setUndefined();
        n.setInt32(0);
        if (!push(key) || !push(n) || !push(a) || !push(a)) return false;
        continue;
      }
      bool accessor = desc->isAccessorDescriptor();
      int flags = (desc->writable() && !accessor ? 1 : 0) | (desc->enumerable() ? 2 : 0) | (desc->configurable() ? 4 : 0) | (accessor ? 8 : 0);
      if (accessor) {
        a = desc->getter() ? JS::ObjectValue(*desc->getter()) : JS::UndefinedValue();
        b = desc->setter() ? JS::ObjectValue(*desc->setter()) : JS::UndefinedValue();
      } else {
        a = desc->value();
        b.setUndefined();
      }
      n.setInt32(flags);
      if (!push(key) || !push(n) || !push(a) || !push(b)) return false;
      // what the walk goes on to: a property value (or accessor) under a string key, when this
      // object's own values are walked; one under a well-known symbol, as baseline.js adds them
      JS::RootedSymbol keySymbol(cx, id.isSymbol() ? id.toSymbol() : nullptr);
      bool wellKnown = keySymbol && JS::GetSymbolCode(keySymbol) < JS::SymbolCode::Limit;
      if (wellKnown ? !item.symbols : (!item.expand || !id.isString())) continue;
      JS::RootedValue seg(cx, key);
      if (wellKnown) {
        JS::RootedString description(cx, JS::GetSymbolDescription(keySymbol));
        std::string text;
        JS::RootedValue dv(cx, description ? JS::StringValue(description) : JS::UndefinedValue());
        if (!description || !ArgUTF8(cx, dv, text) || text.compare(0, 7, "Symbol.") != 0) continue;
        text = text.substr(7);
        if (!NewString(cx, text.data(), text.size(), &seg)) return false;
      }
      for (int part = 0; part < 3; part++) {
        JS::Value target = part == 0 ? (accessor ? JS::UndefinedValue() : a.get()) : !accessor ? JS::UndefinedValue() : part == 1 ? a.get() : b.get();
        if (!target.isObject()) continue;
        bool expand = false;
        if (part == 0 && !wellKnown) {
          bool isPrototype = false;
          if (id.isString()) {
            if (!JS_StringEqualsAscii(cx, id.toString(), "prototype", &isPrototype)) return false;
          }
          expand = (item.length == 1 && isPrototype) ||
                   (namespaced && ((item.length == 1 && JS::IsCallable(&target.toObject())) || (item.length == 2 && isPrototype)));
        }
        if (!objects.append(&target.toObject()) || !segments.append(seg)) return false;
        items.push_back({int(i), (wellKnown ? 3 : 0) + part, item.length + 1, expand, !wellKnown});
      }
    }
  }
  out.set(list);
  return true;
}

static void CheckpointMade(JSContext* cx, JS::HandleObject global, const std::vector<std::string>& names,
                           JS::HandleObject seedObject) {
  if (sCheckpointMadeRunning || names.empty() || (seedObject && names.size() != 1) || JS_IsExceptionPending(cx) || JS::GetClass(global) != &kGlobalClass ||
      !JS::GetReservedSlot(global, SLOT_CHECKPOINT_BASELINE).isObject()) {
    return;
  }
  sCheckpointMadeRunning = true;
  JSAutoRealm ar(cx, global);
  JS::RootedObject made(cx);
  JS::Value slot = JS::GetReservedSlot(global, SLOT_CHECKPOINT_MADE);
  if (slot.isObject()) {
    made = &slot.toObject();
  } else {
    made = JS::NewArrayObject(cx, 0);
    if (made) JS::SetReservedSlot(global, SLOT_CHECKPOINT_MADE, JS::ObjectValue(*made));
  }
  uint32_t length = 0;
  bool ok = made && JS::GetArrayLength(cx, made, &length);
  for (const std::string& name : names) {
    if (!ok) break;
    // (one recorded already: a name the page deleted and named again is not made as fresh)
    bool recorded = false;
    for (uint32_t k = 0; ok && k < length && !recorded; k++) {
      JS::RootedValue entry(cx), first(cx);
      ok = JS_GetElement(cx, made, k, &entry) && entry.isObject();
      JS::RootedObject entryObj(cx, ok ? &entry.toObject() : nullptr);
      ok = ok && JS_GetElement(cx, entryObj, 0, &first);
      std::string text;
      ok = ok && first.isString() && ArgUTF8(cx, first, text);
      recorded = ok && text == name;
    }
    if (!ok || recorded) continue;
    JS::RootedObject seed(cx, seedObject), record(cx);
    if (!seed) {
      JS::Rooted<mozilla::Maybe<JS::PropertyDescriptor>> desc(cx);
      ok = JS_GetOwnPropertyDescriptor(cx, global, name.c_str(), &desc);
      if (!ok || desc.isNothing() || !desc->isDataDescriptor() || !desc->value().isObject()) continue;
      seed = &desc->value().toObject();
    }
    ok = CheckpointMadeRecord(cx, global, name, seed, &record);
    if (ok && record) ok = JS_SetElement(cx, made, length++, record);
  }
  if (!ok) JS_ClearPendingException(cx);
  sCheckpointMadeRunning = false;
}

// checkpointMade(global) in the debugger global (task b9d00): the records CheckpointMade keeps in a
// window's global, `global` (a wrapper of it), wrapped into the debugger's compartment; undefined when
// it has none.
static bool DebuggerGlobal_checkpointMade(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* global = args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr;
  if (global) global = js::ToWindowIfWindowProxy(global);
  args.rval().setUndefined();
  if (!global || JS::GetClass(global) != &kGlobalClass) return true;
  JS::RootedValue v(cx, JS::GetReservedSlot(global, SLOT_CHECKPOINT_MADE));
  if (!v.isObject()) return true;
  if (!JS_WrapValue(cx, &v)) return false;
  args.rval().set(v);
  return true;
}

// checkpointWindows() in the debugger global: the frame windows' globals, in realm order (realm i + 1
// is element i), wrapped into the debugger's compartment. Reads only.
static bool DebuggerGlobal_checkpointWindows(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  MrtJs* js = tJs;
  JS::RootedValueVector list(cx);
  for (auto& w : js->windows) {
    JS::RootedValue v(cx, JS::ObjectValue(**w.global));
    if (!JS_WrapValue(cx, &v) || !list.append(v)) return false;
  }
  JSObject* array = JS::NewArrayObject(cx, list);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}

// ---- blob: URLs (task e39c6) ----
//
// The process's blob: URL table holds a copy of each Blob's bytes. The page window's entries (owner
// "": no worker's) that are not revoked are saved with their URL, bytes, type and origin, and a File's
// name and lastModified (task b34d8); a revoked
// one, findable for 5 s only by a load that parsed the URL before, is dropped.

// blobURLState() in the debugger global: [[url, bytes (a Uint8Array), type, origin]...] of the window's
// live entries, by URL, a File's with its name and lastModified too. Reads only.
static bool DebuggerGlobal_blobURLState(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::vector<std::pair<std::string, BlobURLEntry>> entries;
  {
    std::lock_guard<std::mutex> lock(sBlobURLMutex);
    for (auto& [url, entry] : sBlobURLs) {
      if (entry.owner.empty() && entry.revokedAt < 0) entries.emplace_back(url, entry);
    }
  }
  std::sort(entries.begin(), entries.end(), [](auto& a, auto& b) { return a.first < b.first; });
  JS::RootedValueVector list(cx);
  for (auto& [url, entry] : entries) {
    JS::RootedValueArray<6> item(cx);
    JS::RootedObject bytes(cx, JS_NewUint8Array(cx, entry.bytes.size()));
    if (!bytes) return false;
    {
      JS::AutoCheckCannotGC nogc;
      bool shared;
      size_t length;
      uint8_t* data;
      js::GetUint8ArrayLengthAndData(bytes, &length, &shared, &data);
      if (length) memcpy(data, entry.bytes.data(), length);
    }
    item[1].setObject(*bytes);
    if (!NewString(cx, url.data(), url.size(), item[0]) || !NewString(cx, entry.type.data(), entry.type.size(), item[2]) ||
        !NewString(cx, entry.origin.data(), entry.origin.size(), item[3]) ||
        !NewString(cx, entry.name.data(), entry.name.size(), item[4])) {
      return false;
    }
    item[5].setNumber(entry.lastModified);
    JSObject* array = JS::NewArrayObject(cx, JS::HandleValueArray::subarray(item, 0, entry.isFile ? 6 : 4));
    if (!array || !list.append(JS::ObjectValue(*array))) return false;
  }
  JSObject* array = JS::NewArrayObject(cx, list);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}

// nativeState's description of `obj`, made in its realm (entered); null when it has no native record.
static bool NativeStateOf(JSContext* cx, JS::HandleObject obj, JS::MutableHandleObject result) {
  MrtJs* js = tJs;
  const JSClass* clasp = JS::GetClass(obj);
  JS::RootedObject out(cx, JS_NewPlainObject(cx));
  if (!out) return false;
  JS::RootedValue v(cx);
  // the registry interface of an event, a device part or an exception (CheckpointDefaultProto)
  int defaultIface = -1;
  auto slot = [&](JSObject* o, int i) -> JS::HandleValue {
    v = JS::GetReservedSlot(o, i);
    return v;
  };
  // a window (task 5da5c: a frame's too, seen through its WindowProxy), with its realm
  if (int realm = CheckpointRealmOfWindow(js::ToWindowIfWindowProxy(obj)); realm >= 0) {
    JS::RootedObject window(cx, js::ToWindowIfWindowProxy(obj));
    if (!CheckpointPutString(cx, out, "kind", "window") || !CheckpointPutInt(cx, out, "realm", realm) ||
        !CheckpointListeners(cx, window, out)) {
      return false;
    }
  } else if (uint32_t node = ReflectorNode(obj)) {
    bool legacy = clasp == &kLegacyReflectorClass;
    if (!CheckpointPutString(cx, out, "kind", "node") || !CheckpointPutInt(cx, out, "node", node)) return false;
    v.setBoolean(legacy);
    if (!JS_DefineProperty(cx, out, "legacy", v, JSPROP_ENUMERATE)) return false;
    v.setBoolean(node < js->preserved.size() && js->preserved[node] && js->cache[node].unbarrieredGet() == obj);
    if (!JS_DefineProperty(cx, out, "preserved", v, JSPROP_ENUMERATE)) return false;
    if (legacy) {
      v.setObject(*js::GetProxyTargetObject(obj));
      if (!CheckpointPut(cx, out, "target", v)) return false;
    }
    if (mrt_dom_kind(js->host, node) == KIND_DOCUMENT) {
      JS::RootedValue impl(cx);
      if (!ImplementationOf(cx, obj, true, &impl)) return false;
      if (impl.isObject() && !CheckpointPut(cx, out, "implementation", impl)) return false;
    }
    if (!CheckpointListeners(cx, obj, out)) return false;
  } else if (clasp == &kAttrClass) {
    if (!CheckpointPutString(cx, out, "kind", "attr")) return false;
    const std::pair<const char*, int> slots[] = {{"element", ATTR_ELEMENT}, {"document", ATTR_DOCUMENT}, {"ns", ATTR_NS},
                                                 {"prefix", ATTR_PREFIX},   {"local", ATTR_LOCAL},       {"value", ATTR_VALUE},
                                                 {"order", ATTR_ORDER},     {"childNodes", ATTR_CHILD_NODES}};
    for (const auto& [key, i] : slots) {
      if (!CheckpointPut(cx, out, key, slot(obj, i))) return false;
    }
    bool preserved = false;
    if (uint32_t el = AttrElement(obj)) {
      std::string ns, local;
      std::optional<std::string> prefix;
      if (!AttrNames(cx, obj, ns, prefix, local)) return false;
      auto it = js->lists.find(ListCacheKey(el, AttrCacheKey(ns, local)));
      preserved = it != js->lists.end() && it->second.list.unbarrieredGet() == obj && it->second.preserved;
    }
    v.setBoolean(preserved);
    if (!JS_DefineProperty(cx, out, "preserved", v, JSPROP_ENUMERATE)) return false;
  } else if (clasp == &kDOMImplementationClass) {
    if (!CheckpointPutString(cx, out, "kind", "implementation") || !CheckpointPut(cx, out, "document", slot(obj, DOMIMPL_DOCUMENT))) {
      return false;
    }
  } else if (clasp == &kAbortSignalClass) {
    if (!CheckpointAbortSignalState(cx, obj, out) || !CheckpointListeners(cx, obj, out)) return false;
  } else if (JS_ObjectIsFunction(obj) && JS_IsNativeFunction(obj, AbortSignal_timeoutFired)) {
    // AbortSignal.timeout's timer callback (task e39c6): its signal
    if (!CheckpointPutString(cx, out, "kind", "abortTimeout") ||
        !CheckpointPut(cx, out, "signal", (v = js::GetFunctionNativeReserved(obj, 0)))) {
      return false;
    }
    result.set(out);
    return true;
  } else if (clasp == &kMutationObserverClass) {
    if (!CheckpointMutationObserverState(cx, obj, out)) return false;
  } else if (clasp == &kMutationRecordClass) {
    const std::pair<const char*, int> slots[] = {{"type", MR_TYPE},        {"target", MR_TARGET},     {"added", MR_ADDED},
                                                 {"removed", MR_REMOVED},  {"previous", MR_PREVIOUS}, {"next", MR_NEXT},
                                                 {"name", MR_ATTR_NAME},   {"namespace", MR_ATTR_NS}, {"oldValue", MR_OLD_VALUE}};
    if (!CheckpointPutString(cx, out, "kind", "mutationRecord")) return false;
    for (const auto& [key, i] : slots) {
      if (!CheckpointPut(cx, out, key, slot(obj, i))) return false;
    }
  } else if (clasp == &kAbortControllerClass) {
    if (!CheckpointPutString(cx, out, "kind", "controller") || !CheckpointPut(cx, out, "signal", slot(obj, 0))) return false;
  } else if (clasp == &kRangeClass) {
    if (!CheckpointRangeState(cx, obj, out)) return false;
  } else if (clasp == &kStaticRangeClass) {
    const std::pair<const char*, int> slots[] = {
        {"start", SRANGE_START}, {"startOffset", SRANGE_START_OFFSET}, {"end", SRANGE_END}, {"endOffset", SRANGE_END_OFFSET}};
    if (!CheckpointPutString(cx, out, "kind", "staticRange")) return false;
    for (const auto& [key, i] : slots) {
      if (!CheckpointPut(cx, out, key, slot(obj, i))) return false;
    }
  } else if (clasp == &kNodeIteratorClass || clasp == &kTreeWalkerClass) {
    bool iterator = clasp == &kNodeIteratorClass;
    const std::pair<const char*, int> slots[] = {{"root", TRAV_ROOT},     {"whatToShow", TRAV_WHAT_TO_SHOW}, {"filter", TRAV_FILTER},
                                                 {"active", TRAV_ACTIVE}, {"current", TRAV_CURRENT}};
    if (!CheckpointPutString(cx, out, "kind", iterator ? "iterator" : "walker")) return false;
    for (const auto& [key, i] : slots) {
      if (!CheckpointPut(cx, out, key, slot(obj, i))) return false;
    }
    if (iterator) {
      // (a node root's reference and flag are its boundary record's; an Attr root's, the slots')
      LiveBoundary* r = JS::GetMaybePtrFromReservedSlot<LiveBoundary>(obj, TRAV_RECORD);
      if (!CheckpointPutInt(cx, out, "reference", r ? r->node1 : 0)) return false;
      v = r ? JS::BooleanValue(r->offset1 == 1) : JS::GetReservedSlot(obj, TRAV_BEFORE);
      if (!JS_DefineProperty(cx, out, "before", v, JSPROP_ENUMERATE)) return false;
    }
  } else if (clasp == &kSelectionClass) {
    const std::pair<const char*, int> slots[] = {{"type", SEL_TYPE},     {"text", SEL_TEXT},   {"anchor", SEL_ANCHOR},
                                                 {"anchorOffset", SEL_ANCHOR_OFFSET}, {"focus", SEL_FOCUS},
                                                 {"focusOffset", SEL_FOCUS_OFFSET},   {"range", SEL_RANGE}};
    if (!CheckpointPutString(cx, out, "kind", "selection")) return false;
    for (const auto& [key, i] : slots) {
      if (!CheckpointPut(cx, out, key, slot(obj, i))) return false;
    }
  } else if (clasp == &kNativeXPathExpressionClass) {
    if (!CheckpointPutString(cx, out, "kind", "expression") || !CheckpointPut(cx, out, "source", slot(obj, XE_SOURCE)) ||
        !CheckpointPut(cx, out, "document", slot(obj, XE_DOCUMENT)) || !CheckpointPut(cx, out, "namespaces", slot(obj, XE_NAMESPACES))) {
      return false;
    }
  } else if (clasp == &kXPathResultClass) {
    if (!CheckpointPutString(cx, out, "kind", "result") || !CheckpointPut(cx, out, "resultType", slot(obj, XR_TYPE)) ||
        !CheckpointPut(cx, out, "value", slot(obj, XR_VALUE)) || !CheckpointPut(cx, out, "nodes", slot(obj, XR_NODES)) ||
        !CheckpointPut(cx, out, "position", slot(obj, XR_POSITION))) {
      return false;
    }
    if (auto* w = JS::GetMaybePtrFromReservedSlot<XPathResultWatch>(obj, XR_WATCH)) {
      JS::RootedValueArray<3> watch(cx);
      watch[0].setNumber(w->document);
      watch[1].setNumber(w->contextNode);
      watch[2].setBoolean(w->invalid);
      JS::RootedObject array(cx, JS::NewArrayObject(cx, watch));
      if (!array) return false;
      v.setObject(*array);
      if (!JS_DefineProperty(cx, out, "watch", v, JSPROP_ENUMERATE)) return false;
    }
  } else if (clasp == &kXSLTProcessorClass) {
    if (!CheckpointPutString(cx, out, "kind", "xslt") || !CheckpointPut(cx, out, "document", slot(obj, XS_DOCUMENT)) ||
        !CheckpointPut(cx, out, "root", slot(obj, XS_ROOT)) || !CheckpointPut(cx, out, "params", slot(obj, XS_PARAMS)) ||
        !CheckpointPut(cx, out, "state", slot(obj, XS_STATE))) {
      return false;
    }
    JS::RootedValue doc(cx, JS::GetReservedSlot(obj, XS_DOCUMENT)), root(cx, JS::GetReservedSlot(obj, XS_ROOT));
    uint32_t style = root.isNull() ? NodeOf(doc) : NodeOf(root);
    v.setBoolean(style && CheckpointXSLTImports(style));
    if (!JS_DefineProperty(cx, out, "imports", v, JSPROP_ENUMERATE)) return false;
  } else if (clasp == &kDOMParserClass || clasp == &kXMLSerializerClass || clasp == &kEventTargetClass ||
             clasp == &kXPathEvaluatorClass) {
    if (!CheckpointPutString(cx, out, "kind", "platform") || !CheckpointPutString(cx, out, "class", clasp->name)) return false;
    if (clasp == &kEventTargetClass && !CheckpointListeners(cx, obj, out)) return false;
  } else if (clasp == &kValidityStateClass) {
    if (!CheckpointPutString(cx, out, "kind", "validity") || !CheckpointPut(cx, out, "element", slot(obj, 0))) return false;
  } else if (clasp == &kEventClass) {
    defaultIface = JS::GetReservedSlot(obj, EVENT_IFACE).toInt32();
    if (!CheckpointPutString(cx, out, "kind", "event") || !CheckpointPut(cx, out, "record", slot(obj, EVENT_RECORD)) ||
        !CheckpointPut(cx, out, "iface", slot(obj, EVENT_IFACE))) {
      return false;
    }
  } else if (clasp == &kDevicePartClass) {
    defaultIface = JS::GetReservedSlot(obj, PART_KIND).toInt32();
    JS::RootedValueArray<3> values(cx);
    for (int k = 0; k < 3; k++) values[k].set(JS::GetReservedSlot(obj, PART_V0 + k));
    JS::RootedObject array(cx, JS::NewArrayObject(cx, values));
    if (!array || !CheckpointPutString(cx, out, "kind", "part") || !CheckpointPut(cx, out, "part", slot(obj, PART_KIND))) return false;
    v.setObject(*array);
    if (!JS_DefineProperty(cx, out, "values", v, JSPROP_ENUMERATE)) return false;
  } else if (clasp == &kListenerListClass) {
    if (!CheckpointPutString(cx, out, "kind", "listeners")) return false;
  } else if (CheckpointListLike(clasp)) {
    if (!CheckpointListState(cx, obj, out)) return false;
    // the prototype its maker gives it, when it has an interface (a list of a JS interface: none)
    int iface = CheckpointListIface(obj);
    if (iface >= 0) {
      JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx)), proto(cx), ctor(cx);
      if (!EnsureInterface(cx, global, iface, &proto, &ctor)) return false;
      v.setObject(*proto);
      if (!CheckpointPut(cx, out, "defaultProto", v)) return false;
    }
    result.set(out);
    return true;
  } else {
    JS::RootedObject state(cx);
    if (!ExceptionStateOf(cx, obj, &state)) return false;
    if (!state) {
      // a plain object with a listener list: an EventTarget written in JS (bridge.js's constructor),
      // whose list the native dispatch keeps as it keeps a node's (task c280b)
      JS::RootedObject list(cx);
      if (strcmp(clasp->name, "Object") || !ListObjectOf(cx, obj, false, &list)) return !JS_IsExceptionPending(cx);
      if (!list) return true;  // (result stays null)
      if (!CheckpointPutString(cx, out, "kind", "object") || !CheckpointListeners(cx, obj, out)) return false;
      result.set(out);
      return true;
    }
    if (!CheckpointPutString(cx, out, "kind", "exception")) return false;
    defaultIface = JS::GetReservedSlot(state, EXC_QUOTA).isUndefined() ? IFACE_DOM_EXCEPTION : IFACE_QUOTA_EXCEEDED_ERROR;
    const std::pair<const char*, int> slots[] = {
        {"name", EXC_NAME}, {"message", EXC_MESSAGE}, {"quota", EXC_QUOTA}, {"requested", EXC_REQUESTED}};
    for (const auto& [key, i] : slots) {
      if (!CheckpointPut(cx, out, key, slot(state, i))) return false;
    }
  }
  // the prototype the loader's maker gives it (CheckpointDefaultProto)
  if (CheckpointRealmOfWindow(obj) < 0 && clasp != &kListenerListClass) {
    JS::RootedObject proto(cx);
    if (!CheckpointDefaultProto(cx, clasp, defaultIface, ReflectorNode(obj), &proto)) return false;
    v.setObject(*proto);
    if (!CheckpointPut(cx, out, "defaultProto", v)) return false;
  }
  result.set(out);
  return true;
}

// ---- the writer's side: module scripts (task 1db3e) ----

// The loader's module scripts as the writer and the loader number them: the inline ones in the
// order they ran (but those that did not compile, which nothing can import), then the module map's
// entries by key. A null script is a fetch that failed.
struct CheckpointModuleEntry {
  std::string key;  // the map key, "" for an inline module
  ModuleScript* ms;
};
static std::vector<CheckpointModuleEntry> CheckpointModuleEntries() {
  std::vector<CheckpointModuleEntry> out;
  ModuleLoader& loader = tJs->modules;
  for (auto& ms : loader.mInline) {
    if (ms && !ms->HasParseError()) out.push_back({"", ms.get()});
  }
  std::vector<std::string> keys;
  for (auto& entry : loader.mFetchedModules) keys.push_back(entry.first);
  std::sort(keys.begin(), keys.end());
  for (auto& key : keys) out.push_back({key, loader.mFetchedModules[key].get()});
  return out;
}

// A module record's status and import.meta, which the engine keeps in its CyclicModuleFields
// (builtin/ModuleObject.cpp) behind a private pointer in the record's reserved slot 3
// (ModuleObject::CyclicModuleFieldsSlot). Read with the pinned engine's layout: ModuleStatus `status`
// (int8: 0 new, 1 unlinked, 2 linking, 3 linked, 4 evaluating, 5 evaluating-async, 6 evaluated, 7
// evaluated with an error) at offset 0 and HeapPtr<JSObject*> `metaObject` at 32 (after three bit
// fields, four uint32 fields and the HeapPtr<Value> `evaluationError` at 24). The module fixture
// checks both. False for a synthetic (JSON) module, which has no such fields.
static bool CheckpointModuleFields(JSObject* record, int* status, JSObject** meta) {
  if (!JS::IsCyclicModule(record)) return false;
  JS::Value slot = JS::GetReservedSlot(record, 3);
  if (slot.isUndefined()) return false;
  const uint8_t* fields = static_cast<const uint8_t*>(slot.toPrivate());
  *status = int8_t(fields[0]);
  memcpy(meta, fields + 32, sizeof(JSObject*));
  if (*meta) JS::ExposeObjectToActiveJS(*meta);
  return true;
}

// The page's window global behind the debugger global's `target`.
static JSObject* CheckpointTargetGlobal(JSContext* cx) {
  JS::RootedObject dbgGlobal(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedValue target(cx);
  if (!dbgGlobal || !JS_GetProperty(cx, dbgGlobal, "target", &target) || !target.isObject()) return nullptr;
  return js::CheckedUnwrapStatic(&target.toObject());
}

// checkpointModules() in the debugger global (task 1db3e): the loader's module scripts in
// CheckpointModuleEntries' order, each {url, type ("javascript" or "json"), inline, base (the URL
// its imports resolve against), withCredentials (whether they are fetched with credentials), state, page (whether it is the page window's), namespace, meta
// (import.meta, once made), source (its text, kept on a page opted in to checkpoints)}. state: "failed" (its fetch failed),
// "parse" (it did not compile), "synthetic" (a JSON module), or the engine's status: "new",
// "unlinked", "linking", "linked", "evaluating", "async" (awaiting at its top level), "evaluated" or
// "errored". The namespace comes only with a linked module; making the
// namespace makes it once for good, as an import of it would.
static bool DebuggerGlobal_checkpointModules(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject page(cx, CheckpointTargetGlobal(cx));
  if (!page) return CheckpointFail(cx, "debugger target");
  static const char* const kStates[] = {"new", "unlinked", "linking", "linked", "evaluating", "async", "evaluated", "errored"};
  JS::RootedValueVector items(cx);
  for (auto& entry : CheckpointModuleEntries()) {
    JS::RootedObject out(cx, JS_NewPlainObject(cx));
    if (!out) return false;
    ModuleScript* ms = entry.ms;
    std::string url = entry.key.empty() ? (ms ? ms->mFetchInfo->mBaseURL : "") : entry.key.substr(entry.key.find(' ') + 1);
    // (a window of another compartment than the page's has its own after a line feed, ModuleMapKey)
    url = url.substr(0, url.find('\n'));
    bool json = !entry.key.empty() && entry.key.compare(0, entry.key.find(' '), std::to_string(uint32_t(JS::ModuleType::JSON))) == 0;
    JS::RootedValue v(cx);
    if (!NewString(cx, url.data(), url.size(), &v) || !CheckpointPut(cx, out, "url", v) ||
        !CheckpointPutString(cx, out, "type", json ? "json" : "javascript")) {
      return false;
    }
    v.setBoolean(entry.key.empty());
    if (!JS_DefineProperty(cx, out, "inline", v, JSPROP_ENUMERATE)) return false;
    const char* state = "failed";
    JS::RootedObject record(cx, ms ? ms->mModuleRecord.get() : nullptr);
    if (ms) {
      if (!NewString(cx, ms->mFetchInfo->mBaseURL.data(), ms->mFetchInfo->mBaseURL.size(), &v) || !CheckpointPut(cx, out, "base", v)) {
        return false;
      }
      v.setBoolean(ms->mFetchInfo->mWithCredentials);
      if (!CheckpointPut(cx, out, "withCredentials", v)) return false;
      state = "parse";
    }
    if (record) {
      int status = -1;
      JSObject* metaObject = nullptr;
      state = CheckpointModuleFields(record, &status, &metaObject) ? (status >= 0 && status <= 7 ? kStates[status] : "unknown")
                                                                     : "synthetic";
      v.setBoolean(JS::GetNonCCWObjectGlobal(record) == page);
      if (!JS_DefineProperty(cx, out, "page", v, JSPROP_ENUMERATE)) return false;
      if (metaObject) {
        v.setObject(*metaObject);
        if (!CheckpointPut(cx, out, "meta", v)) return false;
      }
      bool linked = !strcmp(state, "synthetic") ? status == -1 : status >= 3;
      if (linked) {
        JS::RootedValue nsValue(cx);
        {
          JSAutoRealm ar(cx, record);
          JSObject* ns = JS::GetModuleNamespace(cx, record);
          if (!ns) return false;
          nsValue.setObject(*ns);
        }
        if (!CheckpointPut(cx, out, "namespace", nsValue)) return false;
        if (ms->mSource) {
          JS::RootedValue source(cx, JS::StringValue(ms->mSource));
          if (!CheckpointPut(cx, out, "source", source)) return false;
        }
      }
    }
    if (!CheckpointPutString(cx, out, "state", state) || !items.append(JS::ObjectValue(*out))) return false;
  }
  JSObject* array = JS::NewArrayObject(cx, items);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}

// moduleIndexOf(environment) in the debugger global (task 1db3e): the index in checkpointModules()
// of the module whose scope Debugger.Environment `environment` is, or -1. The Debugger gives a module
// scope no scopeKind; its referent (reserved slot 0, a private pointer, as CheckpointHiddenBinding
// reads it) is a DebugEnvironmentProxy whose target is the module's environment object.
static bool DebuggerGlobal_moduleIndexOf(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setInt32(-1);
  JSObject* wrapper = args.get(0).isObject() ? &args[0].toObject() : nullptr;
  if (!wrapper || strcmp(JS::GetClass(wrapper)->name, "Environment") != 0 || JSCLASS_RESERVED_SLOTS(JS::GetClass(wrapper)) < 2) {
    return CheckpointFail(cx, "Debugger.Environment");
  }
  JS::Value slot = JS::GetReservedSlot(wrapper, 0);
  if (slot.isUndefined()) return true;
  JSObject* referent = static_cast<JSObject*>(slot.toPrivate());
  if (referent && js::IsProxy(referent)) referent = js::GetProxyTargetObject(referent);
  if (!referent) return true;
  int index = 0;
  for (auto& entry : CheckpointModuleEntries()) {
    JS::RootedObject record(cx, entry.ms ? entry.ms->mModuleRecord.get() : nullptr);
    if (record && JS::IsCyclicModule(record)) {
      JSAutoRealm ar(cx, record);
      if (JS::GetModuleEnvironment(cx, record) == referent) {
        args.rval().setInt32(index);
        return true;
      }
    }
    index++;
  }
  return true;
}

// ---- the loader's side: checkpointNatives on the fresh page ----
//
// Each maker checks its arguments, which come from a validated image through restore.js, and throws
// on anything else, so the loader's program fails and the restore is rejected.


// A nullable string argument as an optional value, or false.
static bool CheckpointNullableString(const JS::Value& v) { return v.isNull() || v.isString(); }

// node(id, legacy): the reflector of node `id` of the restored arena through the wrapper cache, of
// the kind the image saved (a legacy proxy for a select or form, else ordinary).
static bool CheckpointNatives_node(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.get(0).isInt32() || args[0].toInt32() <= 0 || !args.get(1).isBoolean()) return CheckpointFail(cx, "node");
  uint32_t id = uint32_t(args[0].toInt32());
  if (mrt_dom_kind(tJs->host, id) < 0 || !Wrap(cx, id, args.rval()) || !args.rval().isObject()) return CheckpointFail(cx, "node");
  const JSClass* clasp = JS::GetClass(&args.rval().toObject());
  if (clasp != (args[1].toBoolean() ? &kLegacyReflectorClass : &kReflectorClass)) return CheckpointFail(cx, "node kind");
  return true;
}

// legacyTarget(object): the ordinary object a legacy reflector, a list or a declaration keeps its
// expandos and prototype on.
static bool CheckpointNatives_legacyTarget(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* obj = args.get(0).isObject() ? &args[0].toObject() : nullptr;
  if (!obj || !(JS::GetClass(obj) == &kLegacyReflectorClass || CheckpointListLike(JS::GetClass(obj)))) {
    return CheckpointFail(cx, "legacy reflector");
  }
  args.rval().setObject(*js::GetProxyTargetObject(obj));
  return true;
}

// preserve(object): keep a reflector, an attached Attr or a kept list as long as the page, as an
// expando does.
static bool CheckpointNatives_preserve(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  MrtJs* js = tJs;
  JS::RootedObject obj(cx, args.get(0).isObject() ? &args[0].toObject() : nullptr);
  args.rval().setUndefined();
  if (!obj) return CheckpointFail(cx, "preserved object");
  if (uint32_t node = ReflectorNode(obj)) {
    if (node >= js->cache.size() || js->cache[node] != obj) return CheckpointFail(cx, "preserved reflector");
    js->preserved[node] = 1;
    return true;
  }
  if (CheckpointListLike(JS::GetClass(obj))) {
    std::string key;
    bool preserved;
    uint32_t node = CheckpointListEntry(obj, key, preserved);
    if (!node) return CheckpointFail(cx, "preserved list");
    js->lists[ListCacheKey(node, key)].preserved = true;
    return true;
  }
  if (JS::GetClass(obj) != &kAttrClass || !AttrElement(obj)) return CheckpointFail(cx, "preserved object");
  std::string ns, local;
  std::optional<std::string> prefix;
  if (!AttrNames(cx, obj, ns, prefix, local)) return false;
  auto it = js->lists.find(ListCacheKey(AttrElement(obj), AttrCacheKey(ns, local)));
  if (it == js->lists.end() || it->second.list != obj) return CheckpointFail(cx, "preserved Attr");
  it->second.preserved = true;
  return true;
}

// attr(element, document, ns, prefix, local, value, order): an attached Attr through the element's
// Attr cache (the attribute must be in the restored arena), or a detached one in `document`; its
// place in the order of disconnected Attrs as saved, and later ones after it.
static bool CheckpointNatives_attr(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::HandleValue element = args.get(0), document = args.get(1), ns = args.get(2), prefix = args.get(3), local = args.get(4),
                  value = args.get(5), order = args.get(6);
  if (!CheckpointNullableString(ns) || !CheckpointNullableString(prefix) || !local.isString() || !value.isString() ||
      !(order.isUndefined() || (order.isNumber() && order.toNumber() > 0 && order.toNumber() < 1e15))) {
    return CheckpointFail(cx, "Attr");
  }
  if (!element.isNull()) {
    uint32_t el = NodeOf(element);
    if (!el || mrt_dom_kind(tJs->host, el) != KIND_ELEMENT || !document.isNull()) return CheckpointFail(cx, "Attr element");
    std::string nsText, localText;
    if ((ns.isString() && !ArgUTF8(cx, ns, nsText)) || !ArgUTF8(cx, local, localText)) return false;
    int64_t i = AttrIndexByNS(el, nsText, localText);
    if (i < 0 || !AttrAt(cx, el, uint32_t(i), args.rval())) return i < 0 ? CheckpointFail(cx, "Attr attribute") : false;
  } else {
    uint32_t doc = NodeOf(document);
    if (!doc || mrt_dom_kind(tJs->host, doc) != KIND_DOCUMENT) return CheckpointFail(cx, "Attr document");
    JS::RootedValue none(cx, JS::NullValue());
    if (!NewAttrObject(cx, document, none, document, ns, prefix, local, value, args.rval())) return false;
  }
  JSObject* attr = AttrObject(args.rval());
  if (!attr) return CheckpointFail(cx, "Attr");
  if (order.isNumber()) {
    JS::SetReservedSlot(attr, ATTR_ORDER, order);
    sAttrOrder = std::max(sAttrOrder, order.toNumber());
  }
  return true;
}

// implementation(document): the document's DOMImplementation, made as Document.implementation makes it.
static bool CheckpointNatives_implementation(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t doc = NodeOf(args.get(0));
  if (!doc || mrt_dom_kind(tJs->host, doc) != KIND_DOCUMENT) return CheckpointFail(cx, "DOMImplementation document");
  JS::RootedObject docObj(cx, &args[0].toObject());
  return ImplementationOf(cx, docObj, false, args.rval()) && JS_WrapValue(cx, args.rval());
}

// The prototype argument of a maker: an object, null, or undefined for the class's default
// (CheckpointDefaultProto, with `iface` as it takes it).
static bool CheckpointProto(JSContext* cx, JS::HandleValue v, const JSClass* clasp, int iface, JS::MutableHandleObject proto) {
  if (v.isUndefined()) return CheckpointDefaultProto(cx, clasp, iface, 0, proto);
  if (!v.isObjectOrNull()) return CheckpointFail(cx, "prototype");
  proto.set(v.toObjectOrNull());
  return true;
}

// platform(class, proto): a new DOMParser, XMLSerializer, EventTarget or XPathEvaluator (stateless
// but for an EventTarget's listeners and their JS properties).
static bool CheckpointNatives_platform(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject proto(cx);
  if (!args.get(0).isString()) return CheckpointFail(cx, "platform object");
  JSLinearString* name = JS_EnsureLinearString(cx, args[0].toString());
  if (!name) return false;
  const JSClass* clasp = nullptr;
  for (const JSClass* c : {&kDOMParserClass, &kXMLSerializerClass, &kEventTargetClass, &kXPathEvaluatorClass}) {
    if (JS_LinearStringEqualsAscii(name, c->name)) clasp = c;
  }
  if (!clasp) return CheckpointFail(cx, "platform class");
  if (!CheckpointProto(cx, args.get(1), clasp, -1, &proto)) return false;
  JSObject* obj = JS_NewObjectWithGivenProto(cx, clasp, proto);
  if (!obj) return false;
  args.rval().setObject(*obj);
  return true;
}

// validity(element, proto): a ValidityState over a form control (as __mrtValidity makes one).
static bool CheckpointNatives_validity(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject proto(cx);
  uint32_t el = NodeOf(args.get(0));
  if (!el || mrt_dom_kind(tJs->host, el) != KIND_ELEMENT) return CheckpointFail(cx, "ValidityState");
  if (!CheckpointProto(cx, args.get(1), &kValidityStateClass, -1, &proto)) return false;
  JSObject* obj = JS_NewObjectWithGivenProto(cx, &kValidityStateClass, proto);
  if (!obj) return false;
  JS::SetReservedSlot(obj, 0, args[0]);
  args.rval().setObject(*obj);
  return true;
}

// event(iface, record, proto): an event of interface `iface` (a registry index) over its saved
// record (a null-prototype object), with its isTrusted accessor.
static bool CheckpointNatives_event(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject proto(cx);
  if (!args.get(0).isInt32() || args[0].toInt32() < IFACE_Event || args[0].toInt32() >= IFACE_Event + kEventCount ||
      !args.get(1).isObject() || strcmp(JS::GetClass(&args[1].toObject())->name, "Object")) {
    return CheckpointFail(cx, "event");
  }
  if (!CheckpointProto(cx, args.get(2), &kEventClass, args[0].toInt32(), &proto)) return false;
  JS::RootedObject event(cx, JS_NewObjectWithGivenProto(cx, &kEventClass, proto));
  if (!event) return false;
  JS::SetReservedSlot(event, EVENT_RECORD, args[1]);
  JS::SetReservedSlot(event, EVENT_IFACE, args[0]);
  if (!DefineIsTrusted(cx, event, proto)) return false;
  args.rval().setObject(*event);
  return true;
}

// part(kind, v0, v1, v2, proto): a DeviceAcceleration or DeviceRotationRate.
static bool CheckpointNatives_part(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject proto(cx);
  bool ok = args.get(0).isInt32() &&
            (args[0].toInt32() == IFACE_DEVICE_ACCELERATION || args[0].toInt32() == IFACE_DEVICE_ROTATION_RATE);
  for (unsigned k = 1; ok && k < 4; k++) ok = args.get(k).isNumber() || args.get(k).isNull();
  if (!ok) return CheckpointFail(cx, "device part");
  if (!CheckpointProto(cx, args.get(4), &kDevicePartClass, args[0].toInt32(), &proto)) return false;
  JS::RootedObject part(cx, JS_NewObjectWithGivenProto(cx, &kDevicePartClass, proto));
  if (!part) return false;
  JS::SetReservedSlot(part, PART_KIND, args[0]);
  for (int k = 0; k < 3; k++) JS::SetReservedSlot(part, PART_V0 + k, args[1 + k]);
  args.rval().setObject(*part);
  return true;
}

// exception(name, message, quota, requested, proto): a DOMException (quota undefined) or a
// QuotaExceededError, made as their constructors make them; the stack is the loader's.
static bool CheckpointNatives_exception(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject proto(cx);
  JS::HandleValue quota = args.get(2), requested = args.get(3);
  bool quotaError = !quota.isUndefined();
  auto doubleOrNull = [](const JS::Value& v) { return v.isNumber() || v.isNull(); };
  if (!args.get(0).isString() || !args.get(1).isString() ||
      (quotaError ? !doubleOrNull(quota) || !doubleOrNull(requested) : !requested.isUndefined())) {
    return CheckpointFail(cx, "DOMException");
  }
  if (!CheckpointProto(cx, args.get(4), nullptr, quotaError ? IFACE_QUOTA_EXCEEDED_ERROR : IFACE_DOM_EXCEPTION, &proto)) {
    return false;
  }
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx)), ifaceProto(cx), ctor(cx), obj(cx);
  if (!EnsureInterface(cx, global, quotaError ? IFACE_QUOTA_EXCEEDED_ERROR : IFACE_DOM_EXCEPTION, &ifaceProto, &ctor)) return false;
  JS::RootedString name(cx, args[0].toString()), message(cx, args[1].toString());
  if (!NewException(cx, ctor, name, message, quota, requested, &obj) || !JS_SetPrototype(cx, obj, proto)) return false;
  args.rval().setObject(*obj);
  return true;
}

// error(kind) (task a6bb2): a new error of class `kind` (Error, TypeError...) of the current realm with no saved stack, so its `stack` reads
// as empty rather than naming the loader. The loader removes the own properties it is made with and
// defines the saved ones.
static bool CheckpointNatives_error(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  static const std::pair<const char*, JSExnType> kinds[] = {
      {"Error", JSEXN_ERR}, {"InternalError", JSEXN_INTERNALERR}, {"AggregateError", JSEXN_AGGREGATEERR},
      {"EvalError", JSEXN_EVALERR}, {"RangeError", JSEXN_RANGEERR}, {"ReferenceError", JSEXN_REFERENCEERR},
      {"SyntaxError", JSEXN_SYNTAXERR}, {"TypeError", JSEXN_TYPEERR}, {"URIError", JSEXN_URIERR}};
  std::string kind;
  if (!ArgUTF8(cx, args.get(0), kind)) return CheckpointFail(cx, "error kind");
  const auto* found = std::find_if(std::begin(kinds), std::end(kinds), [&](const auto& k) { return kind == k.first; });
  if (found == std::end(kinds)) return CheckpointFail(cx, "error kind");
  JS::RootedString empty(cx, JS_GetEmptyString(cx));
  JS::Rooted<mozilla::Maybe<JS::Value>> cause(cx, mozilla::Nothing());
  JS::RootedObject stack(cx);
  return JS::CreateError(cx, found->second, stack, empty, 0, JS::ColumnNumberOneOrigin(), nullptr, empty, cause, args.rval());
}

// rejected(reason, handled) (task a6bb2): a promise of the current realm rejected with `reason`. A
// handled one is marked handled and leaves the runtime's rejection tracking; an unhandled one is
// taken as one whose unhandledrejection event the source already fired (a save waits for that
// task), so a handler added later fires rejectionhandled and no second unhandledrejection comes.
static bool CheckpointNatives_rejected(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  MrtJs* js = tJs;
  if (!js || !args.get(1).isBoolean()) return CheckpointFail(cx, "rejected promise");
  JS::RootedObject promise(cx, JS::CallOriginalPromiseReject(cx, args.get(0)));
  if (!promise) return false;
  if (args[1].toBoolean()) {
    if (!JS::SetSettledPromiseIsHandled(cx, promise)) return false;
  } else {
    // (the tracker queued it for the event: the source's event was fired)
    for (auto* list : {&js->aboutToBeNotified, &js->uncaught}) {
      for (auto& p : *list) {
        if (p && p->get() == promise) p.reset();
      }
    }
    js->pendingUnhandled.push_back(JS::GetPromiseID(promise));
  }
  args.rval().setObject(*promise);
  return true;
}

// iteratorIndex(iterator, index, done) (task ad7a0): set a new Array or String Iterator of the
// current realm to the saved position: its next index (ITERATOR_SLOT_NEXT_INDEX, reserved slot 1)
// and, for an Array Iterator that was done, no target (ITERATOR_SLOT_TARGET, slot 0, null), as the
// engine's ArrayIteratorNext leaves one. The loader made it with the bootstrap's own method over the
// saved target, so its kind is already right. Runs no page code.
static bool CheckpointNatives_iteratorIndex(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JSObject* iterator = args.get(0).isObject() ? &args[0].toObject() : nullptr;
  const char* name = iterator ? JS::GetClass(iterator)->name : "";
  const bool array = strcmp(name, "Array Iterator") == 0;
  if ((!array && strcmp(name, "String Iterator") != 0) || !args.get(1).isNumber() || !args.get(2).isBoolean()) {
    return CheckpointFail(cx, "iterator");
  }
  double index = args[1].toNumber();
  if (!(index >= 0 && index <= 9007199254740991.0 && index == std::floor(index)) || (!array && (index > INT32_MAX || args[2].toBoolean()))) {
    return CheckpointFail(cx, "iterator index");
  }
  JS::SetReservedSlot(iterator, 1, array ? JS::NumberValue(index) : JS::Int32Value(int32_t(index)));
  if (args[2].toBoolean()) JS::SetReservedSlot(iterator, 0, JS::NullValue());
  return true;
}

// listeners(target, entries, nextId): `target`'s listener list (a reflector, the window, an
// EventTarget, an AbortSignal or a plain object, with none yet), each entry [type, callback, flags, id, incumbent] in order: flags
// CAPTURE, ONCE and PASSIVE, ids rising and at most nextId, incumbent true for the page's window or the realm
// of its window (a number: 0 the page's, i + 1 frame window i; task 5da5c), false for none.
// An event handler's place (task 994bc) has flag HANDLER (PASSIVE at most), no callback and no
// incumbent, and is the only one of its type; its value is in prelude.js's table (tables.js).
static bool CheckpointNatives_listeners(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  MrtJs* js = tJs;
  args.rval().setUndefined();
  JS::RootedObject target(cx, ListenerTargetOf(args.get(0)));
  if (!target || !(ReflectorNode(target) || CheckpointRealmOfWindow(target) >= 0 || JS::GetClass(target) == &kEventTargetClass ||
                   JS::GetClass(target) == &kAbortSignalClass ||
                   !strcmp(JS::GetClass(target)->name, "Object")) ||
      !args.get(1).isObject() || !args.get(2).isNumber() || args[2].toNumber() < 1 || args[2].toNumber() > UINT32_MAX) {
    return CheckpointFail(cx, "listener target");
  }
  uint32_t nextId = uint32_t(args[2].toNumber());
  JS::RootedObject entries(cx, &args[1].toObject()), item(cx), listObj(cx);
  uint32_t length;
  if (!JS::GetArrayLength(cx, entries, &length)) return false;
  JS::RootedObject window(cx, js::ToWindowProxyIfWindow(js->global->get()));
  JSAutoRealm ar(cx, target);
  // (a target of a window of another origin is of another compartment, task 64af4)
  if (!JS_WrapObject(cx, &entries)) return false;
  if (!ListObjectOf(cx, target, true, &listObj)) return false;
  ListenerList* l = ListOf(listObj);
  if (!l->entries.empty() || !length) return CheckpointFail(cx, "listener list");
  JS::RootedValue v(cx), type(cx), callback(cx), flags(cx), id(cx), incumbent(cx);
  JS::RootedId key(cx);
  uint32_t lastId = 0;
  for (uint32_t i = 0; i < length; i++) {
    if (!JS_GetElement(cx, entries, i, &v)) return false;
    if (!v.isObject()) return CheckpointFail(cx, "listener");
    item = &v.toObject();
    if (!JS_GetElement(cx, item, 0, &type) || !JS_GetElement(cx, item, 1, &callback) || !JS_GetElement(cx, item, 2, &flags) ||
        !JS_GetElement(cx, item, 3, &id) || !JS_GetElement(cx, item, 4, &incumbent)) {
      return false;
    }
    constexpr uint32_t mask = LF_CAPTURE | LF_ONCE | LF_PASSIVE | LF_HANDLER;
    if (!type.isString() || !flags.isInt32() || (uint32_t(flags.toInt32()) & ~mask) ||
        !id.isNumber() || id.toNumber() <= lastId || id.toNumber() > nextId ||
        !(incumbent.isBoolean() || (incumbent.isInt32() && incumbent.toInt32() >= 0 &&
                                    size_t(incumbent.toInt32()) <= js->windows.size()))) {
      return CheckpointFail(cx, "listener");
    }
    // an event handler's place (task 994bc): no callback, no capture or once, no incumbent
    bool handler = flags.toInt32() & LF_HANDLER;
    // (a number is the incumbent's realm, task 5da5c; true the page's window)
    JSObject* incumbentWindow = incumbent.isInt32() ? (incumbent.toInt32() ? js::ToWindowProxyIfWindow(*js->windows[incumbent.toInt32() - 1].global)
                                                                           : window.get())
                                                    : incumbent.toBoolean() ? window.get() : nullptr;
    if (handler ? !callback.isUndefined() || (flags.toInt32() & (LF_CAPTURE | LF_ONCE)) || incumbentWindow
                : !callback.isObject()) {
      return CheckpointFail(cx, "listener");
    }
    JS::RootedString typeString(cx, type.toString());
    if (!JS_WrapValue(cx, &callback) || !JS_StringToId(cx, typeString, &key)) return false;
    l = ListOf(listObj);
    if (handler) {
      for (const ListenerEntry& other : l->entries) {
        if (other.type.get() == key && (other.flags & LF_HANDLER)) return CheckpointFail(cx, "duplicate event handler place");
      }
    } else if (FindListener(l, key, callback, flags.toInt32() & LF_CAPTURE) >= 0) {
      return CheckpointFail(cx, "duplicate listener");
    }
    ListenerEntry e;
    e.type = key;
    e.callback = callback;
    e.incumbent = incumbentWindow;
    e.signal = nullptr;
    e.flags = uint32_t(flags.toInt32());
    e.follower = 0;
    e.id = lastId = uint32_t(id.toNumber());
    l->entries.push_back(std::move(e));
  }
  l->nextId = nextId;
  AccountListenerList(l);
  return true;
}

// ---- collections and declarations (task 0f662) ----

// The arguments of a list over the arena: kind, interface, its string, whether its root's document
// was HTML, its namespace (null for none). Checked as the getter that makes such a list makes it.
struct CheckpointListArgs {
  ListKind kind;
  int iface;
  std::string a;
  bool html;
  std::optional<std::string> ns;
};
static bool CheckpointListArgsOf(JSContext* cx, const JS::CallArgs& args, unsigned at, CheckpointListArgs& out) {
  JS::HandleValue kind = args.get(at), iface = args.get(at + 1), a = args.get(at + 2), html = args.get(at + 3),
                  ns = args.get(at + 4);
  if (!kind.isInt32() || !iface.isInt32() || !a.isString() || !html.isBoolean() || !CheckpointNullableString(ns)) {
    return CheckpointFail(cx, "list");
  }
  int k = kind.toInt32();
  bool arena = k == LK_CHILD_NODES || k == LK_CHILDREN || k == LK_TAG || k == LK_TAG_NS || k == LK_CLASS || k == LK_NAME ||
               k == LK_SELECTOR || k == LK_ALL_NAMED;
  int i = iface.toInt32();
  if (!arena || (i != IFACE_NODE_LIST && i != IFACE_HTML_COLLECTION)) return CheckpointFail(cx, "list kind");
  out.kind = ListKind(k);
  out.iface = i;
  out.html = html.toBoolean();
  if (!ArgUTF8(cx, a, out.a)) return false;
  if (ns.isString()) {
    std::string s;
    if (!ArgUTF8(cx, ns, s)) return false;
    out.ns = s;
  }
  return true;
}

// The list table key the getter that makes a list over the arena with these arguments gives it
// (native_lists.h: childNodes, children, the document's collections, getElementsBy*), or nullopt
// for arguments no getter gives.
static std::optional<std::string> CheckpointListKey(const CheckpointListArgs& list) {
  auto is = [&](ListKind kind, int iface) { return list.kind == kind && list.iface == iface; };
  if (is(LK_CHILD_NODES, IFACE_NODE_LIST)) return std::string("childNodes");
  if (is(LK_CHILDREN, IFACE_HTML_COLLECTION)) return std::string("children");
  if (is(LK_TAG, IFACE_HTML_COLLECTION) && !list.ns) {
    return std::string("getElementsByTagName") + '\0' + list.a + '\0' + (list.html ? "1" : "0");
  }
  if (is(LK_TAG_NS, IFACE_HTML_COLLECTION) && list.html) {
    return std::string("getElementsByTagNameNS") + '\0' + (list.ns ? "1" + *list.ns : "0") + '\0' + list.a;
  }
  if (is(LK_CLASS, IFACE_HTML_COLLECTION) && !list.ns) return std::string("getElementsByClassName") + '\0' + list.a;
  if (is(LK_NAME, IFACE_NODE_LIST) && !list.ns) return std::string("getElementsByName") + '\0' + list.a;
  if (is(LK_SELECTOR, IFACE_HTML_COLLECTION) && !list.ns) {
    for (size_t i = 0; i < sizeof(kDocumentCollectionNames) / sizeof(kDocumentCollectionNames[0]); i++) {
      if (list.a == kDocumentCollectionSelectors[i]) return std::string(kDocumentCollectionNames[i]);
    }
  }
  return std::nullopt;
}

// The node of a reflector argument of the restored arena, or 0.
static uint32_t CheckpointNodeArg(JS::HandleValue v, int kind = -1) {
  uint32_t node = NodeOf(v);
  if (!node || mrt_dom_kind(tJs->host, node) < 0 || (kind >= 0 && mrt_dom_kind(tJs->host, node) != kind)) return 0;
  return node;
}

// keyed(node, class, key, kind, iface, a, html, ns, supported): node's list or declaration `key`
// made through the runtime's path for it, which records it in the list table: a list over the arena
// (kind, iface, a, html, ns as its getter gives them), a token list (key "tokens\0<attribute>",
// supported tokens or null), dataset, document.all, attributes or element.style. Throws unless the
// object made is of `class` and the table has it under `key`.
static bool CheckpointNatives_keyed(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t node = CheckpointNodeArg(args.get(0));
  std::string cls, key;
  if (!node || !args.get(1).isString() || !args.get(2).isString() || !ArgUTF8(cx, args[1], cls) || !ArgUTF8(cx, args[2], key)) {
    return JS_IsExceptionPending(cx) ? false : CheckpointFail(cx, "keyed list");
  }
  bool element = mrt_dom_kind(tJs->host, node) == KIND_ELEMENT;
  bool ok;
  if (key == "dataset" && cls == "DOMStringMap" && element && IsHTMLOrForeignElementNode(node)) {
    ok = DatasetFor(cx, node, args.rval());
  } else if (key == "all" && cls == "HTMLAllCollection" && mrt_dom_kind(tJs->host, node) == KIND_DOCUMENT) {
    ok = AllCollectionFor(cx, node, args.rval());
  } else if (key == "attributes" && cls == "NamedNodeMap" && element) {
    ok = AttributesFor(cx, node, args.rval());
  } else if (key == "style" && cls == "CSSStyleProperties" && element) {
    ok = InlineDeclarationFor(cx, node, args.rval());
  } else if (key.rfind(std::string("tokens") + '\0', 0) == 0 && cls == "DOMTokenList" && element) {
    std::optional<std::vector<std::string>> supported;
    if (args.get(8).isObject()) {
      JS::RootedObject list(cx, &args[8].toObject());
      uint32_t n;
      if (!JS::GetArrayLength(cx, list, &n)) return false;
      supported.emplace();
      JS::RootedValue item(cx);
      for (uint32_t i = 0; i < n; i++) {
        std::string token;
        if (!JS_GetElement(cx, list, i, &item)) return false;
        if (!item.isString()) return CheckpointFail(cx, "supported token");
        if (!ArgUTF8(cx, item, token)) return false;
        supported->push_back(token);
      }
    } else if (!args.get(8).isNull()) {
      return CheckpointFail(cx, "supported tokens");
    }
    ok = TokenListFor(cx, node, key.substr(7), std::move(supported), args.rval());
  } else {
    CheckpointListArgs list;
    if (!CheckpointListArgsOf(cx, args, 3, list)) return false;
    std::optional<std::string> expected = CheckpointListKey(list);
    // (forms and the other document collections, and getElementsByName, are the document's)
    bool documentList = list.kind == LK_SELECTOR || list.kind == LK_NAME;
    if (cls != ListClassOf(list.iface)->name || !expected || *expected != key ||
        (documentList && mrt_dom_kind(tJs->host, node) != KIND_DOCUMENT)) {
      return CheckpointFail(cx, "list key");
    }
    ok = NodeList_for(cx, node, list.kind, list.iface, key, args.rval(), list.a, list.html, list.ns);
  }
  if (!ok) return false;
  JSObject* made = args.rval().isObject() ? js::CheckedUnwrapStatic(&args.rval().toObject()) : nullptr;
  if (!made || cls != JS::GetClass(made)->name || CachedList(node, key) != made) return CheckpointFail(cx, "keyed list");
  return true;
}

// arena(root, kind, iface, a, html, ns): a new list over the arena that no table keeps (document.all's
// named items).
static bool CheckpointNatives_arena(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t root = CheckpointNodeArg(args.get(0));
  CheckpointListArgs list;
  if (!root) return CheckpointFail(cx, "list root");
  if (!CheckpointListArgsOf(cx, args, 1, list)) return false;
  return NodeList_for(cx, root, list.kind, list.iface, std::string(), args.rval(), list.a, list.html, list.ns, false);
}

// cached(node, key): node's list `key` in the table, or undefined (the check of a list a getter made).
static bool CheckpointNatives_cached(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t node = CheckpointNodeArg(args.get(0));
  std::string key;
  args.rval().setUndefined();
  if (!node || !args.get(1).isString()) return CheckpointFail(cx, "list key");
  if (!ArgUTF8(cx, args[1], key)) return false;
  if (JSObject* list = CachedList(node, key)) args.rval().setObject(*list);
  return JS_WrapValue(cx, args.rval());
}

// staticList(iface, items, proto): a static list of interface `iface` (NodeList, HTMLCollection, -1
// for one of a JS interface, whose prototype `proto` then is) over a copy of the array `items`. (A
// changed prototype is the loader's to set, on the list's target.)
static bool CheckpointNatives_staticList(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.get(0).isInt32() || !args.get(1).isObject()) return CheckpointFail(cx, "static list");
  int iface = args[0].toInt32();
  if (iface != -1 && iface != IFACE_NODE_LIST && iface != IFACE_HTML_COLLECTION) return CheckpointFail(cx, "static list interface");
  JS::RootedObject proto(cx), items(cx, &args[1].toObject()), global(cx, JS::CurrentGlobalOrNull(cx));
  bool isArray;
  if (!JS::IsArrayObject(cx, items, &isArray)) return false;
  if (!isArray) return CheckpointFail(cx, "static list members");
  if (!args.get(2).isUndefined()) {
    if (!args[2].isObject()) return CheckpointFail(cx, "static list prototype");
    proto = &args[2].toObject();
  } else if (iface < 0) {
    return CheckpointFail(cx, "static list prototype");
  }
  return StaticList(cx, global, iface, proto, items, args.rval());
}

// computed(element, pseudo): a computed declaration of the element, as getComputedStyle makes one.
static bool CheckpointNatives_computed(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!CheckpointNodeArg(args.get(0), KIND_ELEMENT) || !args.get(1).isString()) return CheckpointFail(cx, "computed style");
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedObject decl(cx, NewDeclaration(cx, global, DK_COMPUTED, args[0], args[1]));
  if (!decl) return false;
  args.rval().setObject(*decl);
  return true;
}

// attrChildNodes(attr, list): an Attr's [SameObject] childNodes, an empty static NodeList.
static bool CheckpointNatives_attrChildNodes(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* attr = AttrObject(args.get(0));
  JSObject* list = ListObject(args.get(1));
  args.rval().setUndefined();
  if (!attr || !list || ListState(list)->kind != LK_STATIC || ListState(list)->iface != IFACE_NODE_LIST) {
    return CheckpointFail(cx, "Attr childNodes");
  }
  uint32_t n;
  JS::RootedObject l(cx, list);
  if (!ListLength(cx, l, &n)) return false;
  if (n) return CheckpointFail(cx, "Attr childNodes");
  JS::SetReservedSlot(attr, ATTR_CHILD_NODES, JS::ObjectValue(*list));
  return true;
}

// sessionStorage(origin, items): the origin's sessionStorage, emptied (a driver may have given the
// new document some) and then filled with `items`, [[key, value]...] in order, within the quota.
static bool CheckpointNatives_sessionStorage(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string origin;
  args.rval().setUndefined();
  if (!args.get(0).isString() || !args.get(1).isObject()) return CheckpointFail(cx, "sessionStorage");
  if (!ArgUTF8(cx, args[0], origin)) return false;
  JS::RootedObject items(cx, &args[1].toObject()), pair(cx);
  uint32_t n;
  if (!JS::GetArrayLength(cx, items, &n)) return false;
  SessionStorageCache& cache = tJs->sessionStorage[origin];
  cache.Clear();
  JS::RootedValue v(cx), key(cx), value(cx);
  for (uint32_t i = 0; i < n; i++) {
    if (!JS_GetElement(cx, items, i, &v)) return false;
    if (!v.isObject()) return CheckpointFail(cx, "sessionStorage item");
    pair = &v.toObject();
    if (!JS_GetElement(cx, pair, 0, &key) || !JS_GetElement(cx, pair, 1, &value)) return false;
    if (!key.isString() || !value.isString()) return CheckpointFail(cx, "sessionStorage item");
    std::u16string k, val;
    if (!ArgUTF16(cx, key, k) || !ArgUTF16(cx, value, val)) return false;
    if (cache.SetItem(k, val) != SessionStorageCache::kOk) return CheckpointFail(cx, "sessionStorage item");
  }
  return true;
}

// ---- ranges, traversal, selection and XML queries (task 67c73) ----

// A whole number in [0, max] as uint32, or false.
static bool CheckpointUint(JS::HandleValue v, double max, uint32_t* out) {
  if (!v.isNumber() || !(v.toNumber() >= 0 && v.toNumber() <= max) || v.toNumber() != double(uint32_t(v.toNumber()))) return false;
  *out = uint32_t(v.toNumber());
  return true;
}
// A boundary point of a restored live range: a node ID of the restored arena (no doctype) or an
// Attr, and an offset within its length.
static bool CheckpointRangePoint(JSContext* cx, JS::HandleValue node, JS::HandleValue offset, RangeAttrs& attrs, RNode* out,
                                 uint32_t* outOffset) {
  *out = RNode();
  if (node.isInt32() && node.toInt32() > 0 && mrt_dom_kind(tJs->host, uint32_t(node.toInt32())) >= 0) {
    out->id = uint32_t(node.toInt32());
  } else if (JSObject* attr = AttrObject(node)) {
    if (!(out->attr = attrs.Tag(attr))) {
      JS_ReportOutOfMemory(cx);
      return false;
    }
  } else {
    return CheckpointFail(cx, "range boundary");
  }
  if (RType(*out) == 10 || !CheckpointUint(offset, RLength(*out), outOffset)) return CheckpointFail(cx, "range boundary");
  return true;
}

// range(start, startOffset, end, endOffset, proto): a live Range with these boundaries (a node ID or
// an Attr each), registered in the boundary table; both in one tree, the start not after the end.
static bool CheckpointNatives_range(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  RangeAttrs attrs(cx);
  RNode s, e;
  uint32_t so, eo;
  if (!CheckpointRangePoint(cx, args.get(0), args.get(1), attrs, &s, &so) || !CheckpointRangePoint(cx, args.get(2), args.get(3), attrs, &e, &eo)) {
    return false;
  }
  if (RRoot(s) != RRoot(e) || RPosition(s, so, e, eo) == 1) return CheckpointFail(cx, "range");
  JS::RootedObject proto(cx);
  if (!CheckpointProto(cx, args.get(4), &kRangeClass, -1, &proto)) return false;
  JS::RootedObject range(cx, NewLiveRange(cx, proto, attrs, s, so));
  if (!range) return false;
  WriteBounds(range, attrs, s, so, e, eo);
  args.rval().setObject(*range);
  return true;
}

// staticRange(start, startOffset, end, endOffset, proto): a StaticRange over nodes (no doctype or
// Attr, as its constructor takes), offsets as stored (a static range's are not checked).
static bool CheckpointNatives_staticRange(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t offsets[2];
  for (unsigned i : {0u, 2u}) {
    uint32_t node = CheckpointNodeArg(args.get(i));
    if (!node || NodeTypeOf(node) == 10 || !CheckpointUint(args.get(i + 1), UINT32_MAX, &offsets[i / 2])) {
      return CheckpointFail(cx, "static range");
    }
  }
  JS::RootedObject proto(cx);
  if (!CheckpointProto(cx, args.get(4), &kStaticRangeClass, -1, &proto)) return false;
  JS::RootedObject obj(cx, JS_NewObjectWithGivenProto(cx, &kStaticRangeClass, proto));
  if (!obj) return false;
  JS::SetReservedSlot(obj, SRANGE_START, args[0]);
  JS::SetReservedSlot(obj, SRANGE_START_OFFSET, JS::NumberValue(offsets[0]));
  JS::SetReservedSlot(obj, SRANGE_END, args[2]);
  JS::SetReservedSlot(obj, SRANGE_END_OFFSET, JS::NumberValue(offsets[1]));
  args.rval().setObject(*obj);
  return true;
}

// The common part of a NodeIterator or TreeWalker: a new one of `clasp` with root (a node or an
// Attr), whatToShow, filter (null or an object) and current, not active.
static JSObject* CheckpointTraversal(JSContext* cx, const JS::CallArgs& args, const JSClass* clasp, JS::HandleValue current,
                                     JS::HandleValue protoValue, RangeAttrs& attrs, RNode* root) {
  uint32_t whatToShow;
  RNode node;
  if (!ValueRNode(args.get(0), attrs, root) || !CheckpointUint(args.get(1), UINT32_MAX, &whatToShow) ||
      !args.get(2).isObjectOrNull() || !ValueRNode(current, attrs, &node)) {
    if (!JS_IsExceptionPending(cx)) CheckpointFail(cx, "traversal");
    return nullptr;
  }
  JS::RootedObject proto(cx);
  if (!CheckpointProto(cx, protoValue, clasp, -1, &proto)) return nullptr;
  JS::RootedObject obj(cx, JS_NewObjectWithGivenProto(cx, clasp, proto));
  if (!obj) return nullptr;
  JS::SetReservedSlot(obj, TRAV_ROOT, args[0]);
  JS::SetReservedSlot(obj, TRAV_WHAT_TO_SHOW, JS::NumberValue(whatToShow));
  JS::SetReservedSlot(obj, TRAV_FILTER, args[2]);
  JS::SetReservedSlot(obj, TRAV_ACTIVE, JS::FalseValue());
  JS::SetReservedSlot(obj, TRAV_CURRENT, current);
  JS::SetReservedSlot(obj, TRAV_BEFORE, JS::TrueValue());
  return obj;
}

// iterator(root, whatToShow, filter, reference, before, proto): a NodeIterator. Over a node root,
// its reference (a node ID, an inclusive descendant of the root) and pointerBeforeReference go in a
// new boundary record, which removals move; over an Attr root (reference null) the flag is a slot.
static bool CheckpointNatives_iterator(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  RangeAttrs attrs(cx);
  RNode root;
  JS::RootedObject obj(cx, CheckpointTraversal(cx, args, &kNodeIteratorClass, args.get(0), args.get(5), attrs, &root));
  if (!obj) return false;
  JS::HandleValue reference = args.get(3);
  if (!args.get(4).isBoolean()) return CheckpointFail(cx, "node iterator");
  if (root.attr) {
    if (!reference.isNull()) return CheckpointFail(cx, "node iterator reference");
    JS::SetReservedSlot(obj, TRAV_BEFORE, args[4]);
  } else {
    uint32_t ref;
    if (!CheckpointUint(reference, UINT32_MAX, &ref) || !ref || mrt_dom_kind(tJs->host, ref) < 0 ||
        !RIsInclusiveAncestor(root, RNode{ref})) {
      return CheckpointFail(cx, "node iterator reference");
    }
    JS::SetReservedSlot(obj, TRAV_RECORD,
                        JS::PrivateValue(NewLiveBoundary(LIVE_NODE_ITERATOR, ref, args[4].toBoolean() ? 1 : 0, root.id, 0)));
  }
  args.rval().setObject(*obj);
  return true;
}

// walker(root, whatToShow, filter, current, proto): a TreeWalker; current is any node or Attr.
static bool CheckpointNatives_walker(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  RangeAttrs attrs(cx);
  RNode root;
  JSObject* obj = CheckpointTraversal(cx, args, &kTreeWalkerClass, args.get(3), args.get(4), attrs, &root);
  if (!obj) return false;
  args.rval().setObject(*obj);
  return true;
}

// selection(selection, type, anchor, anchorOffset, focus, focusOffset, text, range): put the saved
// slots on the window's Selection (bridge.js's, made again by loading it). They are stored as the
// page's calls stored them (Selection's _set takes any value).
static bool CheckpointNatives_selection(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* sel = args.get(0).isObject() ? &args[0].toObject() : nullptr;
  args.rval().setUndefined();
  if (!sel || JS::GetClass(sel) != &kSelectionClass) return CheckpointFail(cx, "selection");
  static const int kSlots[] = {SEL_TYPE, SEL_ANCHOR, SEL_ANCHOR_OFFSET, SEL_FOCUS, SEL_FOCUS_OFFSET, SEL_TEXT, SEL_RANGE};
  for (unsigned i = 0; i < 7; i++) JS::SetReservedSlot(sel, kSlots[i], args.get(i + 1));
  return true;
}

// xpathExpression(source, document, namespaces, proto): an XPathExpression compiled again from its
// source, with its evaluator's document (a node ID, 0 for a constructed evaluator's) and, for one
// made with a resolver, its saved answers [[prefix, uri or null]...] instead of the resolver; the
// compile must ask exactly those, in order.
static bool CheckpointNatives_xpathExpression(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t document;
  if (!args.get(0).isString() || !CheckpointUint(args.get(1), UINT32_MAX, &document) ||
      (document && mrt_dom_kind(tJs->host, document) != KIND_DOCUMENT) || !(args.get(2).isUndefined() || args.get(2).isObject())) {
    return CheckpointFail(cx, "XPath expression");
  }
  std::u16string text;
  if (!ArgUTF16(cx, args[0], text)) return false;
  XPathReplay replay;
  if (args[2].isObject()) {
    JS::RootedObject answers(cx, &args[2].toObject()), pair(cx);
    uint32_t n;
    if (!JS::GetArrayLength(cx, answers, &n)) return false;
    JS::RootedValue v(cx), prefix(cx), uri(cx);
    for (uint32_t i = 0; i < n; i++) {
      if (!JS_GetElement(cx, answers, i, &v)) return false;
      if (!v.isObject()) return CheckpointFail(cx, "XPath namespace");
      pair = &v.toObject();
      if (!JS_GetElement(cx, pair, 0, &prefix) || !JS_GetElement(cx, pair, 1, &uri)) return false;
      if (!prefix.isString() || !CheckpointNullableString(uri)) return CheckpointFail(cx, "XPath namespace");
      auto& answer = replay.answers.emplace_back();
      if (!ArgUTF16(cx, prefix, answer.first)) return false;
      if (uri.isString()) {
        answer.second.emplace();
        if (!ArgUTF16(cx, uri, *answer.second)) return false;
      }
    }
  }
  bool caseSensitive = !document || (mrt_dom_node_flags(tJs->host, document) & 1);
  mrt_xpath::SetHost(tJs->host);
  mrt_xpath::CompileError error;
  mrt_xpath::Expression* compiled =
      mrt_xpath::Compile(text, args[2].isObject() ? XPathReplayResolve : nullptr, &replay, caseSensitive, &error);
  if (!compiled || replay.failed || replay.next != replay.answers.size()) {
    mrt_xpath::Free(compiled);
    return CheckpointFail(cx, "XPath expression source");
  }
  JS::RootedObject proto(cx);
  if (!CheckpointProto(cx, args.get(3), &kNativeXPathExpressionClass, -1, &proto)) {
    mrt_xpath::Free(compiled);
    return false;
  }
  JSObject* obj = JS_NewObjectWithGivenProto(cx, &kNativeXPathExpressionClass, proto);
  if (!obj) {
    mrt_xpath::Free(compiled);
    return false;
  }
  JS::SetReservedSlot(obj, XE_EXPRESSION, JS::PrivateValue(compiled));
  JS::SetReservedSlot(obj, XE_DOCUMENT, JS::Int32Value(int32_t(document)));
  JS::SetReservedSlot(obj, XE_SOURCE, args[0]);
  JS::SetReservedSlot(obj, XE_NAMESPACES, args[2]);
  args.rval().setObject(*obj);
  return true;
}

// A copy of an array of nodes and Attrs (an XPathResult's nodes, a sequence parameter), or null.
static JSObject* CheckpointNodeArray(JSContext* cx, JS::HandleValue v) {
  if (!v.isObject()) return nullptr;
  JS::RootedObject from(cx, &v.toObject());
  bool isArray;
  uint32_t n;
  if (!JS::IsArrayObject(cx, from, &isArray) || !isArray || !JS::GetArrayLength(cx, from, &n)) return nullptr;
  JS::RootedObject copy(cx, JS::NewArrayObject(cx, n));
  JS::RootedValue item(cx);
  for (uint32_t i = 0; copy && i < n; i++) {
    if (!JS_GetElement(cx, from, i, &item)) return nullptr;
    if (!NodeOf(item) && !AttrObject(item)) return nullptr;
    if (!JS_DefineElement(cx, copy, i, item, JSPROP_ENUMERATE)) return nullptr;
  }
  return copy;
}

// xpathResult(type, value, nodes, position, watch, proto): an XPathResult of `type` (1 to 9) with its
// value (number, string or boolean results), its nodes (the node types'), its iterator position, and
// for an iterator that observed a document a new watch record [document, context node, invalid].
static bool CheckpointNatives_xpathResult(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t type, position;
  if (!CheckpointUint(args.get(0), 9, &type) || !type || !CheckpointUint(args.get(3), INT32_MAX, &position)) {
    return CheckpointFail(cx, "XPath result");
  }
  JS::HandleValue value = args.get(1);
  bool valueOk = type == 1 ? value.isNumber() : type == 2 ? value.isString() : type == 3 ? value.isBoolean() : value.isUndefined();
  JS::RootedObject nodes(cx);
  if (type >= 4 && !(nodes = CheckpointNodeArray(cx, args.get(2)))) return JS_IsExceptionPending(cx) ? false : CheckpointFail(cx, "XPath result nodes");
  if (!valueOk || (type < 4 && !args.get(2).isUndefined())) return CheckpointFail(cx, "XPath result");
  XPathResultWatch* watch = nullptr;
  if (args.get(4).isObject()) {
    JS::RootedObject w(cx, &args[4].toObject());
    JS::RootedValue doc(cx), context(cx), invalid(cx);
    uint32_t d, c;
    if (!JS_GetElement(cx, w, 0, &doc) || !JS_GetElement(cx, w, 1, &context) || !JS_GetElement(cx, w, 2, &invalid)) return false;
    if (!IsIteratorType(int(type)) || !CheckpointUint(doc, UINT32_MAX, &d) || !CheckpointUint(context, UINT32_MAX, &c) ||
        !invalid.isBoolean() || (d && mrt_dom_kind(tJs->host, d) != KIND_DOCUMENT) || (c && mrt_dom_kind(tJs->host, c) < 0) ||
        (!d) != invalid.toBoolean()) {
      return CheckpointFail(cx, "XPath result watch");
    }
    watch = new XPathResultWatch{d, c, invalid.toBoolean(), 0};
  } else if (!args.get(4).isNull()) {
    return CheckpointFail(cx, "XPath result watch");
  }
  JS::RootedObject proto(cx);
  JSObject* obj = CheckpointProto(cx, args.get(5), &kXPathResultClass, -1, &proto)
                      ? JS_NewObjectWithGivenProto(cx, &kXPathResultClass, proto) : nullptr;
  if (!obj) {
    delete watch;
    return false;
  }
  if (watch) {
    watch->index = tJs->xpathResults.size();
    tJs->xpathResults.push_back(watch);
    JS::SetReservedSlot(obj, XR_WATCH, JS::PrivateValue(watch));
  }
  JS::SetReservedSlot(obj, XR_TYPE, JS::Int32Value(int32_t(type)));
  JS::SetReservedSlot(obj, XR_VALUE, value);
  JS::SetReservedSlot(obj, XR_NODES, nodes ? JS::ObjectValue(*nodes) : JS::UndefinedValue());
  JS::SetReservedSlot(obj, XR_POSITION, JS::Int32Value(int32_t(position)));
  args.rval().setObject(*obj);
  return true;
}

// xslt(document, root, params, proto): an XSLTProcessor with its imported stylesheet's document and
// element (null and null before importStylesheet; root null for a document stylesheet) and its
// parameters [[namespace, local name, kind, value]...]: a sequence's value an array of nodes, an
// XPathResult's the restored clone. No compiled stylesheet: the next transform compiles it.
static bool CheckpointNatives_xslt(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::HandleValue doc = args.get(0), root = args.get(1);
  uint32_t docId = doc.isNull() ? 0 : CheckpointNodeArg(doc, KIND_DOCUMENT);
  uint32_t rootId = root.isNull() ? 0 : CheckpointNodeArg(root, KIND_ELEMENT);
  if ((!doc.isNull() && !docId) || (!root.isNull() && (!rootId || !docId || mrt_dom_node_document(tJs->host, rootId) != docId)) ||
      !args.get(2).isObject()) {
    return CheckpointFail(cx, "XSLTProcessor");
  }
  JS::RootedObject proto(cx);
  if (!CheckpointProto(cx, args.get(3), &kXSLTProcessorClass, -1, &proto)) return false;
  JS::RootedObject map(cx, JS::NewMapObject(cx)), params(cx, &args[2].toObject()), entry(cx), stored(cx);
  if (!map) return false;
  uint32_t n;
  if (!JS::GetArrayLength(cx, params, &n)) return false;
  JS::RootedValue v(cx), ns(cx), local(cx), kind(cx), value(cx), key(cx);
  for (uint32_t i = 0; i < n; i++) {
    if (!JS_GetElement(cx, params, i, &v)) return false;
    if (!v.isObject()) return CheckpointFail(cx, "XSLT parameter");
    entry = &v.toObject();
    if (!JS_GetElement(cx, entry, 0, &ns) || !JS_GetElement(cx, entry, 1, &local) || !JS_GetElement(cx, entry, 2, &kind) ||
        !JS_GetElement(cx, entry, 3, &value)) {
      return false;
    }
    if (!ns.isString() || !local.isString() || !kind.isInt32()) return CheckpointFail(cx, "XSLT parameter");
    bool ok;
    switch (kind.toInt32()) {
      case XPARAM_NUMBER: ok = value.isNumber(); break;
      case XPARAM_BOOLEAN: ok = value.isBoolean(); break;
      case XPARAM_STRING: ok = value.isString(); break;
      case XPARAM_NODE: ok = IsXPathNodeValue(value); break;
      case XPARAM_SEQUENCE: {
        JSObject* copy = CheckpointNodeArray(cx, value);
        ok = copy != nullptr;
        if (ok) value.setObject(*copy);
        break;
      }
      case XPARAM_RESULT: ok = XPathResultObject(value) != nullptr; break;
      default: ok = false;
    }
    if (!ok) return JS_IsExceptionPending(cx) ? false : CheckpointFail(cx, "XSLT parameter");
    JS::RootedString nsString(cx, ns.toString()), localString(cx, local.toString());
    JS::RootedString keyString(cx, ParamKey(cx, nsString, localString));
    if (!keyString || !(stored = JS::NewArrayObject(cx, 4))) return false;
    if (!JS_DefineElement(cx, stored, 0, ns, JSPROP_ENUMERATE) || !JS_DefineElement(cx, stored, 1, local, JSPROP_ENUMERATE) ||
        !JS_DefineElement(cx, stored, 2, kind, JSPROP_ENUMERATE) || !JS_DefineElement(cx, stored, 3, value, JSPROP_ENUMERATE)) {
      return false;
    }
    key.setString(keyString);
    bool has;
    if (!JS::MapHas(cx, map, key, &has)) return false;
    if (has) return CheckpointFail(cx, "XSLT parameter");
    v.setObject(*stored);
    if (!JS::MapSet(cx, map, key, v)) return false;
  }
  JS::RootedObject obj(cx, JS_NewObjectWithGivenProto(cx, &kXSLTProcessorClass, proto));
  if (!obj) return false;
  JS::SetReservedSlot(obj, XS_DOCUMENT, doc);
  JS::SetReservedSlot(obj, XS_ROOT, root);
  JS::SetReservedSlot(obj, XS_PARAMS, JS::ObjectValue(*map));
  SetXSLTState(obj, XSLT_STATE_NONE);
  args.rval().setObject(*obj);
  return true;
}

// ---- abort graphs (task e39c6) ----

// The AbortSignal of a maker's argument (of the restored page), or null.
static JSObject* CheckpointSignalArg(JS::HandleValue v) {
  if (!v.isObject()) return nullptr;
  JSObject* obj = js::CheckedUnwrapStatic(&v.toObject());
  return obj && JS::GetClass(obj) == &kAbortSignalClass ? obj : nullptr;
}

// signal(aborted, lazy, reason, dependent, proto): a new AbortSignal, aborted with `reason` (or, when
// `lazy`, with the AbortError its reason getter makes on first read), dependent as AbortSignal.any
// made it; sources, dependents and followers come after (abortLinks, follow).
static bool CheckpointNatives_signal(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.get(0).isBoolean() || !args.get(1).isBoolean() || !args.get(3).isBoolean() ||
      (args[1].toBoolean() && (!args[0].toBoolean() || !args.get(2).isUndefined())) ||
      (!args[0].toBoolean() && !args.get(2).isUndefined())) {
    return CheckpointFail(cx, "AbortSignal");
  }
  JS::RootedObject proto(cx), signal(cx);
  if (!CheckpointProto(cx, args.get(4), &kAbortSignalClass, -1, &proto) || !NewAbortSignal(cx, proto, &signal)) return false;
  AbortSignalState* st = AbortStateOf(signal);
  st->aborted = args[0].toBoolean();
  st->dependent = args[3].toBoolean();
  JS::RootedValue reason(cx, args.get(2));
  if (!JS_WrapValue(cx, &reason)) return false;
  st->reason = reason;
  args.rval().setObject(*signal);
  return true;
}

// abortLinks(signal, sources, dependents): a dependent signal's sources, and a source's dependents
// (arrays of signals), as AbortSignal.any linked them: only a dependent signal has sources, an
// aborted one has no dependents, and each link is in both lists.
static bool CheckpointNatives_abortLinks(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JS::RootedObject signal(cx, CheckpointSignalArg(args.get(0)));
  if (!signal || !args.get(1).isObject() || !args.get(2).isObject()) return CheckpointFail(cx, "abort links");
  AbortSignalState* st = AbortStateOf(signal);
  if (!st->sources.empty() || !st->dependents.empty()) return CheckpointFail(cx, "abort links");
  for (int k = 1; k <= 2; k++) {
    JS::RootedObject array(cx, &args[k].toObject());
    uint32_t length;
    if (!JS::GetArrayLength(cx, array, &length)) return false;
    if (length && (k == 1 ? !st->dependent : st->aborted || st->dependent)) return CheckpointFail(cx, "abort links");
    JS::RootedValue v(cx);
    for (uint32_t i = 0; i < length; i++) {
      if (!JS_GetElement(cx, array, i, &v)) return false;
      JSObject* other = CheckpointSignalArg(v);
      auto& list = k == 1 ? st->sources : st->dependents;
      if (!other || other == signal || ContainsSignal(list, other)) return CheckpointFail(cx, "abort links");
      list.emplace_back(other);
    }
  }
  AccountAbortSignal(st);
  return true;
}

// controller(signal, proto): a new AbortController over `signal`, which no other controller has.
static bool CheckpointNatives_controller(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject signal(cx, CheckpointSignalArg(args.get(0))), proto(cx);
  if (!signal || AbortStateOf(signal)->dependent) return CheckpointFail(cx, "AbortController");
  if (!CheckpointProto(cx, args.get(1), &kAbortControllerClass, -1, &proto)) return false;
  JS::RootedObject self(cx, JS_NewObjectWithGivenProto(cx, &kAbortControllerClass, proto));
  if (!self) return false;
  JS::SetReservedSlot(self, 0, JS::ObjectValue(*signal));
  args.rval().setObject(*self);
  return true;
}

// follow(signal, target, id): the listener entry `id` of `target`'s list (made by listeners(), with no
// signal yet) was added with `signal`, which is not aborted: the entry keeps the signal and the signal
// a new follower that removes the entry, as addEventListener's signal option does. Called in the
// order of the signal's saved followers.
static bool CheckpointNatives_follow(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JS::RootedObject signal(cx, CheckpointSignalArg(args.get(0)));
  JS::RootedObject target(cx, ListenerTargetOf(args.get(1))), listObj(cx);
  if (!signal || AbortStateOf(signal)->aborted || !target || !args.get(2).isNumber()) return CheckpointFail(cx, "abort follower");
  double id = args[2].toNumber();
  {
    JSAutoRealm ar(cx, target);
    if (!ListObjectOf(cx, target, false, &listObj)) return false;
  }
  if (!listObj) return CheckpointFail(cx, "abort follower");
  ListenerList* l = ListOf(listObj);
  ListenerEntry* entry = nullptr;
  for (auto& e : l->entries) {
    if (e.id == id) entry = &e;
  }
  if (!entry || entry->signal || (entry->flags & LF_HANDLER)) return CheckpointFail(cx, "abort follower");
  JS::RootedObject signalInList(cx, signal);
  {
    JSAutoRealm ar(cx, listObj);
    if (!JS_WrapObject(cx, &signalInList)) return false;
  }
  JSFunction* fun = js::NewFunctionWithReserved(cx, ListenerAbortFollower, 0, 0, nullptr);
  if (!fun) return false;
  JS::RootedObject fn(cx, JS_GetFunctionObject(fun));
  js::SetFunctionNativeReserved(fn, 0, JS::ObjectValue(*listObj));
  js::SetFunctionNativeReserved(fn, 1, JS::NumberValue(uint32_t(id)));
  uint32_t follower;
  if (!AbortFollow(cx, signal, fn, &follower)) return false;
  for (auto& e : ListOf(listObj)->entries) {
    if (e.id == id) {
      e.signal = signalInList;
      e.follower = follower;
    }
  }
  return true;
}

// abortTimeout(signal): the callback of AbortSignal.timeout's timer, which aborts `signal` (not aborted)
// with a TimeoutError; the loader queues it again with the page's timers.
static bool CheckpointNatives_abortTimeout(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject signal(cx, CheckpointSignalArg(args.get(0)));
  if (!signal || AbortStateOf(signal)->aborted) return CheckpointFail(cx, "AbortSignal.timeout");
  JSFunction* fun = js::NewFunctionWithReserved(cx, AbortSignal_timeoutFired, 0, 0, nullptr);
  if (!fun) return false;
  JS::RootedObject fired(cx, JS_GetFunctionObject(fun));
  js::SetFunctionNativeReserved(fired, 0, JS::ObjectValue(*signal));
  args.rval().setObject(*fired);
  return true;
}

// ---- mutation observers (task e39c6) ----

// mutationObserver(callback, proto): a new observer over a callable `callback`, made after those made
// before it (delivery follows the order they were made in).
static bool CheckpointNatives_mutationObserver(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.get(0).isObject() || !JS::IsCallable(&args[0].toObject())) return CheckpointFail(cx, "MutationObserver");
  JS::RootedObject proto(cx);
  if (!CheckpointProto(cx, args.get(1), &kMutationObserverClass, -1, &proto)) return false;
  JS::RootedObject obj(cx, JS_NewObjectWithGivenProto(cx, &kMutationObserverClass, proto));
  if (!obj) return false;
  auto o = std::make_unique<nsDOMMutationObserver>();
  o->mReflector = obj;
  o->mCallback = &args[0].toObject();
  o->mId = ++tJs->mo.sCount;
  JS::SetReservedSlot(obj, 0, JS::PrivateValue(o.get()));
  tJs->mo.mObservers.push_back(std::move(o));
  args.rval().setObject(*obj);
  return true;
}

// observe(observer, node, childList, attributes, characterData, subtree, attributeOldValue,
// characterDataOldValue, allAttributes, filter): a registration of `observer` on node ID `node` of
// the restored arena, as observe() made it (one per node; with at least one of childList, attributes
// and characterData; an old value or a filter only with its kind; a filter only without
// allAttributes).
static bool CheckpointNatives_observe(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JSObject* obj = args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr;
  auto* o = obj && JS::GetClass(obj) == &kMutationObserverClass ? JS::GetMaybePtrFromReservedSlot<nsDOMMutationObserver>(obj, 0) : nullptr;
  uint32_t node;
  if (!o || !CheckpointUint(args.get(1), double(UINT32_MAX), &node) || !node || mrt_dom_kind(tJs->host, node) < 0 ||
      !args.get(9).isObject()) {
    return CheckpointFail(cx, "observer registration");
  }
  bool flags[7];
  for (int k = 0; k < 7; k++) {
    if (!args.get(2 + k).isBoolean()) return CheckpointFail(cx, "observer registration");
    flags[k] = args[2 + k].toBoolean();
  }
  auto [childList, attributes, characterData, subtree, attributeOldValue, characterDataOldValue, allAttributes] =
      std::tuple(flags[0], flags[1], flags[2], flags[3], flags[4], flags[5], flags[6]);
  JS::RootedObject filterArray(cx, &args[9].toObject());
  uint32_t length;
  if (!JS::GetArrayLength(cx, filterArray, &length)) return false;
  std::vector<std::string> filter;
  JS::RootedValue v(cx);
  for (uint32_t i = 0; i < length; i++) {
    std::string name;
    if (!JS_GetElement(cx, filterArray, i, &v)) return false;
    if (!v.isString() || !ArgUTF8(cx, v, name)) return CheckpointFail(cx, "observer registration");
    filter.push_back(std::move(name));
  }
  if (!(childList || attributes || characterData) || (attributeOldValue && !attributes) || (characterDataOldValue && !characterData) ||
      (allAttributes && length) || (!allAttributes && !attributes) || GetReceiverFor(o, node, false)) {
    return CheckpointFail(cx, "observer registration");
  }
  nsMutationReceiver* r = GetReceiverFor(o, node, true);
  r->mChildList = childList;
  r->mAttributes = attributes;
  r->mCharacterData = characterData;
  r->mSubtree = subtree;
  r->mAttributeOldValue = attributeOldValue;
  r->mCharacterDataOldValue = characterDataOldValue;
  r->mAttributeFilter = std::move(filter);
  r->mAllAttributes = allAttributes;
  return true;
}

// mutationRecord(type, target, added, removed, previous, next, name, namespace, oldValue, proto): a
// MutationRecord with these slots: its type, its target node, its node lists (each an array of nodes
// or a static NodeList), its siblings (nodes or null) and its strings (or null).
static bool CheckpointNatives_mutationRecord(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  auto nodeOrNull = [&](unsigned i) { return args.get(i).isNull() || (args.get(i).isObject() && NodeOf(args[i])); };
  auto list = [&](unsigned i) {
    if (!args.get(i).isObject()) return false;
    bool isArray = false;
    JS::RootedValue lv(cx, args[i]);
    return (JS::IsArrayObject(cx, lv, &isArray) && isArray) || ListObject(lv);
  };
  bool typeOk = false;
  if (args.get(0).isString()) {
    for (const char* t : {"attributes", "characterData", "childList"}) {
      bool same;
      if (!JS_StringEqualsAscii(cx, args[0].toString(), t, &same)) return false;
      typeOk = typeOk || same;
    }
  }
  if (!typeOk || !args.get(1).isObject() || !NodeOf(args[1]) || !list(2) || !list(3) || !nodeOrNull(4) || !nodeOrNull(5) ||
      !CheckpointNullableString(args.get(6)) || !CheckpointNullableString(args.get(7)) || !CheckpointNullableString(args.get(8))) {
    JS_ClearPendingException(cx);
    return CheckpointFail(cx, "MutationRecord");
  }
  JS::RootedObject proto(cx);
  if (!CheckpointProto(cx, args.get(9), &kMutationRecordClass, -1, &proto)) return false;
  JS::RootedObject obj(cx, JS_NewObjectWithGivenProto(cx, &kMutationRecordClass, proto));
  if (!obj) return false;
  const int slots[] = {MR_TYPE, MR_TARGET, MR_ADDED, MR_REMOVED, MR_PREVIOUS, MR_NEXT, MR_ATTR_NAME, MR_ATTR_NS, MR_OLD_VALUE};
  for (int k = 0; k < 9; k++) {
    JS::RootedValue v(cx, args[k]);
    if (!JS_WrapValue(cx, &v)) return false;
    JS::SetReservedSlot(obj, slots[k], v);
  }
  args.rval().setObject(*obj);
  return true;
}

// ---- custom element definitions (task e39c6) ----

// defineElement(name, constructor, adopted, attributeChanged, connected, connectedMove, disconnected,
// observedAttributes, formAssociated, disableInternals, disableShadow, then for a form-associated one
// its formAssociated, formDisabled, formReset and formStateRestore callbacks): a definition of the page
// window's registry, after those defined before it, as define() made it, without reading the
// constructor or its prototype: a valid custom element name not defined yet, a constructor no other
// definition has, callbacks that are callable or null, the observed attributes only with an
// attributeChangedCallback.
static bool CheckpointNatives_defineElement(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  CustomElementRegistryData* registry = RegistryForDoc(1);
  std::string name;
  if (!registry || !args.get(0).isString() || !ArgUTF8(cx, args[0], name) || !mrt_dom_is_custom_element_name(name.data(), name.size()) ||
      registry->mCustomDefinitions.count(name) || !args.get(1).isObject() || !JS::IsConstructor(&args[1].toObject()) ||
      !args.get(7).isObject() || !args.get(8).isBoolean() || !args.get(9).isBoolean() || !args.get(10).isBoolean()) {
    return CheckpointFail(cx, "custom element definition");
  }
  JS::RootedObject constructor(cx, &args[1].toObject());
  if (LookupCustomElementDefinition(registry, constructor)) return CheckpointFail(cx, "custom element definition");
  auto definition = std::make_unique<CustomElementDefinition>();
  definition->mType = name;
  definition->mLocalName = name;
  definition->mConstructor = constructor;
  JS::Heap<JSObject*>* callbacks[] = {&definition->mAdoptedCallback, &definition->mAttributeChangedCallback,
                                      &definition->mConnectedCallback, &definition->mConnectedMoveCallback,
                                      &definition->mDisconnectedCallback};
  for (int k = 0; k < 5; k++) {
    JS::HandleValue cb = args[2 + k];
    if (cb.isNull()) continue;
    if (!cb.isObject() || !JS::IsCallable(&cb.toObject())) return CheckpointFail(cx, "custom element callback");
    *callbacks[k] = &cb.toObject();
  }
  JS::Heap<JSObject*>* formCallbacks[] = {&definition->mFormAssociatedCallback, &definition->mFormDisabledCallback,
                                          &definition->mFormResetCallback, &definition->mFormStateRestoreCallback};
  for (int k = 0; k < 4; k++) {
    JS::HandleValue cb = args.get(11 + k);
    if (cb.isNullOrUndefined()) continue;
    if (!args[8].toBoolean() || !cb.isObject() || !JS::IsCallable(&cb.toObject())) return CheckpointFail(cx, "custom element callback");
    *formCallbacks[k] = &cb.toObject();
  }
  JS::RootedObject observed(cx, &args[7].toObject());
  uint32_t length;
  if (!JS::GetArrayLength(cx, observed, &length)) return false;
  if (length && !definition->mAttributeChangedCallback) return CheckpointFail(cx, "custom element observed attributes");
  JS::RootedValue v(cx);
  for (uint32_t i = 0; i < length; i++) {
    std::string attr;
    if (!JS_GetElement(cx, observed, i, &v)) return false;
    if (!v.isString() || !ArgUTF8(cx, v, attr)) return CheckpointFail(cx, "custom element observed attributes");
    definition->mObservedAttributes.push_back(std::move(attr));
  }
  definition->mFormAssociated = args[8].toBoolean();
  definition->mDisableInternals = args[9].toBoolean();
  definition->mDisableShadow = args[10].toBoolean();
  CustomElementDefinition* def = definition.get();
  registry->mDefinitions.push_back(std::move(definition));
  registry->mCustomDefinitions[name] = def;
  tJs->ce.mDefinitionCount++;
  return true;
}

// elementDefinition(node, index, key): the element of node ID `node` (an element of the restored arena whose
// state is custom, of the definition's name, with none yet) has the page registry's definition `index`.
// (an element that failed to upgrade has none). `key`: a custom control's state key, or undefined.
static bool CheckpointNatives_elementDefinition(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  CustomElementRegistryData* registry = RegistryForDoc(1);
  uint32_t node, index;
  if (!registry || !CheckpointUint(args.get(0), double(UINT32_MAX), &node) || !node ||
      mrt_dom_kind(tJs->host, node) != KIND_ELEMENT || !CheckpointUint(args.get(1), double(UINT32_MAX), &index) ||
      index >= registry->mDefinitions.size() || tJs->ce.mElementDefinition.count(node)) {
    return CheckpointFail(cx, "custom element");
  }
  CustomElementDefinition* def = registry->mDefinitions[index].get();
  int32_t state = mrt_dom_ce_state(tJs->host, node);
  if (state != CE_CUSTOM || LocalName(node) != def->mLocalName) return CheckpointFail(cx, "custom element");
  tJs->ce.mElementDefinition[node] = def;
  // (a custom control: its callbacks were told of the form owner and disabled state it has)
  if (mrt_dom_form_state(tJs->host, node) & FORM_CUSTOM_CONTROL) {
    tJs->ce.mControls[node] = {mrt_dom_form_owner(tJs->host, node), mrt_dom_control_disabled(tJs->host, node) != 0, ""};
    if (args.get(2).isString() && !ArgUTF8(cx, args[2], tJs->ce.mControls[node].mStateKey)) return false;
  }
  return true;
}

// keyedElement(node, key, flags): the element of node ID `node` in the page's document has the state key
// `key` (AddStateKey), with the KEYED_* bits `flags`.
static bool CheckpointNatives_keyedElement(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  uint32_t node, flags;
  std::string key;
  if (!CheckpointUint(args.get(0), double(UINT32_MAX), &node) || !node || mrt_dom_kind(tJs->host, node) != KIND_ELEMENT ||
      !args.get(1).isString() || !ArgUTF8(cx, args[1], key) || key.empty() || !CheckpointUint(args.get(2), double(KEYED_ALL), &flags) ||
      !tJs->ce.mKeyed.try_emplace(node, CustomElements::KeyedElement{1, key, flags}).second) {
    return CheckpointFail(cx, "state key");
  }
  return true;
}

// blobURL(url, bytes, type, origin, name, lastModified): a live entry of the window's in the process's
// blob: URL table (a "blob:" URL of `origin`, without a fragment; bytes an array of byte values; the last
// two a File's, undefined for a Blob).
static bool CheckpointNatives_blobURL(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  std::string url, type, origin;
  if (!args.get(0).isString() || !args.get(2).isString() || !args.get(3).isString() || !args.get(1).isObject() ||
      !ArgUTF8(cx, args[0], url) || !ArgUTF8(cx, args[2], type) || !ArgUTF8(cx, args[3], origin) || origin.empty() ||
      url.rfind("blob:" + origin + "/", 0) != 0 || url.find('#') != std::string::npos) {
    return CheckpointFail(cx, "blob URL");
  }
  JS::RootedObject array(cx, &args[1].toObject());
  uint32_t length;
  if (!JS::GetArrayLength(cx, array, &length)) return false;
  BlobURLEntry entry{{}, type, origin, ""};
  if (!args.get(4).isUndefined()) {
    if (!args[4].isString() || !args.get(5).isNumber() || !ArgUTF8(cx, args[4], entry.name)) return CheckpointFail(cx, "blob URL file");
    entry.isFile = true;
    entry.lastModified = args[5].toNumber();
  }
  entry.bytes.reserve(length);
  JS::RootedValue v(cx);
  for (uint32_t i = 0; i < length; i++) {
    if (!JS_GetElement(cx, array, i, &v)) return false;
    if (!v.isInt32() || v.toInt32() < 0 || v.toInt32() > 255) return CheckpointFail(cx, "blob URL bytes");
    entry.bytes.push_back(uint8_t(v.toInt32()));
  }
  std::lock_guard<std::mutex> lock(sBlobURLMutex);
  sBlobURLs[url] = std::move(entry);
  return true;
}

// fetchInfos(fn, list) (task 5d91cf8c): what the import() calls of the restored functions use. `fn` is
// any function of the program restore.js made them in; each item is [first line, last line, base URL,
// withCredentials], the lines of the program that hold functions of one saved script.
static bool CheckpointNatives_fetchInfos(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject object(cx, args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr);
  JS::RootedObject list(cx, args.get(1).isObject() ? &args[1].toObject() : nullptr);
  bool isArray = false;
  uint32_t length = 0;
  if (!object || !JS_ObjectIsFunction(object) || !list || !JS::IsArrayObject(cx, list, &isArray) || !isArray ||
      !JS::GetArrayLength(cx, list, &length)) {
    return CheckpointFail(cx, "fetch infos");
  }
  RefPtr<ScriptFetchInfo> program = new ScriptFetchInfo();
  JS::RootedValue item(cx), first(cx), last(cx), base(cx), credentials(cx);
  JS::RootedObject entry(cx);
  for (uint32_t i = 0; i < length; i++) {
    if (!JS_GetElement(cx, list, i, &item) || !item.isObject()) return CheckpointFail(cx, "fetch info");
    entry = &item.toObject();
    std::string baseURL;
    if (!JS_GetElement(cx, entry, 0, &first) || !first.isInt32() || !JS_GetElement(cx, entry, 1, &last) || !last.isInt32() ||
        !JS_GetElement(cx, entry, 2, &base) || !base.isString() || !ArgUTF8(cx, base, baseURL) ||
        !JS_GetElement(cx, entry, 3, &credentials) || !credentials.isBoolean()) {
      return CheckpointFail(cx, "fetch info");
    }
    program->mRestored.push_back({uint32_t(first.toInt32()), uint32_t(last.toInt32()),
                                  new ScriptFetchInfo(std::move(baseURL), credentials.toBoolean())});
  }
  JSAutoRealm ar(cx, object);
  JS::RootedFunction fun(cx, JS_GetObjectFunction(object));
  JSScript* script = JS_GetFunctionScript(cx, fun);
  const char* name = script ? JS_GetScriptFilename(script) : nullptr;
  if (!name) return CheckpointFail(cx, "fetch infos");
  program->mProgramName = name;
  JS::SetScriptPrivate(script, JS::PrivateValue(program.get()));
  args.rval().setUndefined();
  return true;
}

// loadModules(list) (task 1db3e): the saved module scripts made again, as restore.js wrote them, in
// the order the writer numbered them. Each item is [inline, url, base, kind, text, value, withCredentials]: kind
// "javascript" (`text`, the generated module of the saved one, compiled with `url` as its name and
// `base` as the URL its imports resolve against, fetched with credentials if `withCredentials`), "json" (a JSON module whose default export is
// `value`, the restored object) or "failed" (a fetch that failed,
// which older images hold; it is left out, as the map keeps none). The
// modules go into the module map under their URLs (inline ones into the inline list), then each
// JavaScript module is loaded, linked and evaluated with fetching off: every import must be one of
// these, and their generated bodies only hand the loader what they made. Returns each module's
// namespace (null for a failed fetch). Throws when any of it fails, so the restore is rejected.
static bool CheckpointNatives_loadModules(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  ModuleLoader& loader = tJs->modules;
  bool isArray = false;
  uint32_t length = 0;
  JS::RootedObject list(cx, args.get(0).isObject() ? &args[0].toObject() : nullptr);
  if (!list || !JS::IsArrayObject(cx, list, &isArray) || !isArray || !JS::GetArrayLength(cx, list, &length)) {
    return CheckpointFail(cx, "module list");
  }
  // (a fresh page has run no module script)
  if (!loader.mFetchedModules.empty() || !loader.mInline.empty()) return CheckpointFail(cx, "module map");
  std::vector<ModuleScript*> made(length, nullptr);
  std::vector<std::string> urls(length);
  for (uint32_t i = 0; i < length; i++) {
    JS::RootedValue item(cx), field(cx);
    JS::RootedObject entry(cx);
    if (!JS_GetElement(cx, list, i, &item) || !item.isObject()) return CheckpointFail(cx, "module");
    entry = &item.toObject();
    std::string url, base, kind;
    bool isInline = false;
    if (!JS_GetElement(cx, entry, 0, &field) || !field.isBoolean()) return CheckpointFail(cx, "module");
    isInline = field.toBoolean();
    if (!JS_GetElement(cx, entry, 1, &field) || !ArgUTF8(cx, field, url) || !JS_GetElement(cx, entry, 2, &field) ||
        !ArgUTF8(cx, field, base) || !JS_GetElement(cx, entry, 3, &field) || !ArgUTF8(cx, field, kind)) {
      return CheckpointFail(cx, "module");
    }
    JS::ModuleType type = kind == "json" ? JS::ModuleType::JSON : JS::ModuleType::JavaScript;
    std::unique_ptr<ModuleScript> ms;
    if (kind == "javascript") {
      if (!JS_GetElement(cx, entry, 4, &field) || !field.isString()) return CheckpointFail(cx, "module text");
      JS::RootedString text(cx, field.toString());
      if (!JS_GetElement(cx, entry, 6, &field) || !field.isBoolean()) return CheckpointFail(cx, "module credentials");
      if (!CreateModuleScript(cx, ms, text, base, url, type, field.toBoolean()) || ms->HasParseError()) {
        return CheckpointFail(cx, "module text");
      }
      // (a restored page can be saved again: its made modules' texts are their sources)
      ms->mSource = text;
    } else if (kind == "json") {
      if (isInline || !JS_GetElement(cx, entry, 5, &field)) return CheckpointFail(cx, "JSON module");
      JS::RootedObject record(cx, JS::CreateDefaultExportSyntheticModule(cx, field));
      if (!record) return false;
      ms = std::make_unique<ModuleScript>();
      ms->mFetchInfo->mBaseURL = base;
      ms->mModuleRecord = record;
    } else if (kind != "failed" || isInline) {
      return CheckpointFail(cx, "module kind");
    }
    made[i] = ms.get();
    urls[i] = url;
    if (isInline) {
      loader.mInline.push_back(std::move(ms));
      continue;
    }
    if (!made[i]) continue;
    std::string key = ModuleMapKey(cx, url, type);
    if (loader.mFetchedModules.count(key)) return CheckpointFail(cx, "module key");
    loader.mFetchedModules.emplace(key, std::move(ms));
  }
  // Load, link and evaluate each, as __mrtModuleScript does a top-level module, with no fetch.
  loader.mRestoring = true;
  loader.mRestoreFetched = false;
  bool ok = true;
  for (uint32_t i = 0; ok && i < length; i++) {
    ModuleScript* ms = made[i];
    if (!ms) continue;
    JS::RootedObject record(cx, ms->mModuleRecord);
    if (JS::IsCyclicModule(record)) {
      ModuleLoadRequest request{ModuleLoadRequest::Kind::TopLevel, urls[i]};
      request.mModuleScript = ms;
      StartFetchingModuleDependencies(cx, &request);
      ok = !request.mErrored && request.mModuleScript && !ms->HasErrorToRethrow();
    }
    JS::RootedValue rval(cx);
    ok = ok && JS::ModuleLink(cx, record) && JS::ModuleEvaluate(cx, record, &rval);
    JS::RootedObject promise(cx, ok && rval.isObject() ? &rval.toObject() : nullptr);
    ok = ok && (!promise || JS::GetPromiseState(promise) == JS::PromiseState::Fulfilled);
  }
  loader.mRestoring = false;
  if (!ok || loader.mRestoreFetched) {
    JS_ClearPendingException(cx);
    return CheckpointFail(cx, loader.mRestoreFetched ? "module import outside the image" : "module evaluation");
  }
  JS::RootedValueVector namespaces(cx);
  for (uint32_t i = 0; i < length; i++) {
    JS::RootedValue ns(cx, JS::NullValue());
    if (made[i]) {
      JS::RootedObject record(cx, made[i]->mModuleRecord);
      JSObject* object = JS::GetModuleNamespace(cx, record);
      if (!object) return false;
      ns.setObject(*object);
    }
    if (!namespaces.append(ns)) return false;
  }
  JSObject* array = JS::NewArrayObject(cx, namespaces);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}

// (task 6284c) The record checkpointNatives.fill is defining: its cell, the loader's cells, restore.js's
// `value`, and for a shaped object its shape's names.
struct CheckpointFill {
  JS::HandleObject cell;
  JS::HandleObject cells;
  JS::HandleValue value;
  // a shaped object's names as property keys (rooted by MrtJs::fillIds); unused for an array's
  // elements
  JS::GCVector<jsid, 8, js::SystemAllocPolicy>& ids;
  bool data;
};

// fill(id, cell, cells, value, names): define record `id`'s values on `cell` straight from the
// validated graph the Rust loader holds (a binary image's, task 6284c), without a list of them in
// JS: a shaped object's values under its shape's `names`, or with `names` null an array's elements,
// each a writable, enumerable, configurable data property, as restore.js's defineData does.
static bool CheckpointNatives_fill(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  MrtJs* js = tJs;
  if (!args.get(0).isInt32() || args[0].toInt32() < 0 || !args.get(1).isObject() || !args.get(2).isObject() ||
      !args.get(3).isObject() || !JS::IsCallable(&args[3].toObject()) || !(args.get(4).isNull() || args.get(4).isObject()) ||
      js->checkpointFill) {
    return CheckpointFail(cx, "fill");
  }
  JS::RootedObject cell(cx, &args[1].toObject()), cells(cx, &args[2].toObject());
  JS::RootedObject names(cx, args[4].isObject() ? &args[4].toObject() : nullptr);
  // (the names' keys once per shape, kept while the next records are of the same shape: the loader
  // made the names atoms)
  if (!js->fillIds) {
    js->fillNames = std::make_unique<JS::PersistentRootedObject>(cx);
    js->fillIds = std::make_unique<JS::PersistentRooted<JS::GCVector<jsid, 8, js::SystemAllocPolicy>>>(cx);
  }
  auto& ids = js->fillIds->get();
  if (names && names != js->fillNames->get()) {
    js->fillNames->set(nullptr);
    ids.clear();
    uint32_t count = 0;
    bool isArray = false;
    if (!JS::IsArrayObject(cx, names, &isArray) || !isArray || !JS::GetArrayLength(cx, names, &count) || !ids.reserve(count)) {
      return CheckpointFail(cx, "fill names");
    }
    JS::RootedValue name(cx);
    JS::RootedId id(cx);
    JS::RootedString key(cx);
    for (uint32_t i = 0; i < count; i++) {
      if (!JS_GetElement(cx, names, i, &name)) return false;
      if (!name.isString()) return CheckpointFail(cx, "fill name");
      key = name.toString();
      if (!JS_StringToId(cx, key, &id)) return false;
      ids.infallibleAppend(id);
    }
    js->fillNames->set(names);
  }
  CheckpointFill fill{cell, cells, args[3], ids, bool(names)};
  js->checkpointFill = &fill;
  int ok = mrt_checkpoint_fill(js, uint32_t(args[0].toInt32()), names ? 1 : 0);
  js->checkpointFill = nullptr;
  if (!ok) return JS_IsExceptionPending(cx) ? false : CheckpointFail(cx, "fill record");
  args.rval().setUndefined();
  return true;
}

// Define value `index` of the record being filled: of `kind` (MRT_GRAPH_*) as the builder makes it,
// a record's cell (MRT_GRAPH_REF), or the tagged value on top of the builder's stack, decoded by
// restore.js's `value` (MRT_GRAPH_TAGGED). 0 on failure, with the exception pending.
int mrt_js_fill_put(MrtJs* js, uint32_t index, int kind, double number, const char* text, size_t len) {
  JSContext* cx = js->cx;
  CheckpointFill* fill = js->checkpointFill;
  if (!fill) return 0;
  JS::RootedValue v(cx);
  if (kind == MRT_GRAPH_REF) {
    if (!(number >= 0 && number < 4294967295.0) || !JS_GetElement(cx, fill->cells, uint32_t(number), &v)) return 0;
  } else if (kind == MRT_GRAPH_TAGGED) {
    auto* stack = GraphStack(js);
    if (js->graphFailed || stack->empty()) {
      js->graphFailed = false;
      stack->clear();
      return CheckpointFail(cx, "fill value"), 0;
    }
    JS::RootedValue tagged(cx, stack->popCopy());
    if (!JS::Call(cx, JS::UndefinedHandleValue, fill->value, JS::HandleValueArray(tagged), &v)) return 0;
  } else if (!GraphValue(cx, kind, number, text, len, &v)) {
    return 0;
  }
  if (!fill->data) return JS_DefineElement(cx, fill->cell, index, v, JSPROP_ENUMERATE) ? 1 : 0;
  if (index >= fill->ids.length()) return CheckpointFail(cx, "fill name"), 0;
  JS::RootedId id(cx, fill->ids[index]);
  return JS_DefinePropertyById(cx, fill->cell, id, v, JSPROP_ENUMERATE) ? 1 : 0;
}

static const JSFunctionSpec kCheckpointNatives[] = {
    JS_FN("node", CheckpointNatives_node, 2, 0),
    JS_FN("legacyTarget", CheckpointNatives_legacyTarget, 1, 0),
    JS_FN("fill", CheckpointNatives_fill, 5, 0),
    JS_FN("preserve", CheckpointNatives_preserve, 1, 0),
    JS_FN("attr", CheckpointNatives_attr, 7, 0),
    JS_FN("implementation", CheckpointNatives_implementation, 1, 0),
    JS_FN("platform", CheckpointNatives_platform, 2, 0),
    JS_FN("validity", CheckpointNatives_validity, 2, 0),
    JS_FN("event", CheckpointNatives_event, 3, 0),
    JS_FN("part", CheckpointNatives_part, 5, 0),
    JS_FN("exception", CheckpointNatives_exception, 5, 0),
    JS_FN("listeners", CheckpointNatives_listeners, 3, 0),
    JS_FN("keyed", CheckpointNatives_keyed, 9, 0),
    JS_FN("arena", CheckpointNatives_arena, 6, 0),
    JS_FN("cached", CheckpointNatives_cached, 2, 0),
    JS_FN("staticList", CheckpointNatives_staticList, 3, 0),
    JS_FN("computed", CheckpointNatives_computed, 2, 0),
    JS_FN("attrChildNodes", CheckpointNatives_attrChildNodes, 2, 0),
    JS_FN("sessionStorage", CheckpointNatives_sessionStorage, 2, 0),
    JS_FN("range", CheckpointNatives_range, 5, 0),
    JS_FN("staticRange", CheckpointNatives_staticRange, 5, 0),
    JS_FN("iterator", CheckpointNatives_iterator, 6, 0),
    JS_FN("walker", CheckpointNatives_walker, 5, 0),
    JS_FN("selection", CheckpointNatives_selection, 8, 0),
    JS_FN("xpathExpression", CheckpointNatives_xpathExpression, 4, 0),
    JS_FN("xpathResult", CheckpointNatives_xpathResult, 6, 0),
    JS_FN("loadModules", CheckpointNatives_loadModules, 1, 0),
    JS_FN("fetchInfos", CheckpointNatives_fetchInfos, 2, 0),
    JS_FN("xslt", CheckpointNatives_xslt, 4, 0),
    JS_FN("signal", CheckpointNatives_signal, 5, 0),
    JS_FN("abortLinks", CheckpointNatives_abortLinks, 3, 0),
    JS_FN("controller", CheckpointNatives_controller, 2, 0),
    JS_FN("follow", CheckpointNatives_follow, 3, 0),
    JS_FN("abortTimeout", CheckpointNatives_abortTimeout, 1, 0),
    JS_FN("mutationObserver", CheckpointNatives_mutationObserver, 2, 0),
    JS_FN("observe", CheckpointNatives_observe, 10, 0),
    JS_FN("mutationRecord", CheckpointNatives_mutationRecord, 10, 0),
    JS_FN("defineElement", CheckpointNatives_defineElement, 11, 0),
    JS_FN("elementDefinition", CheckpointNatives_elementDefinition, 3, 0),
    JS_FN("keyedElement", CheckpointNatives_keyedElement, 3, 0),
    JS_FN("blobURL", CheckpointNatives_blobURL, 4, 0),
    JS_FN("error", CheckpointNatives_error, 1, 0),
    JS_FN("rejected", CheckpointNatives_rejected, 2, 0),
    JS_FN("iteratorIndex", CheckpointNatives_iteratorIndex, 3, 0),
    // compileHandler(element, scope, name, argNames, body, url): a compiled event handler content
    // attribute (task 994bc), made as prelude.js's compileEventHandler makes it
    JS_FN("compileHandler", Global_mrtCompileEventHandler, 6, 0),
    JS_FS_END};

// ---- the loader's interface names, and a test aid ----

// makeInterface(name) in the debugger global: make registry interface `name` on the page's window as
// __mrt.nativeInterface made it on the source page (RealmBindings' interfaces named by script: on a
// page without the bridge, the resolve hook does not make them). The checkpoint loader calls it for
// the names the image lists, after the page's baseline and before it checks their hashes; a name
// that is no registry interface is left to that check. Runs no page code.
static bool DebuggerGlobal_makeInterface(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  MrtJs* js = tJs;
  args.rval().setUndefined();
  if (!args.get(0).isString() || !js) return CheckpointFail(cx, "interface name");
  JS::RootedString name(cx, args[0].toString());
  JSAutoRealm realm(cx, *js->global);
  JSLinearString* linear = JS_EnsureLinearString(cx, name);
  if (!linear) return false;
  int i = NativeInterfaceIndex(linear, EXPOSED_WINDOW | EXPOSED_WORKER | EXPOSED_BY_SCRIPT);
  if (i < 0) return true;
  bool defined;
  JS::RootedObject ctor(cx);
  return DefineNativeInterfaceName(cx, *js->global, i, &defined) && EnsureInterfaceObject(cx, *js->global, i, &ctor);
}

// checkpointFixtureMember(interface, name): a test aid. The functions of a node member as bridge.js
// would put them on its prototype, not put there, so a page without the bridge can make the native
// objects only bridge-loaded pages reach (an Attr) without changing a built-in.
static bool CheckpointFixture_member(JSContext* cx, unsigned argc, JS::Value* vp) {
  return NodeMemberFunctions(cx, JS::CallArgsFromVp(argc, vp), false);
}
int mrt_js_checkpoint_fixture_members(MrtJs* js) {
  JSContext* cx = js->cx;
  JSAutoRealm realm(cx, *js->global);
  if (!JS_DefineFunction(cx, *js->global, "checkpointFixtureMember", CheckpointFixture_member, 2, JSPROP_ENUMERATE)) {
    JS_ClearPendingException(cx);
    return 0;
  }
  return 1;
}
