// Attr, NamedNodeMap and Element's attribute-node members in C++ (A27 native bindings stage 5, task
// e9dce, checkpoint 5e; NATIVE-DOM-BINDINGS.md "Stage 5"). Included once, by native_nodes.h, after
// native_lists.h; not a header of its own.
//
// An Attr (DOM #interface-attr) is the object an element's attribute map keeps for an attribute, the
// same object while the attribute is there (`attributes[i]`, getAttributeNode): found again through
// the list table (MrtJs::lists) by its element and its namespace and local name, weak until the page
// puts state on it. As Gecko's Attr it wraps the element's attribute, not a node of the arena (the
// class and slots are in native_nodes.h): while attached its value is the attribute's; when the
// attribute is removed by any path (RemoveAttr, RemoveAttrNS: DetachAttrNode) or replaced by
// setAttributeNode it keeps its last value and has its element's document as its own. Its Node members
// (a leaf without a parent) are its prototype's own, Attr.prototype under Node.prototype.
//
// NamedNodeMap (Gecko's nsDOMAttributeMap): one per element, a legacy platform object over the
// element's attributes, its indices the Attrs in order and its names (getNamedItem's, unenumerable,
// hidden by the prototype chain) on an HTML element only those without ASCII capitals.

static uint32_t AttrElement(JSObject* attr) {
  JS::RootedValue v(tJs->cx, JS::GetReservedSlot(attr, ATTR_ELEMENT));
  return NodeOf(v);
}
// the namespace ("" for none), prefix and local name of an Attr, as the arena keeps them
static bool AttrNames(JSContext* cx, JSObject* attr, std::string& ns, std::optional<std::string>& prefix, std::string& local) {
  JS::RootedValue v(cx, JS::GetReservedSlot(attr, ATTR_NS));
  ns.clear();
  if (!v.isNull() && !ArgUTF8(cx, v, ns)) return false;
  v = JS::GetReservedSlot(attr, ATTR_PREFIX);
  prefix.reset();
  if (!v.isNull()) {
    prefix.emplace();
    if (!ArgUTF8(cx, v, *prefix)) return false;
  }
  v = JS::GetReservedSlot(attr, ATTR_LOCAL);
  return ArgUTF8(cx, v, local);
}
static std::string AttrCacheKey(const std::string& ns, const std::string& local) {
  return std::string("attr") + '\0' + ns + '\0' + local;
}

// An expando preserves an attached Attr's entry (as an expando preserves a reflector)
static bool Attr_addProperty(JSContext* cx, JS::HandleObject obj, JS::HandleId id, JS::HandleValue v) {
  if (!tJs) return true;
  uint32_t el = AttrElement(obj);
  if (!el) return true;
  std::string ns, local;
  std::optional<std::string> prefix;
  if (!AttrNames(cx, obj, ns, prefix, local)) return false;
  auto it = tJs->lists.find(ListCacheKey(el, AttrCacheKey(ns, local)));
  if (it != tJs->lists.end() && it->second.list.unbarrieredGet() == obj) it->second.preserved = true;
  return true;
}

// The value an Attr has: its element's attribute while it has one (Attr::GetValue), else its own
static bool AttrValueOf(JSContext* cx, JS::HandleObject attr, JS::MutableHandleValue rval) {
  if (uint32_t el = AttrElement(attr)) {
    std::string ns, local;
    std::optional<std::string> prefix;
    if (!AttrNames(cx, attr, ns, prefix, local)) return false;
    const char* s;
    size_t len;
    if (mrt_dom_get_attr_ns(tJs->host, el, ns.data(), ns.size(), local.data(), local.size(), &s, &len)) {
      return NewString(cx, s, len, rval);
    }
  }
  rval.set(JS::GetReservedSlot(attr, ATTR_VALUE));
  return JS_WrapValue(cx, rval);
}
// An Attr's node document: its element's while attached, else the one it keeps
static bool AttrDocumentOf(JSContext* cx, JS::HandleObject attr, JS::MutableHandleValue rval) {
  if (uint32_t el = AttrElement(attr)) return Wrap(cx, mrt_dom_node_document(tJs->host, el), rval) && JS_WrapValue(cx, rval);
  rval.set(JS::GetReservedSlot(attr, ATTR_DOCUMENT));
  return JS_WrapValue(cx, rval);
}

// A new Attr made in the window of `realmNode` (a reflector: its element or document; Gecko wraps a
// node in its own global), attached to `element` (a reflector) or detached in `document`
static bool NewAttrObject(JSContext* cx, JS::HandleValue realmNode, JS::HandleValue element, JS::HandleValue document,
                          JS::HandleValue ns, JS::HandleValue prefix, JS::HandleValue local, JS::HandleValue value,
                          JS::MutableHandleValue rval) {
  JSObject* rn = realmNode.isObject() ? js::CheckedUnwrapStatic(&realmNode.toObject()) : nullptr;
  JS::RootedObject global(cx, rn ? JS::GetNonCCWObjectGlobal(rn) : JS::CurrentGlobalOrNull(cx));
  JS::RootedObject attr(cx);
  {
    JSAutoRealm ar(cx, global);
    JS::RootedObject proto(cx), ctor(cx);
    if (!EnsureInterface(cx, global, IFACE_ATTR, &proto, &ctor)) return false;
    attr = JS_NewObjectWithGivenProto(cx, &kAttrClass, proto);
    if (!attr) return false;
    JS::RootedValue v(cx);
    const std::pair<int, JS::HandleValue> slots[] = {{ATTR_ELEMENT, element}, {ATTR_DOCUMENT, document}, {ATTR_NS, ns},
                                                      {ATTR_PREFIX, prefix}, {ATTR_LOCAL, local}, {ATTR_VALUE, value}};
    for (const auto& [slot, val] : slots) {
      v = val;
      if (!JS_WrapValue(cx, &v)) return false;
      JS::SetReservedSlot(attr, slot, v);
    }
  }
  rval.setObject(*attr);
  return JS_WrapValue(cx, rval);
}
static bool StringOrNull(JSContext* cx, const std::optional<std::string>& s, JS::MutableHandleValue v) {
  if (!s) {
    v.setNull();
    return true;
  }
  return NewString(cx, s->data(), s->size(), v);
}

