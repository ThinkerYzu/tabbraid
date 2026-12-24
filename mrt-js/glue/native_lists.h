// NodeList and HTMLCollection in C++ (A27 native bindings stage 5, task e9dce, NATIVE-DOM-BINDINGS.md
// "Stage 5"). Included once, by native_interfaces.h, before the registry table; not a header of its own.
//
// Checkpoint 5a. A list is a legacy platform object (Web IDL #es-legacy-platform-objects), as Gecko's
// DOMProxyHandler makes nsINodeList and nsIHTMLCollection: a proxy of kNativeListClass whose target
// is an ordinary object holding the expandos, with the interface's prototype. Its supported indices
// (and, for an HTMLCollection, its [LegacyUnenumerableNamedProperties] names) are read from its
// members when asked. The members come from:
//
// - the arena, walked in C++ (childNodes, children, getElementsByTagName/NS/ClassName/Name, the
//   document's forms, images, links, scripts, embeds, plugins and anchors); the member ids are kept
//   with the generation they were read at (ListDepends), and read again only when it moved;
// - a static array (querySelectorAll, MutationRecord's addedNodes and removedNodes, an Attr's
//   childNodes);
// - a JS query (bridge.js's liveList, the adapter for the lists whose code other stages own: a
//   form's elements, a select's options, labels, a table's rows, radio lists, the window's named
//   elements, styleSheets), its result cached the same way unless the list says otherwise.
//
// [SameObject] lists and the getElementsBy* lists are found again through MrtJs::lists, keyed by the
// root's node id and the list's key: weak, as the wrapper cache is, so a list nobody holds goes (GAPS
// A24: Amazon read childNodes on 9,300 nodes); preserved (traced) once the page puts state on the
// list, as an expando preserves a reflector.

enum ListKind : uint8_t { LK_CHILD_NODES, LK_CHILDREN, LK_TAG, LK_TAG_NS, LK_CLASS, LK_NAME, LK_SELECTOR, LK_STATIC, LK_QUERY, LK_ALL_NAMED, LK_TOKENS };
// (the kinds whose members are values in LS_ITEMS, not node ids)
static bool IsValueKind(ListKind k) { return k == LK_STATIC || k == LK_QUERY || k == LK_TOKENS; }
// The proxy's reserved slots: the C++ state; the root's reflector; the members (static and query
// lists: an array); the query and its named getter, supported names and indexed setter (functions).
enum ListSlot { LS_STATE, LS_ROOT, LS_ITEMS, LS_QUERY, LS_NAMED, LS_NAMES, LS_SETTER, LS_COUNT };

// What a list's members depend on, as the __mrtRefresh op that gives its generation: any change of the
// DOM, a control's form state included (selectedOptions); the tree and its attributes; the tree alone.
// The last keeps its members through a loop that writes an attribute of each (task 19c07).
//
// LD_NAMED plus a set of the attributes after it: the tree and those attributes only, so writing
// `disabled` on each of a form's controls keeps form.elements (task bd194). The bits are in the order
// of host.rs's MEMBER_ATTRIBUTES.
enum ListDepends : uint8_t {
  LD_NOT_KEPT = 0, LD_FORM_STATE = 1, LD_ATTRIBUTES = 5, LD_TREE = 6, LD_NAMED = 64,
  LD_CLASS = 1, LD_FORM = 2, LD_HREF = 4, LD_ID = 8, LD_NAME = 16, LD_TYPE = 32
};

struct NativeList {
  ListKind kind;
  int iface = -1;           // the registry interface its members check (NodeList, HTMLCollection), -1 for another
  bool named = false;       // HTMLCollection's named getter (or the query's own)
  ListDepends depends = LD_ATTRIBUTES;  // (a query list as its maker says; else DependsOf its kind)
  bool html = true;         // (LK_TAG: whether root's document was an HTML document when the list was made)
  std::optional<std::string> ns;  // (LK_TAG_NS: the namespace, nullopt for null)
  std::string a;            // the name, local name, selector or name attribute value
  double generation = -1;   // the ListGeneration `ids` (or LS_ITEMS) was read at; -1: never
  std::vector<uint32_t> ids;
  std::string cacheKey;     // its MrtJs::lists key, "" when it has none
  std::optional<std::vector<std::string>> supported;  // (LK_TOKENS: the attribute's supported tokens, lowercase)
  size_t counted = 0;       // its bytes in sNativeListBytes
  size_t Bytes() const { return sizeof(*this) + ids.capacity() * sizeof(uint32_t) + a.capacity() + cacheKey.capacity(); }
};

// Live lists and their bytes, every thread's (native_bindings: lists, list_records).
static std::atomic<size_t> sNativeListsLive{0}, sNativeListBytes{0};

static const char* const kListInterfaceNames[] = {"NodeList", "HTMLCollection", "HTMLFormControlsCollection", "RadioNodeList",
                                                  "HTMLOptionsCollection"};
static_assert(IFACE_HTML_COLLECTION == IFACE_NODE_LIST + 1 && IFACE_HTML_FORM_CONTROLS_COLLECTION == IFACE_NODE_LIST + 2 &&
                  IFACE_RADIO_NODE_LIST == IFACE_NODE_LIST + 3 && IFACE_HTML_OPTIONS_COLLECTION == IFACE_NODE_LIST + 4,
              "the list interfaces are in kListInterfaceNames' order");
static bool EnsureInterface(JSContext* cx, JS::HandleObject global, int i, JS::MutableHandleObject aProto,
                            JS::MutableHandleObject aCtor);

// One class per interface, so that the engine's messages name it ("HTMLCollection doesn't have an
// indexed property setter"); a list of none of them (StyleSheetList) has the last.
static const JSClass kNativeListClass = PROXY_CLASS_DEF("NodeList", JSCLASS_HAS_RESERVED_SLOTS(LS_COUNT));
static const JSClass kNativeCollectionClass = PROXY_CLASS_DEF("HTMLCollection", JSCLASS_HAS_RESERVED_SLOTS(LS_COUNT));
static const JSClass kNativeFormControlsClass = PROXY_CLASS_DEF("HTMLFormControlsCollection", JSCLASS_HAS_RESERVED_SLOTS(LS_COUNT));
static const JSClass kNativeRadioListClass = PROXY_CLASS_DEF("RadioNodeList", JSCLASS_HAS_RESERVED_SLOTS(LS_COUNT));
static const JSClass kNativeOptionsClass = PROXY_CLASS_DEF("HTMLOptionsCollection", JSCLASS_HAS_RESERVED_SLOTS(LS_COUNT));
static const JSClass kNativeOtherListClass = PROXY_CLASS_DEF("StyleSheetList", JSCLASS_HAS_RESERVED_SLOTS(LS_COUNT));
static const JSClass kNativeTokenListClass = PROXY_CLASS_DEF("DOMTokenList", JSCLASS_HAS_RESERVED_SLOTS(LS_COUNT));
static bool IsNativeListClass(const JSClass* c) {
  return c == &kNativeListClass || c == &kNativeCollectionClass || c == &kNativeFormControlsClass || c == &kNativeRadioListClass ||
         c == &kNativeOptionsClass || c == &kNativeOtherListClass || c == &kNativeTokenListClass;
}
static const JSClass* ListClassOf(int iface) {
  switch (iface) {
    case IFACE_NODE_LIST: return &kNativeListClass;
    case IFACE_HTML_COLLECTION: return &kNativeCollectionClass;
    case IFACE_HTML_FORM_CONTROLS_COLLECTION: return &kNativeFormControlsClass;
    case IFACE_RADIO_NODE_LIST: return &kNativeRadioListClass;
    case IFACE_HTML_OPTIONS_COLLECTION: return &kNativeOptionsClass;
    case IFACE_DOM_TOKEN_LIST: return &kNativeTokenListClass;
    default: return &kNativeOtherListClass;
  }
}
// Whether a list of interface `iface` implements `want` (the subclasses of HTMLCollection and NodeList)
static bool ListIfaceIs(int iface, int want) {
  if (iface == want) return true;
  if (want == IFACE_HTML_COLLECTION) return iface == IFACE_HTML_FORM_CONTROLS_COLLECTION || iface == IFACE_HTML_OPTIONS_COLLECTION;
  if (want == IFACE_NODE_LIST) return iface == IFACE_RADIO_NODE_LIST;
  return false;
}

static NativeList* ListState(JSObject* list) {
  return static_cast<NativeList*>(js::GetProxyReservedSlot(list, LS_STATE).toPrivate());
}
// The list `v` is (seen through a permitted wrapper), or null.
static JSObject* ListObject(JS::HandleValue v) {
  if (!v.isObject()) return nullptr;
  JSObject* obj = &v.toObject();
  if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
  return obj && IsNativeListClass(JS::GetClass(obj)) ? obj : nullptr;
}

static ListDepends DependsOf(const NativeList* st) {
  switch (st->kind) {
    case LK_CHILD_NODES:
    case LK_CHILDREN:
    case LK_TAG:
    case LK_TAG_NS: return LD_TREE;
    case LK_CLASS: return ListDepends(LD_NAMED | LD_CLASS);
    case LK_NAME: return ListDepends(LD_NAMED | LD_NAME);
    case LK_ALL_NAMED: return ListDepends(LD_NAMED | LD_ID | LD_NAME);
    case LK_SELECTOR:
      // (one of kDocumentCollectionSelectors: links reads href, anchors name, the others no attribute)
      if (st->a.find('[') == std::string::npos) return LD_TREE;
      return ListDepends(LD_NAMED | LD_HREF | LD_NAME);
    default: return st->depends;
  }
}
// The generation of what the list's members depend on: they are current while it stays the same. A
// list that is not kept (its members depend on state outside the DOM) has NaN, equal to none.
static double ListGeneration(const NativeList* st) {
  ListDepends d = DependsOf(st);
  return d == LD_NOT_KEPT ? std::nan("") : mrt_dom_refresh(tJs->host, d, nullptr, 0);
}

// ---- the members ----

