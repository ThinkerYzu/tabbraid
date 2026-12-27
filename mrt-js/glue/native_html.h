// HTML's members on the node interfaces in C++ (A27 native bindings stage 6, task bd9f6,
// NATIVE-DOM-BINDINGS.md "Stage 6"). Included once, by native_nodes.h, after native_style.h; not a
// header of its own. Checkpoint 6b: the event handler attributes; 6c: reflected content attributes
// (below).
//
// Checkpoint 6b: the event handler IDL attributes of the node interfaces (GlobalEventHandlers on
// HTMLElement and Document, WindowEventHandlers on <body> and <frameset>, ShadowRoot's onslotchange,
// Element's onfullscreenchange and onfullscreenerror). Each is a native getter and setter, as Gecko's
// binding has, whose reserved slots hold the handler's name and the interface it checks `this`
// against. The handlers themselves stay where stage 3 left them, in prelude.js's per-target table
// (eventHandlers, the listener lists' handler entries): the accessors call one adapter,
// __mrt.handlerAccess(self, name, mode, value, set), which finds the target (an HTML <body> or
// <frameset> forwards the window's handlers to its document's window) and reads or sets the handler.

// The reserved slots of an event handler accessor: its name (a string); its interface's prototype
// slot, its forwarding mode (EH_MODE_*) and EH_LENIENT as slot | mode << 16 | lenient.
enum { EH_NAME, EH_CHECK };
// [LegacyLenientThis] (Gecko's GlobalEventHandlers.webidl and Document.webidl, prelude.js's
// LENIENT_THIS): for any other `this` the getter returns undefined and the setter does nothing
static const int32_t EH_LENIENT = 1 << 20;
static bool IsLenientHandler(int slot, const std::string& name) {
  if (name == "onmouseenter" || name == "onmouseleave") {
    return slot == SLOT_HTML_ELEMENT || slot == SLOT_SVG_ELEMENT || slot == SLOT_DOCUMENT;
  }
  return name == "onreadystatechange" && slot == SLOT_DOCUMENT;
}
// How <body> and <frameset> forward: not at all (Document, ShadowRoot, Element), the window's
// forwarded names only (HTMLElement's GlobalEventHandlers), all of them (HTMLBodyElement's and
// HTMLFrameSetElement's own WindowEventHandlers).
enum { EH_MODE_NONE, EH_MODE_FORWARDED, EH_MODE_ALL };

static bool EventHandlerAccess(JSContext* cx, unsigned argc, JS::Value* vp, bool set) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* callee = &args.callee();
  int32_t check = js::GetFunctionNativeReserved(callee, EH_CHECK).toInt32();
  int slot = check & 0xffff, mode = (check >> 16) & 0xf;
  uint32_t id = NodeOf(args.thisv());
  if (!id || !NodeImplementsSlot(id, slot)) {
    if (check & EH_LENIENT) {
      args.rval().setUndefined();
      return true;
    }
    JSAutoRealm ar(cx, callee);
    JS::RootedString fid(cx, JS_GetMaybePartialFunctionId(JS_GetObjectFunction(callee)));
    JS::UniqueChars member = fid ? JS_EncodeStringToUTF8(cx, fid) : nullptr;
    return ThrowTypeError(cx, "'%s' called on an object that does not implement interface %s.", member ? member.get() : "",
                          TrampolineInterface(slot));
  }
  // (the adapter of the member's window)
  JSAutoRealm ar(cx, callee);
  JS::RootedValueArray<5> argv(cx);
  argv[0].set(args.thisv());
  argv[1].set(js::GetFunctionNativeReserved(callee, EH_NAME));
  argv[2].setInt32(mode);
  argv[3].set(set ? args.get(0) : JS::UndefinedValue());
  argv[4].setBoolean(set);
  if (!JS_WrapValue(cx, argv[0]) || !JS_WrapValue(cx, argv[3])) return false;
  if (!CallMrtHook(cx, "handlerAccess", argv, args.rval())) {
    return JS_IsExceptionPending(cx) ? false : ThrowTypeError(cx, "no event handlers");
  }
  if (set) args.rval().setUndefined();
  return JS_WrapValue(cx, args.rval());
}
static bool EventHandler_get(JSContext* cx, unsigned argc, JS::Value* vp) { return EventHandlerAccess(cx, argc, vp, false); }
static bool EventHandler_set(JSContext* cx, unsigned argc, JS::Value* vp) { return EventHandlerAccess(cx, argc, vp, true); }

// The prototype slot of `proto` in `global`, or -1 when it is no node interface's prototype.
static int NodePrototypeSlot(JSObject* global, JSObject* proto) {
  for (int slot = SLOT_NODE; slot < SLOT_HTML_INTERFACES + HTML_INTERFACE_COUNT; slot++) {
    JS::Value v = JS::GetReservedSlot(global, slot);
    if (v.isObject() && &v.toObject() == proto) return slot;
  }
  return -1;
}

