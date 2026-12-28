// Node, CharacterData, Text and ChildNode members in C++ (A27 native bindings stage 4, task 13f40,
// NATIVE-DOM-BINDINGS.md "Stage 4"). Included once, by mrt_js.cpp, after the trampolines and the
// tree, mutation and live range helpers it uses; not a header of its own.
//
// These members were JS functions every window instantiated (prelude.js, bridge.js). Here each is
// a MemberTrampoline made where the JS defined it: prelude.js and bridge.js call __mrtNodeMember at
// the same point, so each prototype keeps its own key order, and record the functions as native
// members, which their receiver-check pass then leaves alone.
//
// An Attr is still bridge.js's JS object until stage 5 (e9dce). A Node member that takes an Attr as
// its receiver or an argument reads it through one adapter, __mrt.attrInfo (AttrOf below).
//
// Checkpoint 4a: Node's, CharacterData's and Text's members that need no insertion steps. 4b: HTML's
// insertion steps (WithInsertionSteps, which calls the scripts and link sheets services through
// __mrt.insertedScript and __mrt.insertedLink) and the members around them: appendChild,
// insertBefore, replaceChild, removeChild, contains, the textContent setter, ChildNode's and
// ParentNode's methods. 4c: DOMImplementation (a registry interface) and document.implementation,
// Document's createAttribute(NS), and importNode/adoptNode given an Attr (the Attr made or moved by
// bridge.js's adapters __mrt.newAttr, attrImport, attrAdopt until stage 5). 4d: HTML's fragment
// serialization and XMLSerializer's, innerHTML, outerHTML, insertAdjacentHTML/Element/Text and
// XMLSerializer (a registry interface). 4e: document.open, write, writeln and close with each
// document's write state, and DOMParser (a registry interface).

// ---- Attr (stage 5e, native_attrs.h) ----
//
// An Attr is a native object of kAttrClass (Gecko's Attr is a wrapper over its element's attribute,
// not a node of the arena): its owner element's reflector (null when detached), its node document's
// reflector while detached, its namespace, prefix and local name, the value it keeps while detached,
// its place in the order of disconnected trees, and its [SameObject] empty childNodes. Node members
// given an Attr read it through AttrOf.
enum AttrSlot { ATTR_ELEMENT, ATTR_DOCUMENT, ATTR_NS, ATTR_PREFIX, ATTR_LOCAL, ATTR_VALUE, ATTR_ORDER, ATTR_CHILD_NODES, ATTR_SLOTS };
static bool Attr_addProperty(JSContext* cx, JS::HandleObject obj, JS::HandleId id, JS::HandleValue v);
static const JSClassOps kAttrOps = {Attr_addProperty, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, nullptr};
static const JSClass kAttrClass = {"Attr", JSCLASS_HAS_RESERVED_SLOTS(ATTR_SLOTS), &kAttrOps};

// The Attr `v` is (seen through a permitted wrapper), or null.
static JSObject* AttrObject(JS::HandleValue v) {
  if (!v.isObject()) return nullptr;
  JSObject* obj = &v.toObject();
  if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
  return obj && JS::GetClass(obj) == &kAttrClass ? obj : nullptr;
}

// What a node member needs of an Attr: its owner element (0 when detached), its names, the value
// it keeps while detached, and its place in the order of disconnected trees.
struct AttrInfo {
  uint32_t element = 0;
  std::optional<std::string> ns, prefix;
  std::string local, detachedValue;
  double order = 0;
  JSObject* object = nullptr;  // (unwrapped; only compared, never kept across a GC)
};

// the next place in the order of disconnected Attrs (compareDocumentPosition), per thread
static thread_local double sAttrOrder = 0;

// Whether `v` is an Attr; its data in *out.
static bool AttrOf(JSContext* cx, JS::HandleValue v, AttrInfo* out, bool* isAttr) {
  *isAttr = false;
  JS::RootedObject attr(cx, AttrObject(v));
  if (!attr) return true;
  JS::RootedValue part(cx, JS::GetReservedSlot(attr, ATTR_ELEMENT));
  out->element = NodeOf(part);
  std::string s;
  for (int slot : {ATTR_NS, ATTR_PREFIX}) {
    part = JS::GetReservedSlot(attr, slot);
    if (part.isNullOrUndefined()) continue;
    if (!ArgUTF8(cx, part, s)) return false;
    (slot == ATTR_NS ? out->ns : out->prefix) = s;
  }
  part = JS::GetReservedSlot(attr, ATTR_LOCAL);
  if (!ArgUTF8(cx, part, out->local)) return false;
  part = JS::GetReservedSlot(attr, ATTR_VALUE);
  if (!ArgDOMString(cx, part, out->detachedValue)) return false;
  part = JS::GetReservedSlot(attr, ATTR_ORDER);
  if (!part.isNumber()) {
    part.setNumber(++sAttrOrder);
    JS::SetReservedSlot(attr, ATTR_ORDER, part);
  }
  out->order = part.toNumber();
  out->object = attr;
  *isAttr = true;
  return true;
}

// An Attr's value: its element's attribute while it has one (Attr::GetValue), else the one it kept.
static std::string AttrValue(const AttrInfo& a) {
  if (a.element) {
    const char* s;
    size_t len;
    const std::string& ns = a.ns ? *a.ns : std::string();
    if (mrt_dom_get_attr_ns(tJs->host, a.element, ns.data(), ns.size(), a.local.data(), a.local.size(), &s, &len)) {
      return std::string(s, len);
    }
  }
  return a.detachedValue;
}

// `this` of a Node member: a node (*id) or an Attr (*isAttr, *attr); anything else throws the
// trampoline's TypeError.
static bool ThisNodeOrAttr(JSContext* cx, const JS::CallArgs& args, uint32_t* id, AttrInfo* attr, bool* isAttr) {
  *id = NodeOf(args.thisv());
  *isAttr = false;
  if (*id) return true;
  if (!AttrOf(cx, args.thisv(), attr, isAttr)) return false;
  return *isAttr || ThrowNotImplementing(cx, args);
}

// A Node argument (Web IDL's interface conversion with Gecko's messages): a node in *id or an Attr in
// *attr; null when `nullable` and null or undefined (both 0 and not an Attr).
static bool ArgNodeOrAttr(JSContext* cx, const JS::CallArgs& args, const char* member, unsigned i, uint32_t* id, AttrInfo* attr,
                          bool* isAttr, bool nullable) {
  *id = 0;
  *isAttr = false;
  JS::HandleValue v = args.get(i);
  if (nullable && v.isNullOrUndefined()) return true;
  if (!v.isObject()) return ThrowTypeError(cx, "Node.%s: Argument %u is not an object.", member, i + 1);
  if ((*id = NodeOf(v))) return true;
  if (!AttrOf(cx, v, attr, isAttr)) return false;
  return *isAttr || ThrowTypeError(cx, "Node.%s: Argument %u does not implement interface Node.", member, i + 1);
}

// The Attr operations the Node and Document members ask for (native_attrs.h; stage 4 called bridge.js
// for these): "newAttr" (document, namespace, prefix, localName), "attrImport" (document, attr) a
// detached copy, "attrAdopt" (document, attr) taken from its element into the document.
static bool NewAttrIn(JSContext* cx, JS::HandleValue doc, JS::HandleValue ns, JS::HandleValue prefix, JS::HandleValue local,
                      JS::HandleValue value, JS::MutableHandleValue rval);
static bool ImportAttr(JSContext* cx, JS::HandleValue doc, JS::HandleValue attr, JS::MutableHandleValue rval);
static bool AdoptAttr(JSContext* cx, JS::HandleValue doc, JS::HandleValue attr, JS::MutableHandleValue rval);
static bool CallAttrAdapter(JSContext* cx, const char* name, const JS::HandleValueArray& args, JS::MutableHandleValue rval) {
  if (!strcmp(name, "newAttr")) {
    JS::RootedValue empty(cx, JS_GetEmptyStringValue(cx));
    return NewAttrIn(cx, args[0], args[1], args[2], args[3], empty, rval);
  }
  if (!strcmp(name, "attrImport")) return ImportAttr(cx, args[0], args[1], rval);
  if (!strcmp(name, "attrAdopt")) return AdoptAttr(cx, args[0], args[1], rval);
  return ThrowTypeError(cx, "no Attr operation %s", name);
}

// ---- small readers of the arena ----

static std::optional<std::string> ElementPart(uint32_t el, int32_t part) {
  const char* s;
  size_t len;
  if (!mrt_dom_element_part(tJs->host, el, part, &s, &len)) return std::nullopt;
  return std::string(s, len);
}
static std::optional<std::string> AttrPart(uint32_t el, uint32_t i, int32_t part) {
  const char* s;
  size_t len;
  if (!mrt_dom_attr_part(tJs->host, el, i, part, &s, &len)) return std::nullopt;
  return std::string(s, len);
}
static uint32_t AttrCount(uint32_t el) {
  uint32_t n = 0;
  while (AttrPart(el, n, 2)) n++;
  return n;
}
static std::string TextData(uint32_t node) {
  const char* s;
  size_t len;
  mrt_dom_text_content(tJs->host, node, &s, &len);
  return std::string(s, len);
}
// The text of an element's own text and CDATA children, not of what is in its child elements
// (nsContentUtils::GetNodeTextContent with aDeep false).
static std::string OwnText(uint32_t element) {
  std::string out;
  for (uint32_t c = FirstChild(element); c; c = NextSibling(c)) {
    if (mrt_dom_kind(tJs->host, c) == KIND_TEXT) out += TextData(c);
  }
  return out;
}
static std::string NameOf(uint32_t node) {
  const char* s;
  size_t len;
  mrt_dom_name(tJs->host, node, &s, &len);
  return std::string(s, len);
}
static std::string DoctypeIdOf(uint32_t node, int which) {
  const char* s;
  size_t len;
  mrt_dom_doctype_id(tJs->host, node, which, &s, &len);
  return std::string(s, len);
}
static bool IsCharacterDataType(int type) { return type == 3 || type == 4 || type == 7 || type == 8; }
// (Text or CDATASection, the nodes Text's members and wholeText take)
static bool IsTextNode(uint32_t node) { return node && mrt_dom_kind(tJs->host, node) == KIND_TEXT; }

// A character data node's data as a JS string (UTF-16, lone surrogates kept).
static JSString* DataString(JSContext* cx, uint32_t node) {
  std::string data = TextData(node);
  JS::RootedValue v(cx);
  if (!NewString(cx, data.data(), data.size(), &v)) return nullptr;
  return v.toString();
}

static bool ThrowIndexSizeError(JSContext* cx) {
  return ThrowNamedDOMException(cx, "IndexSizeError", "Index or size is negative or greater than the allowed amount");
}

// DOM #concept-cd-replace (CharacterData::SetTextInternal): count UTF-16 units at offset replaced by
// `data`, the data set once (one characterData record with the whole old value), the live ranges
// moved. An offset past the length is an IndexSizeError; a count past the end is clamped.
static bool ReplaceData(JSContext* cx, uint32_t node, uint32_t offset, uint32_t count, JS::HandleString data) {
  JS::RootedString old(cx, DataString(cx, node));
  if (!old) return false;
  size_t length = JS_GetStringLength(old);
  if (offset > length) return ThrowIndexSizeError(cx);
  if (count > length - offset) count = uint32_t(length - offset);
  JS::RootedString head(cx, JS_NewDependentString(cx, old, 0, offset));
  JS::RootedString tail(cx, head ? JS_NewDependentString(cx, old, offset + count, length - offset - count) : nullptr);
  if (!tail) return false;
  JS::RootedString joined(cx, JS_ConcatStrings(cx, head, data));
  if (joined) joined = JS_ConcatStrings(cx, joined, tail);
  if (!joined) return false;
  std::string text;
  JS::RootedValue joinedValue(cx, JS::StringValue(joined));
  if (!ArgDOMString(cx, joinedValue, text)) return false;
  NotifyCharacterDataWillChange(node);
  mrt_dom_set_text_content(tJs->host, node, text.data(), text.size());
  LiveRangesReplaceData(node, offset, count, uint32_t(JS_GetStringLength(data)));
  return true;
}

// Web IDL's unsigned long: ToUint32.
static bool ArgUnsignedLong(JSContext* cx, JS::HandleValue v, uint32_t* out) { return JS::ToUint32(cx, v, out); }

// ---- Node ----

// Node.isSameNode(otherNode) (DOM #dom-node-issamenode)
NATIVE(Node_isSameNode) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t self, other;
  AttrInfo selfAttr, otherAttr;
  bool selfIsAttr, otherIsAttr;
  if (!ThisNodeOrAttr(cx, args, &self, &selfAttr, &selfIsAttr) ||
      !ArgNodeOrAttr(cx, args, "isSameNode", 0, &other, &otherAttr, &otherIsAttr, true)) {
    return false;
  }
  args.rval().setBoolean(selfIsAttr ? otherIsAttr && otherAttr.object == selfAttr.object : other == self);
  return true;
}

// Two nodes' own parts equal (DOM #concept-node-equals steps 1 and 2; Gecko's nsINode::IsEqualNode):
// an element by namespace, prefix, local name and its attributes as a set (namespace, local name,
// value); character data by its data, a PI by its target too, a doctype by its name and ids.
static bool ShallowEqual(uint32_t a, uint32_t b) {
  int type = NodeTypeOf(a);
  if (type != NodeTypeOf(b)) return false;
  switch (type) {
    case 1: {
      if (ElementPart(a, 0) != ElementPart(b, 0) || ElementPart(a, 1) != ElementPart(b, 1) || LocalName(a) != LocalName(b)) return false;
      uint32_t n = AttrCount(a);
      if (n != AttrCount(b)) return false;
      for (uint32_t i = 0; i < n; i++) {
        std::string ns = AttrPart(a, i, 0).value_or(""), local = *AttrPart(a, i, 2), value = AttrPart(a, i, 3).value_or("");
        const char* s;
        size_t len;
        if (!mrt_dom_get_attr_ns(tJs->host, b, ns.data(), ns.size(), local.data(), local.size(), &s, &len) || value != std::string(s, len)) {
          return false;
        }
      }
      return true;
    }
    case 7:
      if (NameOf(a) != NameOf(b)) return false;
      [[fallthrough]];
    case 3:
    case 4:
    case 8: return TextData(a) == TextData(b);
    case 10: return NameOf(a) == NameOf(b) && DoctypeIdOf(a, 0) == DoctypeIdOf(b, 0) && DoctypeIdOf(a, 1) == DoctypeIdOf(b, 1);
    default: return true;
  }
}