// The Attr of element `el`'s attribute at index `i` (the one kept for it, or a new one)
static bool AttrAt(JSContext* cx, uint32_t el, uint32_t i, JS::MutableHandleValue rval) {
  std::optional<std::string> nsPart = AttrPart(el, i, 0), prefix = AttrPart(el, i, 1), local = AttrPart(el, i, 2);
  if (!local) {
    rval.setNull();
    return true;
  }
  std::string ns = nsPart ? *nsPart : std::string();
  std::string key = AttrCacheKey(ns, *local);
  if (JSObject* attr = CachedList(el, key)) {
    rval.setObject(*attr);
    return JS_WrapValue(cx, rval);
  }
  JS::RootedValue element(cx), nsv(cx), prefixv(cx), localv(cx), empty(cx, JS_GetEmptyStringValue(cx));
  if (!Wrap(cx, el, &element) || !StringOrNull(cx, nsPart, &nsv) || !StringOrNull(cx, prefix, &prefixv) ||
      !NewString(cx, local->data(), local->size(), &localv)) {
    return false;
  }
  JS::RootedValue none(cx, JS::NullValue());
  if (!NewAttrObject(cx, element, element, none, nsv, prefixv, localv, empty, rval)) return false;
  MrtJs::ListEntry& e = tJs->lists[ListCacheKey(el, key)];
  e.list = &rval.toObject();
  e.preserved = false;
  return true;
}
// The index of element `el`'s attribute (namespace, local name), -1 for none
static int64_t AttrIndexByNS(uint32_t el, const std::string& ns, const std::string& local) {
  for (uint32_t i = 0;; i++) {
    std::optional<std::string> l = AttrPart(el, i, 2);
    if (!l) return -1;
    std::optional<std::string> n = AttrPart(el, i, 0);
    if (*l == local && (n ? *n : std::string()) == ns) return i;
  }
}
// The index of element `el`'s first attribute whose qualified name is `name` (lowercased first on an
// HTML element in an HTML document), -1 for none
static int64_t AttrIndexByName(uint32_t el, std::string name) {
  AttrNameForElement(el, name);
  return mrt_dom_attr_index(tJs->host, el, name.data(), name.size());
}

static void DetachAttrNode(uint32_t el, const std::string& ns, const std::string& local) {
  if (!tJs) return;
  auto it = tJs->lists.find(ListCacheKey(el, AttrCacheKey(ns, local)));
  if (it == tJs->lists.end()) return;
  JSContext* cx = tJs->cx;
  JS::RootedObject attr(cx, it->second.list.get());
  tJs->lists.erase(it);
  if (!attr || JS::GetClass(attr) != &kAttrClass) return;
  JSAutoRealm ar(cx, attr);
  JS::RootedValue value(cx), doc(cx);
  if (!AttrValueOf(cx, attr, &value) || !AttrDocumentOf(cx, attr, &doc)) {
    JS_ClearPendingException(cx);
    return;
  }
  JS::SetReservedSlot(attr, ATTR_VALUE, value);
  JS::SetReservedSlot(attr, ATTR_DOCUMENT, doc);
  JS::SetReservedSlot(attr, ATTR_ELEMENT, JS::NullValue());
}

// DOM #concept-element-attributes-set: `attr` set on `el`, the attribute of the same namespace and
// local name replaced and its Attr returned detached (null when none)
static bool SetAttributeNodeOn(JSContext* cx, uint32_t el, JS::HandleObject attr, const char* member, JS::MutableHandleValue rval) {
  rval.setNull();
  uint32_t owner = AttrElement(attr);
  if (owner && owner != el) return ThrowNamedDOMException(cx, "InUseAttributeError", "%s: Attribute already in use", member);
  if (owner == el) {
    rval.setObject(*attr);
    return JS_WrapValue(cx, rval);
  }
  std::string ns, local;
  std::optional<std::string> prefix;
  if (!AttrNames(cx, attr, ns, prefix, local)) return false;
  int64_t i = AttrIndexByNS(el, ns, local);
  if (i >= 0) {
    if (!AttrAt(cx, el, uint32_t(i), rval)) return false;
    DetachAttrNode(el, ns, local);
  }
  JS::RootedValue v(cx, JS::GetReservedSlot(attr, ATTR_VALUE));
  std::string value;
  if (!ArgDOMString(cx, v, value)) return false;
  AutoCEReaction ceReaction(cx);
  if (!SetAttrNS(cx, el, ns, prefix, local, value)) return false;
  JS::RootedValue element(cx);
  if (!Wrap(cx, el, &element)) return false;
  {
    JSAutoRealm ar(cx, attr);
    if (!JS_WrapValue(cx, &element)) return false;
    JS::SetReservedSlot(attr, ATTR_ELEMENT, element);
    JS::SetReservedSlot(attr, ATTR_DOCUMENT, JS::NullValue());
  }
  // (kept while the page may hold it: an Attr it set is preserved, its expandos with it)
  MrtJs::ListEntry& e = tJs->lists[ListCacheKey(el, AttrCacheKey(ns, local))];
  e.list = attr;
  e.preserved = true;
  return true;
}
// Element::RemoveAttributeNode: `attr`, detached from `el`; NotFoundError when it is not el's
static bool RemoveAttributeNodeFrom(JSContext* cx, uint32_t el, JS::HandleObject attr, const char* member, JS::MutableHandleValue rval) {
  if (AttrElement(attr) != el) return ThrowNamedDOMException(cx, "NotFoundError", "%s: Attribute not found", member);
  std::string ns, local;
  std::optional<std::string> prefix;
  if (!AttrNames(cx, attr, ns, prefix, local)) return false;
  AutoCEReaction ceReaction(cx);
  RemoveAttrNS(cx, el, ns, local);  // (DetachAttrNode detaches it on the way)
  rval.setObject(*attr);
  return JS_WrapValue(cx, rval);
}