// __mrtEventHandlers(proto, names, mode): puts a native event handler accessor pair on node
// interface prototype `proto` for each of `names` (an array of strings), {enumerable, configurable},
// in order, and returns the functions as an array, which prelude.js records as native members; null
// when `proto` is not a node interface's prototype (prelude.js then makes its own).
static bool Global_mrtEventHandlers(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  int slot = args.get(0).isObject() ? NodePrototypeSlot(global, &args[0].toObject()) : -1;
  int32_t mode = 0;
  if (slot < 0 || !args.get(1).isObject() || !JS::ToInt32(cx, args.get(2), &mode)) {
    args.rval().setNull();
    return !JS_IsExceptionPending(cx);
  }
  JS::RootedObject proto(cx, &args[0].toObject()), names(cx, &args[1].toObject());
  uint32_t n;
  if (!JS::GetArrayLength(cx, names, &n)) return false;
  JS::RootedObject out(cx, JS::NewArrayObject(cx, 0));
  if (!out) return false;
  JS::RootedValue name(cx);
  JS::RootedId id(cx);
  uint32_t k = 0;
  for (uint32_t i = 0; i < n; i++) {
    std::string s;
    if (!JS_GetElement(cx, names, i, &name) || !ArgUTF8(cx, name, s)) return false;
    JSString* atom = JS_AtomizeAndPinString(cx, s.c_str());
    if (!atom) return false;
    std::string label = "get " + s;
    // (each rooted before the next allocation, which may move it)
    JSFunction* g = js::NewFunctionWithReserved(cx, EventHandler_get, 0, 0, label.c_str());
    if (!g) return false;
    JS::RootedObject getter(cx, JS_GetFunctionObject(g));
    label[0] = 's';
    JSFunction* f = js::NewFunctionWithReserved(cx, EventHandler_set, 1, 0, label.c_str());
    if (!f) return false;
    JS::RootedObject setter(cx, JS_GetFunctionObject(f));
    for (JSObject* fn : {getter.get(), setter.get()}) {
      js::SetFunctionNativeReserved(fn, EH_NAME, JS::StringValue(atom));
      js::SetFunctionNativeReserved(fn, EH_CHECK, JS::Int32Value(int32_t(slot | (mode << 16)) | (IsLenientHandler(slot, s) ? EH_LENIENT : 0)));
    }
    id = JS::PropertyKey::NonIntAtom(atom);
    if (!JS_DefinePropertyById(cx, proto, id, getter, setter, JSPROP_ENUMERATE) || !JS_SetElement(cx, out, k++, getter) ||
        !JS_SetElement(cx, out, k++, setter)) {
      return false;
    }
  }
  args.rval().setObject(*out);
  return true;
}

// ---- checkpoint 6c: reflected content attributes (HTML #reflecting-content-attributes-in-idl-attributes) ----
//
// The simple reflected attributes of the HTML element interfaces, ARIAMixin's strings and role: a
// native getter and setter per prototype, as Gecko's binding makes them, over the element's
// attribute in the arena (SetAttr and RemoveAttr, with CE reactions and mutation records). What each
// reflects is a spec bridge.js gives where it defined its JS accessors (so each prototype keeps its
// key order), interned once per process; an accessor's reserved slots hold the spec's index and the
// prototype's slot. The kinds, with the JS rules they replace (bridge.js's reflected attributes):
//
//   string    the attribute, "" when absent; the setter sets ToString(v),
//             with "usv" a USVString (U+FFFD for a lone surrogate), with "null-empty" "" for null
//   nullable  the attribute or null; the setter removes it for null and undefined (role, aria-*)
//   url       "" when absent, else resolved against the page's URL by the adapter __mrt.reflectURL
//             (with encode: non-ASCII percent-encoded as the URL serializer gives it); the setter sets.
//             With "document", the document's URL when absent or empty (a form's action)
//   bool      whether the attribute is present; the setter sets "" or removes it
//   enum      the keyword the value matches ASCII case-insensitively, else `invalid`; `missing` when absent
//             (both `otherDefault` when the element has one of the attributes `otherAttrs`: a button's type)
//   nullable-enum  the same, but null when absent, and the setter removes it for null and undefined (crossOrigin)
//   long      Gecko's integer parse (ParseHTMLInteger and its non-negative, positive and dimension
//             forms), else the default; the setter writes ToInt32(v), with the limited length checks
//             (maxLength/minLength against `other`: IndexSizeError)
//   unsigned  the same parse, clamped to [lo, hi] when given; the setter writes ToUint32(v), the
//             default above 2^31 - 1, with Gecko's zero handling (IndexSizeError, or the default)
//   imgdim    HTMLImageElement's hspace/vspace: the leading digits ("+10px" is 10), 0 when none
//   tokens    a [SameObject, PutForwards=value] DOMTokenList over the attribute (native_lists.h), with
//             its supported tokens when given (relList, sizes, htmlFor, sandbox; 6d)

enum ReflectKind : uint8_t { RK_STRING, RK_NULLABLE, RK_URL, RK_BOOL, RK_ENUM, RK_LONG, RK_UNSIGNED, RK_IMGDIM, RK_TOKENS };
enum ReflectParse : uint8_t { RP_INT, RP_NONNEG, RP_POSITIVE, RP_DIMENSION };
enum ReflectZero : uint8_t { RZ_KEEP, RZ_THROW, RZ_DEFAULT };
struct ReflectSpec {
  ReflectKind kind = RK_STRING;
  std::string attr;
  bool encode = false;                  // (url)
  bool documentURL = false;             // (url: the document's when absent or empty)
  bool nullToEmpty = false;             // (string: [LegacyNullToEmptyString], null sets "")
  bool usv = false;                     // (string: the setter takes a USVString)
  std::vector<std::string> keywords;    // (enum, lowercase; tokens: the supported tokens)
  bool hasSupported = false;            // (tokens: whether the attribute has supported tokens)
  std::string missing, invalid;         // (enum)
  bool nullable = false;                // (enum: null instead of `missing`, and null and undefined remove the attribute)
  std::vector<std::string> otherAttrs;  // (enum: with any of these attributes, the default is `otherDefault`)
  std::string otherDefault;
  ReflectParse parse = RP_INT;          // (long, unsigned)
  int32_t dflt = 0;
  bool clamp = false;
  int32_t lo = 0, hi = 0;               // (unsigned, when clamp)
  ReflectZero onZero = RZ_KEEP;         // (unsigned)
  std::string other;                    // (long: the limited-length partner, "" for none)
  bool minFirst = false;                // (long: minLength's check)
};
// Every spec once (windows are all on the main thread; workers have no HTML elements), and its key.
// (a deque: an accessor keeps a pointer to its spec while it runs, and a window making an HTML
// interface meanwhile interns more specs)
static std::deque<ReflectSpec> sReflectSpecs;
static std::unordered_map<std::string, int> sReflectSpecIndex;
static size_t ReflectSpecBytes() {
  size_t n = sReflectSpecs.size() * sizeof(ReflectSpec) + sReflectSpecIndex.bucket_count() * sizeof(void*);
  for (const ReflectSpec& s : sReflectSpecs) {
    n += s.attr.capacity() + s.missing.capacity() + s.invalid.capacity() + s.other.capacity() + s.keywords.capacity() * sizeof(std::string);
  }
  for (auto& [k, v] : sReflectSpecIndex) n += k.capacity() + sizeof(v) + 2 * sizeof(void*);
  return n;
}

