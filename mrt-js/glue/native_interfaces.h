// The native interface registry (A27 native bindings, NATIVE-DOM-BINDINGS.md "The registry"), and
// its first interfaces, DOMException and QuotaExceededError (task 8cf71). Included once, by
// mrt_js.cpp, after the interface helpers it uses (DefineFunctionsChecked, DefinePropertiesChecked,
// the exception helpers); not a header of its own.
//
// Firefox's bindings make an interface object, its prototype and one function per member when a
// window first uses the interface, and nothing per window before that. The registry does the same
// for the interfaces that are not reached by a fixed global slot: a static table describes each one,
// and each realm keeps what it has made in a RealmBindings record.

// ---- the table ----

// A constant of an interface, on both the interface object and its prototype.
struct NativeConst {
  const char* name;
  int32_t value;
};

// What the prototype object inherits from when the interface has no registry parent:
// Object.prototype, the realm's Error.prototype (DOMException, Web IDL #es-DOMException-specialness),
// or EventTarget's prototype in the global's SLOT_EVENT_TARGET (AbortSignal: EventTarget is still a
// slot interface, whose interface object bridge.js replaces).
enum class ProtoParent : uint8_t { Object, Error, EventTarget, Node };  // (Node: Node's slot prototype, for Attr)

// How an entry's prototype orders its own keys (the key-order fixture pins each interface's):
// by default the constructor, attributes, operations, constants, @@toStringTag (Web IDL's order);
// NI_MEMBERS_FIRST: the operations, attributes, constants, then the constructor and @@toStringTag,
// the order the JS glue gave the interfaces it wrote that way (AbortSignal, AbortController).
// NI_NO_INTERFACE_OBJECT: [LegacyNoInterfaceObject], the prototype has no constructor (DeviceAcceleration).
// (Every prototype has @@toStringTag and every interface object length, then name, as Firefox's: the
// exceptions the key-order fixture pinned for the JS glue's classes went in task c395e.)
// NI_CALLBACK_INTERFACE: a callback interface with constants (NodeFilter): its interface object is a
// function that is not a constructor and has no prototype; `ctor` is what calling it does, `consts`
// its constants, read as unsigned (Web IDL's legacy callback interface object).
enum NativeInterfaceFlags : uint8_t { NI_MEMBERS_FIRST = 1, NI_NO_INTERFACE_OBJECT = 2, NI_CALLBACK_INTERFACE = 16 };

// Where an interface is exposed (Web IDL [Exposed]). EXPOSED_BY_SCRIPT: named only where the JS glue
// names it (__mrtNativeInterface), never by the resolve hook (the event interfaces, whose names the
// glue puts on window and worker globals in its own order and conditions).
enum NativeExposure : uint8_t { EXPOSED_WINDOW = 1, EXPOSED_WORKER = 2, EXPOSED_BY_SCRIPT = 4 };

struct NativeInterface {
  const char* name;      // the global's property name and the interface's name in messages
  int16_t parent;        // index of the inherited interface in kNativeInterfaces, -1 for none
  ProtoParent protoParent;  // (for a root interface)
  uint8_t exposure;
  const JSPropertySpec* props;
  const JSFunctionSpec* fns;
  const NativeConst* consts;  // ends with a null name
  JSNative ctor;              // Illegal_constructor when there is none
  uint16_t ctorLength;
  // Whether `obj` (unwrapped, not a WindowProxy) implements the interface: the members' receiver
  // check (Web IDL #implements), by native state, never by [[Prototype]].
  bool (*implements)(JSContext* cx, JS::HandleObject obj, bool* yes);
  const JSFunctionSpec* staticFns;  // static operations, on the interface object after its constants
  uint8_t flags;                    // NativeInterfaceFlags
  // When set, makes the prototype's members after its constructor, in their own order; `consts` are
  // then the interface object's only (the event interfaces, native_events.h).
  bool (*defineMembers)(JSContext* cx, JS::HandleObject proto, int i);
};

// The trampoline's slot field for registry interface i (MemberTrampoline): above every global slot.
static const int kNativeSlotBase = 0x1000;
static_assert(SLOT_COUNT < kNativeSlotBase, "global slots and registry indexes overlap");

// ---- DOMException and QuotaExceededError (Web IDL #idl-DOMException, #quotaexceedederror) ----
//
// An instance is made by the realm's Error constructor with the interface object as NewTarget, as
// #es-DOMException-specialness asks: it has [[ErrorData]] (Error.isError, the engine's
// Error.prototype.stack accessor) and no own properties (SpiderMonkey's own fileName, lineNumber and
// columnNumber are deleted). Its name, message, legacy code and, for a QuotaExceededError, quota and
// requested are kept in a state object of kExceptionStateClass, found through one WeakMap per
// context (MrtJs::exceptionStates): every window of the page shares it, so a frame's getters accept
// the page's exceptions as a platform object of another realm.

enum { EXC_NAME, EXC_MESSAGE, EXC_CODE, EXC_QUOTA, EXC_REQUESTED, EXC_SLOTS };
static const JSClass kExceptionStateClass = {"DOMExceptionState", JSCLASS_HAS_RESERVED_SLOTS(EXC_SLOTS)};

// The error names table's legacy codes (#dfn-error-names-table), and that of a name of Gecko's own (domerr.msg).
static const NativeConst kDOMExceptionNameCodes[] = {
    {"IndexSizeError", 1}, {"HierarchyRequestError", 3}, {"WrongDocumentError", 4}, {"InvalidCharacterError", 5},
    {"NoModificationAllowedError", 7}, {"NotFoundError", 8}, {"NotSupportedError", 9}, {"InUseAttributeError", 10},
    {"InvalidStateError", 11}, {"SyntaxError", 12}, {"InvalidModificationError", 13}, {"NamespaceError", 14},
    {"InvalidAccessError", 15}, {"TypeMismatchError", 17}, {"SecurityError", 18}, {"NetworkError", 19},
    {"AbortError", 20}, {"URLMismatchError", 21}, {"QuotaExceededError", 22}, {"TimeoutError", 23},
    {"InvalidNodeTypeError", 24}, {"DataCloneError", 25}, {"NS_ERROR_DOM_BAD_URI", 1012}, {nullptr, 0}};
static const NativeConst kDOMExceptionConsts[] = {
    {"INDEX_SIZE_ERR", 1}, {"DOMSTRING_SIZE_ERR", 2}, {"HIERARCHY_REQUEST_ERR", 3}, {"WRONG_DOCUMENT_ERR", 4},
    {"INVALID_CHARACTER_ERR", 5}, {"NO_DATA_ALLOWED_ERR", 6}, {"NO_MODIFICATION_ALLOWED_ERR", 7},
    {"NOT_FOUND_ERR", 8}, {"NOT_SUPPORTED_ERR", 9}, {"INUSE_ATTRIBUTE_ERR", 10}, {"INVALID_STATE_ERR", 11},
    {"SYNTAX_ERR", 12}, {"INVALID_MODIFICATION_ERR", 13}, {"NAMESPACE_ERR", 14}, {"INVALID_ACCESS_ERR", 15},
    {"VALIDATION_ERR", 16}, {"TYPE_MISMATCH_ERR", 17}, {"SECURITY_ERR", 18}, {"NETWORK_ERR", 19},
    {"ABORT_ERR", 20}, {"URL_MISMATCH_ERR", 21}, {"QUOTA_EXCEEDED_ERR", 22}, {"TIMEOUT_ERR", 23},
    {"INVALID_NODE_TYPE_ERR", 24}, {"DATA_CLONE_ERR", 25}, {nullptr, 0}};

