// AbstractRange, StaticRange, Range and Document.createRange in C++ (A27 native bindings stage 7,
// task 5bd41, checkpoint 7a; NATIVE-DOM-BINDINGS.md "Stage 7"). Included once, by native_nodes.h,
// after the tree, mutation and live range helpers it uses; not a header of its own.
//
// These were bridge.js's piece "traversal" (DOM #ranges): JS objects whose state was a shared
// WeakMap entry over a LiveBoundary holder. Here a live Range is a native object of kRangeClass that
// owns its LiveBoundary record (in tJs->ranges, which the native mutations move; its finalizer takes
// it out), and a StaticRange one of kStaticRangeClass with its four values in reserved slots. The
// algorithms read the tree by node id and change it through the same internal steps the DOM methods
// use (insertion with its steps, removal, replace data, split, clone), one custom element reaction
// scope per DOM call, as the JS made one native call each.
//
// An Attr (native_attrs.h's object, not an arena node) can be a live range's boundary: it has no
// parent and no children, so no mutation moves it. As in the JS, the table then holds the Attr's
// document at the given offset (a document is never removed and its offset 0 never moves) and the
// Attr itself is in a reserved slot. The algorithms see an Attr as a tree of one node: RNode below,
// whose `attr` tags the distinct Attrs one operation meets (RangeAttrs).

static bool DefineNativeConsts(JSContext* cx, JS::HandleObject obj, const NativeConst* consts);

// ---- the objects ----

enum RangeSlot { RANGE_RECORD, RANGE_START_ATTR, RANGE_END_ATTR, RANGE_SLOTS };
enum StaticRangeSlot { SRANGE_START, SRANGE_START_OFFSET, SRANGE_END, SRANGE_END_OFFSET, SRANGE_SLOTS };

static void Range_finalize(JS::GCContext* gcx, JSObject* obj) {
  DeleteLiveBoundary(JS::GetMaybePtrFromReservedSlot<LiveBoundary>(obj, RANGE_RECORD));
}
static const JSClassOps kRangeOps = {nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, Range_finalize, nullptr, nullptr, nullptr};
static const JSClass kRangeClass = {"Range", JSCLASS_HAS_RESERVED_SLOTS(RANGE_SLOTS) | JSCLASS_FOREGROUND_FINALIZE, &kRangeOps};
static const JSClass kStaticRangeClass = {"StaticRange", JSCLASS_HAS_RESERVED_SLOTS(SRANGE_SLOTS)};

static bool AbstractRange_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kRangeClass || JS::GetClass(obj) == &kStaticRangeClass;
  return true;
}
static bool Range_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kRangeClass;
  return true;
}
static bool IsStaticRange(JSObject* obj) { return JS::GetClass(obj) == &kStaticRangeClass; }
static bool StaticRange_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kStaticRangeClass;
  return true;
}

// The receiver of a member whose trampoline has checked it (seen through a permitted wrapper).
static JSObject* RangeThis(const JS::CallArgs& args) {
  JSObject* obj = &args.thisv().toObject();
  return js::IsCrossCompartmentWrapper(obj) ? js::CheckedUnwrapStatic(obj) : obj;
}
static LiveBoundary* RangeRecord(JSObject* range) {
  return JS::GetMaybePtrFromReservedSlot<LiveBoundary>(range, RANGE_RECORD);
}

// ---- boundary nodes ----

// A boundary point's node: an arena node (id), or an Attr (id 0, attr its tag in the operation's
// RangeAttrs). Null when both are 0.
struct RNode {
  uint32_t id = 0;
  uint8_t attr = 0;
  bool operator==(const RNode& o) const { return id == o.id && attr == o.attr; }
  bool operator!=(const RNode& o) const { return !(*this == o); }
  bool null() const { return !id && !attr; }
};
struct RBounds {
  RNode s;
  uint32_t so = 0;
  RNode e;
  uint32_t eo = 0;
  bool collapsed() const { return s == e && so == eo; }
};

// The node document of an Attr object (unwrapped): its element's, or the one it keeps while detached.
static uint32_t AttrDocumentId(JSObject* attr) {
  if (uint32_t el = AttrElement(attr)) return mrt_dom_node_document(tJs->host, el);
  JS::Value v = JS::GetReservedSlot(attr, ATTR_DOCUMENT);
  return v.isObject() ? ReflectorNode(js::CheckedUnwrapStatic(&v.toObject())) : 0;
}

// The Attrs one operation meets (its ranges' Attr boundaries and its arguments), each tagged by
// identity and kept rooted while the operation runs.
class RangeAttrs {
 public:
  explicit RangeAttrs(JSContext* cx) : objs_(cx) {}
  // The tag of Attr `attr` (unwrapped), 0 only on OOM.
  uint8_t Tag(JSObject* attr) {
    for (size_t i = 0; i < objs_.length(); i++) {
      if (objs_[i] == attr) return uint8_t(i + 1);
    }
    if (!objs_.append(attr)) return 0;
    docs_.push_back(AttrDocumentId(attr));
    return uint8_t(objs_.length());
  }
  JSObject* Object(uint8_t tag) const { return objs_[tag - 1]; }
  uint32_t Document(uint8_t tag) const { return docs_[tag - 1]; }

 private:
  JS::RootedObjectVector objs_;
  std::vector<uint32_t> docs_;
};

// Whether `v` is a node of any window or an Attr; which one in *out.
static bool ValueRNode(JS::HandleValue v, RangeAttrs& attrs, RNode* out) {
  *out = RNode();
  if (uint32_t id = NodeOf(v)) {
    out->id = id;
    return true;
  }
  if (JSObject* attr = AttrObject(v)) {
    out->attr = attrs.Tag(attr);
    return out->attr != 0;
  }
  return false;
}
// The reflector of n, or its Attr.
static bool RNodeValue(JSContext* cx, const RangeAttrs& attrs, RNode n, JS::MutableHandleValue rval) {
  if (n.attr) {
    rval.setObject(*attrs.Object(n.attr));
    return JS_WrapValue(cx, rval);
  }
  return Wrap(cx, n.id, rval);
}