// Gecko's parses of a stored attribute (nsAttrValue::ParseIntValue and friends, as bridge.js's PARSE
// had them): whitespace, then an optional sign, then ASCII digits, anything after them ignored.
static bool IsHTMLSpace(char c) { return c == ' ' || c == '\t' || c == '\n' || c == '\f' || c == '\r'; }
static std::optional<int32_t> ParseReflectedInt(const std::optional<std::string>& v, ReflectParse parse) {
  if (!v) return std::nullopt;
  size_t i = 0, n = v->size();
  while (i < n && IsHTMLSpace((*v)[i])) i++;
  bool negative = false;
  if (parse != RP_DIMENSION && i < n && ((*v)[i] == '-' || (*v)[i] == '+')) negative = (*v)[i++] == '-';
  if (i >= n || !isdigit(static_cast<unsigned char>((*v)[i]))) return std::nullopt;
  double d = 0;
  for (; i < n && isdigit(static_cast<unsigned char>((*v)[i])); i++) d = d * 10 + ((*v)[i] - '0');
  if (negative) d = -d;
  if (d > 2147483647.0 || d < -2147483648.0) return std::nullopt;
  int32_t r = int32_t(d);
  if ((parse == RP_NONNEG && r < 0) || (parse == RP_POSITIVE && r <= 0)) return std::nullopt;
  return r;
}

// __mrtSubmitText(textarea, value): the text the textarea submits for its value, broken into lines of
// its cols when wrap=hard (HTMLTextAreaElement::SubmitNamesValues; mrt_dom_hard_wrap)
NATIVE(Global_mrtSubmitText) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t id = NodeOf(args.get(0));
  std::optional<std::string> wrap = id ? NodeAttr(id, "wrap") : std::nullopt;
  if (!wrap || strcasecmp(wrap->c_str(), "hard") != 0 || wrap->size() != 4) {
    args.rval().set(args.get(1));
    return true;
  }
  std::string value;
  if (!ArgDOMString(cx, args.get(1), value)) return false;
  // (GetWrapCols: a cols that is not a positive integer is the default, DEFAULT_COLS)
  int32_t cols = ParseReflectedInt(NodeAttr(id, "cols"), RP_POSITIVE).value_or(20);
  const char* s;
  size_t len;
  mrt_dom_hard_wrap(value.data(), value.size(), cols, &s, &len);
  return NewString(cx, s, len, args.rval());
}

static bool ReflectedString(JSContext* cx, const std::optional<std::string>& v, JS::MutableHandleValue rval) {
  if (!v) {
    rval.set(JS_GetEmptyStringValue(cx));
    return true;
  }
  return NewString(cx, v->data(), v->size(), rval);
}
// (as Gecko's SetAttr and UnsetAttr of kNameSpaceID_None: an attribute of that name in another namespace stays)
static void ReflectWrite(JSContext* cx, uint32_t el, const std::string& attr, const std::string& value) {
  AutoCEReaction ceReaction(cx);
  SetAttrNS(cx, el, "", std::nullopt, attr, value);
}
static void ReflectRemove(JSContext* cx, uint32_t el, const std::string& attr) {
  AutoCEReaction ceReaction(cx);
  RemoveAttrNS(cx, el, "", attr);
}

// The element whose attribute a reflected member of `node` reads and writes, or 0: `node` itself, except
// for a Document's members. Those reflect the first <body> child of its <html> element (not a <frameset>:
// Document::GetBodyElement), and `dir` the <html> element (Document::GetDir; GAPS B636).
static uint32_t ReflectedElement(uint32_t node, const ReflectSpec& spec) {
  if (NodeTypeOf(node) != 9) return node;
  uint32_t html = FirstElementChild(node);
  if (!html || !IsHTMLNamed(html, "html")) return 0;
  if (spec.attr == "dir") return html;
  uint32_t child = FirstChild(html);
  while (child && !IsHTMLNamed(child, "body")) child = NextSibling(child);
  return child;
}

enum { RF_SPEC, RF_CHECK };
// The accessor's spec and node, `this` checked against its prototype's interface; null spec
// (and the TypeError thrown) when `this` is not one.
static const ReflectSpec* ReflectReceiver(JSContext* cx, const JS::CallArgs& args, uint32_t* el) {
  JSObject* callee = &args.callee();
  int slot = js::GetFunctionNativeReserved(callee, RF_CHECK).toInt32();
  *el = NodeOf(args.thisv());
  if (!*el || !NodeImplementsSlot(*el, slot)) {
    JSAutoRealm ar(cx, callee);
    JS::RootedString fid(cx, JS_GetMaybePartialFunctionId(JS_GetObjectFunction(callee)));
    JS::UniqueChars member = fid ? JS_EncodeStringToUTF8(cx, fid) : nullptr;
    ThrowTypeError(cx, "'%s' called on an object that does not implement interface %s.", member ? member.get() : "",
                   TrampolineInterface(slot));
    return nullptr;
  }
  return &sReflectSpecs[js::GetFunctionNativeReserved(callee, RF_SPEC).toInt32()];
}