// Node.isEqualNode(otherNode) (DOM #dom-node-isequalnode): the two trees compared node by node, each
// node's children in order. An Attr equals an Attr of the same namespace, local name and value.
NATIVE(Node_isEqualNode) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t self, other;
  AttrInfo selfAttr, otherAttr;
  bool selfIsAttr, otherIsAttr;
  if (!ThisNodeOrAttr(cx, args, &self, &selfAttr, &selfIsAttr) ||
      !ArgNodeOrAttr(cx, args, "isEqualNode", 0, &other, &otherAttr, &otherIsAttr, true)) {
    return false;
  }
  if (!other && !otherIsAttr) {
    args.rval().setBoolean(false);
    return true;
  }
  if (selfIsAttr || otherIsAttr) {
    args.rval().setBoolean(selfIsAttr && otherIsAttr && selfAttr.ns == otherAttr.ns && selfAttr.local == otherAttr.local &&
                           AttrValue(selfAttr) == AttrValue(otherAttr));
    return true;
  }
  // (a stack of pairs, not recursion: a deep tree must not exhaust the C stack)
  std::vector<std::pair<uint32_t, uint32_t>> pairs{{self, other}};
  bool equal = true;
  while (equal && !pairs.empty()) {
    auto [a, b] = pairs.back();
    pairs.pop_back();
    if (a == b) continue;
    if (!ShallowEqual(a, b)) {
      equal = false;
      break;
    }
    uint32_t x = FirstChild(a), y = FirstChild(b);
    for (; x && y; x = NextSibling(x), y = NextSibling(y)) pairs.emplace_back(x, y);
    if (x || y) equal = false;
  }
  args.rval().setBoolean(equal);
  return true;
}

// Node.compareDocumentPosition(other) (DOM #dom-node-comparedocumentposition, as Gecko's
// nsINode::CompareDocumentPosition): the two parent chains compared from their roots, then the order
// of the two siblings where they part. An Attr is placed by its owner element, after it and before
// its children, and two Attrs of one element by the order of its attributes. Nodes of different
// trees are disconnected, ordered by their roots: a node root by its node id (ids only grow, and a
// compaction that renumbers them keeps their order, so no table is kept), a detached Attr after
// every node, by the order bridge.js gave it.
enum : int32_t {
  POSITION_DISCONNECTED = 1, POSITION_PRECEDING = 2, POSITION_FOLLOWING = 4, POSITION_CONTAINS = 8,
  POSITION_CONTAINED_BY = 16, POSITION_IMPLEMENTATION_SPECIFIC = 32
};
// (the index of an element's attribute of this namespace and local name, or -1)
static int64_t AttrIndexOf(uint32_t el, const AttrInfo& a) {
  for (uint32_t i = 0;; i++) {
    std::optional<std::string> local = AttrPart(el, i, 2);
    if (!local) return -1;
    if (*local == a.local && AttrPart(el, i, 0) == a.ns) return i;
  }
}
NATIVE(Node_compareDocumentPosition) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t self, other;
  AttrInfo attr2, attr1;
  bool isAttr2, isAttr1;
  if (!ThisNodeOrAttr(cx, args, &self, &attr2, &isAttr2) ||
      !ArgNodeOrAttr(cx, args, "compareDocumentPosition", 0, &other, &attr1, &isAttr1, false)) {
    return false;
  }
  auto result = [&](int32_t r) {
    args.rval().setInt32(r);
    return true;
  };
  if (isAttr1 == isAttr2 && (isAttr1 ? attr1.object == attr2.object : other == self)) return result(0);
  // node1 is `other`, node2 is `this`; an Attr stands for its owner element, a detached one for itself (0)
  uint32_t node1 = isAttr1 ? attr1.element : other, node2 = isAttr2 ? attr2.element : self;
  if (isAttr1 && isAttr2 && node1 && node1 == node2) {
    int64_t i1 = AttrIndexOf(node2, attr1), i2 = AttrIndexOf(node2, attr2);
    return result(POSITION_IMPLEMENTATION_SPECIFIC | (i1 >= 0 && (i2 < 0 || i1 < i2) ? POSITION_PRECEDING : POSITION_FOLLOWING));
  }
  // the roots: a node's subtree root, or a detached Attr itself
  auto rootKey = [](uint32_t node, const AttrInfo& attr) { return node ? double(SubtreeRoot(node)) : 4294967296.0 + attr.order; };
  double root1 = rootKey(node1, attr1), root2 = rootKey(node2, attr2);
  if (root1 != root2 || !node1) {
    return result(POSITION_DISCONNECTED | POSITION_IMPLEMENTATION_SPECIFIC | (root1 < root2 ? POSITION_PRECEDING : POSITION_FOLLOWING));
  }
  // one Attr's owner element is the other node
  if (node1 == node2) {
    return result(isAttr2 ? POSITION_CONTAINS | POSITION_PRECEDING : POSITION_CONTAINED_BY | POSITION_FOLLOWING);
  }
  std::vector<uint32_t> mine, theirs;
  for (uint32_t n = node2; n; n = ParentNode(n)) mine.push_back(n);
  for (uint32_t n = node1; n; n = ParentNode(n)) theirs.push_back(n);
  ptrdiff_t i = ptrdiff_t(mine.size()) - 1, j = ptrdiff_t(theirs.size()) - 1;
  while (i >= 0 && j >= 0 && mine[i] == theirs[j]) {
    i--;
    j--;
  }
  // one chain ended: that node is an ancestor of the other (an Attr's ancestors are its owner's, so
  // its owner's ancestor only precedes it)
  if (i < 0) return result(isAttr2 ? POSITION_FOLLOWING : POSITION_CONTAINED_BY | POSITION_FOLLOWING);
  if (j < 0) return result(isAttr1 ? POSITION_PRECEDING : POSITION_CONTAINS | POSITION_PRECEDING);
  for (uint32_t s = NextSibling(mine[i]); s; s = NextSibling(s)) {
    if (s == theirs[j]) return result(POSITION_FOLLOWING);
  }
  return result(POSITION_PRECEDING);
}

// DOM #locate-a-namespace and #locate-a-namespace-prefix, for lookupNamespaceURI, lookupPrefix and
// isDefaultNamespace. The search starts at the node's element (Gecko's GetNameSpaceElement): an
// element itself, a document's root element, an attribute's owner, character data's parent element,
// nothing for a fragment or a doctype. From it the inclusive ancestor elements are searched, each for
// its own namespace and prefix first, then for its declarations (attributes in the XMLNS namespace).
// Gecko looks at the declarations only (nsIContent::LookupNamespaceURIInternal, the WPT expectations
// of Node-lookupNamespaceURI.html); the DOM Standard decides here (task 3ac91).
static const char kXMLNamespace[] = "http://www.w3.org/XML/1998/namespace";
static const char kXMLNSNamespace[] = "http://www.w3.org/2000/xmlns/";
static uint32_t NamespaceElement(uint32_t node, bool isAttr, const AttrInfo& attr) {
  if (isAttr) return attr.element;
  switch (NodeTypeOf(node)) {
    case 1: return node;
    case 9:
      for (uint32_t c = FirstChild(node); c; c = NextSibling(c)) {
        if (mrt_dom_kind(tJs->host, c) == KIND_ELEMENT) return c;
      }
      return 0;
    case 10:
    case 11: return 0;
    default: {
      uint32_t parent = ParentNode(node);
      return parent && mrt_dom_kind(tJs->host, parent) == KIND_ELEMENT ? parent : 0;
    }
  }
}
static uint32_t ParentElement(uint32_t el) {
  uint32_t parent = ParentNode(el);
  return parent && mrt_dom_kind(tJs->host, parent) == KIND_ELEMENT ? parent : 0;
}
// the namespace `prefix` (none for the default namespace) stands for at element `el`
static std::optional<std::string> LocateNamespace(uint32_t el, const std::optional<std::string>& prefix) {
  if (prefix == "xml") return std::string(kXMLNamespace);
  if (prefix == "xmlns") return std::string(kXMLNSNamespace);
  for (uint32_t e = el; e; e = ParentElement(e)) {
    std::optional<std::string> ns = ElementPart(e, 0);
    if (ns && ElementPart(e, 1) == prefix) return ns;
    for (uint32_t i = 0;; i++) {
      std::optional<std::string> local = AttrPart(e, i, 2);
      if (!local) break;
      if (AttrPart(e, i, 0) != kXMLNSNamespace) continue;
      std::optional<std::string> attrPrefix = AttrPart(e, i, 1);
      if (prefix ? attrPrefix == "xmlns" && *local == *prefix : !attrPrefix && *local == "xmlns") {
        std::string value = AttrPart(e, i, 3).value_or("");
        if (value.empty()) return std::nullopt;
        return value;
      }
    }
  }
  return std::nullopt;
}
// A DOMString? argument where the empty string is null too (the prefix and namespace arguments).
static bool ArgOptionalName(JSContext* cx, JS::HandleValue v, std::optional<std::string>* out) {
  out->reset();
  if (v.isNullOrUndefined()) return true;
  std::string s;
  if (!ArgDOMString(cx, v, s)) return false;
  if (!s.empty()) *out = std::move(s);
  return true;
}
static bool OptionalString(JSContext* cx, const std::optional<std::string>& s, JS::MutableHandleValue rval) {
  if (!s) {
    rval.setNull();
    return true;
  }
  return NewString(cx, s->data(), s->size(), rval);
}

NATIVE(Node_lookupNamespaceURI) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t self;
  AttrInfo attr;
  bool isAttr;
  std::optional<std::string> prefix;
  if (!ThisNodeOrAttr(cx, args, &self, &attr, &isAttr) ||
      !ArgOptionalName(cx, args.get(0), &prefix)) {
    return false;
  }
  uint32_t el = NamespaceElement(self, isAttr, attr);
  return OptionalString(cx, el ? LocateNamespace(el, prefix) : std::nullopt, args.rval());
}

NATIVE(Node_lookupPrefix) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t self;
  AttrInfo attr;
  bool isAttr;
  std::optional<std::string> ns;
  if (!ThisNodeOrAttr(cx, args, &self, &attr, &isAttr) ||
      !ArgOptionalName(cx, args.get(0), &ns)) {
    return false;
  }
  args.rval().setNull();
  if (!ns) return true;
  for (uint32_t e = NamespaceElement(self, isAttr, attr); e; e = ParentElement(e)) {
    std::optional<std::string> prefix = ElementPart(e, 1);
    if (prefix && ElementPart(e, 0) == ns) return OptionalString(cx, prefix, args.rval());
    for (uint32_t i = 0;; i++) {
      std::optional<std::string> local = AttrPart(e, i, 2);
      if (!local) break;
      if (AttrPart(e, i, 1) == "xmlns" && AttrPart(e, i, 3).value_or("") == *ns) return OptionalString(cx, local, args.rval());
    }
  }
  return true;
}

NATIVE(Node_isDefaultNamespace) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t self;
  AttrInfo attr;
  bool isAttr;
  std::optional<std::string> ns;
  if (!ThisNodeOrAttr(cx, args, &self, &attr, &isAttr) ||
      !ArgOptionalName(cx, args.get(0), &ns)) {
    return false;
  }
  uint32_t el = NamespaceElement(self, isAttr, attr);
  args.rval().setBoolean((el ? LocateNamespace(el, std::nullopt) : std::nullopt) == ns);
  return true;
}

// Node.nodeValue: a CharacterData node's data (Text, CDATASection, ProcessingInstruction, Comment),
// set with null as the empty string ([LegacyNullToEmptyString]); null and ignored for the others. An
// Attr has its own nodeValue (bridge.js); this one, called on an Attr, reads null, as the JS did.
NATIVE(Node_nodeValue) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t self;
  AttrInfo attr;
  bool isAttr;
  if (!ThisNodeOrAttr(cx, args, &self, &attr, &isAttr)) return false;
  if (isAttr || !IsCharacterDataType(NodeTypeOf(self))) {
    args.rval().setNull();
    return true;
  }
  std::string data = TextData(self);
  return NewString(cx, data.data(), data.size(), args.rval());
}
NATIVE(Node_set_nodeValue) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t self;
  AttrInfo attr;
  bool isAttr;
  if (!ThisNodeOrAttr(cx, args, &self, &attr, &isAttr)) return false;
  AutoCEReaction ceReaction(cx);
  std::string text;
  if (!args.get(0).isNull() && !ArgDOMString(cx, args.get(0), text)) return false;
  if (!isAttr && IsCharacterDataType(NodeTypeOf(self))) SetTextContent(cx, self, text);
  args.rval().setUndefined();
  return true;
}

// Node.normalize() (DOM #dom-node-normalize): each descendant exclusive Text node in tree order, an
// empty one removed, the next ones merged into it with their live range steps. An Attr has no
// children.
NATIVE(Node_normalize) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t self;
  AttrInfo attr;
  bool isAttr;
  if (!ThisNodeOrAttr(cx, args, &self, &attr, &isAttr)) return false;
  args.rval().setUndefined();
  if (isAttr) return true;
  AutoCEReaction ceReaction(cx);
  auto dataLength = [&](uint32_t n, size_t* length) {
    JSString* s = DataString(cx, n);
    if (!s) return false;
    *length = JS_GetStringLength(s);
    return true;
  };
  auto isExclusiveText = [](uint32_t n) { return n && NodeTypeOf(n) == 3; };
  // (the next node of each level being walked, below the one walked now)
  std::vector<uint32_t> resume;
  uint32_t node = FirstChild(self);
  for (;;) {
    if (!node) {
      if (resume.empty()) break;
      node = resume.back();
      resume.pop_back();
      continue;
    }
    if (!isExclusiveText(node)) {
      resume.push_back(NextSibling(node));
      node = FirstChild(node);
      continue;
    }
    uint32_t parent = ParentNode(node);
    size_t length;
    if (!dataLength(node, &length)) return false;
    if (length == 0) {
      uint32_t next = NextSibling(node);
      RemoveChildInternal(cx, parent, node);
      node = next;
      continue;
    }
    JS::RootedString data(cx, JS_GetEmptyString(cx));
    for (uint32_t c = NextSibling(node); isExclusiveText(c); c = NextSibling(c)) {
      JS::RootedString more(cx, DataString(cx, c));
      if (!more || !(data = JS_ConcatStrings(cx, data, more))) return false;
    }
    if (JS_GetStringLength(data) && !ReplaceData(cx, node, uint32_t(length), 0, data)) return false;
    size_t merged = length;
    for (uint32_t c = NextSibling(node); isExclusiveText(c); c = NextSibling(c)) {
      LiveRangesMergeText(node, c, uint32_t(merged));
      size_t more;
      if (!dataLength(c, &more)) return false;
      merged += more;
    }
    for (uint32_t c = NextSibling(node); isExclusiveText(c);) {
      uint32_t next = NextSibling(c);
      RemoveChildInternal(cx, parent, c);
      c = next;
    }
    node = NextSibling(node);
  }
  return true;
}

// ---- ChildNode ----

// ChildNode.remove() (DOM #dom-childnode-remove, nsINode::Remove): out of its parent, if it has one,
// as removeChild takes it (a page's removeChild is not called).
NATIVE(ChildNode_remove) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  if (uint32_t parent = ParentNode(self)) RemoveChildInternal(cx, parent, self);
  args.rval().setUndefined();
  return true;
}

// ---- CharacterData (CharacterData.webidl; Gecko's CharacterData::SubstringData, SetTextInternal) ----
//
// Offsets and counts are UTF-16 units, as JS strings are; an offset past the length throws
// IndexSizeError and a count past the end is clamped. Each edit sets the data once (ReplaceData).