// mrt_dom_query's matches below `root` (not root), in tree order.
static void QueryIds(uint32_t root, const std::string& sel, std::vector<uint32_t>& out) {
  out.clear();
  int32_t n = mrt_dom_query(tJs->host, root, sel.data(), sel.size(), 0);
  for (int32_t i = 0; i < n; i++) out.push_back(mrt_dom_result(tJs->host, i));
}
static std::optional<std::string> NodeAttr(uint32_t el, const char* name) { return AttrOf(el, name); }
// Whether a tag name is one a type selector names as it is (prelude.js's isPlainTagName had it):
// an ASCII letter or `_`, then letters, digits, `_` and `-`.
static bool IsPlainTagName(const std::string& s) {
  auto letter = [](char c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z'); };
  if (s.empty() || !(letter(s[0]) || s[0] == '_')) return false;
  for (char c : s) {
    if (!(letter(c) || (c >= '0' && c <= '9') || c == '_' || c == '-')) return false;
  }
  return true;
}
// CSSOM #serialize-an-identifier, for a class token as a class selector (prelude.js's cssIdent had it)
static std::string CssIdent(const std::string& t) {
  static const char* hex = "0123456789abcdef";
  std::string out;
  for (size_t i = 0; i < t.size(); i++) {
    unsigned char c = t[i];
    if (c == 0) {
      out += "\xEF\xBF\xBD";
    } else if ((c >= 1 && c <= 0x1f) || c == 0x7f || (c >= '0' && c <= '9' && (i == 0 || (i == 1 && t[0] == '-')))) {
      out += '\\';
      if (c >= 16) out += hex[c >> 4];
      out += hex[c & 15];
      out += ' ';
    } else if (i == 0 && t.size() == 1 && c == '-') {
      out += "\\-";
    } else if (c >= 0x80 || c == '-' || c == '_' || (c >= '0' && c <= '9') || (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z')) {
      out += char(c);
    } else {
      out += '\\';
      out += char(c);
    }
  }
  return out;
}
static bool IsAsciiWhitespace(char c) { return c == ' ' || c == '\t' || c == '\n' || c == '\f' || c == '\r'; }

// HTMLAllCollection's IsAllNamedElement: the HTML elements whose name attribute names them in document.all
static bool IsAllNamedElement(uint32_t el) {
  static const char* const kTags[] = {"a", "button", "embed", "form", "iframe", "img", "input", "map", "meta", "object",
                                      "select", "textarea", "frame", "frameset"};
  if (!IsHTMLElementNode(el)) return false;
  std::string local = LocalName(el);
  for (const char* t : kTags) {
    if (local == t) return true;
  }
  return false;
}
static std::optional<std::string> NodeAttr(uint32_t el, const char* name);
// Whether element `el` has the name `name` in document.all: its id, or the name of an all-named element
static bool IsAllNamedMatch(uint32_t el, const std::string& name) {
  std::optional<std::string> id = NodeAttr(el, "id");
  if (id && *id == name) return true;
  if (!IsAllNamedElement(el)) return false;
  std::optional<std::string> n = NodeAttr(el, "name");
  return n && *n == name;
}

// The list's members from the arena, as node ids (the node kinds).
static void ReadListIds(NativeList* st, uint32_t root) {
  std::vector<uint32_t>& ids = st->ids;
  ids.clear();
  switch (st->kind) {
    case LK_CHILD_NODES:
    case LK_CHILDREN:
      for (uint32_t c = mrt_dom_link(tJs->host, root, LINK_FIRST); c; c = mrt_dom_link(tJs->host, c, LINK_NEXT)) {
        if (st->kind == LK_CHILDREN && mrt_dom_kind(tJs->host, c) != KIND_ELEMENT) continue;
        ids.push_back(c);
      }
      break;
    case LK_TAG: {
      // DOM #concept-getelementsbyqualifiedname: "*" every element; otherwise HTML elements by the
      // name ASCII-lowercased when root's document was an HTML document, the others by the name
      const std::string& name = st->a;
      if (name == "*") {
        QueryIds(root, "*", ids);
        break;
      }
      uint32_t doc = mrt_dom_kind(tJs->host, root) == KIND_DOCUMENT ? root : mrt_dom_node_document(tJs->host, root);
      if (IsPlainTagName(name) && st->html == IsHTMLDocument(doc)) {
        // (a type selector compares as root's document now has it: only the elements without a prefix)
        std::vector<uint32_t> all;
        QueryIds(root, name, all);
        for (uint32_t el : all) {
          if (!ElementPart(el, 1)) ids.push_back(el);
        }
        break;
      }
      std::string lower = name;
      for (char& c : lower) {
        if (c >= 'A' && c <= 'Z') c = char(c - 'A' + 'a');
      }
      std::vector<uint32_t> all;
      QueryIds(root, "*", all);
      for (uint32_t el : all) {
        std::optional<std::string> qualified = ElementPart(el, 2);
        if (qualified && *qualified == (st->html && IsHTMLElementNode(el) ? lower : name)) ids.push_back(el);
      }
      break;
    }
    case LK_TAG_NS: {
      std::vector<uint32_t> all;
      QueryIds(root, "*", all);
      std::string ns = st->ns ? *st->ns : std::string();
      for (uint32_t el : all) {
        if (ns != "*") {
          std::optional<std::string> elNs = ElementPart(el, 0);
          if ((elNs ? *elNs : std::string()) != ns) continue;
        }
        if (st->a != "*" && LocalName(el) != st->a) continue;
        ids.push_back(el);
      }
      break;
    }
    case LK_CLASS: {
      // the class selector of the names (Stylo matches it as root's document's mode asks)
      std::string sel;
      const std::string& names = st->a;
      for (size_t i = 0; i < names.size();) {
        while (i < names.size() && IsAsciiWhitespace(names[i])) i++;
        size_t start = i;
        while (i < names.size() && !IsAsciiWhitespace(names[i])) i++;
        if (i > start) sel += "." + CssIdent(names.substr(start, i - start));
      }
      if (!sel.empty()) QueryIds(root, sel, ids);
      break;
    }
    case LK_NAME: {
      // the elements of the document whose name attribute is the value, in tree order
      std::vector<uint32_t> all;
      QueryIds(root, "[name]", all);
      for (uint32_t el : all) {
        std::optional<std::string> v = NodeAttr(el, "name");
        if (v && *v == st->a) ids.push_back(el);
      }
      break;
    }
    case LK_SELECTOR:
      QueryIds(root, st->a, ids);
      break;
    case LK_ALL_NAMED: {
      // document.all's elements named `a` (HTMLAllCollection::GetNamedItem's content list)
      std::vector<uint32_t> all;
      QueryIds(root, "*", all);
      for (uint32_t el : all) {
        if (IsAllNamedMatch(el, st->a)) ids.push_back(el);
      }
      break;
    }
    default:
      break;
  }
}

// The tokens of attribute `attr` of element `el` (DOMTokenList's token set: split on ASCII whitespace,
// duplicates dropped); false when the element has no such attribute.
static bool TokensOf(uint32_t el, const std::string& attr, std::vector<std::string>& out) {
  out.clear();
  std::optional<std::string> value = NodeAttr(el, attr.c_str());
  if (!value) return false;
  const std::string& v = *value;
  for (size_t i = 0; i < v.size();) {
    while (i < v.size() && IsAsciiWhitespace(v[i])) i++;
    size_t start = i;
    while (i < v.size() && !IsAsciiWhitespace(v[i])) i++;
    if (i == start) continue;
    std::string t = v.substr(start, i - start);
    bool dup = false;
    for (const std::string& o : out) dup = dup || o == t;
    if (!dup) out.push_back(std::move(t));
  }
  return true;
}

// The members of `v` (an array, a list, or any other array-like) as a new array in the current realm.
static bool ListItemsArray(JSContext* cx, JS::HandleValue v, JS::MutableHandleObject out);

// Brings the list's members up to date: `ids` for the arena's kinds, LS_ITEMS for a query's.
static bool ListRefresh(JSContext* cx, JS::HandleObject list) {
  NativeList* st = ListState(list);
  if (st->kind == LK_STATIC) return true;
  double g = ListGeneration(st);
  if (st->kind == LK_TOKENS) {
    if (st->generation == g) return true;
    // DOMTokenList's token set: the attribute's value split on ASCII whitespace, each token once
    JS::RootedValue root(cx, js::GetProxyReservedSlot(list, LS_ROOT));
    std::vector<std::string> tokens;
    TokensOf(NodeOf(root), st->a, tokens);
    JSAutoRealm ar(cx, list);
    JS::RootedObject arr(cx, JS::NewArrayObject(cx, tokens.size()));
    if (!arr) return false;
    JS::RootedValue v(cx);
    for (size_t i = 0; i < tokens.size(); i++) {
      if (!NewString(cx, tokens[i].data(), tokens[i].size(), &v) || !JS_SetElement(cx, arr, uint32_t(i), v)) return false;
    }
    js::SetProxyReservedSlot(list, LS_ITEMS, JS::ObjectValue(*arr));
    ListState(list)->generation = g;
    return true;
  }
  if (st->kind != LK_QUERY) {
    if (st->generation != g) {
      JS::RootedValue root(cx, js::GetProxyReservedSlot(list, LS_ROOT));
      ReadListIds(st, NodeOf(root));
      st->generation = g;
      size_t bytes = st->Bytes();
      sNativeListBytes += bytes - st->counted;
      st->counted = bytes;
    }
    return true;
  }
  if (st->generation == g) return true;
  JSAutoRealm ar(cx, list);
  JS::RootedValue fn(cx, js::GetProxyReservedSlot(list, LS_QUERY)), result(cx);
  if (!JS_CallFunctionValue(cx, nullptr, fn, JS::HandleValueArray::empty(), &result)) return false;
  JS::RootedObject items(cx);
  if (!ListItemsArray(cx, result, &items)) return false;
  js::SetProxyReservedSlot(list, LS_ITEMS, JS::ObjectValue(*items));
  // (a query that changed the DOM is read again next time, as the JS did: the generation before it)
  ListState(list)->generation = g;
  return true;
}

static bool ListLength(JSContext* cx, JS::HandleObject list, uint32_t* n) {
  if (!ListRefresh(cx, list)) return false;
  NativeList* st = ListState(list);
  if (!IsValueKind(st->kind)) {
    *n = uint32_t(st->ids.size());
    return true;
  }
  JS::RootedObject items(cx, &js::GetProxyReservedSlot(list, LS_ITEMS).toObject());
  return JS::GetArrayLength(cx, items, n);
}
// Member `i`, undefined past the end.
static bool ListItem(JSContext* cx, JS::HandleObject list, uint32_t i, JS::MutableHandleValue v) {
  v.setUndefined();
  if (!ListRefresh(cx, list)) return false;
  NativeList* st = ListState(list);
  if (!IsValueKind(st->kind)) {
    if (i >= st->ids.size()) return true;
    if (!Wrap(cx, st->ids[i], v)) return false;
    return JS_WrapValue(cx, v);
  }
  JS::RootedObject items(cx, &js::GetProxyReservedSlot(list, LS_ITEMS).toObject());
  uint32_t n;
  if (!JS::GetArrayLength(cx, items, &n)) return false;
  if (i >= n) return true;
  if (!JS_GetElement(cx, items, i, v)) return false;
  return JS_WrapValue(cx, v);
}

static bool ListItemsArray(JSContext* cx, JS::HandleValue v, JS::MutableHandleObject out) {
  out.set(JS::NewArrayObject(cx, 0));
  if (!out) return false;
  if (!v.isObject()) return true;
  JS::RootedObject src(cx, &v.toObject()), list(cx, ListObject(v));
  JS::RootedValue item(cx);
  uint32_t n;
  if (list) {
    if (!ListLength(cx, list, &n)) return false;
    for (uint32_t i = 0; i < n; i++) {
      if (!ListItem(cx, list, i, &item) || !JS_SetElement(cx, out, i, item)) return false;
    }
    return true;
  }
  bool isArray;
  if (!JS::IsArrayObject(cx, src, &isArray)) return false;
  if (isArray) {
    if (!JS::GetArrayLength(cx, src, &n)) return false;
  } else {
    JS::RootedValue length(cx);
    if (!JS_GetProperty(cx, src, "length", &length)) return false;
    n = length.isNumber() ? uint32_t(length.toNumber()) : 0;
  }
  for (uint32_t i = 0; i < n; i++) {
    if (!JS_GetElement(cx, src, i, &item) || !JS_SetElement(cx, out, i, item)) return false;
  }
  return true;
}

// HTMLCollection's named getter (HTMLCollection::NamedItem): the first member whose id is `key`, or
// an HTML element whose name is; undefined when none (and for "").
static bool DefaultNamedItem(JSContext* cx, JS::HandleObject list, const std::string& key, JS::MutableHandleValue v) {
  v.setUndefined();
  if (key.empty()) return true;
  uint32_t n;
  if (!ListLength(cx, list, &n)) return false;
  NativeList* st = ListState(list);
  JS::RootedValue item(cx);
  for (uint32_t i = 0; i < n; i++) {
    uint32_t el;
    if (!IsValueKind(st->kind)) {
      el = st->ids[i];
    } else {
      if (!ListItem(cx, list, i, &item)) return false;
      el = NodeOf(item);
    }
    if (!el || mrt_dom_kind(tJs->host, el) != KIND_ELEMENT) continue;
    std::optional<std::string> id = NodeAttr(el, "id"), name;
    if ((id && *id == key) || (IsHTMLElementNode(el) && (name = NodeAttr(el, "name")) && *name == key)) {
      if (!Wrap(cx, el, v)) return false;
      return JS_WrapValue(cx, v);
    }
  }
  return true;
}
// HTMLCollection's supported names (GetSupportedNames): each member's id, then an HTML element's
// name, each once, in order.
static bool DefaultNames(JSContext* cx, JS::HandleObject list, std::vector<std::string>& out) {
  uint32_t n;
  if (!ListLength(cx, list, &n)) return false;
  NativeList* st = ListState(list);
  JS::RootedValue item(cx);
  auto add = [&out](const std::optional<std::string>& k) {
    if (!k || k->empty()) return;
    for (const std::string& s : out) {
      if (s == *k) return;
    }
    out.push_back(*k);
  };
  for (uint32_t i = 0; i < n; i++) {
    uint32_t el;
    if (!IsValueKind(st->kind)) {
      el = st->ids[i];
    } else {
      if (!ListItem(cx, list, i, &item)) return false;
      el = NodeOf(item);
    }
    if (!el || mrt_dom_kind(tJs->host, el) != KIND_ELEMENT) continue;
    add(NodeAttr(el, "id"));
    if (IsHTMLElementNode(el)) add(NodeAttr(el, "name"));
  }
  return true;
}

// ---- the [SameObject] and getElementsBy* caches ----

static std::string ListCacheKey(uint32_t node, const std::string& key) {
  return std::string(reinterpret_cast<const char*>(&node), sizeof(node)) + key;
}
// The live list `key` of `node`, if there is one.
static JSObject* CachedList(uint32_t node, const std::string& key) {
  auto it = tJs->lists.find(ListCacheKey(node, key));
  return it == tJs->lists.end() ? nullptr : it->second.list.get();
}
// The page put state on `list`: keep it as long as the runtime, as an expando keeps a reflector
// (Reflector_addProperty). A list without a cache entry has no identity to keep.
static void PreserveList(JSObject* list) {
  NativeList* st = ListState(list);
  if (st->cacheKey.empty() || !tJs) return;
  auto it = tJs->lists.find(st->cacheKey);
  if (it != tJs->lists.end() && it->second.list.unbarrieredGet() == list) it->second.preserved = true;
}

// ---- the proxy ----

static bool ListIndexOf(JS::HandleId id, uint32_t* index) { return LegacyIndexOf(id, index); }

class NativeListHandler : public js::ForwardingProxyHandler {
 public:
  static const char family;
  constexpr NativeListHandler() : js::ForwardingProxyHandler(&family) {}

  // The visible named property `id` (a supported name not on the object or its prototype chain:
  // not [LegacyOverrideBuiltIns]), else undefined.
  static bool Named(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::MutableHandleValue v) {
    v.setUndefined();
    NativeList* st = ListState(proxy);
    if (!st->named || !id.isString()) return true;
    JS::RootedObject target(cx, js::GetProxyTargetObject(proxy));
    bool found;
    if (!JS_HasPropertyById(cx, target, id, &found)) return false;
    if (found) return true;
    JS::RootedValue key(cx, JS::StringValue(id.toString()));
    JS::RootedValue named(cx, js::GetProxyReservedSlot(proxy, LS_NAMED));
    if (named.isObject()) {
      if (!ListRefresh(cx, proxy)) return false;
      JS::RootedValueArray<2> argv(cx);
      argv[0].set(js::GetProxyReservedSlot(proxy, LS_ITEMS));
      argv[1].set(key);
      return JS_CallFunctionValue(cx, nullptr, named, argv, v);
    }
    std::string k;
    if (!ArgDOMString(cx, key, k)) return false;
    return DefaultNamedItem(cx, proxy, k, v);
  }
  static bool HasSetter(JSObject* proxy) { return js::GetProxyReservedSlot(proxy, LS_SETTER).isObject(); }
  static bool CallSetter(JSContext* cx, JS::HandleObject proxy, uint32_t index, JS::HandleValue value) {
    JS::RootedValue fn(cx, js::GetProxyReservedSlot(proxy, LS_SETTER)), ignored(cx);
    JS::RootedValueArray<2> argv(cx);
    argv[0].setNumber(index);
    argv[1].set(value);
    return JS_CallFunctionValue(cx, nullptr, fn, argv, &ignored);
  }

  bool getOwnPropertyDescriptor(JSContext* cx, JS::HandleObject proxy, JS::HandleId id,
                                JS::MutableHandle<mozilla::Maybe<JS::PropertyDescriptor>> desc) const override {
    uint32_t index;
    JS::RootedValue v(cx);
    if (ListIndexOf(id, &index)) {
      if (!ListItem(cx, proxy, index, &v)) return false;
      if (!v.isUndefined()) {
        unsigned attrs = JSPROP_ENUMERATE | (HasSetter(proxy) ? 0 : JSPROP_READONLY);
        desc.set(mozilla::Some(JS::PropertyDescriptor::Data(v, attrs)));
        return true;
      }
      // (an index is never an expando)
      desc.set(mozilla::Nothing());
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
    if (ListIndexOf(id, &index)) {
      // the indexed setter takes a data descriptor's value; anything else is refused
      if (!HasSetter(proxy) || desc.isAccessorDescriptor()) return result.failNoIndexedSetter();
      JS::RootedValue value(cx, desc.hasValue() ? desc.value() : JS::UndefinedValue());
      if (!CallSetter(cx, proxy, index, value)) return false;
      return result.succeed();
    }
    JS::RootedValue v(cx);
    if (!Named(cx, proxy, id, &v)) return false;
    if (!v.isUndefined()) return result.failNoNamedSetter();
    PreserveList(proxy);
    return js::ForwardingProxyHandler::defineProperty(cx, proxy, id, desc, result);
  }
  // indices, the visible names, then the expandos
  bool ownPropertyKeys(JSContext* cx, JS::HandleObject proxy, JS::MutableHandleIdVector props) const override {
    uint32_t n;
    if (!ListLength(cx, proxy, &n)) return false;
    for (uint32_t i = 0; i < n; i++) {
      if (!props.append(JS::PropertyKey::Int(int32_t(i)))) return false;
    }
    JS::RootedObject target(cx, js::GetProxyTargetObject(proxy));
    NativeList* st = ListState(proxy);
    if (st->named) {
      JS::RootedValue namesFn(cx, js::GetProxyReservedSlot(proxy, LS_NAMES));
      JS::RootedValueVector names(cx);
      if (namesFn.isObject()) {
        JS::RootedValueArray<1> argv(cx);
        argv[0].set(js::GetProxyReservedSlot(proxy, LS_ITEMS));
        JS::RootedValue result(cx);
        if (!JS_CallFunctionValue(cx, nullptr, namesFn, argv, &result)) return false;
        JS::RootedObject arr(cx);
        if (!ListItemsArray(cx, result, &arr)) return false;
        uint32_t count;
        if (!JS::GetArrayLength(cx, arr, &count)) return false;
        JS::RootedValue name(cx);
        for (uint32_t i = 0; i < count; i++) {
          if (!JS_GetElement(cx, arr, i, &name) || !names.append(name)) return false;
        }
      } else {
        std::vector<std::string> keys;
        if (!DefaultNames(cx, proxy, keys)) return false;
        JS::RootedValue name(cx);
        for (const std::string& k : keys) {
          if (!NewString(cx, k.data(), k.size(), &name) || !names.append(name)) return false;
        }
      }
      JS::RootedId id(cx);
      for (size_t i = 0; i < names.length(); i++) {
        if (!JS_ValueToId(cx, names[i], &id)) return false;
        uint32_t index;
        if (ListIndexOf(id, &index)) continue;
        bool found;
        if (!JS_HasPropertyById(cx, target, id, &found)) return false;
        if (!found && !props.append(id)) return false;
      }
    }
    return js::GetPropertyKeys(cx, target, JSITER_OWNONLY | JSITER_HIDDEN | JSITER_SYMBOLS, props);
  }
  bool delete_(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::ObjectOpResult& result) const override {
    uint32_t index;
    JS::RootedValue v(cx);
    if (ListIndexOf(id, &index)) {
      if (!ListItem(cx, proxy, index, &v)) return false;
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
    if (ListIndexOf(id, &index)) {
      if (!ListItem(cx, proxy, index, vp)) return false;
    } else if (!Named(cx, proxy, id, vp)) {
      return false;
    }
    if (!vp.isUndefined()) return true;
    return js::ForwardingProxyHandler::get(cx, proxy, receiver, id, vp);
  }
  // Web IDL's [[Set]]: the indexed setter when the receiver is the list; named properties ignored
  bool set(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::HandleValue v, JS::HandleValue receiver,
           JS::ObjectOpResult& result) const override {
    uint32_t index;
    if (ListIndexOf(id, &index)) {
      if (HasSetter(proxy) && receiver.isObject() && &receiver.toObject() == proxy) {
        if (!CallSetter(cx, proxy, index, v)) return false;
        return result.succeed();
      }
      return result.failReadOnly();
    }
    return js::ForwardingProxyHandler::set(cx, proxy, id, v, receiver, result);
  }
  bool setPrototype(JSContext* cx, JS::HandleObject proxy, JS::HandleObject proto, JS::ObjectOpResult& result) const override {
    PreserveList(proxy);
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
  void finalize(JS::GCContext* gcx, JSObject* proxy) const override {
    JS::Value v = js::GetProxyReservedSlot(proxy, LS_STATE);
    if (v.isUndefined()) return;
    NativeList* st = static_cast<NativeList*>(v.toPrivate());
    if (!st) return;
    sNativeListsLive--;
    sNativeListBytes -= st->counted;
    delete st;
  }
  bool finalizeInBackground(const JS::Value& priv) const override { return false; }
};
const char NativeListHandler::family = 0;
static const NativeListHandler kNativeListHandler;

// A new list in `global`'s realm with state `st`, of interface `iface` (its prototype, or `proto`
// when given), over `root` (a reflector, or undefined).
static JSObject* NewNativeList(JSContext* cx, JS::HandleObject global, std::unique_ptr<NativeList> st, JS::HandleObject proto,
                               JS::HandleValue root) {
  JSAutoRealm ar(cx, global);
  JS::RootedObject p(cx, proto), ctor(cx);
  if (!p && st->iface >= 0 && !EnsureInterface(cx, global, st->iface, &p, &ctor)) return nullptr;
  if (!p) p = JS::GetRealmObjectPrototype(cx);
  JS::RootedObject target(cx, JS_NewObjectWithGivenProto(cx, nullptr, p));
  if (!target) return nullptr;
  js::ProxyOptions options;
  options.setClass(ListClassOf(st->iface)).setLazyProto(true);
  JS::RootedValue targetValue(cx, JS::ObjectValue(*target));
  JS::RootedObject list(cx, js::NewProxyObject(cx, &kNativeListHandler, targetValue, nullptr, options));
  if (!list) return nullptr;
  st->counted = st->Bytes();
  sNativeListsLive++;
  sNativeListBytes += st->counted;
  js::SetProxyReservedSlot(list, LS_STATE, JS::PrivateValue(st.release()));
  js::SetProxyReservedSlot(list, LS_ROOT, root);
  return list;
}

// Records `list` as node `node`'s list `key`.
static void RememberList(uint32_t node, const std::string& key, JSObject* list) {
  std::string k = ListCacheKey(node, key);
  NativeList* st = ListState(list);
  st->cacheKey = k;
  size_t bytes = st->Bytes();
  sNativeListBytes += bytes - st->counted;
  st->counted = bytes;
  MrtJs::ListEntry& e = tJs->lists[k];
  e.list = list;
  e.preserved = false;
}

// Node `node`'s list `key` of kind `kind` (string `a`), made in the node's window when there is none.
static bool NodeList_for(JSContext* cx, uint32_t node, ListKind kind, int iface, const std::string& key,
                         JS::MutableHandleValue rval, const std::string& a = std::string(), bool html = true,
                         std::optional<std::string> ns = std::nullopt, bool keep = true) {
  if (JSObject* list = keep ? CachedList(node, key) : nullptr) {
    rval.setObject(*list);
    return JS_WrapValue(cx, rval);
  }
  JS::RootedValue root(cx);
  if (!Wrap(cx, node, &root)) return false;
  JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(js::CheckedUnwrapStatic(&root.toObject())));
  auto st = std::make_unique<NativeList>();
  st->kind = kind;
  st->iface = iface;
  st->named = iface == IFACE_HTML_COLLECTION;
  st->a = a;
  st->html = html;
  st->ns = std::move(ns);
  JS::RootedObject list(cx, NewNativeList(cx, global, std::move(st), nullptr, root));
  if (!list) return false;
  if (keep) RememberList(node, key, list);
  rval.setObject(*list);
  return JS_WrapValue(cx, rval);
}

// A static list of interface `iface` over `items` (an array), made in `global`'s realm.
static bool StaticList(JSContext* cx, JS::HandleObject global, int iface, JS::HandleObject proto, JS::HandleObject items,
                       JS::MutableHandleValue rval) {
  auto st = std::make_unique<NativeList>();
  st->kind = LK_STATIC;
  st->iface = iface;
  st->named = iface == IFACE_HTML_COLLECTION;
  JS::RootedObject list(cx, NewNativeList(cx, global, std::move(st), proto, JS::UndefinedHandleValue));
  if (!list) return false;
  JS::RootedObject copy(cx);
  {
    JSAutoRealm ar(cx, global);
    JS::RootedValue v(cx, JS::ObjectValue(*items));
    if (!JS_WrapValue(cx, &v) || !ListItemsArray(cx, v, &copy)) return false;
  }
  js::SetProxyReservedSlot(list, LS_ITEMS, JS::ObjectValue(*copy));
  rval.setObject(*list);
  return JS_WrapValue(cx, rval);
}

// A static NodeList of nodes `ids`, made in the window of `rootNode`'s reflector (querySelectorAll:
// a [NewObject] in its receiver's realm), or the current one.
static bool StaticNodeList(JSContext* cx, const std::vector<uint32_t>& ids, uint32_t rootNode, JS::MutableHandleValue rval) {
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedValue v(cx);
  if (rootNode) {
    if (!Wrap(cx, rootNode, &v)) return false;
    global = JS::GetNonCCWObjectGlobal(js::CheckedUnwrapStatic(&v.toObject()));
  }
  JS::RootedObject arr(cx);
  {
    JSAutoRealm ar(cx, global);
    arr = JS::NewArrayObject(cx, ids.size());
    if (!arr) return false;
    for (size_t i = 0; i < ids.size(); i++) {
      if (!Wrap(cx, ids[i], &v) || !JS_WrapValue(cx, &v) || !JS_SetElement(cx, arr, uint32_t(i), v)) return false;
    }
  }
  return StaticList(cx, global, IFACE_NODE_LIST, nullptr, arr, rval);
}

// ---- NodeList's and HTMLCollection's members ----

static JSObject* ThisList(const JS::CallArgs& args) { return ListObject(args.thisv()); }

static bool List_item(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject list(cx, ThisList(args));
  uint32_t i;
  if (!JS::ToUint32(cx, args.get(0), &i) || !ListItem(cx, list, i, args.rval())) return false;
  if (args.rval().isUndefined()) args.rval().setNull();
  return true;
}
static bool List_length(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject list(cx, ThisList(args));
  uint32_t n;
  if (!ListLength(cx, list, &n)) return false;
  args.rval().setNumber(n);
  return true;
}
static bool HTMLCollection_namedItem(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject list(cx, ThisList(args));
  std::string key;
  if (!ArgDOMString(cx, args.get(0), key) || !DefaultNamedItem(cx, list, key, args.rval())) return false;
  if (args.rval().isUndefined()) args.rval().setNull();
  return true;
}

template <int IFACE>
static bool List_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = IsNativeListClass(JS::GetClass(obj)) && ListIfaceIs(ListState(obj)->iface, IFACE);
  return true;
}

// The prototype's members in the order bridge.js's listClass gave them (the key-order fixture):
// item, length, then namedItem, or NodeList's forEach, entries, keys and values (Array.prototype's,
// Web IDL #es-iterable), then @@iterator (Array.prototype.values).
static bool DefineListMembers(JSContext* cx, JS::HandleObject proto, int i) {
  int slot = kNativeSlotBase + i;
  JS::RootedObject item(cx, NewTrampoline(cx, List_item, 1, "item", slot, 1));
  JS::RootedObject length(cx, NewTrampoline(cx, List_length, 0, "get length", slot, 0));
  if (!item || !length || !JS_DefineProperty(cx, proto, "item", item, JSPROP_ENUMERATE) ||
      !JS_DefineProperty(cx, proto, "length", length, nullptr, JSPROP_ENUMERATE)) {
    return false;
  }
  JS::RootedObject arrayProto(cx, JS::GetRealmArrayPrototype(cx));
  if (!arrayProto) return false;
  JS::RootedValue f(cx);
  if (i == IFACE_HTML_COLLECTION) {
    JS::RootedObject named(cx, NewTrampoline(cx, HTMLCollection_namedItem, 1, "namedItem", slot, 1));
    if (!named || !JS_DefineProperty(cx, proto, "namedItem", named, JSPROP_ENUMERATE)) return false;
  } else {
    for (const char* name : {"forEach", "entries", "keys", "values"}) {
      if (!JS_GetProperty(cx, arrayProto, name, &f) || !JS_DefineProperty(cx, proto, name, f, JSPROP_ENUMERATE)) return false;
    }
  }
  JS::RootedId iterator(cx, JS::PropertyKey::Symbol(JS::GetWellKnownSymbol(cx, JS::SymbolCode::iterator)));
  return JS_GetProperty(cx, arrayProto, "values", &f) && JS_DefinePropertyById(cx, proto, iterator, f, 0);
}

// ---- the getters and operations that make lists ----

NATIVE(Node_childNodes) {
  THIS_NODE;
  return NodeList_for(cx, self, LK_CHILD_NODES, IFACE_NODE_LIST, "childNodes", args.rval());
}
NATIVE(Element_children) {
  THIS_NODE;
  return NodeList_for(cx, self, LK_CHILDREN, IFACE_HTML_COLLECTION, "children", args.rval());
}
// The document's collections (HTML #dom-document-forms and the others), by the selectors bridge.js
// used: their list keys and selectors.
static const char* const kDocumentCollectionNames[] = {"forms", "images", "links", "scripts", "embeds", "plugins", "anchors"};
static const char* const kDocumentCollectionSelectors[] = {"form", "img", "a[href],area[href]", "script", "embed", "embed", "a[name]"};
template <int I>
static bool Document_collection(JSContext* cx, unsigned argc, JS::Value* vp) {
  THIS_NODE;
  return NodeList_for(cx, self, LK_SELECTOR, IFACE_HTML_COLLECTION, kDocumentCollectionNames[I], args.rval(),
                      kDocumentCollectionSelectors[I]);
}
// getElementsByTagName: the arguments converted at the call; whether root's document is an HTML
// document is decided now (DOM: when the list is created)
NATIVE(ParentNode_getElementsByTagName) {
  THIS_NODE;
  std::string name;
  if (!ArgDOMString(cx, args.get(0), name)) return false;
  uint32_t doc = mrt_dom_kind(tJs->host, self) == KIND_DOCUMENT ? self : mrt_dom_node_document(tJs->host, self);
  bool html = IsHTMLDocument(doc);
  std::string key = std::string("getElementsByTagName") + '\0' + name + '\0' + (html ? "1" : "0");
  return NodeList_for(cx, self, LK_TAG, IFACE_HTML_COLLECTION, key, args.rval(), name, html);
}
NATIVE(ParentNode_getElementsByTagNameNS) {
  THIS_NODE;
  std::optional<std::string> ns;
  std::string local;
  if (!args.get(0).isNullOrUndefined()) {
    std::string s;
    if (!ArgDOMString(cx, args[0], s)) return false;
    if (!s.empty()) ns = s;
  }
  if (!ArgDOMString(cx, args.get(1), local)) return false;
  std::string key = std::string("getElementsByTagNameNS") + '\0' + (ns ? "1" + *ns : "0") + '\0' + local;
  return NodeList_for(cx, self, LK_TAG_NS, IFACE_HTML_COLLECTION, key, args.rval(), local, true, ns);
}
NATIVE(ParentNode_getElementsByClassName) {
  THIS_NODE;
  std::string names;
  if (!ArgDOMString(cx, args.get(0), names)) return false;
  return NodeList_for(cx, self, LK_CLASS, IFACE_HTML_COLLECTION, std::string("getElementsByClassName") + '\0' + names,
                      args.rval(), names);
}
NATIVE(Document_getElementsByName) {
  THIS_NODE;
  std::string name;
  if (!ArgDOMString(cx, args.get(0), name)) return false;
  return NodeList_for(cx, self, LK_NAME, IFACE_NODE_LIST, std::string("getElementsByName") + '\0' + name, args.rval(), name);
}

// The controls form.elements holds, as node ids in tree order: the listed elements of the form's tree
// whose form owner is `form`, without image inputs. (Form-associated custom elements are listed too.)
//
// The owner is found as mrt_dom_form_owner finds it. Controls mostly share a parent or a form
// attribute, so the last owner found by each is kept: an id's element takes a walk of the tree.
static void FormControlIds(uint32_t form, std::vector<uint32_t>& out) {
  out.clear();
  uint32_t root = form;
  while (uint32_t p = mrt_dom_link(tJs->host, root, LINK_PARENT)) root = p;
  std::vector<uint32_t> listed;
  if (tJs->ce.mControls.empty()) {
    QueryIds(root, "button,fieldset,input,object,output,select,textarea", listed);
  } else {
    static const std::unordered_set<std::string> kListed = {"button", "fieldset", "input", "object", "output", "select", "textarea"};
    QueryIds(root, "*", listed);
    std::erase_if(listed, [](uint32_t el) { return !tJs->ce.mControls.count(el) && !kListed.count(LocalName(el)); });
  }
  std::optional<std::string> lastId;
  uint32_t idOwner = 0, lastParent = 0, parentOwner = 0;
  for (uint32_t el : listed) {
    uint32_t owner;
    if (std::optional<std::string> id = NodeAttr(el, "form")) {
      if (id != lastId) {
        idOwner = mrt_dom_form_owner(tJs->host, el);
        lastId = std::move(id);
      }
      owner = idOwner;
    } else if (mrt_dom_has_hidden_form_owner(tJs->host, el)) {
      owner = mrt_dom_form_owner(tJs->host, el);
    } else {
      uint32_t parent = mrt_dom_link(tJs->host, el, LINK_PARENT);
      if (parent != lastParent) {
        lastParent = parentOwner = parent;
        while (parentOwner && !(mrt_dom_kind(tJs->host, parentOwner) == KIND_ELEMENT && LocalName(parentOwner) == "form")) {
          parentOwner = mrt_dom_link(tJs->host, parentOwner, LINK_PARENT);
        }
      }
      owner = parentOwner;
    }
    if (owner != form) continue;
    if (LocalName(el) == "input") {
      std::string type = NodeAttr(el, "type").value_or("");
      for (char& c : type) {
        if (c >= 'A' && c <= 'Z') c = char(c - 'A' + 'a');
      }
      if (type == "image") continue;
    }
    out.push_back(el);
  }
}

// The images that are `form`'s by name, as node ids in tree order: those below it, or, once the parser
// has given any element a form that the tree does not show, all of the tree's whose owner it is.
static void FormImageIds(uint32_t form, std::vector<uint32_t>& out) {
  if (!mrt_dom_has_hidden_form_owner(tJs->host, 0)) return QueryIds(form, "img", out);
  uint32_t root = form;
  while (uint32_t p = mrt_dom_link(tJs->host, root, LINK_PARENT)) root = p;
  QueryIds(root, "img", out);
  std::erase_if(out, [form](uint32_t el) { return mrt_dom_form_owner(tJs->host, el) != form; });
}

// ---- bridge.js's adapters (__mrtList, deleted from the window once taken) ----
//
// __mrtList(op, ...): 0 (iface, proto, query, named, names, setter, depends, node, key): a query list,
//   (named, names, setter: functions or null; named(items, name) undefined when none, names(items) an array)
//   the one node `node` has for `key` when it is alive (node null: none kept); iface 0 NodeList,
//   1 HTMLCollection, -1 neither (StyleSheetList); proto null for the interface's own; depends a
//   ListDepends;
// 1 (iface, proto, items): a static list of a copy of `items`;
// 2 (value): the members of a list as a new array, undefined when `value` is not one;
// 3 (node, key): node's list `key` when it is alive, else undefined.
// 4 (node, key, list): records `list` (a native list) as node's list `key`; returns it.
// 5 (form): the controls of form.elements as a new array (FormControlIds).
// 6 (form): the form's images as a new array (FormImageIds).
NATIVE(Global_mrtList) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int op = args.get(0).isInt32() ? args[0].toInt32() : -1;
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  // (an interface by index, 0 NodeList and 1 HTMLCollection, or by name, one of the list interfaces)
  auto ifaceOf = [cx](JS::HandleValue v) {
    if (v.isString()) {
      JSLinearString* name = JS_EnsureLinearString(cx, v.toString());
      for (int i : {IFACE_NODE_LIST, IFACE_HTML_COLLECTION, IFACE_HTML_FORM_CONTROLS_COLLECTION, IFACE_RADIO_NODE_LIST,
                    IFACE_HTML_OPTIONS_COLLECTION}) {
        if (name && JS_LinearStringEqualsAscii(name, kListInterfaceNames[i - IFACE_NODE_LIST])) return i;
      }
      return -1;
    }
    return !v.isInt32() || v.toInt32() < 0 ? -1 : v.toInt32() == 0 ? IFACE_NODE_LIST : IFACE_HTML_COLLECTION;
  };
  switch (op) {
    case 0: {
      uint32_t node = NodeOf(args.get(8));
      std::string key;
      if (node && !ArgUTF8(cx, args.get(9), key)) return false;
      if (node) {
        if (JSObject* list = CachedList(node, key)) {
          args.rval().setObject(*list);
          return JS_WrapValue(cx, args.rval());
        }
      }
      auto st = std::make_unique<NativeList>();
      st->kind = LK_QUERY;
      st->iface = ifaceOf(args.get(1));
      st->named = ListIfaceIs(st->iface, IFACE_HTML_COLLECTION);
      int depends = args.get(7).isInt32() ? args[7].toInt32() : -1;
      if (depends != LD_NOT_KEPT && depends != LD_FORM_STATE && depends != LD_ATTRIBUTES && depends != LD_TREE &&
          (depends < LD_NAMED || depends >= 2 * LD_NAMED)) {
        return ThrowTypeError(cx, "__mrtList: depends");
      }
      st->depends = ListDepends(depends);
      JS::RootedObject proto(cx, args.get(2).isObject() ? &args[2].toObject() : nullptr);
      JS::RootedObject list(cx, NewNativeList(cx, global, std::move(st), proto, JS::UndefinedHandleValue));
      if (!list) return false;
      JS::RootedObject empty(cx, JS::NewArrayObject(cx, 0));
      if (!empty) return false;
      js::SetProxyReservedSlot(list, LS_ITEMS, JS::ObjectValue(*empty));
      if (!args.get(3).isObject() || !JS::IsCallable(&args[3].toObject())) return ThrowTypeError(cx, "__mrtList: query");
      js::SetProxyReservedSlot(list, LS_QUERY, args[3]);
      const ListSlot slots[] = {LS_NAMED, LS_NAMES, LS_SETTER};
      for (int i = 0; i < 3; i++) {
        if (args.get(4 + i).isObject()) js::SetProxyReservedSlot(list, slots[i], args[4 + i]);
      }
      if (args.get(4).isObject()) ListState(list)->named = true;
      // (an HTMLOptionsCollection's members forward to its select, the node it is kept for)
      if (node && ListState(list)->iface == IFACE_HTML_OPTIONS_COLLECTION) js::SetProxyReservedSlot(list, LS_ROOT, args[8]);
      // (the query runs now: it checks its receiver, as the JS did)
      if (!ListRefresh(cx, list)) return false;
      if (node) RememberList(node, key, list);
      args.rval().setObject(*list);
      return true;
    }
    case 1: {
      if (!args.get(3).isObject()) return ThrowTypeError(cx, "__mrtList: items");
      JS::RootedObject proto(cx, args.get(2).isObject() ? &args[2].toObject() : nullptr), items(cx, &args[3].toObject());
      return StaticList(cx, global, ifaceOf(args.get(1)), proto, items, args.rval());
    }
    case 2: {
      if (!ListObject(args.get(1))) {
        args.rval().setUndefined();
        return true;
      }
      JS::RootedObject arr(cx);
      if (!ListItemsArray(cx, args.get(1), &arr)) return false;
      args.rval().setObject(*arr);
      return true;
    }
    case 3: {
      uint32_t node = NodeOf(args.get(1));
      std::string key;
      args.rval().setUndefined();
      if (!node) return true;
      if (!ArgUTF8(cx, args.get(2), key)) return false;
      JSObject* list = CachedList(node, key);
      if (!list) {
        args.rval().setUndefined();
        return true;
      }
      args.rval().setObject(*list);
      return JS_WrapValue(cx, args.rval());
    }
    case 4: {
      uint32_t node = NodeOf(args.get(1));
      JSObject* list = ListObject(args.get(3));
      std::string key;
      if (!node || !list || !ArgUTF8(cx, args.get(2), key)) return node && list ? false : ThrowTypeError(cx, "__mrtList: (node, key, list)");
      RememberList(node, key, list);
      args.rval().set(args.get(3));
      return true;
    }
    case 5:
    case 6: {
      uint32_t form = NodeOf(args.get(1));
      if (!form) return ThrowTypeError(cx, "__mrtList: (form)");
      std::vector<uint32_t> ids;
      (args[0].toInt32() == 5 ? FormControlIds : FormImageIds)(form, ids);
      JS::RootedObject arr(cx, JS::NewArrayObject(cx, ids.size()));
      if (!arr) return false;
      JS::RootedValue v(cx);
      for (size_t i = 0; i < ids.size(); i++) {
        if (!Wrap(cx, ids[i], &v) || !JS_WrapValue(cx, &v) || !JS_SetElement(cx, arr, uint32_t(i), v)) return false;
      }
      args.rval().setObject(*arr);
      return true;
    }
  }
  return ThrowTypeError(cx, "__mrtList: no op %d", op);
}

// MutationRecord's addedNodes and removedNodes ([SameObject]): the record keeps an array of the
// nodes until the first read, which puts a static NodeList, made in the record's window, in its place.
static bool MutationRecordList(JSContext* cx, JS::HandleObject record, int slot, JS::MutableHandleValue rval) {
  JS::RootedValue v(cx, JS::GetReservedSlot(record, slot));
  if (!v.isObject() || ListObject(v)) {
    rval.set(v);
    return JS_WrapValue(cx, rval);
  }
  JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(record)), items(cx, &v.toObject());
  JS::RootedValue list(cx);
  if (!StaticList(cx, global, IFACE_NODE_LIST, nullptr, items, &list)) return false;
  JS::SetReservedSlot(record, slot, list);
  rval.set(list);
  return JS_WrapValue(cx, rval);
}

// ---- checkpoint 5b: HTMLFormControlsCollection, RadioNodeList, HTMLOptionsCollection ----
//
// Native lists of their own interfaces (subclasses of HTMLCollection and NodeList). Which elements
// they hold, and a form's named controls, are still bridge.js's queries (stage 6 owns forms and
// selects); the members are here.

// HTMLFormControlsCollection.namedItem(name): the query's named getter (bridge.js's formControlNamed:
// the one control, or a RadioNodeList of them), null when nothing has the name
static bool HTMLFormControlsCollection_namedItem(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject list(cx, ThisList(args));
  JS::RootedString name(cx, JS::ToString(cx, args.get(0)));
  if (!name) return false;
  args.rval().setNull();
  JS::RootedValue named(cx, js::GetProxyReservedSlot(list, LS_NAMED));
  if (JS_GetStringLength(name) == 0) return true;
  if (!named.isObject()) {
    std::string key;
    JS::RootedValue v(cx, JS::StringValue(name));
    if (!ArgDOMString(cx, v, key) || !DefaultNamedItem(cx, list, key, args.rval())) return false;
  } else {
    if (!ListRefresh(cx, list)) return false;
    JS::RootedValueArray<2> argv(cx);
    argv[0].set(js::GetProxyReservedSlot(list, LS_ITEMS));
    argv[1].setString(name);
    if (!JS_CallFunctionValue(cx, nullptr, named, argv, args.rval())) return false;
  }
  if (args.rval().isUndefined()) args.rval().setNull();
  return true;
}
static const JSFunctionSpec kHTMLFormControlsCollectionFns[] = {
    JS_FN("namedItem", HTMLFormControlsCollection_namedItem, 1, JSPROP_ENUMERATE), JS_FS_END};

// Whether a member is a radio button (an input whose type attribute is "radio", ASCII case-insensitively)
static bool IsRadioButton(uint32_t el) {
  if (!el || mrt_dom_kind(tJs->host, el) != KIND_ELEMENT || LocalName(el) != "input") return false;
  std::optional<std::string> type = NodeAttr(el, "type");
  if (!type) return false;
  std::string t = *type;
  for (char& c : t) {
    if (c >= 'A' && c <= 'Z') c = char(c - 'A' + 'a');
  }
  return t == "radio";
}
// RadioNodeList.value (HTML #dom-radionodelist-value): the first checked radio button's value, or ""
static bool RadioNodeList_value(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject list(cx, ThisList(args)), el(cx);
  uint32_t n;
  if (!ListLength(cx, list, &n)) return false;
  JS::RootedValue item(cx), checked(cx);
  for (uint32_t i = 0; i < n; i++) {
    if (!ListItem(cx, list, i, &item)) return false;
    if (!IsRadioButton(NodeOf(item))) continue;
    el = &item.toObject();
    if (!JS_GetProperty(cx, el, "checked", &checked)) return false;
    if (JS::ToBoolean(checked)) return JS_GetProperty(cx, el, "value", args.rval());
  }
  args.rval().set(JS_GetEmptyStringValue(cx));
  return true;
}
// and its setter: the first radio button whose value is the value becomes checked
static bool RadioNodeList_set_value(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject list(cx, ThisList(args)), el(cx);
  JS::RootedString v(cx, JS::ToString(cx, args.get(0)));
  if (!v) return false;
  args.rval().setUndefined();
  uint32_t n;
  if (!ListLength(cx, list, &n)) return false;
  JS::RootedValue item(cx), value(cx);
  for (uint32_t i = 0; i < n; i++) {
    if (!ListItem(cx, list, i, &item)) return false;
    if (!IsRadioButton(NodeOf(item))) continue;
    el = &item.toObject();
    if (!JS_GetProperty(cx, el, "value", &value)) return false;
    bool same = false;
    int32_t order = 1;
    if (value.isString() && !JS_CompareStrings(cx, value.toString(), v, &order)) return false;
    same = value.isString() && order == 0;
    if (!same) continue;
    JS::RootedValue on(cx, JS::TrueValue());
    return JS_SetProperty(cx, el, "checked", on);
  }
  return true;
}
static const JSPropertySpec kRadioNodeListProps[] = {
    JS_PSGS("value", RadioNodeList_value, RadioNodeList_set_value, JSPROP_ENUMERATE), JS_PS_END};

// HTMLOptionsCollection's members forward to its select's (HTMLOptionsCollection::Add, Remove,
// GetSelectedIndex... call mSelect's), as bridge.js's did
static bool OptionsSelect(JSContext* cx, const JS::CallArgs& args, JS::MutableHandleObject select) {
  JSObject* list = ThisList(args);
  JS::Value v = list ? js::GetProxyReservedSlot(list, LS_ROOT) : JS::UndefinedValue();
  if (!v.isObject()) return ThrowTypeError(cx, "'HTMLOptionsCollection' method called on an object that does not implement interface HTMLOptionsCollection.");
  select.set(&v.toObject());
  return JS_WrapObject(cx, select);
}
template <bool kIndex>
static bool Options_get(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject select(cx);
  if (!OptionsSelect(cx, args, &select)) return false;
  // length from the options the list holds, while they are current: a loop over the list reads it at
  // each step, and the select counts its options. (A list out of date is not read again for it: a
  // page that appends at options.length each time would make the whole array each time.)
  if (!kIndex) {
    JS::RootedObject list(cx, ThisList(args));
    NativeList* st = ListState(list);
    if (st->generation == ListGeneration(st)) {
      uint32_t n;
      if (!ListLength(cx, list, &n)) return false;
      args.rval().setNumber(n);
      return true;
    }
  }
  return JS_GetProperty(cx, select, kIndex ? "selectedIndex" : "length", args.rval());
}
template <bool kIndex>
static bool Options_set(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject select(cx);
  args.rval().setUndefined();
  return OptionsSelect(cx, args, &select) && JS_SetProperty(cx, select, kIndex ? "selectedIndex" : "length", args.get(0));
}
// add(element, before = null) and remove(index): the select's, with those arguments
template <bool kAdd>
static bool Options_call(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject select(cx);
  if (!OptionsSelect(cx, args, &select)) return false;
  JS::RootedValue self(cx, JS::ObjectValue(*select)), fn(cx);
  if (!JS_GetProperty(cx, select, kAdd ? "add" : "remove", &fn)) return false;
  JS::RootedValueVector argv(cx);
  if (!argv.append(args.get(0))) return false;
  if (kAdd && !argv.append(args.get(1).isUndefined() ? JS::NullValue() : args.get(1))) return false;
  if (!JS::Call(cx, self, fn, argv, args.rval())) return false;
  if (!kAdd) args.rval().setUndefined();
  return true;
}
static const JSPropertySpec kHTMLOptionsCollectionProps[] = {
    JS_PSGS("length", Options_get<false>, Options_set<false>, JSPROP_ENUMERATE),
    JS_PSGS("selectedIndex", Options_get<true>, Options_set<true>, JSPROP_ENUMERATE), JS_PS_END};
static const JSFunctionSpec kHTMLOptionsCollectionFns[] = {
    JS_FN("add", Options_call<true>, 1, JSPROP_ENUMERATE), JS_FN("remove", Options_call<false>, 1, JSPROP_ENUMERATE), JS_FS_END};

// ---- DOMStringMap: an element's dataset (Gecko's nsDOMStringMap) ----
//
// A legacy platform object with a named getter, setter and deleter over the element's data-*
// attributes, [LegacyOverrideBuiltIns]: its names come before the prototype's. One per element
// ([SameObject], kept as a list is: MrtJs::lists, weak until the page puts state on it). The
// proxy's target holds the expandos; LS_ROOT is the element's reflector, LS_STATE a NativeList
// state for the cache entry.

static const JSClass kDOMStringMapClass = PROXY_CLASS_DEF("DOMStringMap", JSCLASS_HAS_RESERVED_SLOTS(LS_COUNT));

static bool DOMStringMap_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kDOMStringMapClass;
  return true;
}