static bool Reflected_get(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t el;
  const ReflectSpec* spec = ReflectReceiver(cx, args, &el);
  if (!spec) return false;
  el = ReflectedElement(el, *spec);
  std::optional<std::string> v = el ? NodeAttr(el, spec->attr.c_str()) : std::nullopt;
  switch (spec->kind) {
    case RK_STRING:
      return ReflectedString(cx, v, args.rval());
    case RK_NULLABLE:
      if (!v) {
        args.rval().setNull();
        return true;
      }
      return NewString(cx, v->data(), v->size(), args.rval());
    case RK_URL: {
      bool documentURL = spec->documentURL && (!v || v->empty());
      if (!v && !documentURL) return ReflectedString(cx, v, args.rval());
      // (the page's URL is bridge.js's: the adapter of the window of the element's document, which is
      // another than the member's for an element moved into a frame; without one, the member's)
      JS::RootedObject window(cx, WindowOfDocument(mrt_dom_node_document(tJs->host, el)));
      JSAutoRealm ar(cx, window ? window.get() : &args.callee());
      JS::RootedValueArray<2> argv(cx);
      if (documentURL) {
        argv[0].setNull();
      } else if (!NewString(cx, v->data(), v->size(), argv[0])) {
        return false;
      }
      argv[1].setBoolean(spec->encode);
      if (!CallMrtHook(cx, "reflectURL", argv, args.rval())) {
        if (JS_IsExceptionPending(cx)) return false;
        args.rval().set(argv[0]);
      }
      return JS_WrapValue(cx, args.rval());
    }
    case RK_BOOL:
      args.rval().setBoolean(v.has_value());
      return true;
    case RK_ENUM: {
      if (!v && spec->nullable) {
        args.rval().setNull();
        return true;
      }
      if (v) {
        std::string lower = *v;
        for (char& c : lower) c = char(tolower(static_cast<unsigned char>(c)));
        for (const std::string& k : spec->keywords) {
          if (k == lower) return NewString(cx, k.data(), k.size(), args.rval());
        }
      }
      for (const std::string& name : spec->otherAttrs) {
        if (NodeAttr(el, name.c_str())) return NewString(cx, spec->otherDefault.data(), spec->otherDefault.size(), args.rval());
      }
      const std::string& other = v ? spec->invalid : spec->missing;
      return NewString(cx, other.data(), other.size(), args.rval());
    }
    case RK_LONG: {
      std::optional<int32_t> n = ParseReflectedInt(v, spec->parse);
      args.rval().setInt32(n ? *n : spec->dflt);
      return true;
    }
    case RK_UNSIGNED: {
      std::optional<int32_t> n = ParseReflectedInt(v, spec->parse);
      int32_t r = n ? *n : spec->dflt;
      if (n && spec->clamp) r = std::min(std::max(r, spec->lo), spec->hi);
      args.rval().setNumber(uint32_t(r));
      return true;
    }
    case RK_TOKENS: {
      std::optional<std::vector<std::string>> supported;
      if (spec->hasSupported) supported = spec->keywords;
      return TokenListFor(cx, el, spec->attr, std::move(supported), args.rval());
    }
    case RK_IMGDIM: {
      int32_t r = 0;
      if (v) {
        size_t i = 0;
        while (i < v->size() && IsHTMLSpace((*v)[i])) i++;
        if (i < v->size() && (*v)[i] == '+') i++;
        double d = 0;
        bool any = false;
        for (; i < v->size() && isdigit(static_cast<unsigned char>((*v)[i])); i++, any = true) d = d * 10 + ((*v)[i] - '0');
        r = any && d <= 2147483647.0 ? int32_t(d) : 0;
      }
      args.rval().setNumber(uint32_t(r));
      return true;
    }
  }
  return false;
}

static bool IndexSizeError(JSContext* cx) {
  return ThrowNativeDOMException(cx, "IndexSizeError", "Index or size is negative or greater than the allowed amount");
}
static bool Reflected_set(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  uint32_t el;
  const ReflectSpec* spec = ReflectReceiver(cx, args, &el);
  if (!spec) return false;
  args.rval().setUndefined();
  JS::HandleValue v = args.get(0);
  switch (spec->kind) {
    case RK_NULLABLE:
      if (v.isNullOrUndefined()) {
        ReflectRemove(cx, el, spec->attr);
        return true;
      }
      [[fallthrough]];
    case RK_STRING:
    case RK_URL:
    case RK_ENUM: {
      if (spec->nullable && v.isNullOrUndefined()) {
        ReflectRemove(cx, el, spec->attr);
        return true;
      }
      std::string s;
      bool empty = spec->nullToEmpty && v.isNull();
      if (!empty && !(spec->usv ? ArgUTF8(cx, v, s) : ArgDOMString(cx, v, s))) return false;
      // (after the conversion, which can run the page's code and change a document's body)
      el = ReflectedElement(el, *spec);
      if (el) ReflectWrite(cx, el, spec->attr, s);
      return true;
    }
    case RK_BOOL:
      if (JS::ToBoolean(v)) ReflectWrite(cx, el, spec->attr, std::string());
      else ReflectRemove(cx, el, spec->attr);
      return true;
    case RK_LONG: {
      int32_t n;
      if (!JS::ToInt32(cx, v, &n)) return false;
      if (!spec->other.empty()) {
        // (HTMLInputElement's and HTMLTextAreaElement's SetMaxLength and SetMinLength)
        if (n < 0) return IndexSizeError(cx);
        std::optional<int32_t> o = ParseReflectedInt(NodeAttr(el, spec->other.c_str()), RP_NONNEG);
        if (o && (spec->minFirst ? n > *o : n < *o)) return IndexSizeError(cx);
      }
      ReflectWrite(cx, el, spec->attr, std::to_string(n));
      return true;
    }
    case RK_UNSIGNED: {
      uint32_t n;
      if (!JS::ToUint32(cx, v, &n)) return false;
      if (n == 0 && spec->onZero == RZ_THROW) return IndexSizeError(cx);
      if (n == 0 && spec->onZero == RZ_DEFAULT) n = uint32_t(spec->dflt);
      ReflectWrite(cx, el, spec->attr, std::to_string(n > 2147483647u ? uint32_t(spec->dflt) : n));
      return true;
    }
    case RK_TOKENS: {
      std::optional<std::vector<std::string>> supported;
      if (spec->hasSupported) supported = spec->keywords;
      JS::RootedValue list(cx);
      if (!TokenListFor(cx, el, spec->attr, std::move(supported), &list)) return false;
      JS::RootedObject obj(cx, &list.toObject());
      return JS_SetProperty(cx, obj, "value", v);
    }
    case RK_IMGDIM: {
      uint32_t n;
      if (!JS::ToUint32(cx, v, &n)) return false;
      ReflectWrite(cx, el, spec->attr, std::to_string(n > 2147483647u ? 0 : n));
      return true;
    }
  }
  return false;
}