// The tree as the DOM's range algorithms see it: an Attr has no parent and no children.
static RNode RParent(RNode n) { return n.attr ? RNode() : RNode{ParentNode(n.id)}; }
static RNode RFirstChild(RNode n) { return n.attr ? RNode() : RNode{FirstChild(n.id)}; }
static RNode RLastChild(RNode n) { return n.attr ? RNode() : RNode{LastChild(n.id)}; }
static RNode RNext(RNode n) { return n.attr ? RNode() : RNode{NextSibling(n.id)}; }
static RNode RPrevious(RNode n) { return n.attr ? RNode() : RNode{PreviousSibling(n.id)}; }
static int RType(RNode n) { return n.attr ? 2 : NodeTypeOf(n.id); }
static bool RIsCharacterData(RNode n) { return IsCharacterDataType(RType(n)); }
static bool RIsText(RNode n) {
  int t = RType(n);
  return t == 3 || t == 4;
}
// The length of a UTF-8 (WTF-8: lone surrogates kept) string in UTF-16 units.
static uint32_t UTF16Length(const std::string& s) {
  uint32_t n = 0;
  for (unsigned char c : s) {
    if ((c & 0xc0) == 0x80) continue;
    n += c >= 0xf0 ? 2 : 1;
  }
  return n;
}
// DOM #concept-node-length
static uint32_t RLength(RNode n) {
  int t = RType(n);
  if (t == 10 || t == 2) return 0;
  if (IsCharacterDataType(t)) return UTF16Length(TextData(n.id));
  uint32_t i = 0;
  for (uint32_t c = FirstChild(n.id); c; c = NextSibling(c)) i++;
  return i;
}
static RNode RRoot(RNode n) {
  for (RNode p = RParent(n); !p.null(); p = RParent(p)) n = p;
  return n;
}
static uint32_t RIndex(RNode n) { return n.attr ? 0 : NodeIndex(n.id); }
static RNode RChildAt(RNode n, uint32_t i) {
  RNode c = RFirstChild(n);
  while (!c.null() && i-- > 0) c = RNext(c);
  return c;
}
static bool RIsInclusiveAncestor(RNode a, RNode n) {
  for (; !n.null(); n = RParent(n)) {
    if (n == a) return true;
  }
  return false;
}
// The next node in tree order after n, inside root (null past its end).
static RNode RFollowing(RNode n, RNode root) {
  RNode first = RFirstChild(n);
  if (!first.null()) return first;
  for (; !n.null() && n != root; n = RParent(n)) {
    RNode next = RNext(n);
    if (!next.null()) return next;
  }
  return RNode();
}
// Whether a precedes b in tree order (both in one tree).
static bool RPrecedes(RNode a, RNode b) {
  if (a == b) return false;
  std::vector<RNode> chainA, chainB;
  for (RNode n = a; !n.null(); n = RParent(n)) chainA.push_back(n);
  for (RNode n = b; !n.null(); n = RParent(n)) chainB.push_back(n);
  ptrdiff_t i = ptrdiff_t(chainA.size()) - 1, j = ptrdiff_t(chainB.size()) - 1;
  while (i >= 0 && j >= 0 && chainA[i] == chainB[j]) {
    i--;
    j--;
  }
  if (i < 0) return true;   // a is an ancestor of b
  if (j < 0) return false;  // b is an ancestor of a
  return RIndex(chainA[i]) < RIndex(chainB[j]);
}
// DOM #concept-range-bp-position: -1 before, 0 equal, 1 after (one root)
static int RPosition(RNode nodeA, uint32_t offsetA, RNode nodeB, uint32_t offsetB) {
  if (nodeA == nodeB) return offsetA == offsetB ? 0 : offsetA < offsetB ? -1 : 1;
  if (RPrecedes(nodeB, nodeA)) return -RPosition(nodeB, offsetB, nodeA, offsetA);
  if (RIsInclusiveAncestor(nodeA, nodeB)) {
    RNode child = nodeB;
    while (RParent(child) != nodeA) child = RParent(child);
    if (RIndex(child) < offsetA) return 1;
  }
  return -1;
}
// DOM #contained and #partially-contained
static bool RContained(RNode n, const RBounds& b) {
  return RRoot(n) == RRoot(b.s) && RPosition(n, 0, b.s, b.so) == 1 && RPosition(n, RLength(n), b.e, b.eo) == -1;
}
static bool RPartiallyContained(RNode n, const RBounds& b) {
  return RIsInclusiveAncestor(n, b.s) != RIsInclusiveAncestor(n, b.e);
}
static RNode RCommonAncestor(RNode a, RNode b) {
  RNode c = a;
  while (!c.null() && !RIsInclusiveAncestor(c, b)) c = RParent(c);
  return c;
}
static uint32_t RDocument(const RangeAttrs& attrs, RNode n) {
  if (n.attr) return attrs.Document(n.attr);
  return RType(n) == 9 ? n.id : mrt_dom_node_document(tJs->host, n.id);
}

// ---- a range's boundaries ----

static bool ReadBounds(JSContext* cx, JS::HandleObject range, RangeAttrs& attrs, RBounds* b) {
  if (JS::GetClass(range) == &kStaticRangeClass) {
    JS::RootedValue v(cx, JS::GetReservedSlot(range, SRANGE_START));
    b->s = RNode{NodeOf(v)};
    b->so = uint32_t(JS::GetReservedSlot(range, SRANGE_START_OFFSET).toNumber());
    v = JS::GetReservedSlot(range, SRANGE_END);
    b->e = RNode{NodeOf(v)};
    b->eo = uint32_t(JS::GetReservedSlot(range, SRANGE_END_OFFSET).toNumber());
    return true;
  }
  LiveBoundary* r = RangeRecord(range);
  b->so = r->offset1;
  b->eo = r->offset2;
  JS::Value sAttr = JS::GetReservedSlot(range, RANGE_START_ATTR), eAttr = JS::GetReservedSlot(range, RANGE_END_ATTR);
  b->s = sAttr.isObject() ? RNode{0, attrs.Tag(&sAttr.toObject())} : RNode{r->node1};
  b->e = eAttr.isObject() ? RNode{0, attrs.Tag(&eAttr.toObject())} : RNode{r->node2};
  if ((sAttr.isObject() && !b->s.attr) || (eAttr.isObject() && !b->e.attr)) {
    JS_ReportOutOfMemory(cx);
    return false;
  }
  return true;
}
// Sets a live range's boundaries (DOM's "set the start and end" without its checks).
static void WriteBounds(JS::HandleObject range, const RangeAttrs& attrs, RNode s, uint32_t so, RNode e, uint32_t eo) {
  LiveBoundary* r = RangeRecord(range);
  JS::SetReservedSlot(range, RANGE_START_ATTR, s.attr ? JS::ObjectValue(*attrs.Object(s.attr)) : JS::NullValue());
  JS::SetReservedSlot(range, RANGE_END_ATTR, e.attr ? JS::ObjectValue(*attrs.Object(e.attr)) : JS::NullValue());
  r->node1 = s.attr ? attrs.Document(s.attr) : s.id;
  r->offset1 = so;
  r->node2 = e.attr ? attrs.Document(e.attr) : e.id;
  r->offset2 = eo;
}