NATIVE(CharacterData_substringData) {
  THIS_NODE;
  uint32_t offset, count;
  if (!ArgUnsignedLong(cx, args.get(0), &offset) || !ArgUnsignedLong(cx, args.get(1), &count)) return false;
  JS::RootedString data(cx, DataString(cx, self));
  if (!data) return false;
  size_t length = JS_GetStringLength(data);
  if (offset > length) return ThrowIndexSizeError(cx);
  size_t end = count < length - offset ? offset + count : length;
  JSString* sub = JS_NewDependentString(cx, data, offset, end - offset);
  if (!sub) return false;
  args.rval().setString(sub);
  return true;
}
NATIVE(CharacterData_appendData) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  JS::RootedString data(cx, JS::ToString(cx, args.get(0)));
  if (!data) return false;
  JSString* old = DataString(cx, self);
  if (!old || !ReplaceData(cx, self, uint32_t(JS_GetStringLength(old)), 0, data)) return false;
  args.rval().setUndefined();
  return true;
}
NATIVE(CharacterData_insertData) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  uint32_t offset;
  if (!ArgUnsignedLong(cx, args.get(0), &offset)) return false;
  JS::RootedString data(cx, JS::ToString(cx, args.get(1)));
  if (!data || !ReplaceData(cx, self, offset, 0, data)) return false;
  args.rval().setUndefined();
  return true;
}
NATIVE(CharacterData_deleteData) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  uint32_t offset, count;
  if (!ArgUnsignedLong(cx, args.get(0), &offset) || !ArgUnsignedLong(cx, args.get(1), &count)) return false;
  JS::RootedString empty(cx, JS_GetEmptyString(cx));
  if (!ReplaceData(cx, self, offset, count, empty)) return false;
  args.rval().setUndefined();
  return true;
}
NATIVE(CharacterData_replaceData) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  uint32_t offset, count;
  if (!ArgUnsignedLong(cx, args.get(0), &offset) || !ArgUnsignedLong(cx, args.get(1), &count)) return false;
  JS::RootedString data(cx, JS::ToString(cx, args.get(2)));
  if (!data || !ReplaceData(cx, self, offset, count, data)) return false;
  args.rval().setUndefined();
  return true;
}

// ---- Text ----

// Text.splitText(offset) (DOM #concept-text-split, Gecko's Text::SplitText): a new node of this
// node's kind (a CDATASection's is a CDATASection) with the data after offset, inserted after this
// one with the live range steps, then this node's data cut.
static bool SplitText(JSContext* cx, uint32_t self, uint32_t offset, uint32_t* out);
NATIVE(Text_splitText) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  uint32_t offset, newNode;
  if (!ArgUnsignedLong(cx, args.get(0), &offset) || !SplitText(cx, self, offset, &newNode)) return false;
  return Wrap(cx, newNode, args.rval());
}
// (and Range.insertNode's split, native_ranges.h)
static bool SplitText(JSContext* cx, uint32_t self, uint32_t offset, uint32_t* out) {
  JS::RootedString data(cx, DataString(cx, self));
  if (!data) return false;
  size_t length = JS_GetStringLength(data);
  if (offset > length) return ThrowIndexSizeError(cx);
  JS::RootedValue rest(cx);
  JSString* restString = JS_NewDependentString(cx, data, offset, length - offset);
  if (!restString) return false;
  rest.setString(restString);
  std::string text;
  if (!ArgDOMString(cx, rest, text)) return false;
  bool cdata = mrt_dom_node_flags(tJs->host, self) & TEXT_CDATA;
  uint32_t newNode = cdata ? mrt_dom_create_node(tJs->host, 8, text.data(), text.size()) : mrt_dom_create_text(tJs->host, text.data(), text.size());
  OwnedBy(mrt_dom_node_document(tJs->host, self), newNode);
  if (uint32_t parent = ParentNode(self)) {
    if (int32_t r = InsertInternal(cx, parent, newNode, NextSibling(self))) return ThrowDOMException(cx, r);
    LiveRangesSplitText(self, newNode, offset);
  }
  JS::RootedString empty(cx, JS_GetEmptyString(cx));
  if (!ReplaceData(cx, self, offset, uint32_t(length - offset), empty)) return false;
  *out = newNode;
  return true;
}

// Text.wholeText: the data of the contiguous Text nodes (CDATASections included), in tree order.
NATIVE(Text_wholeText) {
  THIS_NODE;
  uint32_t first = self;
  for (uint32_t p = PreviousSibling(first); IsTextNode(p); p = PreviousSibling(p)) first = p;
  std::string out;
  for (uint32_t n = first; IsTextNode(n); n = NextSibling(n)) out += TextData(n);
  return NewString(cx, out.data(), out.size(), args.rval());
}

// ---- NonElementParentNode on DocumentFragment (Document's and ShadowRoot's getElementById are
// mrt_js.cpp's): the first element in tree order whose id is elementId ----

NATIVE(DocumentFragment_getElementById) {
  THIS_NODE;
  std::string id;
  if (!ArgDOMString(cx, args.get(0), id)) return false;
  return Wrap(cx, mrt_dom_get_element_by_id(tJs->host, self, id.data(), id.size()), args.rval());
}

// ---- insertion: the insertion steps, an Attr in an insertion, ChildNode and ParentNode (checkpoint 4b) ----

static bool IsAttrValue(JSContext* cx, JS::HandleValue v, bool* isAttr) {
  *isAttr = AttrObject(v) != nullptr;
  return true;
}

// The window a member belongs to (the global of its function's realm): prelude.js's `global` when the
// member was its JS function.
static JSObject* MemberGlobal(const JS::CallArgs& args) { return JS::GetNonCCWObjectGlobal(&args.callee()); }
// The document of window `global` (its `document`), 0 for none.
static uint32_t DocumentOfWindowGlobal(JSObject* global) {
  if (global == *tJs->global) return 1;
  for (auto& w : tJs->windows) {
    if (*w.global == global) return w.doc;
  }
  return 0;
}
// Node.isConnected: the shadow-including root is a document.
static bool IsNodeConnected(uint32_t node) {
  while (uint32_t parent = mrt_dom_link(tJs->host, node, LINK_SHADOW_INCLUDING_PARENT)) node = parent;
  return mrt_dom_kind(tJs->host, node) == KIND_DOCUMENT;
}
static bool IsElementNamed(uint32_t node, std::string_view name, int32_t* ns = nullptr) {
  if (!node || mrt_dom_kind(tJs->host, node) != KIND_ELEMENT) return false;
  const char* s;
  size_t len;
  int32_t n = mrt_dom_name(tJs->host, node, &s, &len);
  if (ns) *ns = n;
  return std::string_view(s, len) == name;
}
static bool IsHTMLNamed(uint32_t node, std::string_view name) {
  int32_t ns;
  return IsElementNamed(node, name, &ns) && ns == NS_HTML;
}
// The element that gives a document its title, or 0 (Document::GetTitleElement): the first <title>
// child of an SVG document's root, else the document's first HTML <title>.
static uint32_t TitleElement(uint32_t document) {
  for (uint32_t root = FirstChild(document); root; root = NextSibling(root)) {
    int32_t ns;
    if (!IsElementNamed(root, "svg", &ns) || ns != NS_SVG) continue;
    for (uint32_t c = FirstChild(root); c; c = NextSibling(c)) {
      if (IsElementNamed(c, "title", &ns) && ns == NS_SVG) return c;
    }
    return 0;
  }
  for (uint32_t n = FirstChild(document); n; n = NextInTree(n, document)) {
    if (IsHTMLNamed(n, "title")) return n;
  }
  return 0;
}
static uint32_t FirstElementChild(uint32_t node) {
  for (uint32_t c = FirstChild(node); c; c = NextSibling(c)) {
    if (mrt_dom_kind(tJs->host, c) == KIND_ELEMENT) return c;
  }
  return 0;
}
// The next node after `node` in `root`'s tree, in tree order, not into shadow trees (a selector's walk).
static uint32_t NextInLightTree(uint32_t node, uint32_t root) {
  if (uint32_t first = FirstChild(node)) return first;
  for (uint32_t n = node; n && n != root; n = ParentNode(n)) {
    if (uint32_t next = NextSibling(n)) return next;
  }
  return 0;
}
static void CallNodeHook(JSContext* cx, JS::HandleObject global, const char* hook, uint32_t node) {
  JS::RootedValue v(cx);
  if (!Wrap(cx, node, &v)) {
    JS_ClearPendingException(cx);
    return;
  }
  CallWindowHook(cx, global, hook, JS::HandleValueArray(v));
}
static bool IsScriptingDocument(uint32_t doc);
// Prepares the connected script `el` in the window of its document (Gecko: the OwnerDoc's script loader),
// whichever window's method inserted it. One in a document without a window, or whose frame is gone, does
// not run and is not fetched.
static void PrepareInsertedScript(JSContext* cx, uint32_t el) {
  uint32_t doc = mrt_dom_node_document(tJs->host, el);
  JS::RootedObject window(cx, IsScriptingDocument(doc) ? WindowGlobalForDoc(doc) : nullptr);
  if (!window) return;
  MrtJs::FrameWindow* frame = FrameWindowOf(window);
  if (!frame || !frame->Gone()) CallNodeHook(cx, window, "insertedScript", el);
}
// Starts the load of the connected <link> or <?xml-stylesheet?> PI `node`, in the window of its document
// (Gecko: the OwnerDoc's css::Loader); in `global`, the inserting method's, when it has none.
static void LoadInsertedLink(JSContext* cx, JS::HandleObject global, uint32_t node) {
  JS::RootedObject window(cx, WindowGlobalForDoc(mrt_dom_node_document(tJs->host, node)));
  if (!window) window = global;
  CallNodeHook(cx, window, "insertedLink", node);
}
// HTML's children changed steps of a script element (HTML #script-processing-model): a connected
// script of a window's document that has not started is prepared when its children change
// (__mrt.insertedScript decides; one already started does not run again).
static void ScriptChildrenChanged(JSContext* cx, uint32_t el) {
  if (IsHTMLNamed(el, "script") && IsNodeConnected(el)) PrepareInsertedScript(cx, el);
}

// HTML's insertion steps around one insertion, as DOM's insert orders them (#concept-node-insert,
// steps 7 to 11), for appendChild, insertBefore, replaceChild and replaceChildren (and so ParentNode's
// and ChildNode's methods, which insert one node). `insert` does the insertion; false when it threw.
// 1. A <link> or <?xml-stylesheet?> PI inserted by script starts its sheet's load
//    (LinkStyle::BindToTree): __mrt.insertedLink, bridge.js's service, fetches the sheet, complete at
//    once. These are the links' insertion steps, so every inserted link has its sheet before any
//    inserted script runs. The links inside a subtree that was already in the document (a move) are
//    left alone.
// 2. The parent's children changed steps (ScriptChildrenChanged).
// 3. The post-connection steps of each inserted node and its descendants, in tree order, each only
//    while it is still connected: a script of a window's document is prepared there
//    (__mrt.insertedScript), a frame gets its window (FrameInserted; the insertion defers them, and
//    FlushDeferredFrames makes the rest). So a script sees the nodes inserted with it, but not the
//    windows of the frames after it, and a script removed by an earlier one does not run.
// Scripts and links load in the window of the document they are in, not in `global`, the window of the
// method called: they differ for an element that one window made and put in the other's document.
// A script runs only in a window's document: one without a browsing context
// (createHTMLDocument's, new Document()'s) has its script loader disabled, as in Gecko.
template <typename Insert>
static bool WithInsertionSteps(JSContext* cx, JS::HandleObject global, uint32_t parent, uint32_t node, Insert insert) {
  std::vector<uint32_t> inserted;
  if (node && mrt_dom_kind(tJs->host, node) == KIND_FRAGMENT) {
    for (uint32_t c = FirstChild(node); c; c = NextSibling(c)) inserted.push_back(c);
  } else {
    inserted.push_back(node);
  }
  std::vector<bool> moved;
  for (uint32_t n : inserted) moved.push_back(n && IsNodeConnected(n));
  tJs->deferNextFrames = true;
  bool ok = insert();
  tJs->deferNextFrames = false;
  if (!ok) return false;
  std::vector<size_t> elements;  // (indexes into inserted)
  for (size_t i = 0; i < inserted.size(); i++) {
    if (inserted[i] && mrt_dom_kind(tJs->host, inserted[i]) == KIND_ELEMENT && IsNodeConnected(inserted[i])) elements.push_back(i);
  }
  // (an <?xml-stylesheet?> PI as a link: XMLStylesheetProcessingInstruction::BindToTree)
  for (size_t i = 0; i < inserted.size(); i++) {
    uint32_t n = inserted[i];
    if (n && NodeTypeOf(n) == 7 && IsNodeConnected(n) && !moved[i]) LoadInsertedLink(cx, global, n);
  }
  for (size_t i : elements) {
    uint32_t n = inserted[i];
    if (IsHTMLNamed(n, "link")) {
      LoadInsertedLink(cx, global, n);
    } else if (!moved[i] && FirstElementChild(n)) {
      std::vector<uint32_t> links;
      for (uint32_t d = NextInLightTree(n, n); d; d = NextInLightTree(d, n)) {
        if (IsHTMLNamed(d, "link")) links.push_back(d);
      }
      for (uint32_t link : links) LoadInsertedLink(cx, global, link);
    }
  }
  ScriptChildrenChanged(cx, parent);
  for (size_t i : elements) {
    uint32_t n = inserted[i];
    std::vector<uint32_t> candidates{n};
    if (FirstElementChild(n)) {
      for (uint32_t d = NextInLightTree(n, n); d; d = NextInLightTree(d, n)) {
        if (IsElementNamed(d, "script") || IsElementNamed(d, "iframe")) candidates.push_back(d);
      }
    }
    for (uint32_t el : candidates) {
      if (!IsNodeConnected(el)) continue;
      if (IsHTMLNamed(el, "script")) {
        PrepareInsertedScript(cx, el);
      } else if (IsHTMLNamed(el, "iframe")) {
        FrameInserted(cx, el);
      }
    }
  }
  FlushDeferredFrames(cx);
  return true;
}

static bool ThrowHierarchyRequestError(JSContext* cx) {
  return ThrowNamedDOMException(cx, "HierarchyRequestError", "Node cannot be inserted at the specified point in the hierarchy");
}
static bool ThrowChildNotFound(JSContext* cx) {
  return ThrowNamedDOMException(cx, "NotFoundError", "Child to insert before is not a child of this node");
}

// DOM #concept-node-ensure-pre-insertion-validity where the node or the child is an Attr, which
// is not a node of the arena (bridge.js's insertingAttr, as it was): the parent's checks (steps 1 and
// 2), then a NotFoundError for a child that is not the parent's (step 3; an Attr never is), then a
// HierarchyRequestError for an Attr node (step 4). Always throws (returns false).
static bool PreInsertAttr(JSContext* cx, uint32_t parent, JS::HandleValue nodeValue, JS::HandleValue childValue) {
  uint32_t node = NodeOf(nodeValue), child = NodeOf(childValue);
  bool nodeIsAttr = false, childIsAttr = false;
  if (!IsAttrValue(cx, nodeValue, &nodeIsAttr) || !IsAttrValue(cx, childValue, &childIsAttr)) return false;
  if (!node && !nodeIsAttr) return ThrowTypeError(cx, "Node.insertBefore: Argument 1 is not an object.");
  int type = NodeTypeOf(parent);
  if (type != 1 && type != 9 && type != 11) return ThrowHierarchyRequestError(cx);
  if (!nodeIsAttr) {
    for (uint32_t a = parent; a; a = ParentNode(a)) {
      if (a == node) return ThrowHierarchyRequestError(cx);
    }
  }
  if (!childValue.isNullOrUndefined() && (childIsAttr || ParentNode(child) != parent)) return ThrowChildNotFound(cx);
  return ThrowHierarchyRequestError(cx);
}