// The spec `arr` describes ([kind, attr, ...], bridge.js's call), interned: its index, or -1 (and a
// TypeError) when it is not one.
static int InternReflectSpec(JSContext* cx, JS::HandleObject arr) {
  uint32_t n;
  if (!JS::GetArrayLength(cx, arr, &n)) return -1;
  std::vector<std::string> parts;
  JS::RootedValue v(cx);
  std::string key;
  for (uint32_t i = 0; i < n; i++) {
    std::string s;
    if (!JS_GetElement(cx, arr, i, &v)) return -1;
    if (!v.isUndefined() && !v.isNull() && !ArgUTF8(cx, v, s)) return -1;
    key += s;
    key += '\0';
    parts.push_back(std::move(s));
  }
  auto it = sReflectSpecIndex.find(key);
  if (it != sReflectSpecIndex.end()) return it->second;
  auto part = [&](size_t i) { return i < parts.size() ? parts[i] : std::string(); };
  auto number = [&](size_t i, int32_t d) { return part(i).empty() ? d : int32_t(strtol(part(i).c_str(), nullptr, 10)); };
  ReflectSpec s;
  const std::string kind = part(0);
  s.attr = part(1);
  if (kind == "string") s.kind = RK_STRING, s.nullToEmpty = part(2) == "null-empty", s.usv = part(2) == "usv";
  else if (kind == "nullable") s.kind = RK_NULLABLE;
  else if (kind == "url") s.kind = RK_URL, s.encode = part(2) == "true", s.documentURL = part(3) == "document";
  else if (kind == "bool") s.kind = RK_BOOL;
  else if (kind == "imgdim") s.kind = RK_IMGDIM;
  else if (kind == "tokens") {
    s.kind = RK_TOKENS;
    s.hasSupported = parts.size() > 2 && !parts[2].empty();
    std::string k = part(2);
    for (size_t at = 0; at < k.size();) {
      size_t sp = k.find(' ', at);
      if (sp == std::string::npos) sp = k.size();
      if (sp > at) s.keywords.push_back(k.substr(at, sp - at));
      at = sp + 1;
    }
  }
  else if (kind == "enum" || kind == "nullable-enum") {
    s.kind = RK_ENUM;
    s.nullable = kind == "nullable-enum";
    std::string k = part(2);
    for (size_t at = 0; at <= k.size();) {
      size_t sp = k.find(' ', at);
      if (sp == std::string::npos) sp = k.size();
      if (sp > at) s.keywords.push_back(k.substr(at, sp - at));
      at = sp + 1;
    }
    s.missing = part(3);
    s.invalid = parts.size() > 4 ? part(4) : s.missing;
    k = part(5);
    for (size_t at = 0; at < k.size();) {
      size_t sp = std::min(k.find(' ', at), k.size());
      s.otherAttrs.push_back(k.substr(at, sp - at));
      at = sp + 1;
    }
    s.otherDefault = part(6);
  } else if (kind == "long" || kind == "unsigned") {
    s.kind = kind == "long" ? RK_LONG : RK_UNSIGNED;
    const std::string p = part(2);
    s.parse = p == "nonneg" ? RP_NONNEG : p == "positive" ? RP_POSITIVE : p == "dimension" ? RP_DIMENSION : RP_INT;
    s.dflt = number(3, 0);
    if (s.kind == RK_LONG) {
      s.other = part(4);
      s.minFirst = part(5) == "true";
    } else {
      s.clamp = !part(4).empty();
      s.lo = number(4, 0);
      s.hi = number(5, 0);
      s.onZero = part(6) == "throw" ? RZ_THROW : part(6) == "default" ? RZ_DEFAULT : RZ_KEEP;
    }
  } else {
    ThrowTypeError(cx, "__mrtReflect: no kind %s", kind.c_str());
    return -1;
  }
  sReflectSpecs.push_back(std::move(s));
  int index = int(sReflectSpecs.size() - 1);
  sReflectSpecIndex[key] = index;
  return index;
}