// ---- the Node and Document operations' Attr steps (CallAttrAdapter) ----

static bool NewAttrIn(JSContext* cx, JS::HandleValue doc, JS::HandleValue ns, JS::HandleValue prefix, JS::HandleValue local,
                      JS::HandleValue value, JS::MutableHandleValue rval) {
  JS::RootedValue none(cx, JS::NullValue());
  return NewAttrObject(cx, doc, none, doc, ns, prefix, local, value, rval);
}
// importNode(attr): a detached copy in `doc`
static bool ImportAttr(JSContext* cx, JS::HandleValue doc, JS::HandleValue attrv, JS::MutableHandleValue rval) {
  JS::RootedObject attr(cx, AttrObject(attrv));
  JS::RootedValue ns(cx, JS::GetReservedSlot(attr, ATTR_NS)), prefix(cx, JS::GetReservedSlot(attr, ATTR_PREFIX)),
      local(cx, JS::GetReservedSlot(attr, ATTR_LOCAL)), value(cx);
  if (!AttrValueOf(cx, attr, &value)) return false;
  return NewAttrIn(cx, doc, ns, prefix, local, value, rval);
}
// adoptNode(attr): taken from its element (DOM #concept-node-adopt step 2) into `doc`
static bool AdoptAttr(JSContext* cx, JS::HandleValue doc, JS::HandleValue attrv, JS::MutableHandleValue rval) {
  JS::RootedObject attr(cx, AttrObject(attrv));
  if (uint32_t el = AttrElement(attr)) {
    JS::RootedValue ignored(cx);
    if (!RemoveAttributeNodeFrom(cx, el, attr, "Element.removeAttributeNode", &ignored)) return false;
  }
  {
    JSAutoRealm ar(cx, attr);
    JS::RootedValue d(cx, doc);
    if (!JS_WrapValue(cx, &d)) return false;
    JS::SetReservedSlot(attr, ATTR_DOCUMENT, d);
  }
  rval.set(attrv);
  return true;
}

// ---- Attr's members ----

static JSObject* ThisAttr(const JS::CallArgs& args) { return AttrObject(args.thisv()); }