// A new live range collapsed at (node, offset), with `proto` (made in proto's realm).
static JSObject* NewLiveRange(JSContext* cx, JS::HandleObject proto, const RangeAttrs& attrs, RNode node, uint32_t offset) {
  JS::RootedObject range(cx);
  {
    JSAutoRealm ar(cx, proto);
    range = JS_NewObjectWithGivenProto(cx, &kRangeClass, proto);
  }
  if (!range) return nullptr;
  uint32_t id = node.attr ? attrs.Document(node.attr) : node.id;
  JS::SetReservedSlot(range, RANGE_RECORD, JS::PrivateValue(NewLiveBoundary(LIVE_RANGE, id, offset, id, offset)));
  WriteBounds(range, attrs, node, offset, node, offset);
  return range;
}
// Range.prototype of `global`'s realm.
static bool RangePrototype(JSContext* cx, JS::HandleObject global, JS::MutableHandleObject proto) {
  JS::RootedObject ctor(cx);
  return EnsureInterface(cx, global, IFACE_RANGE, proto, &ctor);
}

// ---- errors (Gecko's messages, the member's realm) ----

static bool ThrowInvalidNodeType(JSContext* cx) {
  return ThrowNamedDOMException(cx, "InvalidNodeTypeError", "The supplied node is incorrect or has an incorrect ancestor for this operation.");
}
static bool ThrowWrongDocument(JSContext* cx) {
  return ThrowNamedDOMException(cx, "WrongDocumentError", "Node cannot be used in a document other than the one in which it was created");
}
// A node argument (any window's node or an Attr), or the TypeError of Web IDL's conversion.
static bool ArgRNode(JSContext* cx, const JS::CallArgs& args, unsigned i, const char* what, RangeAttrs& attrs, RNode* out) {
  if (ValueRNode(args.get(i), attrs, out)) return true;
  if (JS_IsExceptionPending(cx)) return false;
  return ThrowTypeError(cx, "%s: Argument %u does not implement interface Node.", what, i + 1);
}

// ---- the DOM calls the algorithms make (in the member's custom element reactions scope, as each
// member is one [CEReactions] method) ----

static uint32_t NewFragmentIn(uint32_t doc) { return OwnedBy(doc, mrt_dom_create_node(tJs->host, 5, nullptr, 0)); }
static bool CloneOf(JSContext* cx, uint32_t node, bool deep, uint32_t* out) {
  if (mrt_dom_kind(tJs->host, node) == KIND_SHADOW_ROOT) {
    return ThrowNamedDOMException(cx, "NotSupportedError", "ShadowRoot nodes are not clonable.");
  }
  *out = CloneWithValues(cx, node, deep);
  EnqueueUpgradesForNewSubtree(*out);
  return true;
}
// The UTF-16 units [offset, offset + count) of a character data node's data (clamped, as slice).
static JSString* Substring(JSContext* cx, uint32_t node, uint32_t offset, uint32_t count) {
  JS::RootedString data(cx, DataString(cx, node));
  if (!data) return nullptr;
  size_t length = JS_GetStringLength(data);
  size_t start = std::min<size_t>(offset, length), end = std::min<size_t>(uint64_t(offset) + count, length);
  return JS_NewDependentString(cx, data, start, end > start ? end - start : 0);
}
// CharacterData's data setter
static bool SetData(JSContext* cx, uint32_t node, JS::HandleString data) {
  std::string text;
  JS::RootedValue v(cx, JS::StringValue(data));
  if (!ArgDOMString(cx, v, text)) return false;
  SetTextContent(cx, node, text);
  return true;
}
// replaceData(offset, count, "")
static bool DeleteData(JSContext* cx, uint32_t node, uint32_t offset, uint32_t count) {
  JS::RootedString empty(cx, JS_GetEmptyString(cx));
  return ReplaceData(cx, node, offset, count, empty);
}
// insertBefore(node, child) and appendChild(node), with the insertion steps of `global`'s window
static bool InsertNode(JSContext* cx, JS::HandleObject global, uint32_t parent, uint32_t node, uint32_t child) {
  return WithInsertionSteps(cx, global, parent, node, [&] {
    if (int32_t r = InsertInternal(cx, parent, node, child)) return ThrowDOMException(cx, r);
    return true;
  });
}
static bool RemoveNode(JSContext* cx, uint32_t parent, uint32_t child) {
  if (ParentNode(child) != parent) return ThrowDOMException(cx, 2);
  RemoveChildInternal(cx, parent, child);
  return true;
}
// A data clone: a shallow clone of `node` holding data [offset, offset + count), appended to `fragment`.
static bool AppendDataClone(JSContext* cx, JS::HandleObject global, uint32_t fragment, uint32_t node, uint32_t offset, uint32_t count) {
  uint32_t clone;
  if (!CloneOf(cx, node, false, &clone)) return false;
  JS::RootedString part(cx, Substring(cx, node, offset, count));
  return part && SetData(cx, clone, part) && InsertNode(cx, global, fragment, clone, 0);
}

// ---- the algorithms ----

// The partially contained children of the common ancestor (DOM extract and clone, steps 9 to 12)
// and the contained ones; throws when a contained child is a doctype.
static bool RangeChildren(JSContext* cx, const RBounds& b, RNode ancestor, RNode* firstPartial, RNode* lastPartial,
                          std::vector<uint32_t>* children) {
  *firstPartial = *lastPartial = RNode();
  if (!RIsInclusiveAncestor(b.s, b.e)) {
    for (RNode c = RFirstChild(ancestor); !c.null(); c = RNext(c)) {
      if (RPartiallyContained(c, b)) {
        *firstPartial = c;
        break;
      }
    }
  }
  if (!RIsInclusiveAncestor(b.e, b.s)) {
    for (RNode c = RLastChild(ancestor); !c.null(); c = RPrevious(c)) {
      if (RPartiallyContained(c, b)) {
        *lastPartial = c;
        break;
      }
    }
  }
  for (RNode c = RFirstChild(ancestor); !c.null(); c = RNext(c)) {
    if (RContained(c, b)) children->push_back(c.id);
  }
  for (uint32_t c : *children) {
    if (NodeTypeOf(c) == 10) return ThrowHierarchyRequestError(cx);
  }
  return true;
}

