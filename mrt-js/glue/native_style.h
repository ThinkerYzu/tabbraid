// CSSStyleDeclaration and CSSStyleProperties in C++ (A27 native bindings stage 6, task bd9f6,
// NATIVE-DOM-BINDINGS.md "Stage 6", checkpoint 6a). Included once, by native_nodes.h, after the lists
// and attributes it uses; not a header of its own.
//
// Gecko's CSSStyleDeclaration (dom/webidl/CSSStyleDeclaration.webidl) and its generated subclass
// CSSStyleProperties, one accessor pair per property name (layout/style/GenerateCSSProperties.py; the
// names are release Firefox's, css_properties.h). element.style, getComputedStyle's result and a CSS
// rule's style are all CSSStyleProperties, as in Gecko.
//
// A declaration is a legacy platform object (its indexed getter, `style[0]`): a proxy of
// kDeclarationClass whose target holds the expandos, with CSSStyleProperties.prototype. Its backend,
// Gecko's nsDOMCSSDeclaration subclass, is its kind:
//
// - DK_INLINE (nsDOMCSSAttributeDeclaration): the style attribute of the element in DS_OWNER, read
//   from the arena, parsed and serialized with Stylo (mrt_style_op), written back through SetAttr
//   (custom element reactions, mutation records). One per element ([SameObject]), found again
//   through the list table (MrtJs::lists, key "style") and preserved once the page puts state on it.
// - DK_COMPUTED (nsComputedDOMStyle): read-only, every read asks for the current value of the element
//   in DS_OWNER (mrt_dom_computed_style), or, while an Element.animate() animation is in effect on it,
//   for the value with the animation (prelude.js's animatedStyle, the adapter __mrt.animatedStyle).
// - DK_RULE (a CSS rule's declaration block): the CSSOM piece's JS backend object in DS_OWNER (bridge.js's
//   ruleDeclaration, the adapter: get, priority, set, remove, text, setText, length, item, parentRule).

struct CssPropertyName {
  const char* attr;  // the attribute's name on CSSStyleProperties.prototype
  const char* css;   // the property it reads and writes
};
#include "css_properties.h"
static const int kCssPropertyCount = int(sizeof(kCssProperties) / sizeof(kCssProperties[0]));

enum DeclKind : int32_t { DK_INLINE, DK_COMPUTED, DK_RULE };
// The proxy's reserved slots: its kind; the element's reflector (inline, computed) or the rule's
// backend object; the pseudo-element (computed).
enum DeclSlot { DS_KIND, DS_OWNER, DS_PSEUDO, DS_COUNT };
static const JSClass kDeclarationClass = PROXY_CLASS_DEF("CSSStyleProperties", JSCLASS_HAS_RESERVED_SLOTS(DS_COUNT));

// The declaration `v` is (seen through a permitted wrapper), or null.
static JSObject* DeclarationObject(JS::HandleValue v) {
  if (!v.isObject()) return nullptr;
  JSObject* obj = &v.toObject();
  if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
  return obj && JS::GetClass(obj) == &kDeclarationClass ? obj : nullptr;
}
static DeclKind DeclKindOf(JSObject* decl) { return DeclKind(js::GetProxyReservedSlot(decl, DS_KIND).toInt32()); }
static uint32_t DeclElement(JSObject* decl) {
  JS::RootedValue owner(tJs->cx, js::GetProxyReservedSlot(decl, DS_OWNER));
  return NodeOf(owner);
}

// ---- the backends ----

// mrt_style_op over the inline style `css`: the result, or nullopt when a set or remove changed nothing
static std::optional<std::string> StyleOp(int op, const std::string& css, const std::string& name,
                                          const std::string& value = std::string(), bool important = false) {
  const char* out = nullptr;
  size_t len = 0;
  if (!mrt_style_op(tJs->host, op, css.data(), css.size(), name.data(), name.size(), value.data(), value.size(), important,
                    &out, &len)) {
    return std::nullopt;
  }
  return std::string(out, len);
}
enum { STYLE_GET, STYLE_PRIORITY, STYLE_SET, STYLE_REMOVE, STYLE_TEXT, STYLE_LENGTH, STYLE_ITEM };
enum { COMPUTED_VALUE, COMPUTED_LENGTH, COMPUTED_ITEM, COMPUTED_HAS_STYLE = 10 };