// DataPropToAttr: aBigFish is data-a-big-fish; nullopt for a name with "-" before a to z
static std::optional<std::string> DataPropToAttr(const std::string& prop) {
  for (size_t i = 0; i + 1 < prop.size(); i++) {
    if (prop[i] == '-' && prop[i + 1] >= 'a' && prop[i + 1] <= 'z') return std::nullopt;
  }
  std::string attr = "data-";
  for (char c : prop) {
    if (c >= 'A' && c <= 'Z') {
      attr += '-';
      attr += char(c - 'A' + 'a');
    } else {
      attr += c;
    }
  }
  return attr;
}
// AttrToDataProp: data-a-big-fish is aBigFish; nullopt without the prefix
static std::optional<std::string> AttrToDataProp(const std::string& attr) {
  if (attr.compare(0, 5, "data-") != 0) return std::nullopt;
  std::string prop;
  for (size_t i = 5; i < attr.size(); i++) {
    if (attr[i] == '-' && i + 1 < attr.size() && attr[i + 1] >= 'a' && attr[i + 1] <= 'z') {
      prop += char(attr[++i] - 'a' + 'A');
    } else {
      prop += attr[i];
    }
  }
  return prop;
}

class DOMStringMapHandler : public js::ForwardingProxyHandler {
 public:
  static const char family;
  constexpr DOMStringMapHandler() : js::ForwardingProxyHandler(&family) {}