// DOM #concept-range-extract (`extract`) or #concept-range-clone over bounds b into a new fragment;
// the caller sets a live range's boundaries after an extract.
static bool ExtractOrClone(JSContext* cx, JS::HandleObject global, const RangeAttrs& attrs, const RBounds& b, bool extract,
                           uint32_t* out) {
  uint32_t fragment = *out = NewFragmentIn(RDocument(attrs, b.s));
  if (b.collapsed()) return true;
  if (b.s == b.e && RIsCharacterData(b.s)) {
    if (!AppendDataClone(cx, global, fragment, b.s.id, b.so, b.eo - b.so)) return false;
    return !extract || DeleteData(cx, b.s.id, b.so, b.eo - b.so);
  }
  RNode ancestor = RCommonAncestor(b.s, b.e), firstPartial, lastPartial;
  if (ancestor.null()) return ThrowHierarchyRequestError(cx);
  std::vector<uint32_t> children;
  if (!RangeChildren(cx, b, ancestor, &firstPartial, &lastPartial, &children)) return false;
  if (!firstPartial.null() && RIsCharacterData(firstPartial)) {
    uint32_t length = RLength(b.s);
    if (!AppendDataClone(cx, global, fragment, b.s.id, b.so, length - b.so)) return false;
    if (extract && !DeleteData(cx, b.s.id, b.so, length - b.so)) return false;
  } else if (!firstPartial.null()) {
    uint32_t clone, sub;
    if (!CloneOf(cx, firstPartial.id, false, &clone) || !InsertNode(cx, global, fragment, clone, 0)) return false;
    RBounds inner{b.s, b.so, firstPartial, RLength(firstPartial)};
    if (!ExtractOrClone(cx, global, attrs, inner, extract, &sub) || !InsertNode(cx, global, clone, sub, 0)) return false;
  }
  for (uint32_t c : children) {
    uint32_t n = c;
    if (!extract && !CloneOf(cx, c, true, &n)) return false;
    if (!InsertNode(cx, global, fragment, n, 0)) return false;
  }
  if (!lastPartial.null() && RIsCharacterData(lastPartial)) {
    if (!AppendDataClone(cx, global, fragment, b.e.id, 0, b.eo)) return false;
    if (extract && !DeleteData(cx, b.e.id, 0, b.eo)) return false;
  } else if (!lastPartial.null()) {
    uint32_t clone, sub;
    if (!CloneOf(cx, lastPartial.id, false, &clone) || !InsertNode(cx, global, fragment, clone, 0)) return false;
    RBounds inner{lastPartial, 0, b.e, b.eo};
    if (!ExtractOrClone(cx, global, attrs, inner, extract, &sub) || !InsertNode(cx, global, clone, sub, 0)) return false;
  }
  return true;
}

// Where a range collapses after its contents leave: DOM extract steps 10 and 11 (and delete's).
static void CollapsePoint(const RBounds& b, RNode* node, uint32_t* offset) {
  if (RIsInclusiveAncestor(b.s, b.e)) {
    *node = b.s;
    *offset = b.so;
    return;
  }
  RNode reference = b.s;
  while (!RParent(reference).null() && !RIsInclusiveAncestor(RParent(reference), b.e)) reference = RParent(reference);
  *node = RParent(reference);
  *offset = RIndex(reference) + 1;
}

// DOM #concept-range-bp-set: the start (isStart) or the end of live range `range`
static bool SetBoundary(JSContext* cx, JS::HandleObject range, RangeAttrs& attrs, RNode node, uint32_t offset, bool isStart) {
  if (RType(node) == 10) return ThrowInvalidNodeType(cx);
  if (offset > RLength(node)) return ThrowIndexSizeError(cx);
  RBounds b;
  if (!ReadBounds(cx, range, attrs, &b)) return false;
  bool sameRoot = RRoot(node) == RRoot(b.s);
  if (isStart) {
    if (!sameRoot || RPosition(node, offset, b.e, b.eo) == 1) WriteBounds(range, attrs, node, offset, node, offset);
    else WriteBounds(range, attrs, node, offset, b.e, b.eo);
  } else if (!sameRoot || RPosition(node, offset, b.s, b.so) == -1) {
    WriteBounds(range, attrs, node, offset, node, offset);
  } else {
    WriteBounds(range, attrs, b.s, b.so, node, offset);
  }
  return true;
}

// DOM #concept-range-insert
static bool RangeInsert(JSContext* cx, JS::HandleObject global, JS::HandleObject range, RangeAttrs& attrs, RNode node) {
  RBounds b;
  if (!ReadBounds(cx, range, attrs, &b)) return false;
  int sType = RType(b.s);
  if (sType == 7 || sType == 8 || (RIsText(b.s) && RParent(b.s).null()) || b.s == node) return ThrowHierarchyRequestError(cx);
  RNode reference = RIsText(b.s) ? b.s : RChildAt(b.s, b.so);
  RNode parent = reference.null() ? b.s : RParent(reference);
  // ensure pre-insertion validity (an Attr is neither a parent nor a child)
  if (parent.attr || node.attr) return ThrowHierarchyRequestError(cx);
  if (int32_t r = mrt_dom_check_insert(tJs->host, parent.id, node.id, reference.id)) return ThrowDOMException(cx, r);
  if (RIsText(b.s)) {
    uint32_t split;
    if (!SplitText(cx, b.s.id, b.so, &split)) return false;
    reference = RNode{split};
  }
  if (node == reference) reference = RNext(reference);
  if (uint32_t nodeParent = ParentNode(node.id); nodeParent && !RemoveNode(cx, nodeParent, node.id)) return false;
  uint32_t newOffset = reference.null() ? RLength(parent) : RIndex(reference);
  newOffset += RType(node) == 11 ? RLength(node) : 1;
  if (!InsertNode(cx, global, parent.id, node.id, reference.id)) return false;
  if (!ReadBounds(cx, range, attrs, &b)) return false;
  if (b.collapsed()) WriteBounds(range, attrs, b.s, b.so, parent, newOffset);
  return true;
}

// ---- AbstractRange (DOM #interface-abstractrange) ----

#define RANGE_MEMBER                                     \
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);      \
  JSAutoRealm ar(cx, &args.callee());                    \
  JS::RootedObject range(cx, RangeThis(args));           \
  RangeAttrs attrs(cx);                                  \
  RBounds b;                                             \
  if (!ReadBounds(cx, range, attrs, &b)) return false