static std::string InlineCss(uint32_t el) {
  std::optional<std::string> v = NodeAttr(el, "style");
  return v ? *v : std::string();
}
static void WriteInlineCss(JSContext* cx, uint32_t el, const std::optional<std::string>& next) {
  if (!next) return;
  AutoCEReaction ceReaction(cx);
  SetAttrNS(cx, el, "", std::nullopt, "style", *next);
}
static std::string ComputedOp(int op, uint32_t el, const std::string& pseudo, const std::string& name) {
  const char* out = nullptr;
  size_t len = 0;
  mrt_dom_computed_style(tJs->host, el, op, pseudo.data(), pseudo.size(), name.data(), name.size(), &out, &len);
  return std::string(out, len);
}
static bool OptionalStringValue(JSContext* cx, const std::optional<std::string>& s, JS::MutableHandleValue rval) {
  if (!s) {
    rval.setNull();
    return true;
  }
  return NewString(cx, s->data(), s->size(), rval);
}
static bool NoModification(JSContext* cx, const std::string& text) {
  return ThrowNativeDOMException(cx, "NoModificationAllowedError", text);
}
// Calls method `name` of a rule declaration's backend object with `argv`.
static bool CallRuleBackend(JSContext* cx, JSObject* decl, const char* name, const JS::HandleValueArray& argv,
                            JS::MutableHandleValue rval) {
  JS::RootedValue owner(cx, js::GetProxyReservedSlot(decl, DS_OWNER));
  JS::RootedObject backend(cx, &owner.toObject());
  return JS_CallFunctionName(cx, backend, name, argv, rval);
}
static bool UTF8Of(JSContext* cx, JS::HandleString s, std::string& out) {
  JS::RootedValue v(cx, JS::StringValue(s));
  return ArgUTF8(cx, v, out);
}