  static uint32_t Element(JSObject* proxy) {
    JS::RootedValue v(tJs->cx, js::GetProxyReservedSlot(proxy, LS_ROOT));
    return NodeOf(v);
  }
  // The name `id` stands for as a string property (UTF-8), false for a symbol
  static bool Prop(JSContext* cx, JS::HandleId id, std::string& out) {
    if (!id.isString() && !id.isInt()) return false;
    JS::RootedValue v(cx);
    JS::RootedString s(cx, id.isInt() ? JS_NewStringCopyZ(cx, std::to_string(id.toInt()).c_str()) : id.toString());
    if (!s) return false;
    v.setString(s);
    return ArgUTF8(cx, v, out);
  }
  // The named property `id`'s value (undefined when the name is not supported)
  static bool Named(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::MutableHandleValue v) {
    v.setUndefined();
    std::string prop;
    if (!Prop(cx, id, prop)) return !JS_IsExceptionPending(cx);
    std::optional<std::string> attr = DataPropToAttr(prop);
    if (!attr) return true;
    const char* s;
    size_t len;
    if (!mrt_dom_get_attr_ns(tJs->host, Element(proxy), "", 0, attr->data(), attr->size(), &s, &len)) return true;
    return NewString(cx, s, len, v);
  }
  bool getOwnPropertyDescriptor(JSContext* cx, JS::HandleObject proxy, JS::HandleId id,
                                JS::MutableHandle<mozilla::Maybe<JS::PropertyDescriptor>> desc) const override {
    JS::RootedValue v(cx);
    if (!Named(cx, proxy, id, &v)) return false;
    if (!v.isUndefined()) {
      desc.set(mozilla::Some(JS::PropertyDescriptor::Data(v, JSPROP_ENUMERATE)));
      return true;
    }
    return js::ForwardingProxyHandler::getOwnPropertyDescriptor(cx, proxy, id, desc);
  }
  // NamedSetter: a data descriptor's value (or undefined) set; an accessor refused
  static bool SetNamed(JSContext* cx, JS::HandleObject proxy, const std::string& prop, JS::HandleValue value) {
    std::optional<std::string> attr = DataPropToAttr(prop);
    if (!attr) return ThrowNamedDOMException(cx, "SyntaxError", "DOMStringMap: '%s' is not a valid property name", prop.c_str());
    std::string text;
    if (!ArgDOMString(cx, value, text)) return false;
    // (Element::SetAttribute's checks: a name that is not a valid attribute name throws)
    if (!IsValidAttributeLocalName(*attr)) return ThrowNamedDOMException(cx, "InvalidCharacterError", "String contains an invalid character");
    AutoCEReaction ceReaction(cx);
    return SetAttrNS(cx, Element(proxy), "", std::nullopt, *attr, text);
  }
  bool defineProperty(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::Handle<JS::PropertyDescriptor> desc,
                      JS::ObjectOpResult& result) const override {
    std::string prop;
    if (!Prop(cx, id, prop)) {
      if (JS_IsExceptionPending(cx)) return false;
      PreserveList(proxy);
      return js::ForwardingProxyHandler::defineProperty(cx, proxy, id, desc, result);
    }
    if (desc.isAccessorDescriptor()) return result.failNotDataDescriptor();
    JS::RootedValue value(cx, desc.hasValue() ? desc.value() : JS::UndefinedValue());
    if (!SetNamed(cx, proxy, prop, value)) return false;
    return result.succeed();
  }
  // [[Set]] with a named setter: the setter when the receiver is the map
  bool set(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::HandleValue v, JS::HandleValue receiver,
           JS::ObjectOpResult& result) const override {
    std::string prop;
    if (receiver.isObject() && &receiver.toObject() == proxy && Prop(cx, id, prop)) {
      if (!SetNamed(cx, proxy, prop, v)) return false;
      return result.succeed();
    }
    if (JS_IsExceptionPending(cx)) return false;
    return js::ForwardingProxyHandler::set(cx, proxy, id, v, receiver, result);
  }
  // NamedDeleter: the attribute removed when it is there; a string name always deletes
  bool delete_(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::ObjectOpResult& result) const override {
    std::string prop;
    if (!Prop(cx, id, prop)) {
      if (JS_IsExceptionPending(cx)) return false;
      return js::ForwardingProxyHandler::delete_(cx, proxy, id, result);
    }
    std::optional<std::string> attr = DataPropToAttr(prop);
    uint32_t el = Element(proxy);
    const char* s;
    size_t len;
    if (attr && mrt_dom_get_attr_ns(tJs->host, el, "", 0, attr->data(), attr->size(), &s, &len)) {
      AutoCEReaction ceReaction(cx);
      RemoveAttrNS(cx, el, "", *attr);
    }
    return result.succeed();
  }
  // GetSupportedNames, in attribute order, then the expandos not among them
  bool ownPropertyKeys(JSContext* cx, JS::HandleObject proxy, JS::MutableHandleIdVector props) const override {
    uint32_t el = Element(proxy);
    std::vector<std::string> names;
    for (uint32_t i = 0;; i++) {
      std::optional<std::string> name = AttrPart(el, i, 2);
      if (!name) break;
      if (AttrPart(el, i, 0).value_or("").size()) continue;
      if (std::optional<std::string> prop = AttrToDataProp(*name)) names.push_back(*prop);
    }
    JS::RootedValue v(cx);
    JS::RootedId id(cx);
    for (const std::string& n : names) {
      if (!NewString(cx, n.data(), n.size(), &v) || !JS_ValueToId(cx, v, &id) || !props.append(id)) return false;
    }
    JS::RootedObject target(cx, js::GetProxyTargetObject(proxy));
    JS::RootedIdVector own(cx);
    if (!js::GetPropertyKeys(cx, target, JSITER_OWNONLY | JSITER_HIDDEN | JSITER_SYMBOLS, &own)) return false;
    for (size_t i = 0; i < own.length(); i++) {
      bool dup = false;
      for (size_t j = 0; j < names.size() && !dup; j++) {
        if (own[i].isString()) {
          JS::RootedValue k(cx, JS::StringValue(own[i].toString()));
          std::string s;
          if (!ArgUTF8(cx, k, s)) return false;
          dup = s == names[j];
        }
      }
      if (!dup && !props.append(own[i])) return false;
    }
    return true;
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
    if (!Named(cx, proxy, id, vp)) return false;
    if (!vp.isUndefined()) return true;
    return js::ForwardingProxyHandler::get(cx, proxy, receiver, id, vp);
  }
  bool setPrototype(JSContext* cx, JS::HandleObject proxy, JS::HandleObject proto, JS::ObjectOpResult& result) const override {
    PreserveList(proxy);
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
  void finalize(JS::GCContext* gcx, JSObject* proxy) const override {
    JS::Value v = js::GetProxyReservedSlot(proxy, LS_STATE);
    if (v.isUndefined()) return;
    NativeList* st = static_cast<NativeList*>(v.toPrivate());
    sNativeListsLive--;
    sNativeListBytes -= st->counted;
    delete st;
  }
  bool finalizeInBackground(const JS::Value& priv) const override { return false; }
};
const char DOMStringMapHandler::family = 0;
static const DOMStringMapHandler kDOMStringMapHandler;

// HTMLElement.dataset and SVGElement.dataset ([SameObject]): made in the element's window
static bool DatasetFor(JSContext* cx, uint32_t self, JS::MutableHandleValue rval) {
  if (JSObject* map = CachedList(self, "dataset")) {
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
    if (!EnsureInterface(cx, global, IFACE_DOM_STRING_MAP, &proto, &ctor)) return false;
    JS::RootedObject target(cx, JS_NewObjectWithGivenProto(cx, nullptr, proto));
    if (!target) return false;
    js::ProxyOptions options;
    options.setClass(&kDOMStringMapClass).setLazyProto(true);
    JS::RootedValue targetValue(cx, JS::ObjectValue(*target));
    map = js::NewProxyObject(cx, &kDOMStringMapHandler, targetValue, nullptr, options);
    if (!map) return false;
    auto st = std::make_unique<NativeList>();
    st->kind = LK_STATIC;
    st->counted = st->Bytes();
    sNativeListsLive++;
    sNativeListBytes += st->counted;
    js::SetProxyReservedSlot(map, LS_STATE, JS::PrivateValue(st.release()));
    JS::RootedValue r(cx, root);
    if (!JS_WrapValue(cx, &r)) return false;
    js::SetProxyReservedSlot(map, LS_ROOT, r);
  }
  RememberList(self, "dataset", map);
  rval.setObject(*map);
  return JS_WrapValue(cx, rval);
}
NATIVE(HTMLElement_dataset) {
  THIS_NODE;
  return DatasetFor(cx, self, args.rval());
}

// ---- checkpoint 5c: HTMLAllCollection (document.all, Gecko's dom/html/HTMLAllCollection.cpp) ----
//
// A legacy platform object whose class emulates undefined (typeof gives "undefined", it converts to
// false and equals null and undefined loosely: Codegen.py gives its proxy class
// JSCLASS_EMULATES_UNDEFINED) and that can be called (the legacy caller, item). Its members are the
// document's elements in tree order (getElementsByTagName("*"), Collection()); its named getter finds
// an id on any element and a name on the all-named HTML elements, and gives a live HTMLCollection
// when two or more match (a new one each time: HTML's named item algorithm
// makes one, as WPT's htmlallcollection.html tests; Gecko caches one per name). Names are
// unenumerable and hidden by the prototype chain. The state is a NativeList of kind LK_TAG "*", so
// the list helpers read its members; one per document through the list table.

static const JSClass kNativeAllCollectionClass =
    PROXY_CLASS_DEF("HTMLAllCollection", JSCLASS_HAS_RESERVED_SLOTS(LS_COUNT) | JSCLASS_EMULATES_UNDEFINED);

static bool HTMLAllCollection_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kNativeAllCollectionClass;
  return true;
}