// Node.prototype's appendChild, insertBefore, removeChild, contains and replaceChild called on an Attr
// (not Attr.prototype's own, bridge.js's, which answer the same): an Attr is never a parent, and has
// no child. The arguments are checked first, as bridge.js's nodeArg checks them.
enum class AttrAsParent { AppendChild, InsertBefore, RemoveChild, Contains, ReplaceChild };
static bool NodeArgOrAttr(JSContext* cx, JS::HandleValue v, const char* member, unsigned n) {
  if (NodeOf(v)) return true;
  bool isAttr;
  if (!IsAttrValue(cx, v, &isAttr)) return false;
  return isAttr || ThrowTypeError(cx, "Node.%s: Argument %u is not an object.", member, n);
}
// `this` of one of those members: a node (*self), or an Attr, which this answers for (*handled).
static bool ThisParent(JSContext* cx, JS::CallArgs& args, AttrAsParent member, uint32_t* self, bool* handled) {
  *handled = false;
  if ((*self = NodeOf(args.thisv()))) return true;
  bool isAttr;
  if (!IsAttrValue(cx, args.thisv(), &isAttr)) return false;
  if (!isAttr) return ThrowNotImplementing(cx, args);
  *handled = true;
  switch (member) {
    case AttrAsParent::AppendChild:
      return NodeArgOrAttr(cx, args.get(0), "appendChild", 1) && ThrowHierarchyRequestError(cx);
    case AttrAsParent::InsertBefore:
      return NodeArgOrAttr(cx, args.get(0), "insertBefore", 1) &&
             (args.get(1).isNull() || NodeArgOrAttr(cx, args.get(1), "insertBefore", 2)) && ThrowHierarchyRequestError(cx);
    case AttrAsParent::RemoveChild:
      return NodeArgOrAttr(cx, args.get(0), "removeChild", 1) && ThrowDOMException(cx, 2);
    case AttrAsParent::ReplaceChild:
      return NodeArgOrAttr(cx, args.get(0), "replaceChild", 1) && NodeArgOrAttr(cx, args.get(1), "replaceChild", 2) &&
             ThrowHierarchyRequestError(cx);
    case AttrAsParent::Contains: {
      if (args.get(0).isNull()) {
        args.rval().setBoolean(false);
        return true;
      }
      if (!NodeArgOrAttr(cx, args.get(0), "contains", 1)) return false;
      JSObject* other = args.get(0).isObject() ? js::CheckedUnwrapStatic(&args.get(0).toObject()) : nullptr;
      JSObject* me = js::CheckedUnwrapStatic(&args.thisv().toObject());
      args.rval().setBoolean(other && other == me);
      return true;
    }
  }
  return true;
}

// Node.appendChild(node) and insertBefore(node, child) (nsINode::ReplaceOrInsertBefore), with the
// insertion steps; an Attr as the node or the child fails DOM's checks (PreInsertAttr).
static bool PreInsertMember(JSContext* cx, JS::CallArgs& args, uint32_t self, JS::HandleValue nodeValue, JS::HandleValue childValue,
                            bool hasChild) {
  bool nodeIsAttr = false, childIsAttr = false;
  if (!IsAttrValue(cx, nodeValue, &nodeIsAttr) || (hasChild && !IsAttrValue(cx, childValue, &childIsAttr))) return false;
  if (nodeIsAttr || childIsAttr) return PreInsertAttr(cx, self, nodeValue, childValue);
  AutoCEReaction ceReaction(cx);
  uint32_t node, child = 0;
  if (!ArgNode(cx, args, 0, &node) || (hasChild && !ArgNode(cx, args, 1, &child, true))) return false;
  JS::RootedObject global(cx, MemberGlobal(args));
  if (!WithInsertionSteps(cx, global, self, node, [&] {
        if (int32_t r = InsertInternal(cx, self, node, child)) return ThrowDOMException(cx, r);
        return true;
      })) {
    return false;
  }
  args.rval().set(nodeValue);
  return true;
}
NATIVE(Node_appendChild) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t self;
  bool handled;
  if (!ThisParent(cx, args, AttrAsParent::AppendChild, &self, &handled)) return false;
  if (handled) return true;
  return PreInsertMember(cx, args, self, args.get(0), JS::UndefinedHandleValue, false);
}
NATIVE(Node_insertBefore) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t self;
  bool handled;
  if (!ThisParent(cx, args, AttrAsParent::InsertBefore, &self, &handled)) return false;
  if (handled) return true;
  return PreInsertMember(cx, args, self, args.get(0), args.get(1), true);
}
// Node.removeChild(child): an Attr is no node's child (DOM #concept-node-pre-remove)
NATIVE(Node_removeChild) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t self;
  bool handled;
  if (!ThisParent(cx, args, AttrAsParent::RemoveChild, &self, &handled)) return false;
  if (handled) return true;
  AutoCEReaction ceReaction(cx);
  bool isAttr;
  if (!IsAttrValue(cx, args.get(0), &isAttr)) return false;
  if (isAttr) return ThrowDOMException(cx, 2);
  uint32_t child;
  if (!ArgNode(cx, args, 0, &child)) return false;
  if (ParentNode(child) != self) return ThrowDOMException(cx, 2);
  RemoveChildInternal(cx, self, child);
  args.rval().set(args.get(0));
  return true;
}
// Node.contains(other): an inclusive descendant; an Attr is no node's descendant
NATIVE(Node_contains) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t self;
  bool handled;
  if (!ThisParent(cx, args, AttrAsParent::Contains, &self, &handled)) return false;
  if (handled) return true;
  bool isAttr;
  if (!IsAttrValue(cx, args.get(0), &isAttr)) return false;
  if (isAttr) {
    args.rval().setBoolean(false);
    return true;
  }
  uint32_t other;
  if (!ArgNode(cx, args, 0, &other, true)) return false;
  while (other && other != self) other = ParentNode(other);
  args.rval().setBoolean(other != 0);
  return true;
}
// Node.textContent's setter, then a script's children changed steps
NATIVE(Node_set_textContent) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  std::string text;
  // (DOMString?: undefined is null too)
  if (!args.get(0).isNullOrUndefined() && !ArgDOMString(cx, args.get(0), text)) return false;
  // (HTMLStyleElement::SetTextContentInternal keeps its text node; a <script>'s textContent does not)
  if (IsHTMLNamed(self, "style")) SetTextContentReusingText(cx, self, text);
  else SetTextContent(cx, self, text);
  ScriptChildrenChanged(cx, self);
  args.rval().setUndefined();
  return true;
}

// Node.replaceChild(node, child) (DOM #concept-node-replace, as Gecko's ReplaceOrInsertBefore orders
// it), with the insertion steps; an Attr argument fails the checks that match replace's steps 1 to 4.
NATIVE(Node_replaceChild) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t self;
  bool handled;
  if (!ThisParent(cx, args, AttrAsParent::ReplaceChild, &self, &handled)) return false;
  if (handled) return true;
  AutoCEReaction ceReaction(cx);
  bool nodeIsAttr, childIsAttr;
  if (!IsAttrValue(cx, args.get(0), &nodeIsAttr) || !IsAttrValue(cx, args.get(1), &childIsAttr)) return false;
  if (nodeIsAttr || childIsAttr) return PreInsertAttr(cx, self, args.get(0), args.get(1));
  uint32_t node, child;
  if (!ArgNode(cx, args, 0, &node) || !ArgNode(cx, args, 1, &child)) return false;
  JS::RootedObject global(cx, MemberGlobal(args));
  if (!WithInsertionSteps(cx, global, self, node, [&] {
        if (int32_t r = ReplaceInternal(cx, self, node, child)) return ThrowDOMException(cx, r);
        return true;
      })) {
    return false;
  }
  args.rval().set(args.get(1));
  return true;
}

// The interface of the trampoline that is running (its slot field): ParentNode's members are on three
// interfaces, whose names their messages give.
static const char* RunningInterface(const JS::CallArgs& args) {
  return TrampolineInterface(js::GetFunctionNativeReserved(&args.callee(), TRAMPOLINE_CHECK).toInt32() & 0xffff);
}

// One argument of the variadic (Node or DOMString)... of ChildNode's and ParentNode's methods: a node,
// an Attr, or a string (Web IDL's union conversion: any other value is converted to a string).
struct NodeOrString {
  uint32_t node = 0;
  bool attr = false;
};
// DOM "convert nodes into a node" (nsINode::ConvertNodesOrStringsIntoNode): each string a Text node of
// `self`'s node document, then the one node, or a new fragment holding them all (0 for none). An Attr
// among them makes it fail as the insertion would (*attr: the one Attr, to fail later; several make
// the fragment's insertion fail now).
static bool ConvertNodes(JSContext* cx, uint32_t self, const JS::CallArgs& args, uint32_t* out, bool* attrOut) {
  *out = 0;
  *attrOut = false;
  uint32_t doc = NodeTypeOf(self) == 9 ? self : mrt_dom_node_document(tJs->host, self);
  std::vector<NodeOrString> items;
  for (unsigned i = 0; i < args.length(); i++) {
    NodeOrString item;
    if ((item.node = NodeOf(args[i]))) {
      items.push_back(item);
      continue;
    }
    if (!IsAttrValue(cx, args[i], &item.attr)) return false;
    if (!item.attr) {
      std::string text;
      if (!ArgDOMString(cx, args[i], text)) return false;
      item.node = OwnedBy(doc, mrt_dom_create_text(tJs->host, text.data(), text.size()));
    }
    items.push_back(item);
  }
  if (items.empty()) return true;
  if (items.size() == 1) {
    *out = items[0].node;
    *attrOut = items[0].attr;
    return true;
  }
  uint32_t fragment = OwnedBy(doc, mrt_dom_create_node(tJs->host, 5, nullptr, 0));
  for (const NodeOrString& item : items) {
    if (item.attr) return ThrowHierarchyRequestError(cx);
    if (int32_t r = InsertInternal(cx, fragment, item.node, 0)) return ThrowDOMException(cx, r);
  }
  *out = fragment;
  return true;
}
// Whether node `n` is one of the arguments (the viable sibling's test).
static bool AmongArgs(const JS::CallArgs& args, uint32_t n) {
  for (unsigned i = 0; i < args.length(); i++) {
    if (NodeOf(args[i]) == n) return true;
  }
  return false;
}
// The pre-insertion of the converted node with the insertion steps (an Attr fails its checks)
static bool PreInsertConverted(JSContext* cx, JS::HandleObject global, uint32_t parent, uint32_t node, bool attr, uint32_t before) {
  // (an Attr: DOM #concept-node-ensure-pre-insertion-validity step 4; the parent and the reference
  // child pass steps 1 to 3)
  if (attr) return ThrowHierarchyRequestError(cx);
  if (!node) return true;
  return WithInsertionSteps(cx, global, parent, node, [&] {
    if (int32_t r = InsertInternal(cx, parent, node, before)) return ThrowDOMException(cx, r);
    return true;
  });
}

// ChildNode (DOM #interface-childnode): Element, CharacterData and DocumentType. before and after
// insert at the viable sibling, the nearest one that is not among the arguments (they may be this
// node's own siblings, moved by the insertion); replaceWith replaces this node, unless the
// conversion took it out of its parent (it was in a fragment argument's subtree).
NATIVE(ChildNode_before) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  // (the window before rval is written: rval shares the callee's slot)
  JS::RootedObject global(cx, MemberGlobal(args));
  args.rval().setUndefined();
  uint32_t parent = ParentNode(self);
  if (!parent) return true;
  uint32_t viable = PreviousSibling(self);
  while (viable && AmongArgs(args, viable)) viable = PreviousSibling(viable);
  uint32_t node;
  bool attr;
  if (!ConvertNodes(cx, self, args, &node, &attr)) return false;
  return PreInsertConverted(cx, global, parent, node, attr, viable ? NextSibling(viable) : FirstChild(parent));
}
NATIVE(ChildNode_after) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  // (the window before rval is written: rval shares the callee's slot)
  JS::RootedObject global(cx, MemberGlobal(args));
  args.rval().setUndefined();
  uint32_t parent = ParentNode(self);
  if (!parent) return true;
  uint32_t viable = NextSibling(self);
  while (viable && AmongArgs(args, viable)) viable = NextSibling(viable);
  uint32_t node;
  bool attr;
  if (!ConvertNodes(cx, self, args, &node, &attr)) return false;
  return PreInsertConverted(cx, global, parent, node, attr, viable);
}
NATIVE(ChildNode_replaceWith) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  // (the window before rval is written: rval shares the callee's slot)
  JS::RootedObject global(cx, MemberGlobal(args));
  args.rval().setUndefined();
  uint32_t parent = ParentNode(self);
  if (!parent) return true;
  uint32_t viable = NextSibling(self);
  while (viable && AmongArgs(args, viable)) viable = NextSibling(viable);
  uint32_t node;
  bool attr;
  if (!ConvertNodes(cx, self, args, &node, &attr)) return false;
  if (ParentNode(self) != parent) return PreInsertConverted(cx, global, parent, node, attr, viable);
  if (attr) return ThrowHierarchyRequestError(cx);
  if (!node) {
    RemoveChildInternal(cx, parent, self);
    return true;
  }
  return WithInsertionSteps(cx, global, parent, node, [&] {
    if (int32_t r = ReplaceInternal(cx, parent, node, self)) return ThrowDOMException(cx, r);
    return true;
  });
}

// ParentNode (DOM #interface-parentnode): Element, Document and DocumentFragment; one converted node,
// pre-inserted once.
NATIVE(ParentNode_prepend) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  // (the window before rval is written: rval shares the callee's slot)
  JS::RootedObject global(cx, MemberGlobal(args));
  args.rval().setUndefined();
  uint32_t node;
  bool attr;
  if (!ConvertNodes(cx, self, args, &node, &attr)) return false;
  return PreInsertConverted(cx, global, self, node, attr, FirstChild(self));
}
NATIVE(ParentNode_append) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  // (the window before rval is written: rval shares the callee's slot)
  JS::RootedObject global(cx, MemberGlobal(args));
  args.rval().setUndefined();
  uint32_t node;
  bool attr;
  if (!ConvertNodes(cx, self, args, &node, &attr)) return false;
  return PreInsertConverted(cx, global, self, node, attr, 0);
}
// nsINode::ReplaceChildren: the nodes made into one, then the children removed and it appended in
// one batch that allows nested ones
NATIVE(ParentNode_replaceChildren) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  // (the window before rval is written: rval shares the callee's slot)
  JS::RootedObject global(cx, MemberGlobal(args));
  args.rval().setUndefined();
  uint32_t node;
  bool attr;
  if (!ConvertNodes(cx, self, args, &node, &attr)) return false;
  if (attr) return ThrowHierarchyRequestError(cx);
  return WithInsertionSteps(cx, global, self, node, [&] {
    if (node) {
      if (int32_t r = mrt_dom_check_insert(tJs->host, self, node, 0)) return ThrowDOMException(cx, r);
    }
    nsAutoMutationBatch mb(self, true, true);
    while (uint32_t first = FirstChild(self)) RemoveChildInternal(cx, self, first);
    mb.RemovalDone();
    if (node) {
      if (int32_t r = InsertInternal(cx, self, node, 0)) return ThrowDOMException(cx, r);
      mb.NodesAdded();
    }
    return true;
  });
}
// ParentNode.moveBefore(node, child) (DOM #dom-parentnode-movebefore): MoveInternal, which runs its
// custom element reactions itself. An Attr has its own shadow-including root, so moving one fails the
// move's first check.
NATIVE(ParentNode_moveBefore) {
  THIS_NODE;
  const char* iface = RunningInterface(args);
  uint32_t node = NodeOf(args.get(0)), child = 0;
  bool nodeIsAttr = false, childIsAttr = false;
  if (!node) {
    if (!IsAttrValue(cx, args.get(0), &nodeIsAttr)) return false;
    if (!nodeIsAttr) {
      return ThrowTypeError(cx, args.get(0).isObject() ? "%s.moveBefore: Argument 1 does not implement interface Node." : "%s.moveBefore: Argument 1 is not an object.", iface);
    }
  }
  if (!args.get(1).isNullOrUndefined() && !(child = NodeOf(args.get(1)))) {
    if (!IsAttrValue(cx, args.get(1), &childIsAttr)) return false;
    if (!childIsAttr) {
      return ThrowTypeError(cx, args.get(1).isObject() ? "%s.moveBefore: Argument 2 does not implement interface Node." : "%s.moveBefore: Argument 2 is not an object.", iface);
    }
  }
  if (nodeIsAttr) return ThrowHierarchyRequestError(cx);
  if (childIsAttr) return ThrowChildNotFound(cx);
  // (the move's checks see the reference child: node's next sibling when child is node)
  uint32_t referenceChild = child == node ? NextSibling(node) : child;
  if (int32_t r = mrt_dom_check_move(tJs->host, self, node, referenceChild)) return ThrowDOMException(cx, r);
  MoveInternal(cx, self, node, referenceChild);
  args.rval().setUndefined();
  return true;
}