NATIVE(AbstractRange_startContainer) {
  RANGE_MEMBER;
  return RNodeValue(cx, attrs, b.s, args.rval());
}
NATIVE(AbstractRange_startOffset) {
  RANGE_MEMBER;
  args.rval().setNumber(b.so);
  return true;
}
NATIVE(AbstractRange_endContainer) {
  RANGE_MEMBER;
  return RNodeValue(cx, attrs, b.e, args.rval());
}
NATIVE(AbstractRange_endOffset) {
  RANGE_MEMBER;
  args.rval().setNumber(b.eo);
  return true;
}
NATIVE(AbstractRange_collapsed) {
  RANGE_MEMBER;
  args.rval().setBoolean(b.collapsed());
  return true;
}
static const JSPropertySpec kAbstractRangeProps[] = {
    JS_PSG("startContainer", AbstractRange_startContainer, JSPROP_ENUMERATE),
    JS_PSG("startOffset", AbstractRange_startOffset, JSPROP_ENUMERATE),
    JS_PSG("endContainer", AbstractRange_endContainer, JSPROP_ENUMERATE),
    JS_PSG("endOffset", AbstractRange_endOffset, JSPROP_ENUMERATE),
    JS_PSG("collapsed", AbstractRange_collapsed, JSPROP_ENUMERATE),
    JS_PS_END};

// ---- StaticRange (DOM #interface-staticrange) ----

// new StaticRange(init): StaticRangeInit's members in Web IDL's (lexicographic) order
static bool StaticRange_constructor(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  if (!args.isConstructing()) return ThrowTypeError(cx, "StaticRange constructor: 'new' is required");
  if (args.length() < 1) return ThrowTypeError(cx, "StaticRange constructor: At least 1 argument required, but only 0 passed");
  JS::HandleValue init = args[0];
  if (!init.isNullOrUndefined() && !init.isObject()) {
    return ThrowTypeError(cx, "StaticRange constructor: Argument 1 can't be converted to a dictionary.");
  }
  JS::RootedObject dict(cx, init.isObject() ? &init.toObject() : nullptr);
  JS::RootedValueArray<4> values(cx);
  const char* names[4] = {"endContainer", "endOffset", "startContainer", "startOffset"};
  uint32_t offsets[2] = {0, 0};
  RangeAttrs attrs(cx);
  for (int i = 0; i < 4; i++) {
    if (dict && !JS_GetProperty(cx, dict, names[i], values[i])) return false;
    if (values[i].isUndefined()) {
      return ThrowTypeError(cx, "StaticRange constructor: Missing required '%s' member of StaticRangeInit.", names[i]);
    }
    if (i % 2 == 0) {
      RNode n;
      if (!ValueRNode(values[i], attrs, &n)) {
        if (JS_IsExceptionPending(cx)) return false;
        return ThrowTypeError(cx, "StaticRange constructor: '%s' member of StaticRangeInit does not implement interface Node.", names[i]);
      }
    } else if (!JS::ToUint32(cx, values[i], &offsets[i / 2])) {
      return false;
    }
  }
  for (int i : {2, 0}) {
    RNode n;
    ValueRNode(values[i], attrs, &n);
    int t = RType(n);
    if (t == 10 || t == 2) return ThrowInvalidNodeType(cx);
  }
  JS::RootedObject newTarget(cx, &args.newTarget().toObject()), proto(cx);
  if (!NewTargetPrototype(cx, newTarget, IFACE_STATIC_RANGE, &proto)) return false;
  JS::RootedObject obj(cx, JS_NewObjectWithGivenProto(cx, &kStaticRangeClass, proto));
  if (!obj) return false;
  JS::SetReservedSlot(obj, SRANGE_START, values[2]);
  JS::SetReservedSlot(obj, SRANGE_START_OFFSET, JS::NumberValue(offsets[1]));
  JS::SetReservedSlot(obj, SRANGE_END, values[0]);
  JS::SetReservedSlot(obj, SRANGE_END_OFFSET, JS::NumberValue(offsets[0]));
  args.rval().setObject(*obj);
  return true;
}

// ---- Range (DOM #interface-range) ----

// new Range(): collapsed at (the window's document, 0); a subclass's prototype from new.target
static bool Range_constructor(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  if (!args.isConstructing()) return ThrowTypeError(cx, "Range constructor: 'new' is required");
  JS::RootedObject newTarget(cx, &args.newTarget().toObject()), proto(cx);
  if (!NewTargetPrototype(cx, newTarget, IFACE_RANGE, &proto)) return false;
  RangeAttrs attrs(cx);
  JSObject* range = NewLiveRange(cx, proto, attrs, RNode{DocumentOfWindowGlobal(MemberGlobal(args))}, 0);
  if (!range) return false;
  args.rval().setObject(*range);
  return true;
}