template <int kSlot>
static bool Attr_slot(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().set(JS::GetReservedSlot(ThisAttr(args), kSlot));
  return JS_WrapValue(cx, args.rval());
}
// name and nodeName: the qualified name
static bool Attr_name(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* attr = ThisAttr(args);
  JS::RootedValue prefix(cx, JS::GetReservedSlot(attr, ATTR_PREFIX)), local(cx, JS::GetReservedSlot(attr, ATTR_LOCAL));
  if (prefix.isNull()) {
    args.rval().set(local);
    return JS_WrapValue(cx, args.rval());
  }
  JS::RootedString colon(cx, JS_NewStringCopyZ(cx, ":")), s(cx);
  JS::RootedString p(cx, prefix.toString()), l(cx, local.toString());
  if (!colon || !(s = JS_ConcatStrings(cx, p, colon)) || !(s = JS_ConcatStrings(cx, s, l))) return false;
  args.rval().setString(s);
  return true;
}
static bool Attr_value(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject attr(cx, ThisAttr(args));
  return AttrValueOf(cx, attr, args.rval());
}
// DOM #set-an-existing-attribute-value; `nullAsEmpty` for nodeValue and textContent (DOMString?)
static bool SetAttrValue(JSContext* cx, JS::HandleObject attr, JS::HandleValue v, bool nullAsEmpty) {
  JS::RootedString str(cx, nullAsEmpty && v.isNull() ? JS_GetEmptyString(cx) : JS::ToString(cx, v));
  if (!str) return false;
  if (uint32_t el = AttrElement(attr)) {
    std::string ns, local, value;
    std::optional<std::string> prefix;
    JS::RootedValue sv(cx, JS::StringValue(str));
    if (!AttrNames(cx, attr, ns, prefix, local) || !ArgDOMString(cx, sv, value)) return false;
    AutoCEReaction ceReaction(cx);
    return SetAttrNS(cx, el, ns, prefix, local, value);
  }
  JSAutoRealm ar(cx, attr);
  JS::RootedValue sv(cx, JS::StringValue(str));
  if (!JS_WrapValue(cx, &sv)) return false;
  JS::SetReservedSlot(attr, ATTR_VALUE, sv);
  return true;
}
template <bool kNullAsEmpty>
static bool Attr_set_value(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject attr(cx, ThisAttr(args));
  args.rval().setUndefined();
  return SetAttrValue(cx, attr, args.get(0), kNullAsEmpty);
}
static bool Attr_ownerElement(JSContext* cx, unsigned argc, JS::Value* vp) { return Attr_slot<ATTR_ELEMENT>(cx, argc, vp); }
static bool Attr_true(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setBoolean(true);
  return true;
}
static bool Attr_false(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setBoolean(false);
  return true;
}
static bool Attr_null(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setNull();
  return true;
}
static bool Attr_nodeType(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setInt32(2);
  return true;
}
static bool Attr_this(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().set(args.thisv());
  return true;
}
static bool Attr_ownerDocument(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject attr(cx, ThisAttr(args));
  return AttrDocumentOf(cx, attr, args.rval());
}
// childNodes: [SameObject], always empty
static bool Attr_childNodes(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject attr(cx, ThisAttr(args));
  JS::RootedValue list(cx, JS::GetReservedSlot(attr, ATTR_CHILD_NODES));
  if (!list.isObject()) {
    JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(attr)), empty(cx);
    {
      JSAutoRealm ar(cx, global);
      if (!(empty = JS::NewArrayObject(cx, 0))) return false;
    }
    if (!StaticList(cx, global, IFACE_NODE_LIST, nullptr, empty, &list)) return false;
    JSAutoRealm ar(cx, attr);
    if (!JS_WrapValue(cx, &list)) return false;
    JS::SetReservedSlot(attr, ATTR_CHILD_NODES, list);
  }
  args.rval().set(list);
  return JS_WrapValue(cx, args.rval());
}
// DOM #concept-node-clone: a detached Attr of the same names and value, in the same document
static bool Attr_cloneNode(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject attr(cx, ThisAttr(args));
  JS::RootedValue doc(cx);
  if (!AttrDocumentOf(cx, attr, &doc)) return false;
  JS::RootedValue self(cx, JS::ObjectValue(*attr));
  return ImportAttr(cx, doc, self, args.rval());
}
// a Node argument of an Attr's member: any window's node or Attr, else a TypeError (as before)
static bool AttrNodeArg(JSContext* cx, JS::HandleValue v, const char* member, unsigned n) {
  if (NodeOf(v) || AttrObject(v)) return true;
  return ThrowTypeError(cx, "Node.%s: Argument %u is not an object.", member, n);
}
static bool AttrArgCount(JSContext* cx, const JS::CallArgs& args, const char* member, unsigned required) {
  if (args.length() >= required) return true;
  return ThrowTypeError(cx, "Node.%s: At least %u argument%s required, but only %u passed", member, required, required == 1 ? "" : "s",
                        args.length());
}
static bool Attr_contains(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!AttrArgCount(cx, args, "contains", 1)) return false;
  if (args[0].isNull()) {
    args.rval().setBoolean(false);
    return true;
  }
  if (!AttrNodeArg(cx, args[0], "contains", 1)) return false;
  args.rval().setBoolean(AttrObject(args[0]) == ThisAttr(args));
  return true;
}
// DOM #pre-insert and #concept-node-pre-remove with an Attr as the parent: an Attr is never a parent
static bool Attr_appendChild(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!AttrArgCount(cx, args, "appendChild", 1) || !AttrNodeArg(cx, args[0], "appendChild", 1)) return false;
  return ThrowNamedDOMException(cx, "HierarchyRequestError", "Node cannot be inserted at the specified point in the hierarchy");
}
static bool Attr_insertBefore(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!AttrArgCount(cx, args, "insertBefore", 2) || !AttrNodeArg(cx, args[0], "insertBefore", 1)) return false;
  if (!args[1].isNull() && !AttrNodeArg(cx, args[1], "insertBefore", 2)) return false;
  return ThrowNamedDOMException(cx, "HierarchyRequestError", "Node cannot be inserted at the specified point in the hierarchy");
}
static bool Attr_removeChild(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!AttrArgCount(cx, args, "removeChild", 1) || !AttrNodeArg(cx, args[0], "removeChild", 1)) return false;
  return ThrowNamedDOMException(cx, "NotFoundError", "The node to be removed is not a child of this node");
}

static bool Attr_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kAttrClass;
  return true;
}