// ---- DOMImplementation (checkpoint 4c; DOM #interface-domimplementation) ----
//
// One per document ([SameObject]), made in the document's window on first use: a
// kDOMImplementationClass object whose reserved slot holds its document's reflector (a JS reference,
// so no node id is kept). The documents it makes are in the same arena; one made by createDocument
// or createHTMLDocument has the URL about:blank (DOC_ABOUT_BLANK) and is wrapped in the window of the
// DOMImplementation's document (WrapForImplementation).

enum { DOMIMPL_DOCUMENT, DOMIMPL_SLOTS };
static const JSClass kDOMImplementationClass = {"DOMImplementation", JSCLASS_HAS_RESERVED_SLOTS(DOMIMPL_SLOTS)};

static bool DOMImplementation_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kDOMImplementationClass;
  return true;
}
// The associated document of the receiver (which the trampoline checked).
static uint32_t ImplementationDocument(const JS::CallArgs& args) {
  JSObject* obj = &args.thisv().toObject();
  if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
  if (!obj) return 0;
  JS::Value doc = JS::GetReservedSlot(obj, DOMIMPL_DOCUMENT);
  return doc.isObject() ? ReflectorNode(&doc.toObject()) : 0;
}

// createDocumentType(name, publicId, systemId): after the valid doctype name check
static bool DOMImplementation_createDocumentType(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t doc = ImplementationDocument(args);
  std::string name, publicId, systemId;
  if (!ArgUTF8(cx, args.get(0), name) || !ArgUTF8(cx, args.get(1), publicId) || !ArgUTF8(cx, args.get(2), systemId)) return false;
  for (char c : name) {
    if (IsHTMLWhitespaceByte(c) || c == 0 || c == '>') return ThrowNamedDOMException(cx, "InvalidCharacterError", "String contains an invalid character");
  }
  uint32_t id = mrt_dom_create_doctype(tJs->host, name.data(), name.size(), publicId.data(), publicId.size(), systemId.data(), systemId.size());
  return Wrap(cx, OwnedBy(doc ? doc : 1, id), args.rval());
}
// createDocument(namespace, qualifiedName, doctype = null) (DOM #dom-domimplementation-createdocument):
// an XMLDocument of the namespace's content type, then the internal createElementNS steps (whose
// errors leave the doctype where it was), the doctype appended, the element appended.
static bool DOMImplementation_createDocument(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t implDoc = ImplementationDocument(args);
  JS::RootedValue ns(cx), qname(cx);
  if (!args.get(0).isNullOrUndefined()) {
    JSString* str = JS::ToString(cx, args.get(0));
    if (!str) return false;
    ns.setString(str);
  }
  // ([LegacyNullToEmptyString])
  JSString* q = args.get(1).isNull() ? JS_GetEmptyString(cx) : JS::ToString(cx, args.get(1));
  if (!q) return false;
  qname.setString(q);
  JS::HandleValue doctypeValue = args.get(2);
  uint32_t doctype = 0;
  if (!doctypeValue.isNullOrUndefined()) {
    doctype = NodeOf(doctypeValue);
    if (!doctype || NodeTypeOf(doctype) != 10) {
      return ThrowTypeError(cx, doctypeValue.isObject() ? "DOMImplementation.createDocument: Argument 3 does not implement interface DocumentType."
                                                        : "DOMImplementation.createDocument: Argument 3 is not an object.");
    }
  }
  std::string nsURI;
  if (ns.isString() && !ArgUTF8(cx, ns, nsURI)) return false;
  int32_t type = nsURI == "http://www.w3.org/1999/xhtml" ? CT_XHTML : nsURI == "http://www.w3.org/2000/svg" ? CT_SVG : CT_XML;
  uint32_t doc = mrt_dom_create_document(tJs->host, DOC_XML | type | DOC_XML_INTERFACE | DOC_ABOUT_BLANK);
  JS::RootedValue element(cx);
  if (JS_GetStringLength(q) && !CreateElementNS(cx, doc, ns, qname, &element)) return false;
  if (doctype) {
    if (int32_t r = InsertInternal(cx, doc, doctype, 0)) return ThrowDOMException(cx, r);
  }
  if (uint32_t el = NodeOf(element)) {
    if (int32_t r = InsertInternal(cx, doc, el, 0)) return ThrowDOMException(cx, r);
  }
  return WrapForImplementation(cx, doc, implDoc, args.rval());
}
// createHTMLDocument(title): no title element when `title` is undefined
static bool DOMImplementation_createHTMLDocument(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t implDoc = ImplementationDocument(args);
  std::string title;
  bool hasTitle = !args.get(0).isUndefined();
  if (hasTitle && !ArgUTF8(cx, args.get(0), title)) return false;
  uint32_t id = mrt_dom_create_html_document(tJs->host, title.data(), title.size(), hasTitle);
  return WrapForImplementation(cx, id, implDoc, args.rval());
}
static bool DOMImplementation_hasFeature(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setBoolean(true);
  return true;
}
static const JSFunctionSpec kDOMImplementationFns[] = {
    JS_FN("createDocumentType", DOMImplementation_createDocumentType, 3, JSPROP_ENUMERATE),
    JS_FN("createDocument", DOMImplementation_createDocument, 2, JSPROP_ENUMERATE),
    JS_FN("createHTMLDocument", DOMImplementation_createHTMLDocument, 0, JSPROP_ENUMERATE),
    JS_FN("hasFeature", DOMImplementation_hasFeature, 0, JSPROP_ENUMERATE), JS_FS_END};

// The DOMImplementation of document reflector `docObj` (unwrapped), made the first time in the
// document's window (the current one for a windowless document) and kept in the context's WeakMap;
// with `existing`, only one already made (rval undefined when there is none). Document.implementation
// and the checkpoint loader and writer go through it, so a document has one.
static bool ImplementationOf(JSContext* cx, JS::HandleObject docObj, bool existing, JS::MutableHandleValue impl) {
  MrtJs* js = tJs;
  impl.setUndefined();
  if (!js->implementations) {
    if (existing) return true;
    JSAutoRealm ar(cx, *js->global);
    JSObject* map = JS::NewWeakMapObject(cx);
    if (!map) return false;
    js->implementations = std::make_unique<JS::PersistentRootedObject>(cx, map);
  }
  JS::RootedObject map(cx, *js->implementations);
  JS::RootedValue key(cx, JS::ObjectValue(*docObj));
  {
    JSAutoRealm ar(cx, map);
    if (!JS_WrapValue(cx, &key) || !JS::GetWeakMapEntry(cx, map, key, impl)) return false;
  }
  if (!impl.isObject() && !existing) {
    JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(docObj)), proto(cx), obj(cx);
    {
      JSAutoRealm ar(cx, global);
      JS::RootedObject ctor(cx);
      if (!EnsureInterface(cx, global, IFACE_DOM_IMPLEMENTATION, &proto, &ctor)) return false;
      obj = JS_NewObjectWithGivenProto(cx, &kDOMImplementationClass, proto);
      if (!obj) return false;
      JS::SetReservedSlot(obj, DOMIMPL_DOCUMENT, JS::ObjectValue(*docObj));
    }
    impl.setObject(*obj);
    JSAutoRealm ar(cx, map);
    if (!JS_WrapValue(cx, &key) || !JS_WrapValue(cx, impl) || !JS::SetWeakMapEntry(cx, map, key, impl)) return false;
  }
  if (impl.isObject()) impl.setObject(*js::UncheckedUnwrap(&impl.toObject()));
  return true;
}

// Document.implementation: the document's DOMImplementation ([SameObject], ImplementationOf).
NATIVE(Document_implementation) {
  THIS_NODE;
  JS::RootedValue docValue(cx);
  if (!Wrap(cx, self, &docValue)) return false;
  JS::RootedObject docObj(cx, js::CheckedUnwrapStatic(&docValue.toObject()));
  if (!docObj) return ThrowTypeError(cx, "'get implementation': no document");
  if (!ImplementationOf(cx, docObj, false, args.rval())) return false;
  return JS_WrapValue(cx, args.rval());
}

// ---- Document's Attr factories (checkpoint 4c): the names checked here, the Attr made by bridge.js's
// adapter (__mrt.newAttr) until stage 5 ----

// Document.createAttribute(localName) (Document::CreateAttribute): a detached Attr of no namespace, its
// name checked (DOM #valid-attribute-local-name: not empty, none of NUL, tab, LF, FF, CR, space, >, /,
// =) and ASCII-lowercased in an HTML document, its value "".
NATIVE(Document_createAttribute) {
  THIS_NODE;
  JSString* str = JS::ToString(cx, args.get(0));
  JSLinearString* name = str ? JS_EnsureLinearString(cx, str) : nullptr;
  if (!name) return false;
  size_t length = JS::GetLinearStringLength(name);
  bool lower = IsHTMLDocument(self);
  std::u16string chars;
  chars.reserve(length);
  for (size_t i = 0; i < length; i++) {
    char16_t c = JS::GetLinearStringCharAt(name, i);
    if (c == 0 || c == '\t' || c == '\n' || c == '\f' || c == '\r' || c == ' ' || c == '>' || c == '/' || c == '=') {
      return ThrowNamedDOMException(cx, "InvalidCharacterError", "Invalid attribute name");
    }
    chars += lower && c >= 'A' && c <= 'Z' ? char16_t(c + 32) : c;
  }
  if (chars.empty()) return ThrowNamedDOMException(cx, "InvalidCharacterError", "Invalid attribute name");
  JSString* local = JS_NewUCStringCopyN(cx, chars.data(), chars.size());
  if (!local) return false;
  JS::RootedValueArray<4> a(cx);
  a[0].set(args.thisv());
  a[1].setNull();
  a[2].setNull();
  a[3].setString(local);
  return CallAttrAdapter(cx, "newAttr", a, args.rval());
}
// Document.createAttributeNS(namespace, qualifiedName) (Document::CreateAttributeNS): DOM
// #validate-and-extract, as setAttributeNS checks, no case change.
NATIVE(Document_createAttributeNS) {
  THIS_NODE;
  std::string ns, qname, local;
  std::optional<std::string> prefix;
  if (!NamespaceArg(cx, args.get(0), ns) || !ArgUTF8(cx, args.get(1), qname)) return false;
  if (!ValidateAndExtractAttr(cx, ns, qname, prefix, local)) return false;
  JS::RootedValueArray<4> a(cx);
  a[0].set(args.thisv());
  if (ns.empty()) a[1].setNull();
  else if (!NewString(cx, ns.data(), ns.size(), a[1])) return false;
  if (!prefix) a[2].setNull();
  else if (!NewString(cx, prefix->data(), prefix->size(), a[2])) return false;
  if (!NewString(cx, local.data(), local.size(), a[3])) return false;
  return CallAttrAdapter(cx, "newAttr", a, args.rval());
}

// ---- serialization and the fragment parser (checkpoint 4d) ----
//
// HTML's fragment serialization (HTML #serialising-html-fragments, Gecko's nsHTMLContentSerializer as
// bridge.js wrote it) and nsDOMSerializer's XML serialization, over the arena's UTF-8 (in the private
// form, which NewString turns back into the string the page stored: none of the escaped characters
// is part of an escape).

static void AppendEscaped(std::string& out, const std::string& s, bool attr) {
  for (size_t i = 0; i < s.size(); i++) {
    char c = s[i];
    if (c == '&') out += "&amp;";
    else if (!attr && c == '<') out += "&lt;";
    else if (!attr && c == '>') out += "&gt;";
    else if (attr && c == '"') out += "&quot;";
    else if (c == '\xC2' && i + 1 < s.size() && s[i + 1] == '\xA0') {
      out += "&nbsp;";
      i++;
    } else out += c;
  }
}
static void AppendXMLEscaped(std::string& out, const std::string& s, bool attr) {
  for (char c : s) {
    if (c == '&') out += "&amp;";
    else if (c == '<') out += "&lt;";
    else if (c == '>') out += "&gt;";
    else if (attr && c == '"') out += "&quot;";
    else if (attr && c == '\t') out += "&#9;";
    else if (attr && c == '\n') out += "&#10;";
    else if (attr && c == '\r') out += "&#13;";
    else out += c;
  }
}
// An element of the HTMLOrForeignElement mixin's interfaces, which has dataset: an HTML, SVG or
// MathML one (MathML elements are HTMLElements here, GAPS B281)
static bool IsHTMLOrForeignElementNode(uint32_t n) {
  const char* s;
  size_t len;
  if (!n || mrt_dom_kind(tJs->host, n) != KIND_ELEMENT) return false;
  const int32_t ns = mrt_dom_name(tJs->host, n, &s, &len);
  return ns == NS_HTML || ns == NS_SVG || ns == NS_MATHML;
}
static bool IsHTMLElementNode(uint32_t n) {
  int32_t ns;
  const char* s;
  size_t len;
  if (!n || mrt_dom_kind(tJs->host, n) != KIND_ELEMENT) return false;
  ns = mrt_dom_name(tJs->host, n, &s, &len);
  return ns == NS_HTML;
}
static bool IsVoidHTML(const std::string& tag) {
  static const char* const kVoid[] = {"area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"};
  for (const char* v : kVoid) {
    if (tag == v) return true;
  }
  return false;
}
// Whether `doc` is a window's document (its scripts run): the page's or a frame window's.
static bool IsScriptingDocument(uint32_t doc) {
  if (doc == 1) return true;
  for (auto& w : tJs->windows) {
    if (w.doc == doc) return true;
  }
  return false;
}
// The raw text elements whose text is written as it is (HTML's serialization; nsContentUtils'
// nonEscapingElements: a <noscript>'s only in a document that runs scripts).
static bool IsRawTextElement(uint32_t el) {
  if (!IsHTMLElementNode(el)) return false;
  std::string tag = LocalName(el);
  static const char* const kRaw[] = {"script", "style", "xmp", "iframe", "noembed", "noframes", "plaintext"};
  for (const char* r : kRaw) {
    if (tag == r) return true;
  }
  return tag == "noscript" && IsScriptingDocument(mrt_dom_node_document(tJs->host, el));
}
// An element's qualified name ("p:local", or its local name).
static std::string QualifiedName(uint32_t el) {
  std::optional<std::string> prefix = ElementPart(el, 1);
  std::string local = LocalName(el);
  return prefix ? *prefix + ":" + local : local;
}
// An HTML <template>'s contents stand for its children (bridge.js's contentOf: in an HTML document).
static uint32_t ContentOf(uint32_t node) {
  if (IsHTMLNamed(node, "template") && IsHTMLDocument(mrt_dom_node_document(tJs->host, node))) {
    return mrt_dom_template_contents(tJs->host, node);
  }
  return node;
}