// js::StringIsArrayIndex for a property key or a string
static bool AllIndexOf(JS::HandleId id, uint32_t* index) { return LegacyIndexOf(id, index); }

// NamedGetter: undefined when nothing has the name, the element when one does, else a live
// HTMLCollection of them
static bool AllNamedItem(JSContext* cx, JS::HandleObject all, const std::string& name, JS::MutableHandleValue v) {
  v.setUndefined();
  if (name.empty()) return true;
  uint32_t n;
  if (!ListLength(cx, all, &n)) return false;
  NativeList* st = ListState(all);
  uint32_t first = 0, count = 0;
  for (uint32_t el : st->ids) {
    if (!IsAllNamedMatch(el, name)) continue;
    if (!count++) first = el;
    if (count > 1) break;
  }
  if (count == 0) return true;
  if (count == 1) {
    if (!Wrap(cx, first, v)) return false;
    return JS_WrapValue(cx, v);
  }
  JS::RootedValue root(cx, js::GetProxyReservedSlot(all, LS_ROOT));
  return NodeList_for(cx, NodeOf(root), LK_ALL_NAMED, IFACE_HTML_COLLECTION, std::string(), v, name, true, std::nullopt, false);
}
// The visible named property `id`: a string, not an array index, on neither the object nor its
// prototype chain
static bool AllVisibleNamed(JSContext* cx, JS::HandleObject all, JS::HandleId id, JS::MutableHandleValue v) {
  v.setUndefined();
  uint32_t index;
  if (!id.isString() || AllIndexOf(id, &index)) return true;
  JS::RootedObject target(cx, js::GetProxyTargetObject(all));
  bool found;
  if (!JS_HasPropertyById(cx, target, id, &found)) return false;
  if (found) return true;
  JS::RootedValue key(cx, JS::StringValue(id.toString()));
  std::string name;
  if (!ArgDOMString(cx, key, name)) return false;
  return AllNamedItem(cx, all, name, v);
}
// Item(nameOrIndex): null for undefined (an optional argument not passed); an array index the
// element there or null; any other string the named item or null
static bool AllItem(JSContext* cx, JS::HandleObject all, JS::HandleValue arg, JS::MutableHandleValue rval) {
  rval.setNull();
  if (arg.isUndefined()) return true;
  JS::RootedString s(cx, JS::ToString(cx, arg));
  if (!s) return false;
  JS::RootedId id(cx);
  if (!JS_StringToId(cx, s, &id)) return false;
  uint32_t index;
  if (AllIndexOf(id, &index)) {
    if (!ListItem(cx, all, index, rval)) return false;
  } else {
    JS::RootedValue key(cx, JS::StringValue(s));
    std::string name;
    if (!ArgDOMString(cx, key, name) || !AllNamedItem(cx, all, name, rval)) return false;
  }
  if (rval.isUndefined()) rval.setNull();
  return true;
}