// The prototype's members in bridge.js's order: Attr's own (enumerable), then the Node members it
// answers (not enumerable)
static bool DefineAttrMembers(JSContext* cx, JS::HandleObject proto, int i) {
  int slot = kNativeSlotBase + i;
  struct Member { const char* name; JSNative get; JSNative set; bool enumerable; };
  static const Member kAccessors1[] = {
      {"localName", Attr_slot<ATTR_LOCAL>, nullptr, true}, {"name", Attr_name, nullptr, true},
      {"value", Attr_value, Attr_set_value<false>, true}, {"namespaceURI", Attr_slot<ATTR_NS>, nullptr, true},
      {"prefix", Attr_slot<ATTR_PREFIX>, nullptr, true}, {"ownerElement", Attr_ownerElement, nullptr, true},
      {"specified", Attr_true, nullptr, true}, {"nodeType", Attr_nodeType, nullptr, false}, {"nodeName", Attr_name, nullptr, false},
      {"nodeValue", Attr_value, Attr_set_value<true>, false}, {"textContent", Attr_value, Attr_set_value<true>, false},
      {"parentNode", Attr_null, nullptr, false}, {"parentElement", Attr_null, nullptr, false}, {"firstChild", Attr_null, nullptr, false},
      {"lastChild", Attr_null, nullptr, false}, {"previousSibling", Attr_null, nullptr, false}, {"nextSibling", Attr_null, nullptr, false},
      {"childNodes", Attr_childNodes, nullptr, false}, {"isConnected", Attr_false, nullptr, false},
      {"ownerDocument", Attr_ownerDocument, nullptr, false}};
  for (const Member& m : kAccessors1) {
    std::string label = std::string("get ") + m.name;
    JS::RootedObject getter(cx, NewTrampoline(cx, m.get, 0, label.c_str(), slot, 0)), setter(cx);
    if (!getter) return false;
    if (m.set) {
      label[0] = 's';
      if (!(setter = NewTrampoline(cx, m.set, 1, label.c_str(), slot, 0))) return false;
    }
    if (!JS_DefineProperty(cx, proto, m.name, getter, setter, m.enumerable ? JSPROP_ENUMERATE : 0)) return false;
  }
  struct Op { const char* name; JSNative fn; unsigned nargs; };
  static const Op kOps[] = {{"hasChildNodes", Attr_false, 0}, {"getRootNode", Attr_this, 0}, {"cloneNode", Attr_cloneNode, 0},
                            {"contains", Attr_contains, 1}, {"appendChild", Attr_appendChild, 1},
                            {"insertBefore", Attr_insertBefore, 2}, {"removeChild", Attr_removeChild, 1}};
  for (const Op& op : kOps) {
    // (the argument counts are checked by the members, with Node's names, as before)
    JS::RootedObject f(cx, NewTrampoline(cx, op.fn, op.nargs, op.name, slot, 0));
    if (!f || !JS_DefineProperty(cx, proto, op.name, f, 0)) return false;
  }
  return true;
}

// ---- Element's attribute-node members ----

static bool ArgAttr(JSContext* cx, JS::HandleValue v, const char* member, JS::MutableHandleObject attr) {
  attr.set(AttrObject(v));
  if (attr) return true;
  return ThrowTypeError(cx, "%s: Argument 1 does not implement interface Attr.", member);
}
NATIVE(Element_getAttributeNode) {
  THIS_NODE;
  std::string name;
  if (!ArgUTF8(cx, args.get(0), name)) return false;
  int64_t i = AttrIndexByName(self, name);
  if (i < 0) {
    args.rval().setNull();
    return true;
  }
  return AttrAt(cx, self, uint32_t(i), args.rval());
}
NATIVE(Element_getAttributeNodeNS) {
  THIS_NODE;
  std::string ns, local;
  if (!NamespaceArg(cx, args.get(0), ns) || !ArgUTF8(cx, args.get(1), local)) return false;
  int64_t i = AttrIndexByNS(self, ns, local);
  if (i < 0) {
    args.rval().setNull();
    return true;
  }
  return AttrAt(cx, self, uint32_t(i), args.rval());
}
template <bool kNS>
static bool Element_setAttributeNode(JSContext* cx, unsigned argc, JS::Value* vp) {
  THIS_NODE;
  const char* member = kNS ? "Element.setAttributeNodeNS" : "Element.setAttributeNode";
  JS::RootedObject attr(cx);
  if (!ArgAttr(cx, args.get(0), member, &attr)) return false;
  return SetAttributeNodeOn(cx, self, attr, member, args.rval());
}
NATIVE(Element_removeAttributeNode) {
  THIS_NODE;
  JS::RootedObject attr(cx);
  if (!ArgAttr(cx, args.get(0), "Element.removeAttributeNode", &attr)) return false;
  return RemoveAttributeNodeFrom(cx, self, attr, "Element.removeAttributeNode", args.rval());
}
// DOM #dom-element-toggleattribute: the name checked first, whatever is then done
NATIVE(Element_toggleAttribute) {
  THIS_NODE;
  std::string name;
  if (!ArgUTF8(cx, args.get(0), name)) return false;
  bool bad = name.empty();
  for (char c : name) bad = bad || c == 0 || c == '\t' || c == '\n' || c == '\f' || c == '\r' || c == ' ' || c == '>' || c == '/' || c == '=';
  if (bad) return ThrowNamedDOMException(cx, "InvalidCharacterError", "Element.toggleAttribute: String contains an invalid character");
  AttrNameForElement(self, name);
  const char* s;
  size_t len;
  bool has = mrt_dom_get_attr(tJs->host, self, name.data(), name.size(), &s, &len);
  bool want = args.get(1).isUndefined() ? !has : JS::ToBoolean(args.get(1));
  AutoCEReaction ceReaction(cx);
  if (want && !has) SetAttr(self, name, std::string());
  if (!want && has) RemoveAttr(cx, self, name);
  args.rval().setBoolean(want);
  return true;
}

// ---- NamedNodeMap ----

static const JSClass kNamedNodeMapClass = PROXY_CLASS_DEF("NamedNodeMap", JSCLASS_HAS_RESERVED_SLOTS(1));