static void SerializeHTML(uint32_t node, std::string& out, bool skipNoscript) {
  switch (NodeTypeOf(node)) {
    case 1: {
      std::string tag = LocalName(node);
      bool html = IsHTMLElementNode(node);
      if (skipNoscript && html && tag == "noscript") return;
      std::optional<std::string> ns = ElementPart(node, 0);
      bool localNamed = ns == "http://www.w3.org/1999/xhtml" || ns == "http://www.w3.org/2000/svg" || ns == "http://www.w3.org/1998/Math/MathML";
      std::string name = localNamed ? tag : QualifiedName(node);
      out += '<';
      out += name;
      for (uint32_t i = 0;; i++) {
        std::optional<std::string> local = AttrPart(node, i, 2);
        if (!local) break;
        std::optional<std::string> prefix = AttrPart(node, i, 1);
        out += ' ';
        if (prefix) out += *prefix + ":";
        out += *local;
        out += "=\"";
        AppendEscaped(out, AttrPart(node, i, 3).value_or(""), true);
        out += '"';
      }
      // an is value with no `is` attribute (createElement's `is` option, a customized built-in
      // element's constructor) is written as one (HTML's fragment serializing, task 4881e)
      if (html && !tJs->ce.mIsValue.empty()) {
        auto it = tJs->ce.mIsValue.find(node);
        const char* s;
        size_t len;
        if (it != tJs->ce.mIsValue.end() && !mrt_dom_get_attr_ns(tJs->host, node, "", 0, "is", 2, &s, &len)) {
          out += " is=\"";
          AppendEscaped(out, it->second, true);
          out += '"';
        }
      }
      out += '>';
      if (html && IsVoidHTML(tag)) return;
      if (html && IsRawTextElement(node)) {
        out += TextData(node);
      } else {
        uint32_t parent = html && tag == "template" ? mrt_dom_template_contents(tJs->host, node) : node;
        for (uint32_t c = FirstChild(parent); c; c = NextSibling(c)) SerializeHTML(c, out, skipNoscript);
      }
      out += "</" + name + ">";
      return;
    }
    case 3:
    case 4: {
      // (a CDATASection is a Text node to the HTML serializer)
      uint32_t p = ParentNode(node);
      if (p && IsRawTextElement(p)) out += TextData(node);
      else AppendEscaped(out, TextData(node), false);
      return;
    }
    case 8: out += "<!--" + TextData(node) + "-->"; return;
    // (a PI ends with "?>", as Firefox 162's nsContentUtils::SerializeNodeToMarkup writes it;
    // the space is written even when the data is empty)
    case 7: out += "<?" + NameOf(node) + " " + TextData(node) + "?>"; return;
    case 10: out += "<!DOCTYPE " + NameOf(node) + ">"; return;
    default:
      for (uint32_t c = FirstChild(node); c; c = NextSibling(c)) SerializeHTML(c, out, skipNoscript);
  }
}

static const char kXHTML[] = "http://www.w3.org/1999/xhtml";
// XMLSerializer (nsDOMSerializer with nsXMLContentSerializer): an element gets an xmlns attribute
// where its namespace differs from its parent's (the XHTML one at the top); an HTML void element
// closes as "<br />", any other childless element as "<div></div>" in HTML and "<path/>" elsewhere; a
// template's contents stand for its children; text escapes & < >, attribute values also " and tab,
// newline and carriage return.
static void SerializeXML(uint32_t node, std::string& out, const std::optional<std::string>& parentNS) {
  switch (NodeTypeOf(node)) {
    case 1: {
      std::optional<std::string> ns = ElementPart(node, 0);
      bool xhtml = ns == kXHTML;
      std::string name = xhtml ? LocalName(node) : QualifiedName(node);
      out += '<';
      out += name;
      std::optional<std::string> prefix = xhtml ? std::nullopt : ElementPart(node, 1);
      std::string xmlnsName = prefix ? "xmlns:" + *prefix : "xmlns";
      std::vector<std::pair<std::string, std::string>> attrs;
      bool declared = false;
      for (uint32_t i = 0;; i++) {
        std::optional<std::string> local = AttrPart(node, i, 2);
        if (!local) break;
        std::optional<std::string> attrPrefix = AttrPart(node, i, 1);
        std::string qname = attrPrefix ? *attrPrefix + ":" + *local : *local;
        declared = declared || qname == xmlnsName;
        attrs.emplace_back(qname, AttrPart(node, i, 3).value_or(""));
      }
      if (ns != parentNS && !declared) {
        out += " " + xmlnsName + "=\"";
        AppendXMLEscaped(out, ns.value_or(""), true);
        out += '"';
      }
      for (auto& [qname, value] : attrs) {
        out += " " + qname + "=\"";
        AppendXMLEscaped(out, value, true);
        out += '"';
      }
      uint32_t parent = xhtml && LocalName(node) == "template" ? mrt_dom_template_contents(tJs->host, node) : node;
      if (!FirstChild(parent)) {
        out += xhtml ? (IsVoidHTML(LocalName(node)) ? std::string(" />") : "></" + name + ">") : std::string("/>");
        return;
      }
      out += '>';
      for (uint32_t c = FirstChild(parent); c; c = NextSibling(c)) SerializeXML(c, out, ns);
      out += "</" + name + ">";
      return;
    }
    case 3: AppendXMLEscaped(out, TextData(node), false); return;
    case 4: out += "<![CDATA[" + TextData(node) + "]]>"; return;
    case 8: out += "<!--" + TextData(node) + "-->"; return;
    case 7: {
      std::string data = TextData(node);
      out += "<?" + NameOf(node) + (data.empty() ? "" : " " + data) + "?>";
      return;
    }
    case 10: {
      std::string publicId = DoctypeIdOf(node, 0), systemId = DoctypeIdOf(node, 1);
      out += "<!DOCTYPE " + NameOf(node);
      if (!publicId.empty()) out += " PUBLIC \"" + publicId + "\"";
      if (!systemId.empty()) out += std::string(publicId.empty() ? " SYSTEM" : "") + " \"" + systemId + "\"";
      out += '>';
      return;
    }
    default:
      for (uint32_t c = FirstChild(node); c; c = NextSibling(c)) SerializeXML(c, out, parentNS);
  }
}

// HTML's style and script elements: their innerHTML is their Text children's data, as it is, and
// setting it sets their text content (HTMLStyleElement, HTMLScriptElement)
static bool IsRawTextHTML(uint32_t el) { return IsHTMLNamed(el, "style") || IsHTMLNamed(el, "script"); }

// The fragment `html` parses into in the context of element `context` (0: a <body>), its scripts
// marked never to run (nsHtml5TreeOperation's PreventExecution, prelude.js's __mrt.preventExecution,
// the scripts service's). Its custom elements' upgrades are queued here, unless it is for a
// <template>'s contents (`inert`), whose document has no registry; then it is made in that document.
static bool ParseFragment(JSContext* cx, const std::string& html, uint32_t context, uint32_t* fragment, bool inert = false) {
  *fragment = mrt_dom_parse_fragment(tJs->host, html.data(), html.size(), context, inert);
  if (!inert) EnqueueUpgradesForNewSubtree(*fragment);
  JS::RootedValueArray<1> a(cx);
  JS::RootedValue rval(cx);
  if (!Wrap(cx, *fragment, a[0])) return false;
  if (!CallMrtHook(cx, "preventExecution", a, &rval)) return !JS_IsExceptionPending(cx);
  return true;
}

// Element.innerHTML and DocumentFragment.innerHTML (a shadow root's): the children's markup
NATIVE(InnerHTML_get) {
  THIS_NODE;
  std::string out;
  if (IsRawTextHTML(self)) {
    out = OwnText(self);
  } else {
    uint32_t parent = ContentOf(self);
    for (uint32_t c = FirstChild(parent); c; c = NextSibling(c)) SerializeHTML(c, out, false);
  }
  return NewString(cx, out.data(), out.size(), args.rval());
}
// The children of `self` (a <template>'s contents) replaced by the markup in one mutation batch, for
// innerHTML and setHTMLUnsafe; a shadow root's markup is parsed in its host's context, a <template>'s
// in its own.
//
// The parse queues the new custom elements' upgrades and the removal queues the old ones'
// disconnectedCallback, so which comes first is what the page's callbacks see. innerHTML removes
// first (FragmentOrElement::SetInnerHTMLInternal); setHTMLUnsafe parses first
// (nsContentUtils::SetHTMLUnsafe).
enum class MarkupOrder { RemoveFirst, ParseFirst };
static bool ReplaceChildrenWithMarkup(JSContext* cx, uint32_t self, const std::string& html, MarkupOrder order) {
  uint32_t context = NodeTypeOf(self) == 11 ? mrt_dom_link(tJs->host, self, LINK_HOST) : self;
  uint32_t target = ContentOf(self), fragment = 0;
  // (setHTMLUnsafe's fragment is the element's own document's, also for a <template>: Firefox upgrades it)
  bool inert = target != self && order == MarkupOrder::RemoveFirst;
  auto parse = [&] { return html.empty() || ParseFragment(cx, html, context, &fragment, inert); };
  if (order == MarkupOrder::ParseFirst && !parse()) return false;
  nsAutoMutationBatch mb(target, true, false);
  while (uint32_t first = FirstChild(target)) RemoveChildInternal(cx, target, first);
  mb.RemovalDone();
  if (order == MarkupOrder::RemoveFirst && !parse()) return false;
  if (fragment) {
    if (int32_t r = InsertInternal(cx, target, fragment, 0)) return ThrowDOMException(cx, r);
  }
  mb.NodesAdded();
  return true;
}
// The innerHTML setter ([LegacyNullToEmptyString]): a style or script element gets the text.
NATIVE(InnerHTML_set) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  std::string html;
  if (!args.get(0).isNull() && !ArgDOMString(cx, args.get(0), html)) return false;
  args.rval().setUndefined();
  if (IsRawTextHTML(self)) {
    SetTextContentReusingText(cx, self, html);
    ScriptChildrenChanged(cx, self);
    return true;
  }
  return ReplaceChildrenWithMarkup(cx, self, html, MarkupOrder::RemoveFirst);
}
// Element.setHTMLUnsafe(html) (its options and declarative shadow roots are not built, GAPS B306)
NATIVE(Element_setHTMLUnsafe) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  std::string html;
  if (!ArgDOMString(cx, args.get(0), html)) return false;
  args.rval().setUndefined();
  return ReplaceChildrenWithMarkup(cx, self, html, MarkupOrder::ParseFirst);
}
// Element.outerHTML: the element's own markup
NATIVE(Element_outerHTML) {
  THIS_NODE;
  std::string out;
  SerializeHTML(self, out, false);
  return NewString(cx, out.data(), out.size(), args.rval());
}
// Element::SetOuterHTML: parsed in its parent's context (a <body> for a fragment's child), the element
// replaced by the fragment in one replaceChild (one childList record); a child of the document cannot
// be replaced.
NATIVE(Element_set_outerHTML) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  JS::RootedObject global(cx, MemberGlobal(args));
  std::string html;
  if (!args.get(0).isNull() && !ArgDOMString(cx, args.get(0), html)) return false;
  args.rval().setUndefined();
  uint32_t parent = ParentNode(self);
  if (!parent) return true;
  if (NodeTypeOf(parent) == 9) return ThrowNamedDOMException(cx, "NoModificationAllowedError", "Modifications are not allowed for this document");
  uint32_t fragment;
  if (!ParseFragment(cx, html, NodeTypeOf(parent) == 1 ? parent : 0, &fragment)) return false;
  return WithInsertionSteps(cx, global, parent, fragment, [&] {
    if (int32_t r = ReplaceInternal(cx, parent, fragment, self)) return ThrowDOMException(cx, r);
    return true;
  });
}

// DOM #insert-adjacent: null when the element has no parent for beforebegin or afterend, a SyntaxError
// for any other position (ASCII case-insensitive). *inserted: whether it was inserted.
static bool InsertAdjacent(JSContext* cx, JS::HandleObject global, uint32_t el, JS::HandleValue whereValue, const std::string& where,
                           uint32_t node, bool* inserted) {
  *inserted = false;
  std::string w = where;
  for (char& c : w) c = c >= 'A' && c <= 'Z' ? char(c + 32) : c;
  uint32_t parent, before;
  if (w == "beforebegin") {
    if (!(parent = ParentNode(el))) return true;
    before = el;
  } else if (w == "afterbegin") {
    parent = el;
    before = FirstChild(el);
  } else if (w == "beforeend") {
    parent = el;
    before = 0;
  } else if (w == "afterend") {
    if (!(parent = ParentNode(el))) return true;
    before = NextSibling(el);
  } else {
    JS::RootedString str(cx, JS::ToString(cx, whereValue));
    JS::UniqueChars chars = str ? JS_EncodeStringToUTF8(cx, str) : nullptr;
    return ThrowNamedDOMException(cx, "SyntaxError", "Element.insertAdjacent: '%s' is not a valid position", chars ? chars.get() : "");
  }
  *inserted = true;
  return WithInsertionSteps(cx, global, parent, node, [&] {
    if (int32_t r = InsertInternal(cx, parent, node, before)) return ThrowDOMException(cx, r);
    return true;
  });
}
// Element::InsertAdjacentHTML: the context is the parent for beforebegin and afterend, else the
// element; an <html> element of an HTML document parses as a <body>
NATIVE(Element_insertAdjacentHTML) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  JS::RootedObject global(cx, MemberGlobal(args));
  std::string where, html;
  if (!ArgUTF8(cx, args.get(0), where) || !ArgDOMString(cx, args.get(1), html)) return false;
  std::string position = where;
  for (char& c : position) c = c >= 'A' && c <= 'Z' ? char(c + 32) : c;
  uint32_t context = position == "beforebegin" || position == "afterend" ? ParentNode(self) : self;
  if (context && NodeTypeOf(context) == 9) {
    return ThrowNamedDOMException(cx, "NoModificationAllowedError", "Modifications are not allowed for this document");
  }
  if (!context || NodeTypeOf(context) != 1 || IsHTMLNamed(context, "html")) context = 0;
  uint32_t fragment;
  if (!ParseFragment(cx, html, context, &fragment)) return false;
  JS::RootedValue whereValue(cx, args.get(0));
  bool inserted;
  if (!InsertAdjacent(cx, global, self, whereValue, where, fragment, &inserted)) return false;
  args.rval().setUndefined();
  return true;
}
NATIVE(Element_insertAdjacentElement) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  JS::RootedObject global(cx, MemberGlobal(args));
  std::string where;
  if (!ArgUTF8(cx, args.get(0), where)) return false;
  JS::HandleValue elValue = args.get(1);
  uint32_t el = NodeOf(elValue);
  if (!el || NodeTypeOf(el) != 1) {
    return ThrowTypeError(cx, elValue.isObject() ? "Element.insertAdjacentElement: Argument 2 does not implement interface Element."
                                                 : "Element.insertAdjacentElement: Argument 2 is not an object.");
  }
  JS::RootedValue whereValue(cx, args.get(0)), result(cx, elValue);
  bool inserted;
  if (!InsertAdjacent(cx, global, self, whereValue, where, el, &inserted)) return false;
  if (inserted) args.rval().set(result);
  else args.rval().setNull();
  return true;
}
NATIVE(Element_insertAdjacentText) {
  THIS_NODE;
  AutoCEReaction ceReaction(cx);
  JS::RootedObject global(cx, MemberGlobal(args));
  std::string where, text;
  if (!ArgUTF8(cx, args.get(0), where) || !ArgDOMString(cx, args.get(1), text)) return false;
  uint32_t node = OwnedBy(mrt_dom_node_document(tJs->host, self), mrt_dom_create_text(tJs->host, text.data(), text.size()));
  JS::RootedValue whereValue(cx, args.get(0));
  bool inserted;
  if (!InsertAdjacent(cx, global, self, whereValue, where, node, &inserted)) return false;
  args.rval().setUndefined();
  return true;
}