// __mrtReflect(proto, prop, spec, method): puts a native reflected attribute `prop` (spec: [kind, attr, ...],
// above) on node interface prototype `proto`, {enumerable, configurable}, and returns its getter and
// setter, which prelude.js records as native members. With `method` true, `prop` is instead a method
// (writable too) that returns what the getter would: the stringifier of a reflected attribute.
static bool Global_mrtReflect(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  int slot = args.get(0).isObject() ? NodePrototypeSlot(global, &args[0].toObject()) : -1;
  std::string prop;
  if (slot < 0 || !args.get(2).isObject() || !ArgUTF8(cx, args.get(1), prop)) {
    return JS_IsExceptionPending(cx) ? false : ThrowTypeError(cx, "__mrtReflect: (node interface prototype, name, spec)");
  }
  JS::RootedObject proto(cx, &args[0].toObject()), spec(cx, &args[2].toObject());
  int index = InternReflectSpec(cx, spec);
  if (index < 0) return false;
  if (JS::ToBoolean(args.get(3))) {
    JSFunction* m = js::NewFunctionWithReserved(cx, Reflected_get, 0, 0, prop.c_str());
    if (!m) return false;
    JS::RootedObject method(cx, JS_GetFunctionObject(m));
    js::SetFunctionNativeReserved(method, RF_SPEC, JS::Int32Value(index));
    js::SetFunctionNativeReserved(method, RF_CHECK, JS::Int32Value(slot));
    JS::RootedObject made(cx, JS::NewArrayObject(cx, 1));
    if (!made || !JS_DefineProperty(cx, proto, prop.c_str(), method, JSPROP_ENUMERATE) || !JS_SetElement(cx, made, 0, method)) return false;
    args.rval().setObject(*made);
    return true;
  }
  std::string label = "get " + prop;
  // (each rooted before the next allocation, which may move it)
  JSFunction* g = js::NewFunctionWithReserved(cx, Reflected_get, 0, 0, label.c_str());
  if (!g) return false;
  JS::RootedObject getter(cx, JS_GetFunctionObject(g));
  label[0] = 's';
  JSFunction* f = js::NewFunctionWithReserved(cx, Reflected_set, 1, 0, label.c_str());
  if (!f) return false;
  JS::RootedObject setter(cx, JS_GetFunctionObject(f));
  for (JSObject* fn : {getter.get(), setter.get()}) {
    js::SetFunctionNativeReserved(fn, RF_SPEC, JS::Int32Value(index));
    js::SetFunctionNativeReserved(fn, RF_CHECK, JS::Int32Value(slot));
  }
  JS::RootedObject out(cx, JS::NewArrayObject(cx, 2));
  if (!out || !JS_DefineProperty(cx, proto, prop.c_str(), getter, setter, JSPROP_ENUMERATE) ||
      !JS_SetElement(cx, out, 0, getter) || !JS_SetElement(cx, out, 1, setter)) {
    return false;
  }
  args.rval().setObject(*out);
  return true;
}

// ---- checkpoint 6d: members whose implementation is a piece made on first use ----
//
// The HTML element members that keep JS state or use JS services (the popover's open set, the ARIA
// element references, the tables' DOM operations, the JS URL parser of HTMLHyperlinkElementUtils,
// meter/progress number rules, ...). Each is a native function per prototype, made where bridge.js
// defined its JS one (the prototype keeps its key order), as Gecko's binding makes one: it checks
// `this` against its prototype's interface, then calls the implementation, which a bridge.js piece
// registers when it is first needed (__mrt.pieceMember(piece, key): the window instantiates the
// piece then). The key is "<interface>.<the member's label>" ("HTMLElement.get tabIndex",
// "HTMLElement.showPopover"); the stand-in keeps what it found in its first reserved slot, so a
// window pays for the piece only once it calls one of its members, and a call is then one native
// hop. A window that never calls one never makes the piece (its cost is charged to the windows that
// do: piece_stencils and their realms' JS).

// the implementation once found (undefined before); slot | piece << 16 | LM_PROMISE
enum { LM_IMPL, LM_CHECK };
// an operation that returns a promise: a `this` of another interface rejects it (Web IDL
// #dfn-create-operation-function step 2, prelude.js's PROMISE_MEMBERS) instead of throwing
static const int32_t LM_PROMISE = 1 << 24;
static bool LazyMember_call(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* callee = &args.callee();
  int32_t check = js::GetFunctionNativeReserved(callee, LM_CHECK).toInt32();
  int slot = check & 0xffff, piece = (check >> 16) & 0xff;
  uint32_t id = NodeOf(args.thisv());
  if (!id || !NodeImplementsSlot(id, slot)) {
    JSAutoRealm ar(cx, callee);
    JS::RootedString fid(cx, JS_GetMaybePartialFunctionId(JS_GetObjectFunction(callee)));
    JS::UniqueChars member = fid ? JS_EncodeStringToUTF8(cx, fid) : nullptr;
    ThrowTypeError(cx, "'%s' called on an object that does not implement interface %s.", member ? member.get() : "",
                   TrampolineInterface(slot));
    if (!(check & LM_PROMISE)) return false;
    JS::RootedValue error(cx);
    if (!JS_GetPendingException(cx, &error)) return false;
    JS_ClearPendingException(cx);
    JSObject* promise = JS::CallOriginalPromiseReject(cx, error);
    if (!promise) return false;
    args.rval().setObject(*promise);
    return true;
  }
  JS::RootedValue impl(cx, js::GetFunctionNativeReserved(callee, LM_IMPL));
  if (!impl.isObject()) {
    JSAutoRealm ar(cx, callee);
    JS::RootedString fid(cx, JS_GetMaybePartialFunctionId(JS_GetObjectFunction(callee)));
    JS::UniqueChars member = fid ? JS_EncodeStringToUTF8(cx, fid) : nullptr;
    if (!member) return false;
    std::string key = std::string(TrampolineInterface(slot)) + "." + member.get();
    JS::RootedValueArray<2> argv(cx);
    argv[0].setInt32(piece);
    if (!NewString(cx, key.data(), key.size(), argv[1])) return false;
    if (!CallMrtHook(cx, "pieceMember", argv, &impl)) {
      return JS_IsExceptionPending(cx) ? false : ThrowTypeError(cx, "no piece for %s", key.c_str());
    }
    if (!impl.isObject() || !JS::IsCallable(&impl.toObject())) return ThrowTypeError(cx, "no implementation of %s", key.c_str());
    // (the hook may have run a compacting GC: the callee as args holds it now, not `callee`)
    js::SetFunctionNativeReserved(&args.callee(), LM_IMPL, impl);
  }
  JS::RootedValue thisv(cx, args.thisv());
  JS::RootedValueVector argv(cx);
  if (!argv.append(args.array(), args.length())) return false;
  return JS::Call(cx, thisv, impl, JS::HandleValueArray(argv), args.rval());
}