static uint32_t MapElement(JSObject* map) {
  JS::RootedValue v(tJs->cx, js::GetProxyReservedSlot(map, 0));
  return NodeOf(v);
}
static JSObject* ThisMap(const JS::CallArgs& args) {
  if (!args.thisv().isObject()) return nullptr;
  JSObject* obj = &args.thisv().toObject();
  if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
  return obj && JS::GetClass(obj) == &kNamedNodeMapClass ? obj : nullptr;
}
static bool NamedNodeMap_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kNamedNodeMapClass;
  return true;
}
// whether element `el` lists only lowercase names (an HTML element in an HTML document)
static bool MapLowercaseOnly(uint32_t el) {
  const char* tag;
  size_t len;
  return mrt_dom_name(tJs->host, el, &tag, &len) == 3 && IsHTMLDocument(mrt_dom_node_document(tJs->host, el));
}

class NamedNodeMapHandler : public js::ForwardingProxyHandler {
 public:
  static const char family;
  constexpr NamedNodeMapHandler() : js::ForwardingProxyHandler(&family) {}

  // a visible named property: a string, not an index, on neither the map nor its prototype chain,
  // and found by getNamedItem (which lowercases: attributes.ID finds id, as Gecko's proxy asks it)
  static bool Named(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::MutableHandleValue v) {
    v.setUndefined();
    uint32_t index;
    if (!id.isString() || LegacyIndexOf(id, &index)) return true;
    JS::RootedObject target(cx, js::GetProxyTargetObject(proxy));
    bool found;
    if (!JS_HasPropertyById(cx, target, id, &found)) return false;
    if (found) return true;
    JS::RootedValue key(cx, JS::StringValue(id.toString()));
    std::string name;
    if (!ArgUTF8(cx, key, name)) return false;
    uint32_t el = MapElement(proxy);
    int64_t i = AttrIndexByName(el, name);
    if (i < 0) return true;
    return AttrAt(cx, el, uint32_t(i), v);
  }
  static bool Item(JSContext* cx, JS::HandleObject proxy, uint32_t index, JS::MutableHandleValue v) {
    v.setUndefined();
    uint32_t el = MapElement(proxy);
    if (!AttrPart(el, index, 2)) return true;
    return AttrAt(cx, el, index, v);
  }
  bool getOwnPropertyDescriptor(JSContext* cx, JS::HandleObject proxy, JS::HandleId id,
                                JS::MutableHandle<mozilla::Maybe<JS::PropertyDescriptor>> desc) const override {
    uint32_t index;
    JS::RootedValue v(cx);
    if (LegacyIndexOf(id, &index)) {
      if (!Item(cx, proxy, index, &v)) return false;
      if (v.isUndefined()) desc.set(mozilla::Nothing());
      else desc.set(mozilla::Some(JS::PropertyDescriptor::Data(v, JSPROP_ENUMERATE | JSPROP_READONLY)));
      return true;
    }
    if (!Named(cx, proxy, id, &v)) return false;
    if (!v.isUndefined()) {
      desc.set(mozilla::Some(JS::PropertyDescriptor::Data(v, JSPROP_READONLY)));
      return true;
    }
    return js::ForwardingProxyHandler::getOwnPropertyDescriptor(cx, proxy, id, desc);
  }
  bool defineProperty(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::Handle<JS::PropertyDescriptor> desc,
                      JS::ObjectOpResult& result) const override {
    uint32_t index;
    if (LegacyIndexOf(id, &index)) return result.failNoIndexedSetter();
    JS::RootedValue v(cx);
    if (!Named(cx, proxy, id, &v)) return false;
    if (!v.isUndefined()) return result.failNoNamedSetter();
    uint32_t el = MapElement(proxy);
    auto it = tJs->lists.find(ListCacheKey(el, "attributes"));
    if (it != tJs->lists.end() && it->second.list.unbarrieredGet() == proxy) it->second.preserved = true;
    return js::ForwardingProxyHandler::defineProperty(cx, proxy, id, desc, result);
  }
  // the indices, the supported names (DOM #concept-namednodemap: qualified names in order, each once;
  // on an HTML element in an HTML document only those without ASCII capitals), then the expandos
  bool ownPropertyKeys(JSContext* cx, JS::HandleObject proxy, JS::MutableHandleIdVector props) const override {
    uint32_t el = MapElement(proxy), n = AttrCount(el);
    for (uint32_t i = 0; i < n; i++) {
      if (!props.append(JS::PropertyKey::Int(int32_t(i)))) return false;
    }
    bool lowerOnly = MapLowercaseOnly(el);
    std::vector<std::string> names;
    for (uint32_t i = 0; i < n; i++) {
      std::optional<std::string> local = AttrPart(el, i, 2), prefix = AttrPart(el, i, 1);
      std::string q = prefix ? *prefix + ":" + *local : *local;
      bool upper = false;
      for (char c : q) upper = upper || (c >= 'A' && c <= 'Z');
      if (lowerOnly && upper) continue;
      bool dup = false;
      for (const std::string& o : names) dup = dup || o == q;
      if (!dup) names.push_back(q);
    }
    JS::RootedObject target(cx, js::GetProxyTargetObject(proxy));
    JS::RootedValue v(cx);
    JS::RootedId id(cx);
    for (const std::string& q : names) {
      if (!NewString(cx, q.data(), q.size(), &v) || !JS_ValueToId(cx, v, &id)) return false;
      uint32_t index;
      if (LegacyIndexOf(id, &index)) continue;
      bool found;
      if (!JS_HasPropertyById(cx, target, id, &found)) return false;
      if (!found && !props.append(id)) return false;
    }
    return js::GetPropertyKeys(cx, target, JSITER_OWNONLY | JSITER_HIDDEN | JSITER_SYMBOLS, props);
  }
  bool delete_(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::ObjectOpResult& result) const override {
    uint32_t index;
    JS::RootedValue v(cx);
    if (LegacyIndexOf(id, &index)) {
      if (!Item(cx, proxy, index, &v)) return false;
      return v.isUndefined() ? result.succeed() : result.failCantDelete();
    }
    if (!Named(cx, proxy, id, &v)) return false;
    if (!v.isUndefined()) return result.failCantDelete();
    return js::ForwardingProxyHandler::delete_(cx, proxy, id, result);
  }
  bool hasOwn(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, bool* bp) const override {
    JS::Rooted<mozilla::Maybe<JS::PropertyDescriptor>> desc(cx);
    if (!getOwnPropertyDescriptor(cx, proxy, id, &desc)) return false;
    *bp = desc.isSome();
    return true;
  }
  bool has(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, bool* bp) const override {
    if (!hasOwn(cx, proxy, id, bp)) return false;
    return *bp || js::ForwardingProxyHandler::has(cx, proxy, id, bp);
  }
  bool get(JSContext* cx, JS::HandleObject proxy, JS::HandleValue receiver, JS::HandleId id,
           JS::MutableHandleValue vp) const override {
    uint32_t index;
    if (LegacyIndexOf(id, &index)) {
      if (!Item(cx, proxy, index, vp)) return false;
    } else if (!Named(cx, proxy, id, vp)) {
      return false;
    }
    if (!vp.isUndefined()) return true;
    return js::ForwardingProxyHandler::get(cx, proxy, receiver, id, vp);
  }
  bool set(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::HandleValue v, JS::HandleValue receiver,
           JS::ObjectOpResult& result) const override {
    uint32_t index;
    if (LegacyIndexOf(id, &index)) return result.failReadOnly();
    JS::RootedValue named(cx);
    if (receiver.isObject() && &receiver.toObject() == proxy) {
      if (!Named(cx, proxy, id, &named)) return false;
      if (!named.isUndefined()) return result.failReadOnly();
    }
    return js::ForwardingProxyHandler::set(cx, proxy, id, v, receiver, result);
  }
  bool setPrototype(JSContext* cx, JS::HandleObject proxy, JS::HandleObject proto, JS::ObjectOpResult& result) const override {
    uint32_t el = MapElement(proxy);
    auto it = tJs->lists.find(ListCacheKey(el, "attributes"));
    if (it != tJs->lists.end() && it->second.list.unbarrieredGet() == proxy) it->second.preserved = true;
    return js::ForwardingProxyHandler::setPrototype(cx, proxy, proto, result);
  }
  bool getOwnEnumerablePropertyKeys(JSContext* cx, JS::HandleObject proxy, JS::MutableHandleIdVector props) const override {
    return js::BaseProxyHandler::getOwnEnumerablePropertyKeys(cx, proxy, props);
  }
  bool enumerate(JSContext* cx, JS::HandleObject proxy, JS::MutableHandleIdVector props) const override {
    return js::BaseProxyHandler::enumerate(cx, proxy, props);
  }
  bool preventExtensions(JSContext* cx, JS::HandleObject proxy, JS::ObjectOpResult& result) const override {
    return result.failCantPreventExtensions();
  }
  bool isExtensible(JSContext* cx, JS::HandleObject proxy, bool* extensible) const override {
    *extensible = true;
    return true;
  }
};
const char NamedNodeMapHandler::family = 0;
static const NamedNodeMapHandler kNamedNodeMapHandler;