// The event interfaces (native_events.h): name, parent's registry index (-1 for Event), the interface
// object's constants, and whether it has a constructor.
#define MRT_EVENT_INTERFACES(X)                                      \
  X(Event, -1, kEventConsts, true)                                   \
  X(CustomEvent, IFACE_Event, nullptr, true)                         \
  X(UIEvent, IFACE_Event, kUIEventConsts, true)                      \
  X(MouseEvent, IFACE_UIEvent, kMouseEventConsts, true)              \
  X(PointerEvent, IFACE_MouseEvent, nullptr, true)                   \
  X(KeyboardEvent, IFACE_UIEvent, nullptr, true)                     \
  X(FocusEvent, IFACE_UIEvent, nullptr, true)                        \
  X(CompositionEvent, IFACE_UIEvent, nullptr, true)                  \
  X(MessageEvent, IFACE_Event, nullptr, true)                        \
  X(CloseEvent, IFACE_Event, nullptr, true)                          \
  X(ErrorEvent, IFACE_Event, nullptr, true)                          \
  X(PopStateEvent, IFACE_Event, nullptr, true)                       \
  X(StorageEvent, IFACE_Event, nullptr, true)                        \
  X(ProgressEvent, IFACE_Event, nullptr, true)                       \
  X(PageTransitionEvent, IFACE_Event, nullptr, true)                 \
  X(HashChangeEvent, IFACE_Event, nullptr, true)                     \
  X(AnimationEvent, IFACE_Event, nullptr, true)                      \
  X(TransitionEvent, IFACE_Event, nullptr, true)                     \
  X(WheelEvent, IFACE_MouseEvent, nullptr, true)                     \
  X(DragEvent, IFACE_MouseEvent, nullptr, true)                      \
  X(TouchEvent, IFACE_UIEvent, nullptr, true)                        \
  X(InputEvent, IFACE_UIEvent, nullptr, true)                        \
  X(SubmitEvent, IFACE_Event, nullptr, true)                         \
  X(FormDataEvent, IFACE_Event, nullptr, true)                       \
  X(PromiseRejectionEvent, IFACE_Event, nullptr, true)               \
  X(TrackEvent, IFACE_Event, nullptr, true)                          \
  X(AnimationPlaybackEvent, IFACE_Event, nullptr, true)              \
  X(ToggleEvent, IFACE_Event, nullptr, true)                         \
  X(SecurityPolicyViolationEvent, IFACE_Event, nullptr, true)        \
  X(TextEvent, IFACE_UIEvent, nullptr, false)                        \
  X(BeforeUnloadEvent, IFACE_Event, nullptr, false)                  \
  X(DeviceOrientationEvent, IFACE_Event, nullptr, true)              \
  X(DeviceMotionEvent, IFACE_Event, nullptr, true)                   \
  X(CommandEvent, IFACE_Event, nullptr, true)                        \
  X(ClipboardEvent, IFACE_Event, nullptr, true)                      \
  X(PageRevealEvent, IFACE_Event, nullptr, true)                     \
  X(PageSwapEvent, IFACE_Event, nullptr, true)                       \
  X(MediaQueryListEvent, IFACE_Event, nullptr, true)                 \
  X(NavigateEvent, IFACE_Event, nullptr, true)                       \
  X(NavigationCurrentEntryChangeEvent, IFACE_Event, nullptr, true)

enum {
  IFACE_DOM_EXCEPTION,
  IFACE_QUOTA_EXCEEDED_ERROR,
  IFACE_ABORT_SIGNAL,
  IFACE_ABORT_CONTROLLER,
#define MRT_EVENT_INDEX(name, parent, consts, constructible) IFACE_##name,
  MRT_EVENT_INTERFACES(MRT_EVENT_INDEX)
#undef MRT_EVENT_INDEX
  IFACE_DEVICE_ACCELERATION,
  IFACE_DEVICE_ROTATION_RATE,
  IFACE_DOM_IMPLEMENTATION,
  IFACE_XML_SERIALIZER,
  IFACE_DOM_PARSER,
  IFACE_NODE_LIST,
  IFACE_HTML_COLLECTION,
  IFACE_HTML_FORM_CONTROLS_COLLECTION,
  IFACE_RADIO_NODE_LIST,
  IFACE_HTML_OPTIONS_COLLECTION,
  IFACE_DOM_STRING_MAP,
  IFACE_HTML_ALL_COLLECTION,
  IFACE_DOM_TOKEN_LIST,
  IFACE_ATTR,
  IFACE_NAMED_NODE_MAP,
  IFACE_CSS_STYLE_DECLARATION,
  IFACE_CSS_STYLE_PROPERTIES,
  IFACE_VALIDITY_STATE,
  IFACE_ABSTRACT_RANGE,
  IFACE_STATIC_RANGE,
  IFACE_RANGE,
  IFACE_NODE_FILTER,
  IFACE_TREE_WALKER,
  IFACE_NODE_ITERATOR,
  IFACE_XPATH_RESULT,
  IFACE_XPATH_EXPRESSION,
  IFACE_XPATH_EVALUATOR,
  IFACE_XSLT_PROCESSOR,
  IFACE_SELECTION,
};
// (native_xpath.h, which mrt_js.cpp includes after the XPath engine's glue)
static bool XPathResult_implements(JSContext* cx, JS::HandleObject obj, bool* yes);
static bool XPathExpression_implements(JSContext* cx, JS::HandleObject obj, bool* yes);
static bool XPathEvaluator_implements(JSContext* cx, JS::HandleObject obj, bool* yes);
static bool XPathEvaluator_constructor(JSContext* cx, unsigned argc, JS::Value* vp);
static bool DefineXPathResultMembers(JSContext* cx, JS::HandleObject proto, int i);
static bool DefineXPathExpressionMembers(JSContext* cx, JS::HandleObject proto, int i);
static bool DefineXPathEvaluatorMembers(JSContext* cx, JS::HandleObject proto, int i);
// (native_xslt.h, likewise)
static bool XSLTProcessor_implements(JSContext* cx, JS::HandleObject obj, bool* yes);
static bool XSLTProcessor_constructor(JSContext* cx, unsigned argc, JS::Value* vp);
static bool DefineXSLTProcessorMembers(JSContext* cx, JS::HandleObject proto, int i);

// The WeakMap of the exceptions' states, made in the current realm on first use (the page's
// windows share one compartment, so the page's window and its frames all use it).
static JSObject* ExceptionStates(JSContext* cx) {
  MrtJs* js = tJs;
  if (!js->exceptionStates) {
    // (in the page's own realm, so that no frame's global is kept alive by it)
    JSAutoRealm ar(cx, *js->global);
    JSObject* map = JS::NewWeakMapObject(cx);
    if (!map) return nullptr;
    js->exceptionStates = std::make_unique<JS::PersistentRootedObject>(cx, map);
  }
  return *js->exceptionStates;
}