class AllCollectionHandler : public js::ForwardingProxyHandler {
 public:
  static const char family;
  constexpr AllCollectionHandler() : js::ForwardingProxyHandler(&family) {}

  bool getOwnPropertyDescriptor(JSContext* cx, JS::HandleObject proxy, JS::HandleId id,
                                JS::MutableHandle<mozilla::Maybe<JS::PropertyDescriptor>> desc) const override {
    uint32_t index;
    JS::RootedValue v(cx);
    if (AllIndexOf(id, &index)) {
      if (!ListItem(cx, proxy, index, &v)) return false;
      if (!v.isUndefined()) desc.set(mozilla::Some(JS::PropertyDescriptor::Data(v, JSPROP_ENUMERATE | JSPROP_READONLY)));
      else desc.set(mozilla::Nothing());
      return true;
    }
    if (!AllVisibleNamed(cx, proxy, id, &v)) return false;
    if (!v.isUndefined()) {
      desc.set(mozilla::Some(JS::PropertyDescriptor::Data(v, JSPROP_READONLY)));
      return true;
    }
    return js::ForwardingProxyHandler::getOwnPropertyDescriptor(cx, proxy, id, desc);
  }
  bool defineProperty(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::Handle<JS::PropertyDescriptor> desc,
                      JS::ObjectOpResult& result) const override {
    uint32_t index;
    if (AllIndexOf(id, &index)) return result.failNoIndexedSetter();
    JS::RootedValue v(cx);
    if (!AllVisibleNamed(cx, proxy, id, &v)) return false;
    if (!v.isUndefined()) return result.failNoNamedSetter();
    PreserveList(proxy);
    return js::ForwardingProxyHandler::defineProperty(cx, proxy, id, desc, result);
  }
  bool ownPropertyKeys(JSContext* cx, JS::HandleObject proxy, JS::MutableHandleIdVector props) const override {
    uint32_t n;
    if (!ListLength(cx, proxy, &n)) return false;
    for (uint32_t i = 0; i < n; i++) {
      if (!props.append(JS::PropertyKey::Int(int32_t(i)))) return false;
    }
    // ContentList::GetSupportedNames with IsAllNamedElement, less the names the prototype hides
    std::vector<std::string> names;
    auto add = [&names](const std::optional<std::string>& k) {
      if (!k || k->empty()) return;
      for (const std::string& s : names) {
        if (s == *k) return;
      }
      names.push_back(*k);
    };
    for (uint32_t el : ListState(proxy)->ids) {
      add(NodeAttr(el, "id"));
      if (IsAllNamedElement(el)) add(NodeAttr(el, "name"));
    }
    JS::RootedObject target(cx, js::GetProxyTargetObject(proxy));
    JS::RootedValue v(cx);
    JS::RootedId id(cx);
    for (const std::string& k : names) {
      uint32_t index;
      if (!NewString(cx, k.data(), k.size(), &v) || !JS_ValueToId(cx, v, &id)) return false;
      if (AllIndexOf(id, &index)) continue;
      bool found;
      if (!JS_HasPropertyById(cx, target, id, &found)) return false;
      if (!found && !props.append(id)) return false;
    }
    return js::GetPropertyKeys(cx, target, JSITER_OWNONLY | JSITER_HIDDEN | JSITER_SYMBOLS, props);
  }
  bool delete_(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::ObjectOpResult& result) const override {
    uint32_t index;
    JS::RootedValue v(cx);
    if (AllIndexOf(id, &index)) {
      if (!ListItem(cx, proxy, index, &v)) return false;
      return v.isUndefined() ? result.succeed() : result.failCantDelete();
    }
    if (!AllVisibleNamed(cx, proxy, id, &v)) return false;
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
    if (AllIndexOf(id, &index)) {
      if (!ListItem(cx, proxy, index, vp)) return false;
    } else if (!AllVisibleNamed(cx, proxy, id, vp)) {
      return false;
    }
    if (!vp.isUndefined()) return true;
    return js::ForwardingProxyHandler::get(cx, proxy, receiver, id, vp);
  }
  // an index or a visible name cannot be assigned ("is read-only", as before)
  bool set(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::HandleValue v, JS::HandleValue receiver,
           JS::ObjectOpResult& result) const override {
    uint32_t index;
    if (AllIndexOf(id, &index)) return result.failReadOnly();
    JS::RootedValue named(cx);
    if (receiver.isObject() && &receiver.toObject() == proxy) {
      if (!AllVisibleNamed(cx, proxy, id, &named)) return false;
      if (!named.isUndefined()) return result.failReadOnly();
    }
    return js::ForwardingProxyHandler::set(cx, proxy, id, v, receiver, result);
  }
  bool setPrototype(JSContext* cx, JS::HandleObject proxy, JS::HandleObject proto, JS::ObjectOpResult& result) const override {
    PreserveList(proxy);
    return js::ForwardingProxyHandler::setPrototype(cx, proxy, proto, result);
  }
  // the legacy caller: Item(nameOrIndex)
  bool call(JSContext* cx, JS::HandleObject proxy, const JS::CallArgs& args) const override {
    return AllItem(cx, proxy, args.get(0), args.rval());
  }
  bool construct(JSContext* cx, JS::HandleObject proxy, const JS::CallArgs& args) const override {
    return ThrowTypeError(cx, "document.all is not a constructor");
  }
  bool isCallable(JSObject* obj) const override { return true; }
  bool isConstructor(JSObject* obj) const override { return false; }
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
  void finalize(JS::GCContext* gcx, JSObject* proxy) const override {
    JS::Value v = js::GetProxyReservedSlot(proxy, LS_STATE);
    if (v.isUndefined()) return;
    NativeList* st = static_cast<NativeList*>(v.toPrivate());
    sNativeListsLive--;
    sNativeListBytes -= st->counted;
    delete st;
  }
  bool finalizeInBackground(const JS::Value& priv) const override { return false; }
};
const char AllCollectionHandler::family = 0;
static const AllCollectionHandler kAllCollectionHandler;