// The prototype of an object a registry constructor makes for NewTarget (Web IDL
// #internally-create-a-new-object-implementing-the-interface steps 3 and 4): NewTarget's "prototype"
// when it is an object, else interface `iface`'s prototype in NewTarget's own realm
// (GetFunctionRealm), wrapped for the current one.
static bool NewTargetPrototype(JSContext* cx, JS::HandleObject newTarget, int iface, JS::MutableHandleObject proto) {
  JS::RootedValue p(cx);
  if (!JS_GetProperty(cx, newTarget, "prototype", &p)) return false;
  if (p.isObject()) {
    proto.set(&p.toObject());
  } else {
    JS::Realm* realm = JS::GetFunctionRealm(cx, newTarget);
    if (!realm) return false;
    JS::RootedObject global(cx, JS::GetRealmGlobalOrNull(realm)), ctor(cx);
    // (a realm without the registry, a sandbox's: the current one's)
    if (!global || JSCLASS_RESERVED_SLOTS(JS::GetClass(global)) <= SLOT_NATIVE_BINDINGS) global = JS::CurrentGlobalOrNull(cx);
    if (!EnsureInterface(cx, global, iface, proto, &ctor)) return false;
  }
  return JS_WrapObject(cx, proto);
}

// XMLSerializer, a registry interface (its object has no state)
static const JSClass kXMLSerializerClass = {"XMLSerializer", 0};
static bool XMLSerializer_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kXMLSerializerClass;
  return true;
}
// new XMLSerializer(): new.target's prototype (a subclass's), its realm's
static bool XMLSerializer_constructor(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  if (!args.isConstructing()) return ThrowTypeError(cx, "XMLSerializer constructor: 'new' is required");
  JS::RootedObject newTarget(cx, &args.newTarget().toObject()), proto(cx);
  if (!NewTargetPrototype(cx, newTarget, IFACE_XML_SERIALIZER, &proto)) return false;
  JSObject* obj = JS_NewObjectWithGivenProto(cx, &kXMLSerializerClass, proto);
  if (!obj) return false;
  args.rval().setObject(*obj);
  return true;
}
// serializeToString(root): an Attr has no children, so its markup is ""
static bool XMLSerializer_serializeToString(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::HandleValue v = args.get(0);
  uint32_t node = NodeOf(v);
  if (!node) {
    bool isAttr = false;
    if (!IsAttrValue(cx, v, &isAttr)) return false;
    if (!isAttr) {
      return ThrowTypeError(cx, v.isObject() ? "XMLSerializer.serializeToString: Argument 1 does not implement interface Node."
                                             : "XMLSerializer.serializeToString: Argument 1 is not an object.");
    }
    args.rval().setString(JS_GetEmptyString(cx));
    return true;
  }
  std::string out;
  SerializeXML(node, out, std::nullopt);
  return NewString(cx, out.data(), out.size(), args.rval());
}
static const JSFunctionSpec kXMLSerializerFns[] = {
    JS_FN("serializeToString", XMLSerializer_serializeToString, 1, JSPROP_ENUMERATE), JS_FS_END};

// __mrtSerialize(node, skipNoscript): the node's HTML markup (bridge.js's render; deleted from the
// window once bridge.js has it).
static bool Global_mrtSerialize(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t node;
  if (!ArgNode(cx, args, 0, &node)) return false;
  std::string out;
  SerializeHTML(node, out, JS::ToBoolean(args.get(1)));
  return NewString(cx, out.data(), out.size(), args.rval());
}

// ---- document.open, write, writeln and close; DOMParser (checkpoint 4e) ----
//
// HTML #dynamic-markup-insertion as Gecko's Document::Open, WriteCommon and Close. A document's active
// parser is the arena's (mrt_dom_write_parser): the page's load parser until the page is parsed, or
// the script-created parser document.open made, until document.close's end of input is parsed. The
// insertion point is defined in a script-created parser, and in the load's parser while it runs a
// parser-blocking script (its script nesting level, which bridge.js's parserScript counts). There a
// write inserts its text and parses it at once, up to the end of that text, as nsHtml5Parser::Parse
// does: the nodes are in the document when write returns, and each script in it runs where it is,
// through the document's window's scripts service (__mrt.parserScript; no script runs in a document
// without a window). An external classic script in the written text blocks the parser instead (Gecko's
// pending parsing-blocking script): the write returns with the rest of its text not parsed, text
// written meanwhile is kept in order, and bridge.js's blockParser runs the script in a task of its own
// once it has loaded, after which the parser goes on (ResumeBlockedParser). In the load's parser it
// runs when the writing script has returned (mrt_js_parser_blocked_script). Elsewhere a write is
// ignored while an external or module script runs (Gecko's ignore-destructive-writes counter, which
// bridge.js's runScriptElement counts), else it stops that parser and opens the document.

enum WriteParserOp { WP_HAS, WP_BEGIN, WP_INSERT, WP_RESUME, WP_END, WP_STOP };
static const int32_t kMaxWriteDepth = 20;  // (Gecko's NS_MAX_DOCUMENT_WRITE_DEPTH)

static int64_t WriteParser(int32_t op, uint32_t doc, const std::string& text = std::string(), uint32_t limit = 0) {
  return mrt_dom_write_parser(tJs->host, op, doc, text.data(), text.size(), limit);
}
static MrtJs::WriteState WriteStateOf(uint32_t doc) {
  auto it = tJs->writeStates.find(doc);
  return it == tJs->writeStates.end() ? MrtJs::WriteState() : it->second;
}
// Document `doc`'s parser is blocked at script element `script`, or with 0 no longer.
static void SetParserBlocked(uint32_t doc, uint32_t script) {
  if (script) tJs->writeStates[doc].blocked = script;
  else if (auto it = tJs->writeStates.find(doc); it != tJs->writeStates.end()) it->second.blocked = 0;
  EraseIdleWriteState(doc);
}
// Stops document `doc`'s parser, if it has one, and forgets the script it is blocked at (Gecko's
// Terminate, which cancels the pending parsing-blocking script).
static void StopParser(uint32_t doc) {
  WriteParser(WP_STOP, doc);
  SetParserBlocked(doc, 0);
}
// The window of document `doc` (its defaultView), or null.
static JSObject* WindowOfDocument(uint32_t doc) { return IsScriptingDocument(doc) ? WindowGlobalForDoc(doc) : nullptr; }

// Parses document `doc`'s input down to `limit` pieces (what the insert returned, 0 for all of it),
// running each script the parser pops before going on, until one blocks the parser. Nothing while the
// parser is blocked.
static bool ParseWritten(JSContext* cx, uint32_t doc, uint32_t limit) {
  if (WriteStateOf(doc).blocked) return true;
  if (WriteStateOf(doc).level > kMaxWriteDepth) {
    JS_ReportErrorASCII(cx, "document.write: too much recursion");
    return false;
  }
  tJs->writeStates[doc].level++;
  for (;;) {
    int64_t script = WriteParser(WP_RESUME, doc, std::string(), limit);
    JS::RootedObject parserGlobal(cx, WindowGlobalForDoc(doc));
    ParserStopped(tJs, parserGlobal, tJs->callbackDepth == 0);
    if (script <= 0) break;
    JS::RootedObject window(cx, WindowOfDocument(doc));
    if (window) CallNodeHook(cx, window, "writtenScript", uint32_t(script));
    if (WriteStateOf(doc).blocked) break;
  }
  tJs->writeStates[doc].level--;
  EraseIdleWriteState(doc);
  return true;
}
// The script that blocked document `doc`'s script-created parser has run: the parser goes on, unless
// that script blocked it again; at the end of a closed document's input, what document.close does.
static bool ResumeBlockedParser(JSContext* cx, uint32_t doc) {
  if (WriteParser(WP_HAS, doc) != 2 || WriteStateOf(doc).blocked) return true;
  if (!ParseWritten(cx, doc, 0)) return false;
  if (WriteParser(WP_HAS, doc)) return true;
  JS::RootedObject window(cx, WindowOfDocument(doc));
  if (window) CallNodeHook(cx, window, "writtenDocumentClosed", doc);
  return true;
}
static bool CheckHTMLDocument(JSContext* cx, uint32_t doc) {
  if (IsHTMLDocument(doc)) return true;
  return ThrowNamedDOMException(cx, "InvalidStateError", "The operation is not supported on an XML document");
}
// Document::Open: an active parser running a script makes it a no-op (step 5); otherwise that parser
// stops, the children go and a script-created parser begins.
static bool OpenDocument(JSContext* cx, uint32_t doc) {
  if (!CheckHTMLDocument(cx, doc)) return false;
  int64_t kind = WriteParser(WP_HAS, doc);
  if (kind && WriteStateOf(doc).nesting > 0) return true;
  if (kind) StopParser(doc);
  AutoCEReaction ceReaction(cx);
  while (uint32_t first = FirstChild(doc)) RemoveChildInternal(cx, doc, first);
  WriteParser(WP_BEGIN, doc);
  JS::RootedObject window(cx, WindowOfDocument(doc));
  if (window) {
    JS::RootedValueArray<2> hookArgs(cx);
    JSObject* caller = JS::GetScriptedCallerGlobal(cx);
    hookArgs[1].setObjectOrNull(caller ? js::ToWindowProxyIfWindow(caller) : nullptr);
    if (Wrap(cx, doc, hookArgs[0])) CallWindowHook(cx, window, "documentOpened", hookArgs);
    else JS_ClearPendingException(cx);
  }
  return true;
}
NATIVE(Document_open) {
  THIS_NODE;
  if (!OpenDocument(cx, self)) return false;
  args.rval().set(args.thisv());
  return true;
}
static bool HasBlobURLs();
// document `doc`'s parser is blocked at a script: tells bridge.js what the written text behind it loads,
// as the page may revoke a blob: URL in it before the parser gets there (nsHtml5Parser::Parse gives that
// text to its speculative tokenizer). `after`: how many pieces of the input come after the written text
static void ScanWrittenAhead(JSContext* cx, uint32_t doc, uint32_t after) {
  if (!WriteStateOf(doc).blocked || !HasBlobURLs()) return;
  JS::RootedObject window(cx, WindowOfDocument(doc));
  if (!window) return;
  const char* found;
  size_t len;
  mrt_dom_scan_pending(tJs->host, doc, after, &found, &len);
  if (!len) return;
  JS::RootedValueArray<1> hookArgs(cx);
  if (NewString(cx, found, len, hookArgs[0])) CallWindowHook(cx, window, "writtenAhead", hookArgs);
  else JS_ClearPendingException(cx);
}
// Document::WriteCommon: the arguments' strings joined, then `suffix`
static bool DocumentWrite(JSContext* cx, JS::CallArgs& args, uint32_t doc, const char* suffix) {
  JS::RootedString joined(cx, JS_GetEmptyString(cx));
  for (unsigned i = 0; i < args.length(); i++) {
    JS::RootedString part(cx, JS::ToString(cx, args[i]));
    if (!part || !(joined = JS_ConcatStrings(cx, joined, part))) return false;
  }
  std::string text;
  JS::RootedValue joinedValue(cx, JS::StringValue(joined));
  if (!ArgDOMString(cx, joinedValue, text)) return false;
  text += suffix;
  args.rval().setUndefined();
  if (!CheckHTMLDocument(cx, doc)) return false;
  int64_t kind = WriteParser(WP_HAS, doc);
  if (kind == 1 && WriteStateOf(doc).nesting == 0) {
    // the insertion point is undefined
    if (WriteStateOf(doc).ignore) return true;
    StopParser(doc);
    kind = 0;
  }
  if (!kind) {
    if (WriteStateOf(doc).ignore) return true;
    if (!OpenDocument(cx, doc)) return false;
    if (WriteParser(WP_HAS, doc) != 2) return true;
  }
  // (a blocked parser's text not parsed yet comes first, up to the insertion point of the script that
  // runs; from outside the parser's scripts, all of it)
  const MrtJs::WriteState st = WriteStateOf(doc);
  const uint32_t after = !st.blocked ? UINT32_MAX : st.points.empty() ? 0 : st.points.back();
  int64_t limit = WriteParser(WP_INSERT, doc, text, after);
  if (limit < 0) return true;
  if (!ParseWritten(cx, doc, uint32_t(limit))) return false;
  // (a parser that was blocked already has the older written text before this one)
  ScanWrittenAhead(cx, doc, st.blocked ? after : uint32_t(limit));
  return true;
}
NATIVE(Document_write) {
  THIS_NODE;
  return DocumentWrite(cx, args, self, "");
}
NATIVE(Document_writeln) {
  THIS_NODE;
  return DocumentWrite(cx, args, self, "\n");
}
// Document::Close: the end of a script-created parser's input parsed, once no script blocks it; then
// the window's side (prelude.js's writtenDocumentClosed: its deferred scripts and load events, in a task).
NATIVE(Document_close) {
  THIS_NODE;
  JS::RootedObject global(cx, MemberGlobal(args));
  args.rval().setUndefined();
  if (!CheckHTMLDocument(cx, self)) return false;
  if (WriteParser(WP_HAS, self) != 2) return true;
  WriteParser(WP_END, self);
  if (!ParseWritten(cx, self, 0)) return false;
  if (WriteParser(WP_HAS, self)) return true;
  CallNodeHook(cx, global, "writtenDocumentClosed", self);
  return true;
}