// The state object of exception `obj` (unwrapped), or null when it is not one.
static bool ExceptionStateOf(JSContext* cx, JS::HandleObject obj, JS::MutableHandleObject state) {
  state.set(nullptr);
  if (!tJs->exceptionStates) return true;
  JS::RootedObject map(cx, *tJs->exceptionStates);
  JS::RootedValue v(cx);
  {
    // (an exception of a frame of another origin, its own compartment, is a key through its wrapper)
    JSAutoRealm ar(cx, map);
    JS::RootedObject keyObj(cx, obj);
    if (!JS_WrapObject(cx, &keyObj)) return false;
    JS::RootedValue key(cx, JS::ObjectValue(*keyObj));
    if (!JS::GetWeakMapEntry(cx, map, key, &v)) return false;
  }
  // (the state is the exception's compartment's; the map holds it through a wrapper then)
  if (v.isObject()) state.set(js::UncheckedUnwrap(&v.toObject()));
  return true;
}

static bool DOMException_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  JS::RootedObject state(cx);
  if (!ExceptionStateOf(cx, obj, &state)) return false;
  *yes = state != nullptr;
  return true;
}
static bool QuotaExceededError_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  JS::RootedObject state(cx);
  if (!ExceptionStateOf(cx, obj, &state)) return false;
  *yes = state && !JS::GetReservedSlot(state, EXC_QUOTA).isUndefined();
  return true;
}

// A new exception of the interface whose interface object is `newTarget` (a DOMException's or a
// subclass's), in the current realm: an Error with no own properties, its state recorded. `quota`
// and `requested` are undefined except for a QuotaExceededError (a double or null each).
static bool NewException(JSContext* cx, JS::HandleObject newTarget, JS::HandleString name, JS::HandleString message,
                         JS::HandleValue quota, JS::HandleValue requested, JS::MutableHandleObject rval) {
  JS::RootedObject errorCtor(cx);
  if (!JS_GetClassObject(cx, JSProto_Error, &errorCtor)) return false;
  JS::RootedValue errorValue(cx, JS::ObjectValue(*errorCtor));
  if (!JS::Construct(cx, errorValue, newTarget, JS::HandleValueArray::empty(), rval)) return false;
  for (const char* key : {"fileName", "lineNumber", "columnNumber"}) {
    if (!JS_DeleteProperty(cx, rval, key)) return false;
  }
  int32_t code = 0;
  for (const NativeConst* c = kDOMExceptionNameCodes; c->name; c++) {
    bool same;
    if (!JS_StringEqualsAscii(cx, name, c->name, &same)) return false;
    if (same) {
      code = c->value;
      break;
    }
  }
  JS::RootedObject map(cx, ExceptionStates(cx));
  if (!map) return false;
  JS::RootedObject state(cx, JS_NewObjectWithGivenProto(cx, &kExceptionStateClass, nullptr));
  if (!state) return false;
  JS::SetReservedSlot(state, EXC_NAME, JS::StringValue(name));
  JS::SetReservedSlot(state, EXC_MESSAGE, JS::StringValue(message));
  JS::SetReservedSlot(state, EXC_CODE, JS::Int32Value(code));
  JS::SetReservedSlot(state, EXC_QUOTA, quota);
  JS::SetReservedSlot(state, EXC_REQUESTED, requested);
  // (one map for every compartment of the page: a frame of another origin's exception and state are
  // a key and a value through wrappers; task 52a65, such a frame could not make one before)
  JSAutoRealm ar(cx, map);
  JS::RootedObject keyObj(cx, rval);
  JS::RootedValue value(cx, JS::ObjectValue(*state));
  if (!JS_WrapObject(cx, &keyObj) || !JS_WrapValue(cx, &value)) return false;
  JS::RootedValue key(cx, JS::ObjectValue(*keyObj));
  return JS::SetWeakMapEntry(cx, map, key, value);
}

// Web IDL's DOMString conversion of an optional argument with a default: the default for undefined,
// otherwise ToString (a Symbol throws; lone surrogates are kept, the string is the engine's own).
static bool OptionalDOMString(JSContext* cx, JS::HandleValue v, const char* aDefault, JS::MutableHandleString rval) {
  rval.set(v.isUndefined() ? JS_NewStringCopyZ(cx, aDefault) : JS::ToString(cx, v));
  return rval != nullptr;
}

// new DOMException(message = "", name = "Error")
static bool DOMException_constructor(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  if (!args.isConstructing()) return ThrowTypeError(cx, "DOMException constructor: 'new' is required");
  JS::RootedString message(cx), name(cx);
  if (!OptionalDOMString(cx, args.get(0), "", &message) || !OptionalDOMString(cx, args.get(1), "Error", &name)) return false;
  JS::RootedObject newTarget(cx, &args.newTarget().toObject()), obj(cx);
  if (!NewException(cx, newTarget, name, message, JS::UndefinedHandleValue, JS::UndefinedHandleValue, &obj)) return false;
  args.rval().setObject(*obj);
  return true;
}

// A member of QuotaExceededErrorOptions (`double` quota, requested, both optional): null when
// absent, otherwise a finite, non-negative number.
static bool QuotaOption(JSContext* cx, JS::HandleObject options, const char* key, JS::MutableHandleValue rval) {
  rval.setNull();
  if (!options) return true;
  JS::RootedValue v(cx);
  if (!JS_GetProperty(cx, options, key, &v)) return false;
  if (v.isUndefined()) return true;
  double d;
  if (!JS::ToNumber(cx, v, &d)) return false;
  if (!std::isfinite(d)) {
    return ThrowTypeError(cx, "QuotaExceededError constructor: '%s' member of QuotaExceededErrorOptions is not a finite floating-point value.", key);
  }
  if (d < 0) {
    JS_ReportErrorNumberUTF8(cx, GetMrtErrorMessage, nullptr, MRT_MSG_RANGEERR,
                             (std::string("QuotaExceededError constructor: ") + key + " must not be negative").c_str());
    return false;
  }
  rval.setDouble(d);
  return true;
}

// new QuotaExceededError(message = "", options = {}), with Firefox 160's messages
static bool QuotaExceededError_constructor(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  if (!args.isConstructing()) return ThrowTypeError(cx, "QuotaExceededError constructor: 'new' is required");
  JS::RootedString message(cx);
  if (!OptionalDOMString(cx, args.get(0), "", &message)) return false;
  // a dictionary: undefined and null are an empty one; members in lexicographic order (#es-dictionary)
  JS::RootedObject options(cx);
  JS::HandleValue o = args.get(1);
  if (o.isObject()) options = &o.toObject();
  else if (!o.isNullOrUndefined()) return ThrowTypeError(cx, "QuotaExceededError constructor: Argument 2 can't be converted to a dictionary.");
  JS::RootedValue quota(cx), requested(cx);
  if (!QuotaOption(cx, options, "quota", &quota) || !QuotaOption(cx, options, "requested", &requested)) return false;
  if (quota.isDouble() && requested.isDouble() && requested.toDouble() < quota.toDouble()) {
    JS_ReportErrorNumberUTF8(cx, GetMrtErrorMessage, nullptr, MRT_MSG_RANGEERR,
                             "QuotaExceededError constructor: requested must not be less than quota");
    return false;
  }
  JS::RootedString name(cx, JS_NewStringCopyZ(cx, "QuotaExceededError"));
  JS::RootedObject newTarget(cx, &args.newTarget().toObject()), obj(cx);
  if (!name || !NewException(cx, newTarget, name, message, quota, requested, &obj)) return false;
  args.rval().setObject(*obj);
  return true;
}

