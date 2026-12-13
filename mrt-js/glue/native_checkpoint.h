// The persistent checkpoint's native records (src/checkpoint, tasks 4d3d8 and 0f662). Included once, by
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

// The listener list of `target` (a page object) as `out.listeners`: {nextId, entries: [[type,
// callback, flags, id, incumbent, signal]]}, incumbent "window" (the page's), "none" or "other".
// Also `out.listenersKey`, the symbol the list is kept under. Nothing when it has no list.
static bool CheckpointListeners(JSContext* cx, JS::HandleObject target, JS::HandleObject out) {
  MrtJs* js = tJs;
  JS::RootedObject listObj(cx);
  {
    JSAutoRealm ar(cx, target);
    if (!ListObjectOf(cx, target, false, &listObj)) return false;
  }
  if (!listObj) return true;
  const ListenerList* l = ListOf(listObj);
  JS::RootedObject entries(cx, JS::NewArrayObject(cx, 0));
  if (!entries) return false;
  JS::RootedObject window(cx, js::ToWindowProxyIfWindow(js->global->get()));
  JS::RootedValue v(cx);
  uint32_t n = 0;
  (void)js;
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
    const char* incumbent = !e.incumbent ? "none" : e.incumbent.get() == window ? "window" : "other";
    JS::RootedString s(cx, JS_NewStringCopyZ(cx, incumbent));
    if (!s) return false;
    item[4].setString(s);
    item[5].setBoolean(e.signal || e.follower);
    JS::RootedObject pair(cx, JS::NewArrayObject(cx, item));
    if (!pair) return false;
    v.setObject(*pair);
    if (!JS_SetElement(cx, entries, n++, v)) return false;
  }
  JS::RootedObject desc(cx, JS_NewPlainObject(cx));
  if (!desc || !CheckpointPutInt(cx, desc, "nextId", l->nextId)) return false;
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
// "computed": a computed declaration, "rule" and "unkeyed-query": refused by the writer); node, key,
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
    if (kind != DK_RULE && !CheckpointPut(cx, out, "owner", (v = js::GetProxyReservedSlot(obj, DS_OWNER)))) return false;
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
    iface = clasp == &kAttrClass                ? IFACE_ATTR
            : clasp == &kDOMImplementationClass ? IFACE_DOM_IMPLEMENTATION
            : clasp == &kDOMParserClass         ? IFACE_DOM_PARSER
            : clasp == &kXMLSerializerClass     ? IFACE_XML_SERIALIZER
            : clasp == &kValidityStateClass     ? IFACE_VALIDITY_STATE
                                                : -1;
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
// Reads only; runs no page code.
static bool DebuggerGlobal_nativeState(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  MrtJs* js = tJs;
  JS::RootedObject obj(cx, CheckpointPageObject(args.get(0)));
  args.rval().setNull();
  if (!obj || !js || js->worker || JS::GetCompartment(obj) != JS::GetCompartment(*js->global)) return true;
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
  if (obj == js->global->get()) {
    if (!CheckpointPutString(cx, out, "kind", "window") || !CheckpointListeners(cx, obj, out)) return false;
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
  } else if (clasp == &kDOMParserClass || clasp == &kXMLSerializerClass || clasp == &kEventTargetClass) {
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
  if (obj != js->global->get() && clasp != &kListenerListClass) {
    JS::RootedObject proto(cx);
    if (!CheckpointDefaultProto(cx, clasp, defaultIface, ReflectorNode(obj), &proto)) return false;
    v.setObject(*proto);
    if (!CheckpointPut(cx, out, "defaultProto", v)) return false;
  }
  result.set(out);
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

// platform(class, proto): a new DOMParser, XMLSerializer or EventTarget (stateless but for their
// listeners and JS properties).
static bool CheckpointNatives_platform(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject proto(cx);
  if (!args.get(0).isString()) return CheckpointFail(cx, "platform object");
  JSLinearString* name = JS_EnsureLinearString(cx, args[0].toString());
  if (!name) return false;
  const JSClass* clasp = nullptr;
  for (const JSClass* c : {&kDOMParserClass, &kXMLSerializerClass, &kEventTargetClass}) {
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

// listeners(target, entries, nextId): `target`'s listener list (a reflector, the window, an
// EventTarget or a plain object, with none yet), each entry [type, callback, flags, id, incumbent] in order: flags
// CAPTURE, ONCE and PASSIVE, ids rising and at most nextId, incumbent true for the page's window.
// An event handler's place (task 994bc) has flag HANDLER (PASSIVE at most), no callback and no
// incumbent, and is the only one of its type; its value is in prelude.js's table (tables.js).
static bool CheckpointNatives_listeners(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  MrtJs* js = tJs;
  args.rval().setUndefined();
  JS::RootedObject target(cx, ListenerTargetOf(args.get(0)));
  if (!target || !(ReflectorNode(target) || target == js->global->get() || JS::GetClass(target) == &kEventTargetClass ||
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
        !id.isNumber() || id.toNumber() <= lastId || id.toNumber() > nextId || !incumbent.isBoolean()) {
      return CheckpointFail(cx, "listener");
    }
    // an event handler's place (task 994bc): no callback, no capture or once, no incumbent
    bool handler = flags.toInt32() & LF_HANDLER;
    if (handler ? !callback.isUndefined() || (flags.toInt32() & (LF_CAPTURE | LF_ONCE)) || incumbent.toBoolean()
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
    e.incumbent = incumbent.toBoolean() ? window.get() : nullptr;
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
  if (key == "dataset" && cls == "DOMStringMap" && element && IsHTMLElementNode(node)) {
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

static const JSFunctionSpec kCheckpointNatives[] = {
    JS_FN("node", CheckpointNatives_node, 2, 0),
    JS_FN("legacyTarget", CheckpointNatives_legacyTarget, 1, 0),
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
  if (!args.get(0).isString() || !js || js->worker) return CheckpointFail(cx, "interface name");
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