static bool NamedNodeMap_getNamedItem(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t el = MapElement(ThisMap(args));
  std::string name;
  if (!ArgUTF8(cx, args.get(0), name)) return false;
  int64_t i = AttrIndexByName(el, name);
  if (i < 0) {
    args.rval().setNull();
    return true;
  }
  return AttrAt(cx, el, uint32_t(i), args.rval());
}
static bool NamedNodeMap_getNamedItemNS(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t el = MapElement(ThisMap(args));
  std::string ns, local;
  if (!NamespaceArg(cx, args.get(0), ns) || !ArgUTF8(cx, args.get(1), local)) return false;
  int64_t i = AttrIndexByNS(el, ns, local);
  if (i < 0) {
    args.rval().setNull();
    return true;
  }
  return AttrAt(cx, el, uint32_t(i), args.rval());
}
template <bool kNS>
static bool NamedNodeMap_setNamedItem(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  const char* member = kNS ? "NamedNodeMap.setNamedItemNS" : "NamedNodeMap.setNamedItem";
  JS::RootedObject attr(cx);
  if (!ArgAttr(cx, args.get(0), member, &attr)) return false;
  return SetAttributeNodeOn(cx, MapElement(ThisMap(args)), attr, member, args.rval());
}
// Element::RemoveAttribute's node path (nsDOMAttributeMap::RemoveNamedItem): the Attr, detached
static bool RemoveNamedAt(JSContext* cx, uint32_t el, int64_t i, const char* what, JS::MutableHandleValue rval) {
  if (i < 0) return ThrowNamedDOMException(cx, "NotFoundError", "NamedNodeMap.%s: Attribute not found", what);
  if (!AttrAt(cx, el, uint32_t(i), rval)) return false;
  std::optional<std::string> ns = AttrPart(el, uint32_t(i), 0), local = AttrPart(el, uint32_t(i), 2);
  AutoCEReaction ceReaction(cx);
  RemoveAttrNS(cx, el, ns ? *ns : std::string(), *local);
  return true;
}
static bool NamedNodeMap_removeNamedItem(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t el = MapElement(ThisMap(args));
  std::string name;
  if (!ArgUTF8(cx, args.get(0), name)) return false;
  return RemoveNamedAt(cx, el, AttrIndexByName(el, name), "removeNamedItem", args.rval());
}
static bool NamedNodeMap_removeNamedItemNS(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t el = MapElement(ThisMap(args));
  std::string ns, local;
  if (!NamespaceArg(cx, args.get(0), ns) || !ArgUTF8(cx, args.get(1), local)) return false;
  return RemoveNamedAt(cx, el, AttrIndexByNS(el, ns, local), "removeNamedItemNS", args.rval());
}
static bool NamedNodeMap_item(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject map(cx, ThisMap(args));
  uint32_t i;
  if (!JS::ToUint32(cx, args.get(0), &i) || !NamedNodeMapHandler::Item(cx, map, i, args.rval())) return false;
  if (args.rval().isUndefined()) args.rval().setNull();
  return true;
}
static bool NamedNodeMap_length(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setNumber(AttrCount(MapElement(ThisMap(args))));
  return true;
}
// The prototype's members in bridge.js's order
static bool DefineNamedNodeMapMembers(JSContext* cx, JS::HandleObject proto, int i) {
  int slot = kNativeSlotBase + i;
  struct Op { const char* name; JSNative fn; unsigned nargs, required; };
  static const Op kOps1[] = {{"getNamedItem", NamedNodeMap_getNamedItem, 1, 1}, {"setNamedItem", NamedNodeMap_setNamedItem<false>, 1, 1},
                             {"removeNamedItem", NamedNodeMap_removeNamedItem, 1, 1}, {"item", NamedNodeMap_item, 1, 1}};
  static const Op kOps2[] = {{"getNamedItemNS", NamedNodeMap_getNamedItemNS, 2, 2}, {"setNamedItemNS", NamedNodeMap_setNamedItem<true>, 1, 1},
                             {"removeNamedItemNS", NamedNodeMap_removeNamedItemNS, 2, 2}};
  JS::RootedObject f(cx);
  for (const Op& op : kOps1) {
    if (!(f = NewTrampoline(cx, op.fn, op.nargs, op.name, slot, op.required)) || !JS_DefineProperty(cx, proto, op.name, f, JSPROP_ENUMERATE)) return false;
  }
  if (!(f = NewTrampoline(cx, NamedNodeMap_length, 0, "get length", slot, 0)) ||
      !JS_DefineProperty(cx, proto, "length", f, nullptr, JSPROP_ENUMERATE)) {
    return false;
  }
  for (const Op& op : kOps2) {
    if (!(f = NewTrampoline(cx, op.fn, op.nargs, op.name, slot, op.required)) || !JS_DefineProperty(cx, proto, op.name, f, JSPROP_ENUMERATE)) return false;
  }
  JS::RootedObject arrayProto(cx, JS::GetRealmArrayPrototype(cx));
  JS::RootedValue v(cx);
  JS::RootedId iterator(cx, JS::PropertyKey::Symbol(JS::GetWellKnownSymbol(cx, JS::SymbolCode::iterator)));
  return arrayProto && JS_GetProperty(cx, arrayProto, "values", &v) && JS_DefinePropertyById(cx, proto, iterator, v, 0);
}