static JSObject* ThisAll(const JS::CallArgs& args) {
  if (!args.thisv().isObject()) return nullptr;
  JSObject* obj = &args.thisv().toObject();
  if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
  return obj && JS::GetClass(obj) == &kNativeAllCollectionClass ? obj : nullptr;
}
static bool HTMLAllCollection_namedItem(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject all(cx, ThisAll(args));
  std::string name;
  if (!ArgDOMString(cx, args.get(0), name) || !AllNamedItem(cx, all, name, args.rval())) return false;
  if (args.rval().isUndefined()) args.rval().setNull();
  return true;
}
static bool HTMLAllCollection_item(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject all(cx, ThisAll(args));
  return AllItem(cx, all, args.get(0), args.rval());
}
static bool HTMLAllCollection_length(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject all(cx, ThisAll(args));
  uint32_t n;
  if (!ListLength(cx, all, &n)) return false;
  args.rval().setNumber(n);
  return true;
}
// The prototype's members in bridge.js's order: namedItem, item, length, @@iterator
static bool DefineAllCollectionMembers(JSContext* cx, JS::HandleObject proto, int i) {
  int slot = kNativeSlotBase + i;
  JS::RootedObject named(cx, NewTrampoline(cx, HTMLAllCollection_namedItem, 1, "namedItem", slot, 1));
  JS::RootedObject item(cx, NewTrampoline(cx, HTMLAllCollection_item, 0, "item", slot, 0));
  JS::RootedObject length(cx, NewTrampoline(cx, HTMLAllCollection_length, 0, "get length", slot, 0));
  if (!named || !item || !length || !JS_DefineProperty(cx, proto, "namedItem", named, JSPROP_ENUMERATE) ||
      !JS_DefineProperty(cx, proto, "item", item, JSPROP_ENUMERATE) ||
      !JS_DefineProperty(cx, proto, "length", length, nullptr, JSPROP_ENUMERATE)) {
    return false;
  }
  JS::RootedObject arrayProto(cx, JS::GetRealmArrayPrototype(cx));
  JS::RootedValue f(cx);
  JS::RootedId iterator(cx, JS::PropertyKey::Symbol(JS::GetWellKnownSymbol(cx, JS::SymbolCode::iterator)));
  return arrayProto && JS_GetProperty(cx, arrayProto, "values", &f) && JS_DefinePropertyById(cx, proto, iterator, f, JSPROP_RESOLVING);
}

// Document.all ([SameObject] per document, made in the document's window)
static bool AllCollectionFor(JSContext* cx, uint32_t self, JS::MutableHandleValue rval) {
  if (JSObject* all = CachedList(self, "all")) {
    rval.setObject(*all);
    return JS_WrapValue(cx, rval);
  }
  JS::RootedValue root(cx);
  if (!Wrap(cx, self, &root)) return false;
  JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(js::CheckedUnwrapStatic(&root.toObject())));
  JS::RootedObject all(cx);
  {
    JSAutoRealm ar(cx, global);
    JS::RootedObject proto(cx), ctor(cx);
    if (!EnsureInterface(cx, global, IFACE_HTML_ALL_COLLECTION, &proto, &ctor)) return false;
    JS::RootedObject target(cx, JS_NewObjectWithGivenProto(cx, nullptr, proto));
    if (!target) return false;
    js::ProxyOptions options;
    options.setClass(&kNativeAllCollectionClass).setLazyProto(true);
    JS::RootedValue targetValue(cx, JS::ObjectValue(*target));
    all = js::NewProxyObject(cx, &kAllCollectionHandler, targetValue, nullptr, options);
    if (!all) return false;
    auto st = std::make_unique<NativeList>();
    st->kind = LK_TAG;
    st->a = "*";
    st->counted = st->Bytes();
    sNativeListsLive++;
    sNativeListBytes += st->counted;
    js::SetProxyReservedSlot(all, LS_STATE, JS::PrivateValue(st.release()));
    JS::RootedValue r(cx, root);
    if (!JS_WrapValue(cx, &r)) return false;
    js::SetProxyReservedSlot(all, LS_ROOT, r);
  }
  RememberList(self, "all", all);
  rval.setObject(*all);
  return JS_WrapValue(cx, rval);
}
NATIVE(Document_all) {
  THIS_NODE;
  return AllCollectionFor(cx, self, args.rval());
}

// ---- checkpoint 5d: DOMTokenList (Gecko's dom/base/nsDOMTokenList.cpp) ----
//
// A native list of kind LK_TOKENS over attribute `a` of the element in LS_ROOT: its indexed
// properties are the token set, read again when the DOM changed. One list per element and attribute
// ([SameObject], the list table). The methods read and write the attribute through the arena's paths
// (SetAttr, with the custom element reactions and mutation records).