// The state of the getter's receiver, which the trampoline has checked already.
static JSObject* ReceiverExceptionState(JSContext* cx, const JS::CallArgs& args) {
  JSObject* obj = &args.thisv().toObject();
  if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
  JS::RootedObject target(cx, obj), state(cx);
  if (!target || !ExceptionStateOf(cx, target, &state)) return nullptr;
  return state;
}

// A getter returning reserved slot `Slot` of the receiver's state.
template <int Slot>
static bool ExceptionState_get(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* state = ReceiverExceptionState(cx, args);
  if (!state) {
    if (!JS_IsExceptionPending(cx)) ThrowTypeError(cx, "not an exception");
    return false;
  }
  args.rval().set(JS::GetReservedSlot(state, Slot));
  return JS_WrapValue(cx, args.rval());
}

static const JSPropertySpec kDOMExceptionProps[] = {
    JS_PSG("name", ExceptionState_get<EXC_NAME>, JSPROP_ENUMERATE),
    JS_PSG("message", ExceptionState_get<EXC_MESSAGE>, JSPROP_ENUMERATE),
    JS_PSG("code", ExceptionState_get<EXC_CODE>, JSPROP_ENUMERATE),
    JS_PS_END};
static const JSPropertySpec kQuotaExceededErrorProps[] = {
    JS_PSG("quota", ExceptionState_get<EXC_QUOTA>, JSPROP_ENUMERATE),
    JS_PSG("requested", ExceptionState_get<EXC_REQUESTED>, JSPROP_ENUMERATE),
    JS_PS_END};

#include "native_abort.h"
#include "native_listeners.h"
#include "native_events.h"
#include "native_dispatch.h"
#include "native_nodes.h"