// Range.setStart/setEnd(node, offset)
template <bool IsStart>
static bool Range_setBoundary(JSContext* cx, unsigned argc, JS::Value* vp) {
  RANGE_MEMBER;
  RNode node;
  uint32_t offset;
  if (!ArgRNode(cx, args, 0, IsStart ? "Range.setStart" : "Range.setEnd", attrs, &node) || !JS::ToUint32(cx, args.get(1), &offset) ||
      !SetBoundary(cx, range, attrs, node, offset, IsStart)) {
    return false;
  }
  args.rval().setUndefined();
  return true;
}
// setStartBefore, setStartAfter, setEndBefore, setEndAfter(node)
template <bool IsStart, bool After>
static bool Range_setAround(JSContext* cx, unsigned argc, JS::Value* vp) {
  RANGE_MEMBER;
  static const char* kNames[2][2] = {{"Range.setEndBefore", "Range.setEndAfter"}, {"Range.setStartBefore", "Range.setStartAfter"}};
  RNode node;
  if (!ArgRNode(cx, args, 0, kNames[IsStart][After], attrs, &node)) return false;
  RNode parent = RParent(node);
  if (parent.null()) return ThrowInvalidNodeType(cx);
  if (!SetBoundary(cx, range, attrs, parent, RIndex(node) + (After ? 1 : 0), IsStart)) return false;
  args.rval().setUndefined();
  return true;
}
NATIVE(Range_collapse) {
  RANGE_MEMBER;
  if (JS::ToBoolean(args.get(0))) WriteBounds(range, attrs, b.s, b.so, b.s, b.so);
  else WriteBounds(range, attrs, b.e, b.eo, b.e, b.eo);
  args.rval().setUndefined();
  return true;
}
// selectNode(node): (parent, index) to (parent, index + 1)
static bool SelectNode(JSContext* cx, JS::HandleObject range, RangeAttrs& attrs, RNode node) {
  RNode parent = RParent(node);
  if (parent.null()) return ThrowInvalidNodeType(cx);
  uint32_t index = RIndex(node);
  WriteBounds(range, attrs, parent, index, parent, index + 1);
  return true;
}
NATIVE(Range_selectNode) {
  RANGE_MEMBER;
  RNode node;
  if (!ArgRNode(cx, args, 0, "Range.selectNode", attrs, &node) || !SelectNode(cx, range, attrs, node)) return false;
  args.rval().setUndefined();
  return true;
}
NATIVE(Range_selectNodeContents) {
  RANGE_MEMBER;
  RNode node;
  if (!ArgRNode(cx, args, 0, "Range.selectNodeContents", attrs, &node)) return false;
  if (RType(node) == 10) return ThrowInvalidNodeType(cx);
  WriteBounds(range, attrs, node, 0, node, RLength(node));
  args.rval().setUndefined();
  return true;
}
NATIVE(Range_compareBoundaryPoints) {
  RANGE_MEMBER;
  uint16_t how;
  if (!JS::ToUint16(cx, args.get(0), &how)) return false;
  JSObject* source = args.get(1).isObject() ? &args[1].toObject() : nullptr;
  if (source && js::IsCrossCompartmentWrapper(source)) source = js::CheckedUnwrapStatic(source);
  if (!source || JS::GetClass(source) != &kRangeClass) {
    return ThrowTypeError(cx, "Range.compareBoundaryPoints: Argument 2 does not implement interface Range.");
  }
  if (how > 3) return ThrowNamedDOMException(cx, "NotSupportedError", "Range.compareBoundaryPoints: the comparison method is not supported");
  JS::RootedObject sourceRange(cx, source);
  RBounds s;
  if (!ReadBounds(cx, sourceRange, attrs, &s)) return false;
  if (RRoot(b.s) != RRoot(s.s)) return ThrowWrongDocument(cx);
  int r;
  switch (how) {
    case 0: r = RPosition(b.s, b.so, s.s, s.so); break;
    case 1: r = RPosition(b.e, b.eo, s.s, s.so); break;
    case 2: r = RPosition(b.e, b.eo, s.e, s.eo); break;
    default: r = RPosition(b.s, b.so, s.e, s.eo); break;
  }
  args.rval().setInt32(r);
  return true;
}
NATIVE(Range_deleteContents) {
  RANGE_MEMBER;
  AutoCEReaction ceReaction(cx);
  args.rval().setUndefined();
  if (b.collapsed()) return true;
  if (b.s == b.e && RIsCharacterData(b.s)) return DeleteData(cx, b.s.id, b.so, b.eo - b.so);
  // the contained nodes whose parent is not contained, in tree order
  std::vector<uint32_t> toRemove;
  RNode ancestor = RCommonAncestor(b.s, b.e);
  if (ancestor.null()) return ThrowHierarchyRequestError(cx);
  for (RNode n = RFollowing(ancestor, ancestor); !n.null();) {
    if (RContained(n, b)) {
      toRemove.push_back(n.id);
      // (its subtree skipped)
      RNode next;
      for (RNode m = n; !m.null() && m != ancestor; m = RParent(m)) {
        next = RNext(m);
        if (!next.null()) break;
      }
      n = next;
    } else {
      n = RFollowing(n, ancestor);
    }
  }
  RNode newNode;
  uint32_t newOffset;
  CollapsePoint(b, &newNode, &newOffset);
  if (RIsCharacterData(b.s) && !DeleteData(cx, b.s.id, b.so, RLength(b.s) - b.so)) return false;
  for (uint32_t n : toRemove) {
    if (uint32_t p = ParentNode(n); p && !RemoveNode(cx, p, n)) return false;
  }
  if (RIsCharacterData(b.e) && !DeleteData(cx, b.e.id, 0, b.eo)) return false;
  WriteBounds(range, attrs, newNode, newOffset, newNode, newOffset);
  return true;
}
// extractContents(), which surroundContents calls too
static bool ExtractContents(JSContext* cx, JS::HandleObject global, JS::HandleObject range, RangeAttrs& attrs, uint32_t* fragment) {
  RBounds b;
  if (!ReadBounds(cx, range, attrs, &b)) return false;
  if (b.collapsed()) {
    *fragment = NewFragmentIn(RDocument(attrs, b.s));
    return true;
  }
  RNode newNode = b.s;
  uint32_t newOffset = b.so;
  if (!(b.s == b.e && RIsCharacterData(b.s))) CollapsePoint(b, &newNode, &newOffset);
  if (!ExtractOrClone(cx, global, attrs, b, true, fragment)) return false;
  WriteBounds(range, attrs, newNode, newOffset, newNode, newOffset);
  return true;
}
NATIVE(Range_extractContents) {
  RANGE_MEMBER;
  AutoCEReaction ceReaction(cx);
  JS::RootedObject global(cx, MemberGlobal(args));
  uint32_t fragment;
  return ExtractContents(cx, global, range, attrs, &fragment) && Wrap(cx, fragment, args.rval());
}
NATIVE(Range_cloneContents) {
  RANGE_MEMBER;
  AutoCEReaction ceReaction(cx);
  JS::RootedObject global(cx, MemberGlobal(args));
  uint32_t fragment;
  return ExtractOrClone(cx, global, attrs, b, false, &fragment) && Wrap(cx, fragment, args.rval());
}
NATIVE(Range_insertNode) {
  RANGE_MEMBER;
  AutoCEReaction ceReaction(cx);
  JS::RootedObject global(cx, MemberGlobal(args));
  RNode node;
  if (!ArgRNode(cx, args, 0, "Range.insertNode", attrs, &node) || !RangeInsert(cx, global, range, attrs, node)) return false;
  args.rval().setUndefined();
  return true;
}
NATIVE(Range_surroundContents) {
  RANGE_MEMBER;
  AutoCEReaction ceReaction(cx);
  JS::RootedObject global(cx, MemberGlobal(args));
  RNode newParent;
  if (!ArgRNode(cx, args, 0, "Range.surroundContents", attrs, &newParent)) return false;
  // (a partially contained node is an inclusive ancestor of one boundary node only)
  for (RNode end : {b.s, b.e}) {
    for (RNode n = end; !n.null(); n = RParent(n)) {
      if (!RIsText(n) && RPartiallyContained(n, b)) {
        return ThrowNamedDOMException(cx, "InvalidStateError", "The Range has partially contained non-Text nodes");
      }
    }
  }
  int t = RType(newParent);
  if (t == 9 || t == 10 || t == 11) return ThrowInvalidNodeType(cx);
  uint32_t fragment;
  if (!ExtractContents(cx, global, range, attrs, &fragment)) return false;
  for (RNode first = RFirstChild(newParent); !first.null(); first = RFirstChild(newParent)) {
    if (!RemoveNode(cx, newParent.id, first.id)) return false;
  }
  if (!RangeInsert(cx, global, range, attrs, newParent) || !InsertNode(cx, global, newParent.id, fragment, 0) ||
      !SelectNode(cx, range, attrs, newParent)) {
    return false;
  }
  args.rval().setUndefined();
  return true;
}
NATIVE(Range_cloneRange) {
  RANGE_MEMBER;
  JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(range)), proto(cx);
  if (!RangePrototype(cx, global, &proto)) return false;
  JS::RootedObject clone(cx, NewLiveRange(cx, proto, attrs, b.s, b.so));
  if (!clone) return false;
  WriteBounds(clone, attrs, b.s, b.so, b.e, b.eo);
  args.rval().setObject(*clone);
  return JS_WrapValue(cx, args.rval());
}
NATIVE(Range_detach) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  return true;
}
// The checks isPointInRange and comparePoint share: node, offset; false with an exception, or with
// *otherRoot when the node is in another tree (checked first).
static bool PointArgs(JSContext* cx, const JS::CallArgs& args, const char* what, RangeAttrs& attrs, const RBounds& b, RNode* node,
                      uint32_t* offset, bool* otherRoot) {
  *otherRoot = false;
  if (!ArgRNode(cx, args, 0, what, attrs, node) || !JS::ToUint32(cx, args.get(1), offset)) return false;
  if (RRoot(*node) != RRoot(b.s)) {
    *otherRoot = true;
    return true;
  }
  if (RType(*node) == 10) return ThrowInvalidNodeType(cx);
  if (*offset > RLength(*node)) return ThrowIndexSizeError(cx);
  return true;
}
NATIVE(Range_isPointInRange) {
  RANGE_MEMBER;
  RNode node;
  uint32_t offset;
  bool otherRoot;
  if (!PointArgs(cx, args, "Range.isPointInRange", attrs, b, &node, &offset, &otherRoot)) return false;
  args.rval().setBoolean(!otherRoot && RPosition(node, offset, b.s, b.so) != -1 && RPosition(node, offset, b.e, b.eo) != 1);
  return true;
}
NATIVE(Range_comparePoint) {
  RANGE_MEMBER;
  RNode node;
  uint32_t offset;
  bool otherRoot;
  if (!PointArgs(cx, args, "Range.comparePoint", attrs, b, &node, &offset, &otherRoot)) return false;
  if (otherRoot) return ThrowWrongDocument(cx);
  args.rval().setInt32(RPosition(node, offset, b.s, b.so) == -1 ? -1 : RPosition(node, offset, b.e, b.eo) == 1 ? 1 : 0);
  return true;
}
NATIVE(Range_intersectsNode) {
  RANGE_MEMBER;
  RNode node;
  if (!ArgRNode(cx, args, 0, "Range.intersectsNode", attrs, &node)) return false;
  if (RRoot(node) != RRoot(b.s)) {
    args.rval().setBoolean(false);
    return true;
  }
  RNode parent = RParent(node);
  if (parent.null()) {
    args.rval().setBoolean(true);
    return true;
  }
  uint32_t offset = RIndex(node);
  args.rval().setBoolean(RPosition(parent, offset, b.e, b.eo) == -1 && RPosition(parent, offset + 1, b.s, b.so) == 1);
  return true;
}
// the stringifier: the Text data in the range, in tree order
NATIVE(Range_toString) {
  RANGE_MEMBER;
  if (b.s == b.e && RIsText(b.s)) {
    JSString* s = Substring(cx, b.s.id, b.so, b.eo > b.so ? b.eo - b.so : 0);
    if (!s) return false;
    args.rval().setString(s);
    return true;
  }
  JS::RootedString out(cx, JS_GetEmptyString(cx)), part(cx);
  auto add = [&](JSString* s) {
    if (!s) return false;
    part = s;
    out = JS_ConcatStrings(cx, out, part);
    return out != nullptr;
  };
  if (RIsText(b.s) && !add(Substring(cx, b.s.id, b.so, UINT32_MAX))) return false;
  RNode ancestor = RCommonAncestor(b.s, b.e);
  for (RNode n = ancestor.null() ? RNode() : RFollowing(ancestor, ancestor); !n.null(); n = RFollowing(n, ancestor)) {
    if (RIsText(n) && RContained(n, b) && !add(DataString(cx, n.id))) return false;
  }
  if (RIsText(b.e) && !add(Substring(cx, b.e.id, 0, b.eo))) return false;
  args.rval().setString(out);
  return true;
}
// HTML's createContextualFragment parses as innerHTML does (the context element is not used), but
// its scripts are not marked: they run once inserted, as in Gecko. (A Symbol throws, Web IDL's
// DOMString conversion; the JS used String().)
NATIVE(Range_createContextualFragment) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  std::string html;
  if (!ArgDOMString(cx, args.get(0), html)) return false;
  AutoCEReaction ceReaction(cx);
  struct Restore {
    bool& flag;
    bool saved;
    ~Restore() { flag = saved; }
  } restore{tJs->ce.mInCompoundMethod, tJs->ce.mInCompoundMethod};
  tJs->ce.mInCompoundMethod = true;
  uint32_t fragment = mrt_dom_parse_fragment(tJs->host, html.data(), html.size(), 0, 0);
  EnqueueUpgradesForNewSubtree(fragment);
  return Wrap(cx, fragment, args.rval());
}
// CSSOM View's geometry, from layout after a flush (mrt-layout's GetRangeClientRects): the numbers of
// the range's rectangles in a string, or with `one` those of the one around them. An Attr has no box.
static JSString* RangeRectNumbers(JSContext* cx, const RBounds& b, bool one) {
  const char* out = "";
  size_t len = 0;
  if (!b.s.attr && !b.e.attr) mrt_dom_range_rects(tJs->host, b.s.id, b.so, b.e.id, b.eo, one, &out, &len);
  return JS_NewStringCopyN(cx, out, len);
}
// getClientRects() and getBoundingClientRect(): bridge.js makes the objects, in the range's window
template <bool one>
static bool Range_clientRects(JSContext* cx, unsigned argc, JS::Value* vp) {
  RANGE_MEMBER;
  {
    JSAutoRealm own(cx, range);
    JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
    JS::RootedString numbers(cx, RangeRectNumbers(cx, b, one));
    JS::RootedValue mrt(cx), rects(cx);
    if (!numbers || !JS_GetProperty(cx, global, "__mrt", &mrt) || !mrt.isObject()) return false;
    JS::RootedObject hooks(cx, &mrt.toObject());
    rects.setString(numbers);
    if (!JS_CallFunctionName(cx, hooks, one ? "rangeRect" : "rangeRectList", JS::HandleValueArray(rects), args.rval())) return false;
  }
  return JS_WrapValue(cx, args.rval());
}
// __mrtRangeRects(range): the numbers of getClientRects() for a live or static range, "" for a static
// one that is not valid any more (Gecko's StaticRange::IsValid)
NATIVE(Global_mrtRangeRects) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject range(cx, args.get(0).isObject() ? js::CheckedUnwrapStatic(&args[0].toObject()) : nullptr);
  if (!range || (JS::GetClass(range) != &kRangeClass && !IsStaticRange(range))) {
    args.rval().setString(JS_GetEmptyString(cx));
    return true;
  }
  RangeAttrs attrs(cx);
  RBounds b;
  if (!ReadBounds(cx, range, attrs, &b)) return false;
  if (IsStaticRange(range) && (b.s.null() || b.e.null() || b.so > RLength(b.s) || b.eo > RLength(b.e) || RRoot(b.s) != RRoot(b.e) ||
                               RPosition(b.s, b.so, b.e, b.eo) == 1)) {
    args.rval().setString(JS_GetEmptyString(cx));
    return true;
  }
  JSString* numbers = RangeRectNumbers(cx, b, false);
  if (!numbers) return false;
  args.rval().setString(numbers);
  return true;
}
NATIVE(Range_commonAncestorContainer) {
  RANGE_MEMBER;
  return RNodeValue(cx, attrs, RCommonAncestor(b.s, b.e), args.rval());
}