// Element.attributes ([SameObject], made in the element's window)
static bool AttributesFor(JSContext* cx, uint32_t self, JS::MutableHandleValue rval) {
  if (JSObject* map = CachedList(self, "attributes")) {
    rval.setObject(*map);
    return JS_WrapValue(cx, rval);
  }
  JS::RootedValue root(cx);
  if (!Wrap(cx, self, &root)) return false;
  JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(js::CheckedUnwrapStatic(&root.toObject())));
  JS::RootedObject map(cx);
  {
    JSAutoRealm ar(cx, global);
    JS::RootedObject proto(cx), ctor(cx);
    if (!EnsureInterface(cx, global, IFACE_NAMED_NODE_MAP, &proto, &ctor)) return false;
    JS::RootedObject target(cx, JS_NewObjectWithGivenProto(cx, nullptr, proto));
    if (!target) return false;
    js::ProxyOptions options;
    options.setClass(&kNamedNodeMapClass).setLazyProto(true);
    JS::RootedValue targetValue(cx, JS::ObjectValue(*target));
    map = js::NewProxyObject(cx, &kNamedNodeMapHandler, targetValue, nullptr, options);
    if (!map) return false;
    JS::RootedValue r(cx, root);
    if (!JS_WrapValue(cx, &r)) return false;
    js::SetProxyReservedSlot(map, 0, r);
  }
  MrtJs::ListEntry& e = tJs->lists[ListCacheKey(self, "attributes")];
  e.list = map;
  e.preserved = false;
  rval.setObject(*map);
  return JS_WrapValue(cx, rval);
}
NATIVE(Element_attributes) {
  THIS_NODE;
  return AttributesFor(cx, self, args.rval());
}