static const NativeInterface kNativeInterfaces[] = {
    {"DOMException", -1, ProtoParent::Error, EXPOSED_WINDOW | EXPOSED_WORKER, kDOMExceptionProps, nullptr,
     kDOMExceptionConsts, DOMException_constructor, 0, DOMException_implements},
    {"QuotaExceededError", IFACE_DOM_EXCEPTION, ProtoParent::Object, EXPOSED_WINDOW | EXPOSED_WORKER,
     kQuotaExceededErrorProps, nullptr, nullptr, QuotaExceededError_constructor, 0, QuotaExceededError_implements},
    {"AbortSignal", -1, ProtoParent::EventTarget, EXPOSED_WINDOW | EXPOSED_WORKER, kAbortSignalProps, kAbortSignalFns,
     nullptr, Illegal_constructor, 0, AbortSignal_implements, kAbortSignalStatics, NI_MEMBERS_FIRST},
    {"AbortController", -1, ProtoParent::Object, EXPOSED_WINDOW | EXPOSED_WORKER, kAbortControllerProps,
     kAbortControllerFns, nullptr, AbortController_constructor, 0, AbortController_implements, nullptr, NI_MEMBERS_FIRST},
#define MRT_EVENT_ENTRY(name, parent, consts, constructible)                                                          \
  {#name, int16_t(parent), ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, consts,                          \
   constructible ? EventConstructor<IFACE_##name> : Illegal_constructor, uint16_t(constructible ? EventConstructorLength(IFACE_##name) : 0), \
   EventInterface_implements<IFACE_##name>, nullptr, 0, DefineEventMembers},
    MRT_EVENT_INTERFACES(MRT_EVENT_ENTRY)
#undef MRT_EVENT_ENTRY
    {"DeviceAcceleration", -1, ProtoParent::Object, 0, kDeviceAccelerationProps, nullptr, nullptr, Illegal_constructor, 0,
     DevicePart_implements<IFACE_DEVICE_ACCELERATION>, nullptr, NI_NO_INTERFACE_OBJECT},
    {"DeviceRotationRate", -1, ProtoParent::Object, 0, kDeviceRotationRateProps, nullptr, nullptr, Illegal_constructor, 0,
     DevicePart_implements<IFACE_DEVICE_ROTATION_RATE>, nullptr, NI_NO_INTERFACE_OBJECT},
    // (named where prelude.js named its JS one, native_nodes.h)
    {"DOMImplementation", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, kDOMImplementationFns, nullptr,
     Illegal_constructor, 0, DOMImplementation_implements},
    {"XMLSerializer", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, kXMLSerializerFns, nullptr,
     XMLSerializer_constructor, 0, XMLSerializer_implements, nullptr, 0},
    {"DOMParser", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, kDOMParserFns, nullptr, DOMParser_constructor, 0,
     DOMParser_implements, nullptr, 0},
    // (named where bridge.js's listClass named its JS ones; members in that order, native_lists.h)
    {"NodeList", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, Illegal_constructor, 0,
     List_implements<IFACE_NODE_LIST>, nullptr, 0, DefineListMembers},
    {"HTMLCollection", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, Illegal_constructor, 0,
     List_implements<IFACE_HTML_COLLECTION>, nullptr, 0, DefineListMembers},
    // (stage 5b: named where bridge.js named its JS ones)
    {"HTMLFormControlsCollection", IFACE_HTML_COLLECTION, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr,
     kHTMLFormControlsCollectionFns, nullptr, Illegal_constructor, 0, List_implements<IFACE_HTML_FORM_CONTROLS_COLLECTION>},
    {"RadioNodeList", IFACE_NODE_LIST, ProtoParent::Object, EXPOSED_BY_SCRIPT, kRadioNodeListProps, nullptr, nullptr,
     Illegal_constructor, 0, List_implements<IFACE_RADIO_NODE_LIST>},
    {"HTMLOptionsCollection", IFACE_HTML_COLLECTION, ProtoParent::Object, EXPOSED_BY_SCRIPT, kHTMLOptionsCollectionProps,
     kHTMLOptionsCollectionFns, nullptr, Illegal_constructor, 0, List_implements<IFACE_HTML_OPTIONS_COLLECTION>},
    {"DOMStringMap", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, Illegal_constructor, 0,
     DOMStringMap_implements},
    {"HTMLAllCollection", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, Illegal_constructor, 0,
     HTMLAllCollection_implements, nullptr, 0, DefineAllCollectionMembers},
    {"DOMTokenList", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, Illegal_constructor, 0,
     TokenList_implements, nullptr, 0, DefineTokenListMembers},
    // (stage 5e: named where bridge.js named its JS ones; native_attrs.h)
    {"Attr", -1, ProtoParent::Node, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, Illegal_constructor, 0, Attr_implements,
     nullptr, 0, DefineAttrMembers},
    {"NamedNodeMap", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, Illegal_constructor, 0,
     NamedNodeMap_implements, nullptr, 0, DefineNamedNodeMapMembers},
    // (stage 6a: named where prelude.js named its JS ones; native_style.h)
    {"CSSStyleDeclaration", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, Illegal_constructor, 0,
     Declaration_implements, nullptr, 0, DefineDeclarationMembers},
    {"CSSStyleProperties", IFACE_CSS_STYLE_DECLARATION, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr,
     Illegal_constructor, 0, Declaration_implements, nullptr, 0, DefineCssPropertyAccessors},
    // (stage 6e: named where bridge.js named its JS one; native_html.h)
    {"ValidityState", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, kValidityStateProps, nullptr, nullptr, Illegal_constructor, 0,
     ValidityState_implements, nullptr, 0},
    // (stage 7a: named where bridge.js's traversal piece named its JS ones, on first read; native_ranges.h)
    {"AbstractRange", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, kAbstractRangeProps, nullptr, nullptr, Illegal_constructor, 0,
     AbstractRange_implements},
    {"StaticRange", IFACE_ABSTRACT_RANGE, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, StaticRange_constructor, 1,
     StaticRange_implements},
    {"Range", IFACE_ABSTRACT_RANGE, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, kRangeConsts, Range_constructor, 0,
     Range_implements, nullptr, 0, DefineRangeMembers},
    // (stage 7b; native_traversal.h)
    {"NodeFilter", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, kNodeFilterConsts, NodeFilter_call, 0,
     NodeFilter_implements, nullptr, NI_CALLBACK_INTERFACE},
    {"TreeWalker", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, Illegal_constructor, 0,
     TreeWalker_implements, nullptr, 0, DefineTreeWalkerMembers},
    {"NodeIterator", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, Illegal_constructor, 0,
     NodeIterator_implements, nullptr, 0, DefineNodeIteratorMembers},
    // (stage 7c; native_xpath.h)
    {"XPathResult", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, Illegal_constructor, 0,
     XPathResult_implements, nullptr, 0, DefineXPathResultMembers},
    {"XPathExpression", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, Illegal_constructor, 0,
     XPathExpression_implements, nullptr, 0, DefineXPathExpressionMembers},
    {"XPathEvaluator", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, XPathEvaluator_constructor, 0,
     XPathEvaluator_implements, nullptr, 0, DefineXPathEvaluatorMembers},
    // (stage 7d; native_xslt.h)
    {"XSLTProcessor", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, XSLTProcessor_constructor, 0,
     XSLTProcessor_implements, nullptr, 0, DefineXSLTProcessorMembers},
    // (stage 7e: named where bridge.js named its JS class; native_selection.h)
    {"Selection", -1, ProtoParent::Object, EXPOSED_BY_SCRIPT, nullptr, nullptr, nullptr, Illegal_constructor, 0, Selection_implements,
     nullptr, 0, DefineSelectionMembers},
};
static const int kNativeInterfaceCount = int(sizeof(kNativeInterfaces) / sizeof(kNativeInterfaces[0]));

// ---- per-realm records ----
//
// What a realm has made: each interface's prototype and interface object, and whether its name has
// been put on the global once (by the resolve hook or __mrtNativeInterface). A name the page deleted
// or redefined after that is never put back, as a Firefox window's resolve hook defines a name only
// the first time. The record is a C++ allocation owned by a holder object in the global's
// SLOT_NATIVE_BINDINGS, which traces it and deletes it when the global dies.
// A name put as an accessor that makes the interface on first read (__mrtLazyInterfaceName), until
// it is read, written or its group is made: its interface, its group (0: none) and its getter.
struct LazyName {
  int iface;
  uint8_t group;
  JS::Heap<JSObject*> getter;
};
struct RealmBindings {
  std::vector<JS::Heap<JSObject*>> protos, ctors;
  std::vector<uint8_t> named;
  std::vector<LazyName> lazyNames;
  explicit RealmBindings(size_t n) : protos(n), ctors(n), named(n) {}
  size_t Bytes() const {
    return sizeof(*this) + protos.capacity() * sizeof(protos[0]) + ctors.capacity() * sizeof(ctors[0]) + named.capacity() +
           lazyNames.capacity() * sizeof(LazyName);
  }
};

// Live records and their bytes, in every thread (a worker's context has its own globals): the
// native_bindings report and the frame churn check.
static std::atomic<size_t> sRealmBindingsLive{0}, sRealmBindingsBytes{0};

static void RealmBindings_trace(JSTracer* trc, JSObject* obj) {
  auto* r = JS::GetMaybePtrFromReservedSlot<RealmBindings>(obj, 0);
  if (!r) return;
  for (auto& p : r->protos) JS::TraceEdge(trc, &p, "native interface prototype");
  for (auto& c : r->ctors) JS::TraceEdge(trc, &c, "native interface object");
  for (auto& l : r->lazyNames) JS::TraceEdge(trc, &l.getter, "lazy interface name");
}
static void RealmBindings_finalize(JS::GCContext* gcx, JSObject* obj) {
  auto* r = JS::GetMaybePtrFromReservedSlot<RealmBindings>(obj, 0);
  if (!r) return;
  sRealmBindingsLive--;
  sRealmBindingsBytes -= r->Bytes();
  delete r;
}
static const JSClassOps kRealmBindingsOps = {nullptr, nullptr, nullptr, nullptr, nullptr,
                                             nullptr, RealmBindings_finalize, nullptr, nullptr, RealmBindings_trace};
static const JSClass kRealmBindingsClass = {"RealmBindings", JSCLASS_HAS_RESERVED_SLOTS(1) | JSCLASS_FOREGROUND_FINALIZE,
                                            &kRealmBindingsOps};

// The record of `global`, made on first use (in the global's realm); null only on OOM.
static RealmBindings* RealmBindingsOf(JSContext* cx, JS::HandleObject global) {
  JS::Value v = JS::GetReservedSlot(global, SLOT_NATIVE_BINDINGS);
  if (v.isObject()) return JS::GetMaybePtrFromReservedSlot<RealmBindings>(&v.toObject(), 0);
  JSAutoRealm ar(cx, global);
  JS::RootedObject holder(cx, JS_NewObjectWithGivenProto(cx, &kRealmBindingsClass, nullptr));
  if (!holder) return nullptr;
  auto* r = new RealmBindings(kNativeInterfaceCount);
  JS::SetReservedSlot(holder, 0, JS::PrivateValue(r));
  sRealmBindingsLive++;
  sRealmBindingsBytes += r->Bytes();
  JS::SetReservedSlot(global, SLOT_NATIVE_BINDINGS, JS::ObjectValue(*holder));
  return r;
}

// Whether the glue named interface i on `global` (__mrtNativeInterface): the event interfaces it
// names only under a condition (TouchEvent with touch events).
static bool InterfaceNamed(JSContext* cx, JS::HandleObject global, int i) {
  RealmBindings* r = RealmBindingsOf(cx, global);
  return r && r->named[i];
}

// ---- making an interface ----

// Constants with Web IDL's descriptor: {writable: false, enumerable: true, configurable: false}.
static bool DefineNativeConsts(JSContext* cx, JS::HandleObject obj, const NativeConst* consts) {
  for (; consts && consts->name; consts++) {
    if (!JS_DefineProperty(cx, obj, consts->name, consts->value, JSPROP_ENUMERATE | JSPROP_READONLY | JSPROP_PERMANENT)) {
      return false;
    }
  }
  return true;
}

// Interface `i` of `global`'s realm, made if it is not yet (its parent first), into *aProto and
// *aCtor. Does not put the name on the global (DefineNativeInterfaceName).
// The objects are made in Web IDL's step order (#interface-object, #interface-prototype-object):
// the interface object's length, name, prototype, then its constants; the prototype's constructor,
// attributes, operations, constants, then @@toStringTag. The members are MemberTrampoline functions
// whose receiver check is the entry's `implements`.
static bool ResolveLazyGroupOf(JSContext* cx, JS::HandleObject global, int i);
static bool EnsureInterfaceMade(JSContext* cx, JS::HandleObject global, int i, JS::MutableHandleObject aProto,
                                JS::MutableHandleObject aCtor);
// (an interface of a lazy group made while its parents are made, or they are, has its group's names
// put once the outermost one is done: putting them makes the group's other interfaces, which must not
// be made a second time by an EnsureInterface still running)
static thread_local int sEnsureDepth = 0;
struct MadeInGroups {
  JS::RootedObjectVector globals;
  std::vector<int> ifaces;
  explicit MadeInGroups(JSContext* cx) : globals(cx) {}
};
static thread_local MadeInGroups* sMadeInGroups = nullptr;
static bool EnsureInterface(JSContext* cx, JS::HandleObject global, int i, JS::MutableHandleObject aProto,
                            JS::MutableHandleObject aCtor) {
  if (sEnsureDepth) return EnsureInterfaceMade(cx, global, i, aProto, aCtor);
  MadeInGroups made(cx);
  sEnsureDepth++;
  sMadeInGroups = &made;
  bool ok = EnsureInterfaceMade(cx, global, i, aProto, aCtor);
  sMadeInGroups = nullptr;
  sEnsureDepth--;
  if (!ok) return false;
  for (size_t k = 0; k < made.ifaces.size(); k++) {
    JS::RootedObject madeGlobal(cx, made.globals[k]);
    if (!ResolveLazyGroupOf(cx, madeGlobal, made.ifaces[k])) return false;
  }
  return true;
}
static bool EnsureInterfaceMade(JSContext* cx, JS::HandleObject global, int i, JS::MutableHandleObject aProto,
                                JS::MutableHandleObject aCtor) {
  RealmBindings* r = RealmBindingsOf(cx, global);
  if (!r) return false;
  // (task d1db6) made in this call, so recorded as made for a checkpoint below
  bool madeNow = !r->protos[i];
  if (!r->protos[i] && (kNativeInterfaces[i].flags & NI_CALLBACK_INTERFACE)) {
    const NativeInterface& e = kNativeInterfaces[i];
    JSAutoRealm ar(cx, global);
    JSFunction* fun = JS_NewFunction(cx, e.ctor, e.ctorLength, 0, e.name);
    if (!fun) return false;
    JS::RootedObject ctor(cx, JS_GetFunctionObject(fun));
    JS::RootedValue ignored(cx);
    // (length, name, then the constants, as Firefox's; the JS glue's function had its name last, which
    // the key-order fixture pinned until task c395e)
    if (!JS_GetProperty(cx, ctor, "length", &ignored) || !JS_GetProperty(cx, ctor, "name", &ignored)) return false;
    for (const NativeConst* c = e.consts; c && c->name; c++) {
      if (!JS_DefineProperty(cx, ctor, c->name, double(uint32_t(c->value)), JSPROP_ENUMERATE | JSPROP_READONLY | JSPROP_PERMANENT)) {
        return false;
      }
    }
    // (the record's prototype slot holds the interface object too: "made")
    r->protos[i] = ctor;
    r->ctors[i] = ctor;
    if (sMadeInGroups && !r->lazyNames.empty()) {
      if (!sMadeInGroups->globals.append(global)) return false;
      sMadeInGroups->ifaces.push_back(i);
    }
  }
  if (!r->protos[i]) {
    const NativeInterface& e = kNativeInterfaces[i];
    JSAutoRealm ar(cx, global);
    JS::RootedObject parentProto(cx), parentCtor(cx);
    if (e.parent >= 0) {
      if (!EnsureInterface(cx, global, e.parent, &parentProto, &parentCtor)) return false;
    } else if (e.protoParent == ProtoParent::EventTarget || e.protoParent == ProtoParent::Node) {
      // EventTarget's interface object is what its prototype's own constructor is now: bridge.js's,
      // which prelude.js's nameGlobal later replaces by a native everywhere it is a [[Prototype]]
      // (Node's, a slot interface of the C++ layer, the same way)
      parentProto = &JS::GetReservedSlot(global, e.protoParent == ProtoParent::Node ? SLOT_NODE : SLOT_EVENT_TARGET).toObject();
      JS::Rooted<mozilla::Maybe<JS::PropertyDescriptor>> desc(cx);
      if (!JS_GetOwnPropertyDescriptor(cx, parentProto, "constructor", &desc)) return false;
      if (desc.isSome() && desc->hasValue() && desc->value().isObject() && JS::IsCallable(&desc->value().toObject())) {
        parentCtor = &desc->value().toObject();
      } else {
        parentCtor = JS::GetRealmFunctionPrototype(cx);
      }
      if (!parentCtor) return false;
    } else {
      parentProto = e.protoParent == ProtoParent::Error ? JS::GetRealmErrorPrototype(cx) : JS::GetRealmObjectPrototype(cx);
      parentCtor = JS::GetRealmFunctionPrototype(cx);
      if (!parentProto || !parentCtor) return false;
    }
    JS::RootedObject proto(cx, JS_NewObjectWithGivenProto(cx, nullptr, parentProto));
    JSFunction* fun = proto ? JS_NewFunction(cx, e.ctor, e.ctorLength, JSFUN_CONSTRUCTOR, e.name) : nullptr;
    if (!fun) return false;
    JS::RootedObject ctor(cx, JS_GetFunctionObject(fun));
    JS::RootedValue ignored(cx);
    int slot = kNativeSlotBase + i;
    bool membersFirst = e.flags & NI_MEMBERS_FIRST;
    bool withCtor = !(e.flags & NI_NO_INTERFACE_OBJECT);
    if (!JS_SetPrototype(cx, ctor, parentCtor) || !JS_GetProperty(cx, ctor, "length", &ignored) ||
        !JS_GetProperty(cx, ctor, "name", &ignored) ||
        !JS_DefineProperty(cx, ctor, "prototype", proto, JSPROP_PERMANENT | JSPROP_READONLY) ||
        !DefineNativeConsts(cx, ctor, e.consts) || (e.staticFns && !JS_DefineFunctions(cx, ctor, e.staticFns))) {
      return false;
    }
    if (e.defineMembers) {
      if (!JS_DefineProperty(cx, proto, "constructor", ctor, 0) || !e.defineMembers(cx, proto, i)) return false;
    } else if ((!membersFirst && withCtor && !JS_DefineProperty(cx, proto, "constructor", ctor, 0)) ||
        (membersFirst && e.fns && !DefineFunctionsChecked(cx, proto, e.fns, slot)) ||
        (e.props && !DefinePropertiesChecked(cx, proto, e.props, slot)) ||
        (!membersFirst && e.fns && !DefineFunctionsChecked(cx, proto, e.fns, slot)) || !DefineNativeConsts(cx, proto, e.consts) ||
        (membersFirst && withCtor && !JS_DefineProperty(cx, proto, "constructor", ctor, 0))) {
      return false;
    }
    JS::RootedId tag(cx, JS::PropertyKey::Symbol(JS::GetWellKnownSymbol(cx, JS::SymbolCode::toStringTag)));
    JS::RootedValue tagValue(cx);
    if (!NewString(cx, e.name, strlen(e.name), &tagValue) || !JS_DefinePropertyById(cx, proto, tag, tagValue, JSPROP_READONLY)) {
      return false;
    }
    r->protos[i] = proto;
    r->ctors[i] = ctor;
    if (sMadeInGroups && !r->lazyNames.empty()) {
      if (!sMadeInGroups->globals.append(global)) return false;
      sMadeInGroups->ifaces.push_back(i);
    }
  }
  aProto.set(r->protos[i]);
  aCtor.set(r->ctors[i]);
  // (task d1db6) its state as made, for a checkpoint of a window that makes it after its baseline,
  // keyed by its name whether a name or an object of it made it: the name may come later, with the
  // page's changes made through the object
  if (madeNow && !(kNativeInterfaces[i].flags & NI_NO_INTERFACE_OBJECT)) CheckpointMade(cx, global, {kNativeInterfaces[i].name}, aCtor);
  return true;
}
// Interface `i`'s interface object in `global`'s realm, made if it is not yet.
static bool EnsureInterfaceObject(JSContext* cx, JS::HandleObject global, int i, JS::MutableHandleObject aCtor) {
  JS::RootedObject proto(cx);
  return EnsureInterface(cx, global, i, &proto, aCtor);
}

// Puts interface `i`'s name on `global` ({writable, configurable, not enumerable}), the first time
// only; true with nothing done after that.
static bool DefineNativeInterfaceName(JSContext* cx, JS::HandleObject global, int i, bool* aDefined) {
  *aDefined = false;
  RealmBindings* r = RealmBindingsOf(cx, global);
  if (!r) return false;
  if (r->named[i]) return true;
  // (set first: defining the name asks the resolve hook, which then leaves it alone)
  r->named[i] = 1;
  JS::RootedObject ctor(cx);
  if (!EnsureInterfaceObject(cx, global, i, &ctor)) return false;
  {
    JSAutoRealm ar(cx, global);
    if (!JS_DefineProperty(cx, global, kNativeInterfaces[i].name, ctor, 0)) return false;
  }
  *aDefined = true;
  return true;
}

// The registry index of interface `name` exposed in a global of `exposure`, or -1.
static int NativeInterfaceIndex(JSLinearString* name, uint8_t exposure) {
  for (int i = 0; i < kNativeInterfaceCount; i++) {
    if ((kNativeInterfaces[i].exposure & exposure) && JS_LinearStringEqualsAscii(name, kNativeInterfaces[i].name)) return i;
  }
  return -1;
}

// The resolve hook's part (Global_resolve): a registry name not yet put on this window.
static bool ResolveNativeInterface(JSContext* cx, JS::HandleObject global, JSLinearString* name, bool* resolvedp) {
  int i = NativeInterfaceIndex(name, EXPOSED_WINDOW);
  if (i < 0) return true;
  return DefineNativeInterfaceName(cx, global, i, resolvedp);
}

// Whether the resolve hook may define `id` for the registry (Global_mayResolve).
static bool MayResolveNativeInterface(JSLinearString* s) {
  size_t length = JS::GetLinearStringLength(s);
  for (int i = 0; i < kNativeInterfaceCount; i++) {
    const char* name = kNativeInterfaces[i].name;
    if (!(kNativeInterfaces[i].exposure & EXPOSED_WINDOW) || strlen(name) != length) continue;
    size_t k = 0;
    while (k < length && JS::GetLinearStringCharAt(s, k) == char16_t(name[k])) k++;
    if (k == length) return true;
  }
  return false;
}

// The enumerate hook's part (Global_enumerate): the registry names this window has not put yet.
static bool EnumerateNativeInterfaces(JSContext* cx, JS::HandleObject global, JS::MutableHandleIdVector properties) {
  JS::Value v = JS::GetReservedSlot(global, SLOT_NATIVE_BINDINGS);
  RealmBindings* r = v.isObject() ? JS::GetMaybePtrFromReservedSlot<RealmBindings>(&v.toObject(), 0) : nullptr;
  for (int i = 0; i < kNativeInterfaceCount; i++) {
    if (!(kNativeInterfaces[i].exposure & EXPOSED_WINDOW) || (r && r->named[i])) continue;
    JSString* str = JS_AtomizeAndPinString(cx, kNativeInterfaces[i].name);
    if (!str || !properties.append(JS::PropertyKey::NonIntAtom(str))) return false;
  }
  return true;
}

// __mrtNativeInterface(name): registry interface `name`'s interface object, its name put on the
// global now if it never was. prelude.js calls it where it used to define the interface, so the
// global's key order stays the one the binding tests pin (and a worker's global, which has no
// resolve hook, gets the name at all).
static bool Global_mrtNativeInterface(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JSLinearString* name = args.get(0).isString() ? JS_EnsureLinearString(cx, args[0].toString()) : nullptr;
  int i = name ? NativeInterfaceIndex(name, EXPOSED_WINDOW | EXPOSED_WORKER | EXPOSED_BY_SCRIPT) : -1;
  if (i < 0) return ThrowTypeError(cx, "no native interface");
  bool defined;
  JS::RootedObject ctor(cx);
  if (!DefineNativeInterfaceName(cx, global, i, &defined) || !EnsureInterfaceObject(cx, global, i, &ctor)) return false;
  args.rval().setObject(*ctor);
  return true;
}

// ---- a name made on first read (CSSStyleProperties, native_style.h) ----
//
// prelude.js puts the name where the key-order fixture has it, as an accessor: the interface (and its
// 1,159 accessor pairs) is made on the first read, which replaces the accessor by the interface
// object; a write replaces it by the value. CSSStyleDeclaration is named eagerly (__mrtNativeInterface).

enum { LAZY_NAME_INDEX };
static bool LazyInterfaceName_get(JSContext* cx, unsigned argc, JS::Value* vp);

// Takes interface i's lazy name record out of r (it is read, written or made); its group, 0 for none.
static uint8_t TakeLazyName(RealmBindings* r, int i) {
  for (size_t k = 0; k < r->lazyNames.size(); k++) {
    if (r->lazyNames[k].iface != i) continue;
    uint8_t group = r->lazyNames[k].group;
    r->lazyNames.erase(r->lazyNames.begin() + ptrdiff_t(k));
    return group;
  }
  return 0;
}

// A group's names are put together, as bridge.js's lazyGlobals made a group at once (the traversal
// piece's, group 1: the ranges, NodeFilter, the iterators, XPath's interfaces and XSLTProcessor,
// stage 7): when one of them is read or one of the interfaces is made, each name of the group still
// on the global as its accessor becomes its interface object (a data property, as a Firefox window's
// names are). A name the page deleted or replaced stays so.
static bool ResolveLazyGroup(JSContext* cx, JS::HandleObject global, uint8_t group) {
  RealmBindings* r = RealmBindingsOf(cx, global);
  if (!r) return false;
  std::vector<int> members;
  for (size_t k = 0; k < r->lazyNames.size();) {
    if (r->lazyNames[k].group == group) {
      members.push_back(r->lazyNames[k].iface);
      JS::RootedObject getter(cx, r->lazyNames[k].getter);
      r->lazyNames.erase(r->lazyNames.begin() + ptrdiff_t(k));
      // (still the accessor? then the name becomes the interface object)
      const char* name = kNativeInterfaces[members.back()].name;
      JS::Rooted<mozilla::Maybe<JS::PropertyDescriptor>> desc(cx);
      {
        JSAutoRealm ar(cx, global);
        if (!JS_GetOwnPropertyDescriptor(cx, global, name, &desc)) return false;
      }
      if (!desc.isSome() || !desc->hasGetter() || desc->getter() != getter) members.pop_back();
    } else {
      k++;
    }
  }
  for (int m : members) {
    JS::RootedObject ctor(cx);
    if (!EnsureInterfaceObject(cx, global, m, &ctor)) return false;
    r->named[m] = 1;
    JSAutoRealm ar(cx, global);
    if (!JS_DefineProperty(cx, global, kNativeInterfaces[m].name, ctor, 0)) return false;
  }
  return true;
}
// After interface i is made in global's realm: its group's names, when it has one still pending.
static bool ResolveLazyGroupOf(JSContext* cx, JS::HandleObject global, int i) {
  RealmBindings* r = RealmBindingsOf(cx, global);
  if (!r) return false;
  for (const LazyName& l : r->lazyNames) {
    if (l.iface == i && l.group) return ResolveLazyGroup(cx, global, l.group);
  }
  return true;
}

// prelude.js and bridge.js put the name where the key-order fixture has it, as an accessor: the
// interface is made on the first read, which replaces the accessor by the interface object (and its
// group's names, above); a write replaces it by the value.
static bool LazyInterfaceName_get(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int i = js::GetFunctionNativeReserved(&args.callee(), LAZY_NAME_INDEX).toInt32();
  JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(&args.callee())), ctor(cx);
  RealmBindings* r = RealmBindingsOf(cx, global);
  if (!r) return false;
  for (const LazyName& l : r->lazyNames) {
    if (l.iface == i && l.group) {
      if (!ResolveLazyGroup(cx, global, l.group)) return false;
      break;
    }
  }
  if (!EnsureInterfaceObject(cx, global, i, &ctor)) return false;
  TakeLazyName(r, i);
  r->named[i] = 1;
  {
    JSAutoRealm ar(cx, global);
    if (!JS_DefineProperty(cx, global, kNativeInterfaces[i].name, ctor, 0)) return false;
  }
  args.rval().setObject(*ctor);
  return JS_WrapValue(cx, args.rval());
}
static bool LazyInterfaceName_set(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  int i = js::GetFunctionNativeReserved(&args.callee(), LAZY_NAME_INDEX).toInt32();
  JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(&args.callee()));
  RealmBindings* r = RealmBindingsOf(cx, global);
  if (!r) return false;
  TakeLazyName(r, i);
  r->named[i] = 1;
  JS::RootedValue v(cx, args.get(0));
  JSAutoRealm ar(cx, global);
  args.rval().setUndefined();
  return JS_WrapValue(cx, &v) && JS_DefineProperty(cx, global, kNativeInterfaces[i].name, v, 0);
}
// __mrtLazyInterfaceName(name, group = 0): puts registry interface `name`'s name on the global as the
// accessor above, in lazy group `group` (0: none)
static bool Global_mrtLazyInterfaceName(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSLinearString* name = args.get(0).isString() ? JS_EnsureLinearString(cx, args[0].toString()) : nullptr;
  int i = name ? NativeInterfaceIndex(name, EXPOSED_BY_SCRIPT) : -1;
  if (i < 0) return ThrowTypeError(cx, "no native interface");
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  RealmBindings* r = RealmBindingsOf(cx, global);
  if (!r) return false;
  // (each rooted before the next allocation: a GC there may move the first)
  JSFunction* g = js::NewFunctionWithReserved(cx, LazyInterfaceName_get, 0, 0, "get");
  if (!g) return false;
  JS::RootedObject getter(cx, JS_GetFunctionObject(g));
  JSFunction* s = js::NewFunctionWithReserved(cx, LazyInterfaceName_set, 1, 0, "set");
  if (!s) return false;
  JS::RootedObject setter(cx, JS_GetFunctionObject(s));
  js::SetFunctionNativeReserved(getter, LAZY_NAME_INDEX, JS::Int32Value(i));
  js::SetFunctionNativeReserved(setter, LAZY_NAME_INDEX, JS::Int32Value(i));
  size_t before = r->Bytes();
  LazyName lazy{i, uint8_t(args.get(1).isInt32() ? args[1].toInt32() : 0), {}};
  lazy.getter = getter;
  r->lazyNames.push_back(lazy);
  sRealmBindingsBytes += r->Bytes() - before;
  args.rval().setUndefined();
  return JS_DefineProperty(cx, global, kNativeInterfaces[i].name, getter, setter, 0);
}