// getPropertyValue(name), and the property accessors' getters
static bool DeclGet(JSContext* cx, JS::HandleObject decl, JS::HandleString name, JS::MutableHandleValue rval) {
  switch (DeclKindOf(decl)) {
    case DK_RULE: {
      JS::RootedValueArray<1> argv(cx);
      argv[0].setString(name);
      return CallRuleBackend(cx, decl, "get", argv, rval);
    }
    case DK_COMPUTED: {
      // an element that a script animates has the animation's values (prelude.js's animatedStyle)
      JS::RootedValueArray<3> argv(cx);
      argv[0].set(js::GetProxyReservedSlot(decl, DS_OWNER));
      argv[1].set(js::GetProxyReservedSlot(decl, DS_PSEUDO));
      argv[2].setString(name);
      if (!JS_WrapValue(cx, argv[0]) || !JS_WrapValue(cx, argv[1])) return false;
      // (a window without the adapter: no animation)
      if (!CallMrtHook(cx, "animatedStyle", argv, rval)) {
        if (JS_IsExceptionPending(cx)) return false;
        rval.setNull();
      }
      if (rval.isString()) {
        // (an element detached or outside the flat tree has no style, animated or not)
        if (ComputedOp(COMPUTED_HAS_STYLE, DeclElement(decl), std::string(), std::string()).empty()) rval.set(JS_GetEmptyStringValue(cx));
        return true;
      }
      std::string n, pseudo;
      JS::RootedValue p(cx, js::GetProxyReservedSlot(decl, DS_PSEUDO));
      if (!UTF8Of(cx, name, n) || !ArgUTF8(cx, p, pseudo)) return false;
      std::string v = ComputedOp(COMPUTED_VALUE, DeclElement(decl), pseudo, n);
      return NewString(cx, v.data(), v.size(), rval);
    }
    case DK_INLINE: {
      std::string n;
      if (!UTF8Of(cx, name, n)) return false;
      return OptionalStringValue(cx, StyleOp(STYLE_GET, InlineCss(DeclElement(decl)), n), rval);
    }
  }
  return false;
}
static bool DeclPriority(JSContext* cx, JS::HandleObject decl, JS::HandleString name, JS::MutableHandleValue rval) {
  switch (DeclKindOf(decl)) {
    case DK_RULE: {
      JS::RootedValueArray<1> argv(cx);
      argv[0].setString(name);
      return CallRuleBackend(cx, decl, "priority", argv, rval);
    }
    case DK_COMPUTED:
      rval.set(JS_GetEmptyStringValue(cx));
      return true;
    case DK_INLINE: {
      std::string n;
      if (!UTF8Of(cx, name, n)) return false;
      return OptionalStringValue(cx, StyleOp(STYLE_PRIORITY, InlineCss(DeclElement(decl)), n), rval);
    }
  }
  return false;
}
static bool DeclRemove(JSContext* cx, JS::HandleObject decl, JS::HandleString name, JS::MutableHandleValue rval) {
  switch (DeclKindOf(decl)) {
    case DK_RULE: {
      JS::RootedValueArray<1> argv(cx);
      argv[0].setString(name);
      return CallRuleBackend(cx, decl, "remove", argv, rval);
    }
    case DK_COMPUTED: {
      std::string n;
      if (!UTF8Of(cx, name, n)) return false;
      return NoModification(cx, "Can't remove property '" + n + "' from computed style");
    }
    case DK_INLINE: {
      std::string n;
      if (!UTF8Of(cx, name, n)) return false;
      uint32_t el = DeclElement(decl);
      std::string css = InlineCss(el);
      std::optional<std::string> old = StyleOp(STYLE_GET, css, n);
      WriteInlineCss(cx, el, StyleOp(STYLE_REMOVE, css, n));
      return OptionalStringValue(cx, old, rval);
    }
  }
  return false;
}
// nsDOMCSSDeclaration::SetProperty: an empty value removes; a priority other than "" or "important"
// (ASCII case-insensitively) is ignored
static bool DeclSet(JSContext* cx, JS::HandleObject decl, JS::HandleString name, JS::HandleString value,
                    JS::HandleString priority) {
  switch (DeclKindOf(decl)) {
    case DK_RULE: {
      JS::RootedValueArray<3> argv(cx);
      argv[0].setString(name);
      argv[1].setString(value);
      argv[2].setString(priority);
      JS::RootedValue ignored(cx);
      return CallRuleBackend(cx, decl, "set", argv, &ignored);
    }
    case DK_COMPUTED: {
      std::string n;
      if (!UTF8Of(cx, name, n)) return false;
      return NoModification(cx, "Can't set value for property '" + n + "' in computed style");
    }
    case DK_INLINE: {
      std::string n, v, p;
      if (!UTF8Of(cx, name, n) || !UTF8Of(cx, value, v) || !UTF8Of(cx, priority, p)) return false;
      uint32_t el = DeclElement(decl);
      if (v.empty()) {
        std::string css = InlineCss(el);
        WriteInlineCss(cx, el, StyleOp(STYLE_REMOVE, css, n));
        return true;
      }
      std::string lower = p;
      for (char& c : lower) c = char(tolower(static_cast<unsigned char>(c)));
      if (!p.empty() && lower != "important") return true;
      WriteInlineCss(cx, el, StyleOp(STYLE_SET, InlineCss(el), n, v, !p.empty()));
      return true;
    }
  }
  return false;
}
static bool DeclText(JSContext* cx, JS::HandleObject decl, JS::MutableHandleValue rval) {
  switch (DeclKindOf(decl)) {
    case DK_RULE:
      return CallRuleBackend(cx, decl, "text", JS::HandleValueArray::empty(), rval);
    case DK_COMPUTED:
      rval.set(JS_GetEmptyStringValue(cx));
      return true;
    case DK_INLINE:
      return OptionalStringValue(cx, StyleOp(STYLE_TEXT, InlineCss(DeclElement(decl)), std::string()), rval);
  }
  return false;
}
static bool DeclSetText(JSContext* cx, JS::HandleObject decl, JS::HandleString text) {
  switch (DeclKindOf(decl)) {
    case DK_RULE: {
      JS::RootedValueArray<1> argv(cx);
      argv[0].setString(text);
      JS::RootedValue ignored(cx);
      return CallRuleBackend(cx, decl, "setText", argv, &ignored);
    }
    case DK_COMPUTED:
      return NoModification(cx, "Can't set cssText on computed style");
    case DK_INLINE: {
      std::string t;
      if (!UTF8Of(cx, text, t)) return false;
      std::optional<std::string> css = StyleOp(STYLE_TEXT, t, std::string());
      WriteInlineCss(cx, DeclElement(decl), css ? css : std::optional<std::string>(std::string()));
      return true;
    }
  }
  return false;
}
static bool DeclLength(JSContext* cx, JS::HandleObject decl, uint32_t* n) {
  *n = 0;
  std::string s;
  switch (DeclKindOf(decl)) {
    case DK_RULE: {
      JS::RootedValue v(cx);
      if (!CallRuleBackend(cx, decl, "length", JS::HandleValueArray::empty(), &v)) return false;
      double d;
      if (!JS::ToNumber(cx, v, &d)) return false;
      *n = d > 0 && d < 4294967295.0 ? uint32_t(d) : 0;
      return true;
    }
    case DK_COMPUTED: {
      std::string pseudo;
      JS::RootedValue p(cx, js::GetProxyReservedSlot(decl, DS_PSEUDO));
      if (!ArgUTF8(cx, p, pseudo)) return false;
      s = ComputedOp(COMPUTED_LENGTH, DeclElement(decl), pseudo, std::string());
      break;
    }
    case DK_INLINE:
      s = StyleOp(STYLE_LENGTH, InlineCss(DeclElement(decl)), std::string()).value_or("0");
      break;
  }
  *n = uint32_t(strtoul(s.c_str(), nullptr, 10));
  return true;
}
static bool DeclItem(JSContext* cx, JS::HandleObject decl, uint32_t i, JS::MutableHandleValue rval) {
  std::string index = std::to_string(i);
  switch (DeclKindOf(decl)) {
    case DK_RULE: {
      JS::RootedValueArray<1> argv(cx);
      argv[0].setNumber(i);
      return CallRuleBackend(cx, decl, "item", argv, rval);
    }
    case DK_COMPUTED: {
      std::string v = ComputedOp(COMPUTED_ITEM, 0, std::string(), index);
      return NewString(cx, v.data(), v.size(), rval);
    }
    case DK_INLINE:
      return OptionalStringValue(cx, StyleOp(STYLE_ITEM, InlineCss(DeclElement(decl)), std::string(), index), rval);
  }
  return false;
}