static JSObject* NewLazyMember(JSContext* cx, const std::string& label, unsigned nargs, int slot, int piece, bool promise = false) {
  JSFunction* f = js::NewFunctionWithReserved(cx, LazyMember_call, nargs, 0, label.c_str());
  if (!f) return nullptr;
  JSObject* obj = JS_GetFunctionObject(f);
  js::SetFunctionNativeReserved(obj, LM_CHECK, JS::Int32Value(int32_t(slot | (piece << 16)) | (promise ? LM_PROMISE : 0)));
  return obj;
}

// __mrtLazyMember(proto, name, kind, length, piece): puts member `name` of node interface prototype
// `proto` as native stand-ins over piece `piece`'s implementation, and returns its functions, which
// prelude.js records as native members. kind: "method" (writable, enumerable, configurable; its
// length `length`), "promise" (the same, returning a promise), "getter" or "accessor" (enumerable,
// configurable; a getter and a setter).
static bool Global_mrtLazyMember(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  int slot = args.get(0).isObject() ? NodePrototypeSlot(global, &args[0].toObject()) : -1;
  std::string name, kind;
  int32_t length = 0, piece = 0;
  if (slot < 0 || !ArgUTF8(cx, args.get(1), name) || !ArgUTF8(cx, args.get(2), kind) || !JS::ToInt32(cx, args.get(3), &length) ||
      !JS::ToInt32(cx, args.get(4), &piece)) {
    return JS_IsExceptionPending(cx) ? false : ThrowTypeError(cx, "__mrtLazyMember: (node interface prototype, name, kind, length, piece)");
  }
  JS::RootedObject proto(cx, &args[0].toObject());
  JS::RootedObject out(cx, JS::NewArrayObject(cx, 0));
  if (!out) return false;
  if (kind == "method" || kind == "promise") {
    JS::RootedObject f(cx, NewLazyMember(cx, name, unsigned(length), slot, piece, kind == "promise"));
    if (!f || !JS_DefineProperty(cx, proto, name.c_str(), f, JSPROP_ENUMERATE) || !JS_SetElement(cx, out, 0, f)) return false;
  } else {
    JS::RootedObject getter(cx, NewLazyMember(cx, "get " + name, 0, slot, piece)), setter(cx);
    if (!getter || !JS_SetElement(cx, out, 0, getter)) return false;
    if (kind == "accessor" && (!(setter = NewLazyMember(cx, "set " + name, 1, slot, piece)) || !JS_SetElement(cx, out, 1, setter))) return false;
    if (!JS_DefineProperty(cx, proto, name.c_str(), getter, setter, JSPROP_ENUMERATE)) return false;
  }
  args.rval().setObject(*out);
  return true;
}

// ---- checkpoint 6e: ValidityState (dom/html/ValidityState.cpp) ----
//
// A ValidityState is a native object over its control (the reflector in its reserved slot). Its
// members read what the arena works out (mrt_dom_validity) from its form state, which bridge.js writes
// whenever a control's value, custom error or checkedness changes: FORM_CUSTOM_ERROR for a non-empty
// custom validity message, bit 17 for a missing value (Dom::value_missing), and the other flags where
// FORM_SET_OTHER_ERRORS has them: Dom::value_errors' for an input or textarea, and those that
// ElementInternals.setValidity gave a form-associated custom element.
static const JSClass kValidityStateClass = {"ValidityState", JSCLASS_HAS_RESERVED_SLOTS(1)};
static bool ValidityState_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kValidityStateClass;
  return true;
}
static int32_t ValidityFormState(const JS::CallArgs& args) {
  JSObject* obj = &args.thisv().toObject();
  if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
  JS::RootedValue el(tJs->cx, JS::GetReservedSlot(obj, 0));
  uint32_t id = NodeOf(el);
  return id ? mrt_dom_validity(tJs->host, id) : 0;
}
enum {
  VS_CUSTOM_ERROR = 16, VS_VALUE_MISSING = 1 << 17,
  // (FORM_SET_OTHER_ERRORS, in its order)
  VS_TYPE_MISMATCH = 1 << 19, VS_PATTERN_MISMATCH = 1 << 20, VS_TOO_LONG = 1 << 21, VS_TOO_SHORT = 1 << 22,
  VS_RANGE_UNDERFLOW = 1 << 23, VS_RANGE_OVERFLOW = 1 << 24, VS_STEP_MISMATCH = 1 << 25, VS_BAD_INPUT = 1 << 26,
  VS_OTHER_ERRORS = 0xff << 19
};
template <int32_t Bit>
static bool Validity_bit(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setBoolean((ValidityFormState(args) & Bit) != 0);
  return true;
}
static bool Validity_valid(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setBoolean((ValidityFormState(args) & (VS_CUSTOM_ERROR | VS_VALUE_MISSING | VS_OTHER_ERRORS)) == 0);
  return true;
}
static const JSPropertySpec kValidityStateProps[] = {
    JS_PSG("customError", Validity_bit<VS_CUSTOM_ERROR>, JSPROP_ENUMERATE),
    JS_PSG("valueMissing", Validity_bit<VS_VALUE_MISSING>, JSPROP_ENUMERATE),
    JS_PSG("typeMismatch", Validity_bit<VS_TYPE_MISMATCH>, JSPROP_ENUMERATE),
    JS_PSG("patternMismatch", Validity_bit<VS_PATTERN_MISMATCH>, JSPROP_ENUMERATE),
    JS_PSG("tooLong", Validity_bit<VS_TOO_LONG>, JSPROP_ENUMERATE),
    JS_PSG("tooShort", Validity_bit<VS_TOO_SHORT>, JSPROP_ENUMERATE),
    JS_PSG("rangeUnderflow", Validity_bit<VS_RANGE_UNDERFLOW>, JSPROP_ENUMERATE),
    JS_PSG("rangeOverflow", Validity_bit<VS_RANGE_OVERFLOW>, JSPROP_ENUMERATE),
    JS_PSG("stepMismatch", Validity_bit<VS_STEP_MISMATCH>, JSPROP_ENUMERATE),
    JS_PSG("badInput", Validity_bit<VS_BAD_INPUT>, JSPROP_ENUMERATE),
    JS_PSG("valid", Validity_valid, JSPROP_ENUMERATE),
    JS_PS_END};