static bool Global_mrtValidity(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  if (!NodeOf(args.get(0))) return ThrowTypeError(cx, "__mrtValidity: (control)");
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx)), proto(cx), ctor(cx);
  if (!EnsureInterface(cx, global, IFACE_VALIDITY_STATE, &proto, &ctor)) return false;
  JS::RootedObject obj(cx, JS_NewObjectWithGivenProto(cx, &kValidityStateClass, proto));
  if (!obj) return false;
  JS::RootedValue el(cx, args[0]);
  if (!JS_WrapValue(cx, &el)) return false;
  JS::SetReservedSlot(obj, 0, el);
  args.rval().setObject(*obj);
  return true;
}

// The receiver check of a registry member (MemberTrampoline): `thisv` seen through the engine's
// permitted wrappers.
static bool NativeImplements(JSContext* cx, int i, JS::HandleValue thisv, bool* yes) {
  *yes = false;
  if (!thisv.isObject()) return true;
  JSObject* obj = &thisv.toObject();
  if (js::IsCrossCompartmentWrapper(obj)) {
    obj = js::CheckedUnwrapStatic(obj);
    if (!obj) return true;
  }
  JS::RootedObject target(cx, obj);
  return kNativeInterfaces[i].implements(cx, target, yes);
}

// Throws a new DOMException named `aName` with `aText` of the current realm, made from the realm's
// own interface (never what the page put at window.DOMException); false, for the native to return.
static bool ThrowNativeDOMException(JSContext* cx, const char* aName, const std::string& aText) {
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx)), ctor(cx), obj(cx);
  // (a global without the registry's slot, the debugger's: a TypeError naming the exception)
  if (!global || JSCLASS_RESERVED_SLOTS(JS::GetClass(global)) <= SLOT_NATIVE_BINDINGS) {
    return ThrowTypeError(cx, "%s: %s", aName, aText.c_str());
  }
  JS::RootedString message(cx, JS_NewStringCopyUTF8Z(cx, JS::ConstUTF8CharsZ(aText.c_str(), aText.size())));
  JS::RootedString name(cx, JS_NewStringCopyZ(cx, aName));
  if (!message || !name || !EnsureInterfaceObject(cx, global, IFACE_DOM_EXCEPTION, &ctor) ||
      !NewException(cx, ctor, name, message, JS::UndefinedHandleValue, JS::UndefinedHandleValue, &obj)) {
    return false;
  }
  JS::RootedValue v(cx, JS::ObjectValue(*obj));
  JS_SetPendingException(cx, v);
  return false;
}