// ---- the proxy: the indexed getter, `obj[i]` is item(i) while i < length, read-only ----

// The page put state on an element's style: keep it, as an expando keeps a reflector.
static void PreserveDeclaration(JSObject* decl) {
  if (DeclKindOf(decl) != DK_INLINE || !tJs) return;
  auto it = tJs->lists.find(ListCacheKey(DeclElement(decl), "style"));
  if (it != tJs->lists.end() && it->second.list.unbarrieredGet() == decl) it->second.preserved = true;
}

class DeclarationHandler : public js::ForwardingProxyHandler {
 public:
  static const char family;
  constexpr DeclarationHandler() : js::ForwardingProxyHandler(&family) {}

  // The supported index `index`'s value, else undefined.
  static bool Indexed(JSContext* cx, JS::HandleObject proxy, uint32_t index, JS::MutableHandleValue v) {
    v.setUndefined();
    if (DeclKindOf(proxy) == DK_COMPUTED) {
      // nsComputedDOMStyle::IndexedGetter gives a property's name whatever the length, which is 0
      // without a style
      if (!DeclItem(cx, proxy, index, v)) return false;
      if (v.isString() && JS_GetStringLength(v.toString()) == 0) v.setUndefined();
      return true;
    }
    uint32_t n;
    if (!DeclLength(cx, proxy, &n)) return false;
    return index >= n || DeclItem(cx, proxy, index, v);
  }
  bool getOwnPropertyDescriptor(JSContext* cx, JS::HandleObject proxy, JS::HandleId id,
                                JS::MutableHandle<mozilla::Maybe<JS::PropertyDescriptor>> desc) const override {
    uint32_t index;
    if (LegacyIndexOf(id, &index)) {
      JS::RootedValue v(cx);
      if (!Indexed(cx, proxy, index, &v)) return false;
      if (v.isUndefined()) desc.set(mozilla::Nothing());
      else desc.set(mozilla::Some(JS::PropertyDescriptor::Data(v, JSPROP_ENUMERATE | JSPROP_READONLY)));
      return true;
    }
    return js::ForwardingProxyHandler::getOwnPropertyDescriptor(cx, proxy, id, desc);
  }
  bool defineProperty(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::Handle<JS::PropertyDescriptor> desc,
                      JS::ObjectOpResult& result) const override {
    uint32_t index;
    if (LegacyIndexOf(id, &index)) return result.failNoIndexedSetter();
    PreserveDeclaration(proxy);
    return js::ForwardingProxyHandler::defineProperty(cx, proxy, id, desc, result);
  }
  // the indices, then the expandos
  bool ownPropertyKeys(JSContext* cx, JS::HandleObject proxy, JS::MutableHandleIdVector props) const override {
    uint32_t n;
    if (!DeclLength(cx, proxy, &n)) return false;
    for (uint32_t i = 0; i < n; i++) {
      if (!props.append(JS::PropertyKey::Int(int32_t(i)))) return false;
    }
    JS::RootedObject target(cx, js::GetProxyTargetObject(proxy));
    return js::GetPropertyKeys(cx, target, JSITER_OWNONLY | JSITER_HIDDEN | JSITER_SYMBOLS, props);
  }
  bool delete_(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::ObjectOpResult& result) const override {
    uint32_t index;
    if (LegacyIndexOf(id, &index)) {
      JS::RootedValue v(cx);
      if (!Indexed(cx, proxy, index, &v)) return false;
      return v.isUndefined() ? result.succeed() : result.failCantDelete();
    }
    return js::ForwardingProxyHandler::delete_(cx, proxy, id, result);
  }
  bool hasOwn(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, bool* bp) const override {
    JS::Rooted<mozilla::Maybe<JS::PropertyDescriptor>> desc(cx);
    if (!getOwnPropertyDescriptor(cx, proxy, id, &desc)) return false;
    *bp = desc.isSome();
    return true;
  }
  bool has(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, bool* bp) const override {
    uint32_t index;
    if (LegacyIndexOf(id, &index)) return hasOwn(cx, proxy, id, bp);
    return js::ForwardingProxyHandler::has(cx, proxy, id, bp);
  }
  bool get(JSContext* cx, JS::HandleObject proxy, JS::HandleValue receiver, JS::HandleId id,
           JS::MutableHandleValue vp) const override {
    uint32_t index;
    if (LegacyIndexOf(id, &index)) return Indexed(cx, proxy, index, vp);
    return js::ForwardingProxyHandler::get(cx, proxy, receiver, id, vp);
  }
  bool set(JSContext* cx, JS::HandleObject proxy, JS::HandleId id, JS::HandleValue v, JS::HandleValue receiver,
           JS::ObjectOpResult& result) const override {
    uint32_t index;
    if (LegacyIndexOf(id, &index)) return result.failReadOnly();
    return js::ForwardingProxyHandler::set(cx, proxy, id, v, receiver, result);
  }
  bool setPrototype(JSContext* cx, JS::HandleObject proxy, JS::HandleObject proto, JS::ObjectOpResult& result) const override {
    PreserveDeclaration(proxy);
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
const char DeclarationHandler::family = 0;
static const DeclarationHandler kDeclarationHandler;

// A new declaration of kind `kind` over `owner` (and `pseudo`), made in `global`'s realm.
static JSObject* NewDeclaration(JSContext* cx, JS::HandleObject global, DeclKind kind, JS::HandleValue owner,
                                JS::HandleValue pseudo) {
  JSAutoRealm ar(cx, global);
  JS::RootedObject proto(cx), ctor(cx);
  if (!EnsureInterface(cx, global, IFACE_CSS_STYLE_PROPERTIES, &proto, &ctor)) return nullptr;
  JS::RootedObject target(cx, JS_NewObjectWithGivenProto(cx, nullptr, proto));
  if (!target) return nullptr;
  js::ProxyOptions options;
  options.setClass(&kDeclarationClass).setLazyProto(true);
  JS::RootedValue targetValue(cx, JS::ObjectValue(*target)), o(cx, owner), p(cx, pseudo);
  if (!JS_WrapValue(cx, &o) || !JS_WrapValue(cx, &p)) return nullptr;
  JS::RootedObject decl(cx, js::NewProxyObject(cx, &kDeclarationHandler, targetValue, nullptr, options));
  if (!decl) return nullptr;
  js::SetProxyReservedSlot(decl, DS_KIND, JS::Int32Value(kind));
  js::SetProxyReservedSlot(decl, DS_OWNER, o);
  js::SetProxyReservedSlot(decl, DS_PSEUDO, p);
  return decl;
}

// ---- CSSStyleDeclaration's members ----

static bool Declaration_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kDeclarationClass;
  return true;
}
// The receiver, which the trampoline has checked already.
static JSObject* ThisDeclaration(const JS::CallArgs& args) { return DeclarationObject(args.thisv()); }
// A [LegacyNullToEmptyString] DOMString argument (CSSOM's UTF8String values): null is ""
static JSString* NullToEmptyString(JSContext* cx, JS::HandleValue v) {
  return v.isNull() ? JS_GetEmptyString(cx) : JS::ToString(cx, v);
}

static bool Declaration_cssText(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject decl(cx, ThisDeclaration(args));
  return DeclText(cx, decl, args.rval());
}
static bool Declaration_set_cssText(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject decl(cx, ThisDeclaration(args));
  JS::RootedString text(cx, JS::ToString(cx, args.get(0)));
  args.rval().setUndefined();
  return text && DeclSetText(cx, decl, text);
}
static bool Declaration_length(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject decl(cx, ThisDeclaration(args));
  uint32_t n;
  if (!DeclLength(cx, decl, &n)) return false;
  args.rval().setNumber(n);
  return true;
}
static bool Declaration_item(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject decl(cx, ThisDeclaration(args));
  uint32_t i;
  if (!JS::ToUint32(cx, args.get(0), &i)) return false;
  return DeclItem(cx, decl, i, args.rval());
}
static bool Declaration_getPropertyValue(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject decl(cx, ThisDeclaration(args));
  JS::RootedString name(cx, JS::ToString(cx, args.get(0)));
  return name && DeclGet(cx, decl, name, args.rval());
}
static bool Declaration_getPropertyPriority(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject decl(cx, ThisDeclaration(args));
  JS::RootedString name(cx, JS::ToString(cx, args.get(0)));
  return name && DeclPriority(cx, decl, name, args.rval());
}
static bool Declaration_setProperty(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject decl(cx, ThisDeclaration(args));
  JS::RootedString name(cx, JS::ToString(cx, args.get(0)));
  if (!name) return false;
  JS::RootedString value(cx, NullToEmptyString(cx, args.get(1)));
  if (!value) return false;
  JS::RootedString priority(cx, args.get(2).isUndefined() ? JS_GetEmptyString(cx) : NullToEmptyString(cx, args.get(2)));
  if (!priority) return false;
  args.rval().setUndefined();
  return DeclSet(cx, decl, name, value, priority);
}
static bool Declaration_removeProperty(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject decl(cx, ThisDeclaration(args));
  JS::RootedString name(cx, JS::ToString(cx, args.get(0)));
  return name && DeclRemove(cx, decl, name, args.rval());
}
static bool Declaration_parentRule(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject decl(cx, ThisDeclaration(args));
  args.rval().setNull();
  if (DeclKindOf(decl) != DK_RULE) return true;
  JS::RootedValue owner(cx, js::GetProxyReservedSlot(decl, DS_OWNER));
  JS::RootedObject backend(cx, &owner.toObject());
  if (!JS_GetProperty(cx, backend, "parentRule", args.rval())) return false;
  if (!JS::ToBoolean(args.rval())) args.rval().setNull();
  return JS_WrapValue(cx, args.rval());
}

// The prototype's members in prelude.js's order (the key-order fixture)
static bool DefineDeclarationMembers(JSContext* cx, JS::HandleObject proto, int i) {
  int slot = kNativeSlotBase + i;
  struct Member { const char* name; JSNative fn; JSNative setter; unsigned nargs; bool attribute; };
  static const Member kMembers[] = {
      {"cssText", Declaration_cssText, Declaration_set_cssText, 0, true},
      {"length", Declaration_length, nullptr, 0, true},
      {"item", Declaration_item, nullptr, 1, false},
      {"getPropertyValue", Declaration_getPropertyValue, nullptr, 1, false},
      {"getPropertyPriority", Declaration_getPropertyPriority, nullptr, 1, false},
      {"setProperty", Declaration_setProperty, nullptr, 2, false},
      {"removeProperty", Declaration_removeProperty, nullptr, 1, false},
      {"parentRule", Declaration_parentRule, nullptr, 0, true},
  };
  for (const Member& m : kMembers) {
    if (!m.attribute) {
      JS::RootedObject f(cx, NewTrampoline(cx, m.fn, m.nargs, m.name, slot, m.nargs));
      if (!f || !JS_DefineProperty(cx, proto, m.name, f, JSPROP_ENUMERATE)) return false;
      continue;
    }
    std::string label = std::string("get ") + m.name;
    JS::RootedObject getter(cx, NewTrampoline(cx, m.fn, 0, label.c_str(), slot, 0)), setter(cx);
    if (!getter) return false;
    if (m.setter) {
      label[0] = 's';
      if (!(setter = NewTrampoline(cx, m.setter, 1, label.c_str(), slot, 0))) return false;
    }
    if (!JS_DefineProperty(cx, proto, m.name, getter, setter, JSPROP_ENUMERATE)) return false;
  }
  return true;
}

// ---- CSSStyleProperties' property accessors ----
//
// One getter and one setter per entry of kCssProperties, as Gecko's generated binding has: native
// functions whose reserved slot holds the entry's index. The getter is getPropertyValue of the CSS
// name, the setter setProperty with no priority ([LegacyNullToEmptyString]), neither through the
// JS-visible methods. They are made with the prototype, when a window first uses the interface.

enum { CSS_ACCESSOR_INDEX };
static bool CssAccessorCheck(JSContext* cx, const JS::CallArgs& args, bool setter, JS::MutableHandleObject decl, int* index) {
  *index = js::GetFunctionNativeReserved(&args.callee(), CSS_ACCESSOR_INDEX).toInt32();
  decl.set(DeclarationObject(args.thisv()));
  if (decl) return true;
  JSAutoRealm ar(cx, &args.callee());
  return ThrowTypeError(cx, "'%s %s' called on an object that does not implement interface CSSStyleProperties.",
                        setter ? "set" : "get", kCssProperties[*index].attr);
}
static bool CssProperty_get(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject decl(cx);
  int index;
  if (!CssAccessorCheck(cx, args, false, &decl, &index)) return false;
  JS::RootedString name(cx, JS_NewStringCopyZ(cx, kCssProperties[index].css));
  return name && DeclGet(cx, decl, name, args.rval());
}
static bool CssProperty_set(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject decl(cx);
  int index;
  if (!CssAccessorCheck(cx, args, true, &decl, &index)) return false;
  JS::RootedString name(cx, JS_NewStringCopyZ(cx, kCssProperties[index].css));
  JS::RootedString value(cx, name ? NullToEmptyString(cx, args.get(0)) : nullptr);
  if (!value) return false;
  JS::RootedString priority(cx, JS_GetEmptyString(cx));
  args.rval().setUndefined();
  return DeclSet(cx, decl, name, value, priority);
}
static bool DefineCssPropertyAccessors(JSContext* cx, JS::HandleObject proto, int i) {
  std::string label;
  for (int k = 0; k < kCssPropertyCount; k++) {
    label = std::string("get ") + kCssProperties[k].attr;
    // (each rooted before the next allocation, which may move it)
    JSFunction* g = js::NewFunctionWithReserved(cx, CssProperty_get, 0, 0, label.c_str());
    if (!g) return false;
    JS::RootedObject getter(cx, JS_GetFunctionObject(g));
    label[0] = 's';
    JSFunction* s = js::NewFunctionWithReserved(cx, CssProperty_set, 1, 0, label.c_str());
    if (!s) return false;
    JS::RootedObject setter(cx, JS_GetFunctionObject(s));
    js::SetFunctionNativeReserved(getter, CSS_ACCESSOR_INDEX, JS::Int32Value(k));
    js::SetFunctionNativeReserved(setter, CSS_ACCESSOR_INDEX, JS::Int32Value(k));
    if (!JS_DefineProperty(cx, proto, kCssProperties[k].attr, getter, setter, JSPROP_ENUMERATE)) return false;
  }
  return true;
}

// ---- element.style, getComputedStyle, and the CSSOM piece's declarations ----

// ElementCSSInlineStyle: [SameObject, PutForwards=cssText] style, one object per element, made in
// its window; HTML and SVG elements include it
static bool InlineDeclarationFor(JSContext* cx, uint32_t el, JS::MutableHandleValue rval) {
  if (JSObject* decl = CachedList(el, "style")) {
    rval.setObject(*decl);
    return JS_WrapValue(cx, rval);
  }
  JS::RootedValue root(cx);
  if (!Wrap(cx, el, &root)) return false;
  JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(js::CheckedUnwrapStatic(&root.toObject())));
  JS::RootedObject decl(cx, NewDeclaration(cx, global, DK_INLINE, root, JS::UndefinedHandleValue));
  if (!decl) return false;
  MrtJs::ListEntry& e = tJs->lists[ListCacheKey(el, "style")];
  e.list = decl;
  e.preserved = false;
  rval.setObject(*decl);
  return JS_WrapValue(cx, rval);
}
static bool Element_style(JSContext* cx, unsigned argc, JS::Value* vp) {
  THIS_NODE;
  return InlineDeclarationFor(cx, self, args.rval());
}
// [PutForwards=cssText] (Web IDL #dfn-attribute-setter): Q = Get(this, "style"), which a page may
// have overridden, must be an object; then Set(Q, "cssText", V, false), so a false [[Set]] does not throw
static bool Element_set_style(JSContext* cx, unsigned argc, JS::Value* vp) {
  THIS_NODE;
  (void)self;
  JS::RootedObject thisObj(cx, &args.thisv().toObject());
  JS::RootedValue style(cx);
  if (!JS_GetProperty(cx, thisObj, "style", &style)) return false;
  if (!style.isObject()) return ThrowTypeError(cx, "Value being assigned to style is not an object.");
  JS::RootedObject obj(cx, &style.toObject());
  JS::ObjectOpResult ignored;
  JSString* key = JS_AtomizeAndPinString(cx, "cssText");
  if (!key) return false;
  JS::RootedId id(cx, JS::PropertyKey::NonIntAtom(key));
  args.rval().setUndefined();
  return JS_ForwardSetPropertyTo(cx, obj, id, args.get(0), style, ignored);
}