static JSObject* ThisTokenList(const JS::CallArgs& args) {
  JSObject* list = ListObject(args.thisv());
  return list && ListState(list)->iface == IFACE_DOM_TOKEN_LIST ? list : nullptr;
}
static uint32_t TokenElement(JSObject* list) {
  JS::RootedValue root(tJs->cx, js::GetProxyReservedSlot(list, LS_ROOT));
  return NodeOf(root);
}
static void WriteTokens(JSContext* cx, JSObject* list, const std::vector<std::string>& tokens) {
  std::string value;
  for (size_t i = 0; i < tokens.size(); i++) value += (i ? " " : "") + tokens[i];
  AutoCEReaction ceReaction(cx);
  SetAttrNS(cx, TokenElement(list), "", std::nullopt, ListState(list)->a, value);
}
static bool HasHTMLWhitespace(const std::string& t) {
  for (char c : t) {
    if (IsAsciiWhitespace(c)) return true;
  }
  return false;
}
// CheckToken: "" a SyntaxError, a token with whitespace an InvalidCharacterError
static bool CheckToken(JSContext* cx, const std::string& t, const char* method) {
  if (t.empty()) return ThrowNamedDOMException(cx, "SyntaxError", "DOMTokenList.%s: The empty string is not a valid token.", method);
  if (HasHTMLWhitespace(t)) return ThrowNamedDOMException(cx, "InvalidCharacterError", "DOMTokenList.%s: The token can not contain whitespace.", method);
  return true;
}
// the arguments as DOMStrings, all converted before any is checked
static bool TokenArgs(JSContext* cx, const JS::CallArgs& args, std::vector<std::string>& out) {
  for (unsigned i = 0; i < args.length(); i++) {
    std::string t;
    if (!ArgDOMString(cx, args[i], t)) return false;
    out.push_back(std::move(t));
  }
  return true;
}
static bool Contains(const std::vector<std::string>& v, const std::string& t) {
  for (const std::string& o : v) {
    if (o == t) return true;
  }
  return false;
}

static bool TokenList_length(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::vector<std::string> tokens;
  TokensOf(TokenElement(ThisTokenList(args)), ListState(ThisTokenList(args))->a, tokens);
  args.rval().setNumber(uint32_t(tokens.size()));
  return true;
}
static bool TokenList_contains(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* list = ThisTokenList(args);
  std::string token;
  if (!ArgDOMString(cx, args.get(0), token)) return false;
  std::vector<std::string> tokens;
  TokensOf(TokenElement(list), ListState(list)->a, tokens);
  args.rval().setBoolean(Contains(tokens, token));
  return true;
}
// AddInternal
static bool TokenList_add(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject list(cx, ThisTokenList(args));
  std::vector<std::string> add;
  if (!TokenArgs(cx, args, add)) return false;
  for (const std::string& t : add) {
    if (!CheckToken(cx, t, "add")) return false;
  }
  std::vector<std::string> tokens;
  TokensOf(TokenElement(list), ListState(list)->a, tokens);
  for (const std::string& t : add) {
    if (!Contains(tokens, t)) tokens.push_back(t);
  }
  WriteTokens(cx, list, tokens);
  args.rval().setUndefined();
  return true;
}
// RemoveInternal: nothing is written without the attribute
static bool TokenList_remove(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject list(cx, ThisTokenList(args));
  std::vector<std::string> remove;
  if (!TokenArgs(cx, args, remove)) return false;
  for (const std::string& t : remove) {
    if (!CheckToken(cx, t, "remove")) return false;
  }
  args.rval().setUndefined();
  std::vector<std::string> tokens, kept;
  if (!TokensOf(TokenElement(list), ListState(list)->a, tokens)) return true;
  for (const std::string& t : tokens) {
    if (!Contains(remove, t)) kept.push_back(t);
  }
  WriteTokens(cx, list, kept);
  return true;
}
// toggle(token, force): force read from the arguments (Web IDL's length counts the required one)
static bool TokenList_toggle(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject list(cx, ThisTokenList(args));
  std::string token;
  if (!ArgDOMString(cx, args.get(0), token) || !CheckToken(cx, token, "toggle")) return false;
  bool forced = !args.get(1).isUndefined(), force = JS::ToBoolean(args.get(1));
  std::vector<std::string> tokens;
  bool had = TokensOf(TokenElement(list), ListState(list)->a, tokens);
  bool present = had && Contains(tokens, token);
  if (present) {
    if (!(forced && force)) {
      std::vector<std::string> kept;
      for (const std::string& t : tokens) {
        if (t != token) kept.push_back(t);
      }
      WriteTokens(cx, list, kept);
      present = false;
    }
  } else if (!(forced && !force)) {
    tokens.push_back(token);
    WriteTokens(cx, list, tokens);
    present = true;
  }
  args.rval().setBoolean(present);
  return true;
}
// Replace and ReplaceInternal: the first of the old or new token becomes the new one; the attribute
// is not touched when the old token is absent
static bool TokenList_replace(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject list(cx, ThisTokenList(args));
  std::string token, newToken;
  if (!ArgDOMString(cx, args.get(0), token) || !ArgDOMString(cx, args.get(1), newToken)) return false;
  // (both checked for the empty string before either for whitespace: DOM #dom-domtokenlist-replace)
  if (token.empty() || newToken.empty()) {
    return ThrowNamedDOMException(cx, "SyntaxError", "DOMTokenList.replace: The empty string is not a valid token.");
  }
  if (!CheckToken(cx, token, "replace") || !CheckToken(cx, newToken, "replace")) return false;
  std::vector<std::string> tokens, result;
  args.rval().setBoolean(false);
  if (!TokensOf(TokenElement(list), ListState(list)->a, tokens) || !Contains(tokens, token)) return true;
  bool saw = false;
  for (const std::string& t : tokens) {
    if (t == token || t == newToken) {
      if (!saw) {
        saw = true;
        result.push_back(newToken);
      }
      continue;
    }
    result.push_back(t);
  }
  WriteTokens(cx, list, result);
  args.rval().setBoolean(true);
  return true;
}
// DOM #concept-domtokenlist-validation: a TypeError without supported tokens, else the token
// ASCII-lowercased among them
static bool TokenList_supports(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* list = ThisTokenList(args);
  NativeList* st = ListState(list);
  if (!st->supported) return ThrowTypeError(cx, "DOMTokenList.supports: %s attribute has no supported tokens", st->a.c_str());
  std::string token;
  if (!ArgDOMString(cx, args.get(0), token)) return false;
  for (char& c : token) {
    if (c >= 'A' && c <= 'Z') c = char(c - 'A' + 'a');
  }
  args.rval().setBoolean(Contains(*st->supported, token));
  return true;
}
// value and toString: the attribute's value, "" without it
static bool TokenList_value(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* list = ThisTokenList(args);
  std::optional<std::string> v = NodeAttr(TokenElement(list), ListState(list)->a.c_str());
  if (!v) {
    args.rval().set(JS_GetEmptyStringValue(cx));
    return true;
  }
  return NewString(cx, v->data(), v->size(), args.rval());
}
static bool TokenList_set_value(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject list(cx, ThisTokenList(args));
  std::string value;
  if (!ArgDOMString(cx, args.get(0), value)) return false;
  AutoCEReaction ceReaction(cx);
  SetAttrNS(cx, TokenElement(list), "", std::nullopt, ListState(list)->a, value);
  args.rval().setUndefined();
  return true;
}

// The prototype's members in prelude.js's order (the key-order fixture)
static bool DefineTokenListMembers(JSContext* cx, JS::HandleObject proto, int i) {
  int slot = kNativeSlotBase + i;
  struct Fn { const char* name; JSNative fn; unsigned nargs, required; };
  static const Fn kFns1[] = {{"item", List_item, 1, 1}, {"contains", TokenList_contains, 1, 1}, {"add", TokenList_add, 0, 0},
                             {"remove", TokenList_remove, 0, 0}, {"toggle", TokenList_toggle, 1, 1},
                             {"replace", TokenList_replace, 2, 2}, {"supports", TokenList_supports, 1, 1}};
  JS::RootedObject f(cx), getter(cx, NewTrampoline(cx, TokenList_length, 0, "get length", slot, 0));
  if (!getter || !JS_DefineProperty(cx, proto, "length", getter, nullptr, JSPROP_ENUMERATE)) return false;
  for (const Fn& fn : kFns1) {
    if (!(f = NewTrampoline(cx, fn.fn, fn.nargs, fn.name, slot, fn.required)) || !JS_DefineProperty(cx, proto, fn.name, f, JSPROP_ENUMERATE)) return false;
  }
  JS::RootedObject vget(cx, NewTrampoline(cx, TokenList_value, 0, "get value", slot, 0));
  JS::RootedObject vset(cx, NewTrampoline(cx, TokenList_set_value, 1, "set value", slot, 0));
  if (!vget || !vset || !JS_DefineProperty(cx, proto, "value", vget, vset, JSPROP_ENUMERATE)) return false;
  if (!(f = NewTrampoline(cx, TokenList_value, 0, "toString", slot, 0)) || !JS_DefineProperty(cx, proto, "toString", f, JSPROP_ENUMERATE)) return false;
  JS::RootedObject arrayProto(cx, JS::GetRealmArrayPrototype(cx));
  if (!arrayProto) return false;
  JS::RootedValue v(cx);
  for (const char* name : {"forEach", "keys", "values", "entries"}) {
    if (!JS_GetProperty(cx, arrayProto, name, &v) || !JS_DefineProperty(cx, proto, name, v, JSPROP_ENUMERATE)) return false;
  }
  JS::RootedId iterator(cx, JS::PropertyKey::Symbol(JS::GetWellKnownSymbol(cx, JS::SymbolCode::iterator)));
  return JS_GetProperty(cx, arrayProto, "values", &v) && JS_DefinePropertyById(cx, proto, iterator, v, 0);
}
static bool TokenList_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = IsNativeListClass(JS::GetClass(obj)) && ListState(obj)->iface == IFACE_DOM_TOKEN_LIST;
  return true;
}

// Element `el`'s token list for attribute `attr` (supported tokens `supported`), made in its window
static bool TokenListFor(JSContext* cx, uint32_t el, const std::string& attr, std::optional<std::vector<std::string>> supported,
                         JS::MutableHandleValue rval) {
  std::string key = std::string("tokens") + '\0' + attr;
  if (JSObject* list = CachedList(el, key)) {
    rval.setObject(*list);
    return JS_WrapValue(cx, rval);
  }
  JS::RootedValue root(cx);
  if (!Wrap(cx, el, &root)) return false;
  JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(js::CheckedUnwrapStatic(&root.toObject())));
  auto st = std::make_unique<NativeList>();
  st->kind = LK_TOKENS;
  st->iface = IFACE_DOM_TOKEN_LIST;
  st->a = attr;
  st->supported = std::move(supported);
  JS::RootedValue r(cx, root);
  {
    JSAutoRealm ar(cx, global);
    if (!JS_WrapValue(cx, &r)) return false;
  }
  JS::RootedObject list(cx, NewNativeList(cx, global, std::move(st), nullptr, r));
  if (!list) return false;
  JS::RootedObject empty(cx);
  {
    JSAutoRealm ar(cx, global);
    empty = JS::NewArrayObject(cx, 0);
  }
  if (!empty) return false;
  js::SetProxyReservedSlot(list, LS_ITEMS, JS::ObjectValue(*empty));
  RememberList(el, key, list);
  rval.setObject(*list);
  return JS_WrapValue(cx, rval);
}

// Element.classList and Element.part, [PutForwards=value]: the setter sets the list's value
template <int kPart>
static bool Element_tokenList(JSContext* cx, unsigned argc, JS::Value* vp) {
  THIS_NODE;
  return TokenListFor(cx, self, kPart ? "part" : "class", std::nullopt, args.rval());
}
template <int kPart>
static bool Element_set_tokenList(JSContext* cx, unsigned argc, JS::Value* vp) {
  THIS_NODE;
  JS::RootedValue list(cx);
  if (!TokenListFor(cx, self, kPart ? "part" : "class", std::nullopt, &list)) return false;
  JS::RootedObject obj(cx, &list.toObject());
  args.rval().setUndefined();
  return JS_SetProperty(cx, obj, "value", args.get(0));
}