static const NativeConst kRangeConsts[] = {
    {"START_TO_START", 0}, {"START_TO_END", 1}, {"END_TO_END", 2}, {"END_TO_START", 3}, {nullptr, 0}};

// Range.prototype's members after its constructor, in the order the key-order fixture pins (the JS
// glue's): the operations, commonAncestorContainer, then the constants.
static bool DefineRangeMembers(JSContext* cx, JS::HandleObject proto, int i) {
  int slot = kNativeSlotBase + i;
  struct Fn {
    const char* name;
    JSNative fn;
    unsigned nargs;
  };
  static const Fn kFns[] = {{"setStart", Range_setBoundary<true>, 2},
                            {"setEnd", Range_setBoundary<false>, 2},
                            {"setStartBefore", Range_setAround<true, false>, 1},
                            {"setStartAfter", Range_setAround<true, true>, 1},
                            {"setEndBefore", Range_setAround<false, false>, 1},
                            {"setEndAfter", Range_setAround<false, true>, 1},
                            {"collapse", Range_collapse, 0},
                            {"selectNode", Range_selectNode, 1},
                            {"selectNodeContents", Range_selectNodeContents, 1},
                            {"compareBoundaryPoints", Range_compareBoundaryPoints, 2},
                            {"deleteContents", Range_deleteContents, 0},
                            {"extractContents", Range_extractContents, 0},
                            {"cloneContents", Range_cloneContents, 0},
                            {"insertNode", Range_insertNode, 1},
                            {"surroundContents", Range_surroundContents, 1},
                            {"cloneRange", Range_cloneRange, 0},
                            {"detach", Range_detach, 0},
                            {"isPointInRange", Range_isPointInRange, 2},
                            {"comparePoint", Range_comparePoint, 2},
                            {"intersectsNode", Range_intersectsNode, 1},
                            {"toString", Range_toString, 0},
                            {"createContextualFragment", Range_createContextualFragment, 1},
                            {"getClientRects", Range_clientRects<false>, 0},
                            {"getBoundingClientRect", Range_clientRects<true>, 0}};
  JS::RootedObject f(cx);
  for (const Fn& fn : kFns) {
    if (!(f = NewTrampoline(cx, fn.fn, fn.nargs, fn.name, slot, fn.nargs)) || !JS_DefineProperty(cx, proto, fn.name, f, JSPROP_ENUMERATE)) {
      return false;
    }
  }
  JS::RootedObject getter(cx, NewTrampoline(cx, Range_commonAncestorContainer, 0, "get commonAncestorContainer", slot, 0));
  return getter && JS_DefineProperty(cx, proto, "commonAncestorContainer", getter, nullptr, JSPROP_ENUMERATE) &&
         DefineNativeConsts(cx, proto, kRangeConsts);
}