// DOMParser (dom/base/DOMParser.cpp), a registry interface: text/html into a new document, scripts
// not run and no declarative shadow roots; the XML types into an XMLDocument by mrt-dom's XML parser
// (its error document when the string is not well-formed, with the document's URL as its location).
// A document it makes belongs to the parser's window (Web IDL's [NewObject] in the receiver's realm).
static const JSClass kDOMParserClass = {"DOMParser", 0};
static bool DOMParser_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kDOMParserClass;
  return true;
}
static bool DOMParser_constructor(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  if (!args.isConstructing()) return ThrowTypeError(cx, "DOMParser constructor: 'new' is required");
  JS::RootedObject newTarget(cx, &args.newTarget().toObject()), proto(cx);
  if (!NewTargetPrototype(cx, newTarget, IFACE_DOM_PARSER, &proto)) return false;
  JSObject* obj = JS_NewObjectWithGivenProto(cx, &kDOMParserClass, proto);
  if (!obj) return false;
  args.rval().setObject(*obj);
  return true;
}
static bool DOMParser_parseFromString(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  // (the parser's window: the trampoline checked the receiver)
  JSObject* self = &args.thisv().toObject();
  if (js::IsCrossCompartmentWrapper(self)) self = js::CheckedUnwrapStatic(self);
  if (!self) return ThrowTypeError(cx, "DOMParser.parseFromString: no parser");
  JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(self));
  std::string src, type;
  if (!ArgDOMString(cx, args.get(0), src) || !ArgUTF8(cx, args.get(1), type)) return false;
  static const char* const kTypes[] = {"text/html", "text/xml", "application/xml", "application/xhtml+xml", "image/svg+xml"};
  bool known = false;
  for (const char* t : kTypes) known = known || type == t;
  if (!known) {
    return ThrowTypeError(cx, "DOMParser.parseFromString: '%s' (value of argument 2) is not a valid value for enumeration SupportedType.",
                          type.c_str());
  }
  JS::RootedValue doc(cx);
  {
    JSAutoRealm ar(cx, global);
    uint32_t id;
    if (type == "text/html") {
      id = mrt_dom_parse_document(tJs->host, src.data(), src.size());
    } else {
      // (the window's document's URL, as the JS read it)
      JS::RootedValue document(cx), url(cx);
      std::string urlText;
      if (!JS_GetProperty(cx, global, "document", &document)) return false;
      if (document.isObject()) {
        JS::RootedObject documentObj(cx, &document.toObject());
        if (!JS_GetProperty(cx, documentObj, "URL", &url) || !ArgUTF8(cx, url, urlText)) return false;
      }
      id = mrt_dom_parse_typed_document(tJs->host, src.data(), src.size(), type.data(), type.size(), urlText.data(), urlText.size(), false,
                                        false);
    }
    if (!Wrap(cx, id, &doc)) return false;
    JS::RootedValueArray<1> a(cx);
    a[0].set(doc);
    JS::RootedValue ignored(cx);
    if (!CallMrtHook(cx, "preventExecution", a, &ignored) && JS_IsExceptionPending(cx)) return false;
  }
  args.rval().set(doc);
  return JS_WrapValue(cx, args.rval());
}
static const JSFunctionSpec kDOMParserFns[] = {JS_FN("parseFromString", DOMParser_parseFromString, 2, JSPROP_ENUMERATE), JS_FS_END};

// NodeList, HTMLCollection and the members that make them (stage 5, task e9dce)
#include "native_lists.h"
// Attr, NamedNodeMap and Element's attribute-node members (stage 5e)
#include "native_attrs.h"
// CSSStyleDeclaration, CSSStyleProperties, element.style and getComputedStyle (stage 6a)
#include "native_style.h"
// HTML's members on the node interfaces: the event handler IDL attributes (stage 6b)
#include "native_html.h"
// AbstractRange, StaticRange, Range and Document.createRange (stage 7a)
#include "native_ranges.h"
// NodeFilter, NodeIterator, TreeWalker, createNodeIterator and createTreeWalker (stage 7b)
#include "native_traversal.h"
// Selection (stage 7e)
#include "native_selection.h"

// (native_xpath.h, included later by mrt_js.cpp)
static bool Document_createExpression(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Document_createNSResolver(JSContext* cx, unsigned argc, JS::Value* vp);
static bool Document_evaluate(JSContext* cx, unsigned argc, JS::Value* vp);

// ---- where the JS glue defined them ----

// The members above, by interface and name: what __mrtNodeMember puts on the interface's prototype.
struct NodeMember {
  int slot;
  const char* name;
  JSNative fn;      // an operation, or an attribute's getter
  JSNative setter;  // (an attribute's)
  uint16_t nargs;
  bool attribute;
  int8_t required = -1;  // the required argument count when it is not nargs (insertAdjacentHTML: none, as the JS had)
};
static const NodeMember kNodeMembers[] = {
    {SLOT_NODE, "normalize", Node_normalize, nullptr, 0, false},
    {SLOT_NODE, "nodeValue", Node_nodeValue, Node_set_nodeValue, 0, true},
    {SLOT_NODE, "isSameNode", Node_isSameNode, nullptr, 1, false},
    {SLOT_NODE, "isEqualNode", Node_isEqualNode, nullptr, 1, false},
    {SLOT_NODE, "compareDocumentPosition", Node_compareDocumentPosition, nullptr, 1, false},
    {SLOT_NODE, "lookupPrefix", Node_lookupPrefix, nullptr, 1, false},
    {SLOT_NODE, "lookupNamespaceURI", Node_lookupNamespaceURI, nullptr, 1, false},
    {SLOT_NODE, "isDefaultNamespace", Node_isDefaultNamespace, nullptr, 1, false},
    {SLOT_ELEMENT, "remove", ChildNode_remove, nullptr, 0, false},
    {SLOT_CHARACTER_DATA, "remove", ChildNode_remove, nullptr, 0, false},
    {SLOT_DOCUMENT_TYPE, "remove", ChildNode_remove, nullptr, 0, false},
    {SLOT_CHARACTER_DATA, "substringData", CharacterData_substringData, nullptr, 2, false},
    {SLOT_CHARACTER_DATA, "appendData", CharacterData_appendData, nullptr, 1, false},
    {SLOT_CHARACTER_DATA, "insertData", CharacterData_insertData, nullptr, 2, false},
    {SLOT_CHARACTER_DATA, "deleteData", CharacterData_deleteData, nullptr, 2, false},
    {SLOT_CHARACTER_DATA, "replaceData", CharacterData_replaceData, nullptr, 3, false},
    {SLOT_TEXT, "splitText", Text_splitText, nullptr, 1, false},
    {SLOT_TEXT, "wholeText", Text_wholeText, nullptr, 0, true},
    {SLOT_DOCUMENT_FRAGMENT, "getElementById", DocumentFragment_getElementById, nullptr, 1, false},
    {SLOT_NODE, "replaceChild", Node_replaceChild, nullptr, 2, false},
    {SLOT_DOCUMENT, "implementation", Document_implementation, nullptr, 0, true},
    {SLOT_DOCUMENT, "createAttribute", Document_createAttribute, nullptr, 1, false},
    {SLOT_DOCUMENT, "createAttributeNS", Document_createAttributeNS, nullptr, 2, false},
    {SLOT_ELEMENT, "innerHTML", InnerHTML_get, InnerHTML_set, 0, true},
    {SLOT_DOCUMENT_FRAGMENT, "innerHTML", InnerHTML_get, InnerHTML_set, 0, true},
    {SLOT_ELEMENT, "setHTMLUnsafe", Element_setHTMLUnsafe, nullptr, 1, false},
    {SLOT_ELEMENT, "outerHTML", Element_outerHTML, Element_set_outerHTML, 0, true},
    {SLOT_ELEMENT, "insertAdjacentHTML", Element_insertAdjacentHTML, nullptr, 2, false, 0},
    {SLOT_ELEMENT, "insertAdjacentElement", Element_insertAdjacentElement, nullptr, 2, false},
    {SLOT_ELEMENT, "insertAdjacentText", Element_insertAdjacentText, nullptr, 2, false},
    {SLOT_DOCUMENT, "open", Document_open, nullptr, 0, false},
    {SLOT_DOCUMENT, "write", Document_write, nullptr, 0, false},
    {SLOT_DOCUMENT, "writeln", Document_writeln, nullptr, 0, false},
    {SLOT_DOCUMENT, "close", Document_close, nullptr, 0, false},
    // (the lists, native_lists.h)
    {SLOT_DOCUMENT, "forms", Document_collection<0>, nullptr, 0, true},
    {SLOT_DOCUMENT, "images", Document_collection<1>, nullptr, 0, true},
    {SLOT_DOCUMENT, "links", Document_collection<2>, nullptr, 0, true},
    {SLOT_DOCUMENT, "scripts", Document_collection<3>, nullptr, 0, true},
    {SLOT_DOCUMENT, "embeds", Document_collection<4>, nullptr, 0, true},
    {SLOT_DOCUMENT, "plugins", Document_collection<5>, nullptr, 0, true},
    {SLOT_DOCUMENT, "anchors", Document_collection<6>, nullptr, 0, true},
    {SLOT_DOCUMENT, "getElementsByName", Document_getElementsByName, nullptr, 1, false},
    {SLOT_HTML_ELEMENT, "dataset", HTMLElement_dataset, nullptr, 0, true},
    {SLOT_SVG_ELEMENT, "dataset", HTMLElement_dataset, nullptr, 0, true},
    {SLOT_DOCUMENT, "all", Document_all, nullptr, 0, true},
    {SLOT_ELEMENT, "classList", Element_tokenList<0>, Element_set_tokenList<0>, 0, true},
    {SLOT_ELEMENT, "part", Element_tokenList<1>, Element_set_tokenList<1>, 0, true},
    // (Attr and NamedNodeMap, native_attrs.h)
    {SLOT_ELEMENT, "getAttributeNode", Element_getAttributeNode, nullptr, 1, false},
    {SLOT_ELEMENT, "getAttributeNodeNS", Element_getAttributeNodeNS, nullptr, 2, false},
    {SLOT_ELEMENT, "setAttributeNode", Element_setAttributeNode<false>, nullptr, 1, false},
    {SLOT_ELEMENT, "setAttributeNodeNS", Element_setAttributeNode<true>, nullptr, 1, false},
    {SLOT_ELEMENT, "removeAttributeNode", Element_removeAttributeNode, nullptr, 1, false},
    {SLOT_ELEMENT, "attributes", Element_attributes, nullptr, 0, true},
    {SLOT_ELEMENT, "toggleAttribute", Element_toggleAttribute, nullptr, 1, false},
    // (element.style, native_style.h)
    {SLOT_HTML_ELEMENT, "style", Element_style, Element_set_style, 0, true},
    {SLOT_SVG_ELEMENT, "style", Element_style, Element_set_style, 0, true},
    // (Document.createRange, native_ranges.h)
    {SLOT_DOCUMENT, "createEvent", Document_createEvent, nullptr, 1, false},
    {SLOT_DOCUMENT, "createRange", Document_createRange, nullptr, 0, false},
    // (native_traversal.h)
    {SLOT_DOCUMENT, "createNodeIterator", Document_createTraversal<true>, nullptr, 1, false},
    {SLOT_DOCUMENT, "createTreeWalker", Document_createTraversal<false>, nullptr, 1, false},
    // (XPathEvaluatorMixin, native_xpath.h)
    {SLOT_DOCUMENT, "createExpression", Document_createExpression, nullptr, 1, false},
    {SLOT_DOCUMENT, "createNSResolver", Document_createNSResolver, nullptr, 1, false},
    {SLOT_DOCUMENT, "evaluate", Document_evaluate, nullptr, 2, false},
#define MRT_ELEMENTS_BY(slot) {slot, "getElementsByTagName", ParentNode_getElementsByTagName, nullptr, 1, false}, {slot, "getElementsByClassName", ParentNode_getElementsByClassName, nullptr, 1, false}, {slot, "getElementsByTagNameNS", ParentNode_getElementsByTagNameNS, nullptr, 2, false}
    MRT_ELEMENTS_BY(SLOT_ELEMENT), MRT_ELEMENTS_BY(SLOT_DOCUMENT), MRT_ELEMENTS_BY(SLOT_DOCUMENT_FRAGMENT),
#undef MRT_ELEMENTS_BY
#define MRT_CHILD_NODE(slot)                                       {slot, "before", ChildNode_before, nullptr, 0, false},               {slot, "after", ChildNode_after, nullptr, 0, false},             {slot, "replaceWith", ChildNode_replaceWith, nullptr, 0, false}
    MRT_CHILD_NODE(SLOT_ELEMENT), MRT_CHILD_NODE(SLOT_CHARACTER_DATA), MRT_CHILD_NODE(SLOT_DOCUMENT_TYPE),
#undef MRT_CHILD_NODE
#define MRT_PARENT_NODE(slot)                                                  {slot, "prepend", ParentNode_prepend, nullptr, 0, false},                       {slot, "append", ParentNode_append, nullptr, 0, false},                     {slot, "replaceChildren", ParentNode_replaceChildren, nullptr, 0, false},       {slot, "moveBefore", ParentNode_moveBefore, nullptr, 2, false}
    MRT_PARENT_NODE(SLOT_ELEMENT), MRT_PARENT_NODE(SLOT_DOCUMENT), MRT_PARENT_NODE(SLOT_DOCUMENT_FRAGMENT),
#undef MRT_PARENT_NODE
};

// The functions of member `name` of node interface `iface` as an array (an operation's, or an
// attribute's getter and setter), put on this window's prototype when `install`, as the JS glue put
// its own there (an operation writable, enumerable and configurable; an attribute an enumerable,
// configurable accessor).
static bool NodeMemberFunctions(JSContext* cx, const JS::CallArgs& args, bool install) {
  std::string iface, name;
  if (!ArgUTF8(cx, args.get(0), iface) || !ArgUTF8(cx, args.get(1), name)) return false;
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  for (const NodeMember& m : kNodeMembers) {
    int parent;
    if (name != m.name || iface != SlotInterface(m.slot, &parent)) continue;
    JS::RootedObject proto(cx, &JS::GetReservedSlot(global, m.slot).toObject());
    JS::RootedObject arr(cx, JS::NewArrayObject(cx, 0));
    if (!arr) return false;
    if (!m.attribute) {
      JS::RootedObject fun(cx, NewTrampoline(cx, m.fn, m.nargs, m.name, m.slot, m.required >= 0 ? m.required : m.nargs));
      if (!fun || (install && !JS_DefineProperty(cx, proto, m.name, fun, JSPROP_ENUMERATE)) || !JS_SetElement(cx, arr, 0, fun)) return false;
    } else {
      std::string label = std::string("get ") + m.name;
      JS::RootedObject getter(cx, NewTrampoline(cx, m.fn, 0, label.c_str(), m.slot, 0)), setter(cx);
      if (!getter || !JS_SetElement(cx, arr, 0, getter)) return false;
      if (m.setter) {
        label[0] = 's';
        if (!(setter = NewTrampoline(cx, m.setter, 1, label.c_str(), m.slot, 0)) || !JS_SetElement(cx, arr, 1, setter)) return false;
      }
      if (install && !JS_DefineProperty(cx, proto, m.name, getter, setter, JSPROP_ENUMERATE)) return false;
    }
    args.rval().setObject(*arr);
    return true;
  }
  return ThrowTypeError(cx, "__mrtNodeMember: no member %s.%s", iface.c_str(), name.c_str());
}

// __mrtNodeMember(interface, name): puts member `name` of node interface `interface` on this window's
// prototype and returns its functions as an array, which prelude.js records as native members.
static bool Global_mrtNodeMember(JSContext* cx, unsigned argc, JS::Value* vp) {
  return NodeMemberFunctions(cx, JS::CallArgsFromVp(argc, vp), true);
}