// __mrtValidity(control): a new ValidityState over `control`, made in the current window
static bool Global_mrtValidity(JSContext* cx, unsigned argc, JS::Value* vp);

// ---- HTML's legacy factory functions: Image, Audio, Option (6f) ----
//
// A native constructor per window, as Gecko's [LegacyFactoryFunction] (its `prototype` the element
// interface's): called without `new` it throws; constructed, it calls its "make" function, which the
// piece html-misc registers as "Window.<name>" (the element it makes, its state set as the JS had
// it), and gives the result the prototype of a subclass's new.target. Reserved slots: the make
// function once found; the piece.
enum { LF_IMPL, LF_PIECE };
static bool LegacyFactory_call(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedString fid(cx, JS_GetMaybePartialFunctionId(JS_GetObjectFunction(&args.callee())));
  JS::UniqueChars name = fid ? JS_EncodeStringToUTF8(cx, fid) : nullptr;
  if (!name) return false;
  if (!args.isConstructing()) return ThrowTypeError(cx, "%s constructor: 'new' is required", name.get());
  JS::RootedValue impl(cx, js::GetFunctionNativeReserved(&args.callee(), LF_IMPL));
  if (!impl.isObject()) {
    JSAutoRealm ar(cx, &args.callee());
    std::string key = std::string("Window.") + name.get();
    JS::RootedValueArray<2> argv(cx);
    argv[0].set(js::GetFunctionNativeReserved(&args.callee(), LF_PIECE));
    if (!NewString(cx, key.data(), key.size(), argv[1])) return false;
    if (!CallMrtHook(cx, "pieceMember", argv, &impl)) {
      return JS_IsExceptionPending(cx) ? false : ThrowTypeError(cx, "no piece for %s", key.c_str());
    }
    if (!impl.isObject() || !JS::IsCallable(&impl.toObject())) return ThrowTypeError(cx, "no implementation of %s", key.c_str());
    js::SetFunctionNativeReserved(&args.callee(), LF_IMPL, impl);
  }
  JS::RootedValueVector argv(cx);
  if (!argv.append(args.array(), args.length())) return false;
  JS::RootedValue made(cx);
  if (!JS::Call(cx, JS::UndefinedHandleValue, impl, JS::HandleValueArray(argv), &made)) return false;
  if (!made.isObject()) return ThrowTypeError(cx, "%s constructor: no element", name.get());
  JS::RootedObject obj(cx, &made.toObject());
  JS::RootedObject newTarget(cx, &args.newTarget().toObject());
  if (newTarget != &args.callee()) {
    // (a subclass: new.target's prototype, as the JS's objectSetPrototypeOf)
    JS::RootedValue proto(cx);
    if (!JS_GetProperty(cx, newTarget, "prototype", &proto)) return false;
    if (proto.isObject()) {
      JS::RootedObject p(cx, &proto.toObject());
      if (!JS_WrapObject(cx, &p) || !JS_SetPrototype(cx, obj, p)) return false;
    }
  }
  args.rval().setObject(*obj);
  return true;
}

// __mrtLegacyFactory(name, proto, piece): the native legacy factory function `name` of this window,
// its prototype `proto` ({writable: false, enumerable: false, configurable: false}); its own keys
// length, name, prototype, as the JS one had them
static bool Global_mrtLegacyFactory(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  std::string name;
  int32_t piece = 0;
  if (!ArgUTF8(cx, args.get(0), name) || !args.get(1).isObject() || !JS::ToInt32(cx, args.get(2), &piece)) {
    return JS_IsExceptionPending(cx) ? false : ThrowTypeError(cx, "__mrtLegacyFactory: (name, prototype, piece)");
  }
  JSFunction* f = js::NewFunctionWithReserved(cx, LegacyFactory_call, 0, JSFUN_CONSTRUCTOR, name.c_str());
  if (!f) return false;
  JS::RootedObject fn(cx, JS_GetFunctionObject(f)), proto(cx, &args[1].toObject());
  js::SetFunctionNativeReserved(fn, LF_PIECE, JS::Int32Value(piece));
  JS::RootedValue ignored(cx);
  if (!JS_GetProperty(cx, fn, "length", &ignored) || !JS_GetProperty(cx, fn, "name", &ignored) ||
      !JS_DefineProperty(cx, fn, "prototype", proto, JSPROP_PERMANENT | JSPROP_READONLY)) {
    return false;
  }
  args.rval().setObject(*fn);
  return true;
}