// Document.createRange(): a live range of the document's window (the realm of `this`), collapsed at
// (the document, 0)
NATIVE(Document_createRange) {
  THIS_NODE;
  JSObject* self_ = js::CheckedUnwrapStatic(&args.thisv().toObject());
  JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(self_)), proto(cx);
  if (!RangePrototype(cx, global, &proto)) return false;
  RangeAttrs attrs(cx);
  JSObject* range = NewLiveRange(cx, proto, attrs, RNode{self}, 0);
  if (!range) return false;
  args.rval().setObject(*range);
  return JS_WrapValue(cx, args.rval());
}

// The Selection's range (native_selection.h): a live range of `global`'s window from the anchor to the
// focus, in tree order. Two points in different trees give a range collapsed at the anchor: a live
// range's boundaries always share a root (the JS gave this one boundaries in two trees).
static bool RangeBetween(JSContext* cx, JS::HandleObject global, JS::HandleValue anchorValue, JS::HandleValue anchorOffsetValue,
                         JS::HandleValue focusValue, JS::HandleValue focusOffsetValue, JS::MutableHandleValue rval) {
  RangeAttrs attrs(cx);
  RNode anchor, focus;
  uint32_t anchorOffset, focusOffset;
  // (the JS's live boundary refused a value that is not a node so)
  if (!ValueRNode(anchorValue, attrs, &anchor)) return ThrowTypeError(cx, "argument 2 is not a Node");
  if (!ValueRNode(focusValue, attrs, &focus)) return ThrowTypeError(cx, "argument 4 is not a Node");
  if (!JS::ToUint32(cx, anchorOffsetValue, &anchorOffset) || !JS::ToUint32(cx, focusOffsetValue, &focusOffset)) return false;
  JS::RootedObject proto(cx);
  if (!RangePrototype(cx, global, &proto)) return false;
  JS::RootedObject range(cx, NewLiveRange(cx, proto, attrs, anchor, anchorOffset));
  if (!range) return false;
  if (RRoot(focus) == RRoot(anchor)) {
    if (RPosition(focus, focusOffset, anchor, anchorOffset) == -1) WriteBounds(range, attrs, focus, focusOffset, anchor, anchorOffset);
    else WriteBounds(range, attrs, anchor, anchorOffset, focus, focusOffset);
  }
  rval.setObject(*range);
  return JS_WrapValue(cx, rval);
}