// Window.getComputedStyle(elt, pseudoElt): a new declaration of the element's current values, made
// in this window. The pseudo-element is kept as given and parsed on the Rust side.
static bool Window_getComputedStyle(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  if (args.length() < 1) return ThrowTypeError(cx, "Window.getComputedStyle: At least 1 argument required, but only 0 passed");
  uint32_t el = NodeOf(args[0]);
  if (!el || mrt_dom_kind(tJs->host, el) != KIND_ELEMENT) {
    return ThrowTypeError(cx, "Window.getComputedStyle: Argument 1 does not implement interface Element.");
  }
  JS::RootedValue pseudo(cx, JS_GetEmptyStringValue(cx));
  if (!args.get(1).isNullOrUndefined()) {
    JSString* s = JS::ToString(cx, args[1]);
    if (!s) return false;
    pseudo.setString(s);
  }
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedValue owner(cx, args[0]);
  JS::RootedObject decl(cx, NewDeclaration(cx, global, DK_COMPUTED, owner, pseudo));
  if (!decl) return false;
  args.rval().setObject(*decl);
  return true;
}

// __mrt.makeDeclaration(backend): a CSS rule's declaration over the CSSOM piece's backend object,
// made in the current window (bridge.js's ruleDeclaration)
static bool Global_mrtMakeDeclaration(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!args.get(0).isObject()) return ThrowTypeError(cx, "makeDeclaration: (backend)");
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedObject decl(cx, NewDeclaration(cx, global, DK_RULE, args[0], JS::UndefinedHandleValue));
  if (!decl) return false;
  args.rval().setObject(*decl);
  return true;
}
