// Event, CustomEvent and the event subclasses as native platform objects (DOM #interface-event,
// UI Events, HTML's event interfaces; Gecko's dom/events), task c925a checkpoint 3b (A27 native
// bindings stage 3). Included once, by native_interfaces.h, before the registry table.
//
// An event is an object of kEventClass. Its reserved slots hold its record and its interface: the
// registry index of the most derived event interface it implements (an event implements that one and
// its ancestors). The record is a null-prototype JS object with the event's state (Gecko's
// WidgetEvent and dom::Event members): type, target, the flags, the subclass members, and the
// runtime's own `_` members that prelude.js's dispatch reads and writes (the stop flags, the path
// while dispatching, the legacy target, whether a listener threw). It stays a JS object until
// dispatch is native (stage 3d), so the JS dispatch keeps reading it as it was; the event owns it
// through its slot, so it lives exactly as long as the event. An interface the JS adds to an event
// (IndexedDB's IDBVersionChangeEvent) goes into the record's `ifaces` object, made when first needed.
//
// [LegacyUnforgeable] isTrusted is an own accessor of each event whose getter is the one of the
// event's interface in that interface's window (Gecko copies it from the unforgeable holder): one
// getter per interface prototype, found through a WeakMap of prototypes every window of the page
// shares (an event's prototype may be another window's, or a page subclass's).
//
// The JS that keeps using events (dispatch, createEvent, the runtime's own events, IndexedDB) reaches
// the records through __mrtEvents (DefineEventAdapters).

// ---- the objects ----

enum { EVENT_RECORD, EVENT_IFACE, EVENT_SLOTS };
static const JSClass kEventClass = {"Event", JSCLASS_HAS_RESERVED_SLOTS(EVENT_SLOTS)};

// Each event interface's parent, by registry index (-1: Event, the root).
static const int16_t kEventParents[] = {
#define MRT_EVENT_PARENT(name, parent, consts, constructible) parent,
    MRT_EVENT_INTERFACES(MRT_EVENT_PARENT)
#undef MRT_EVENT_PARENT
};
static const char* const kEventNames[] = {
#define MRT_EVENT_NAME(name, parent, consts, constructible) #name,
    MRT_EVENT_INTERFACES(MRT_EVENT_NAME)
#undef MRT_EVENT_NAME
};
static const int kEventCount = int(sizeof(kEventNames) / sizeof(kEventNames[0]));

static int EventParent(int i) { return kEventParents[i - IFACE_Event]; }

// Whether event interface `leaf` is `i` or inherits from it.
static bool EventIfaceInherits(int leaf, int i) {
  for (int k = leaf; k >= 0; k = EventParent(k)) {
    if (k == i) return true;
  }
  return false;
}

// The event `v` is, seen through a permitted wrapper, when it is one of `cx`'s current compartment
// (the page's windows share one); null otherwise. An event of another compartment (a cross-origin
// frame's) is not one here, as the JS records' shared table never held one: its record would be read
// in the wrong compartment.
static JSObject* EventFromValue(JSContext* cx, JS::HandleValue v) {
  if (!v.isObject()) return nullptr;
  JSObject* obj = &v.toObject();
  if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
  if (!obj || JS::GetClass(obj) != &kEventClass) return nullptr;
  return JS::GetCompartment(obj) == js::GetContextCompartment(cx) ? obj : nullptr;
}
static JSObject* EventRecord(JSObject* event) { return &JS::GetReservedSlot(event, EVENT_RECORD).toObject(); }

// The event `v` is when it belongs to another compartment whose objects `cx`'s may use (a frame of
// another origin that is same origin-domain with this one, through document.domain): unwrapped, so
// its record must be wrapped into `cx`'s compartment before it is read. Null otherwise (also when the
// wrapper refuses access: a cross-origin frame's event is not an Event here, as in Gecko).
static JSObject* EventOfOtherCompartment(JSContext* cx, JS::HandleValue v) {
  if (!v.isObject() || !js::IsCrossCompartmentWrapper(&v.toObject())) return nullptr;
  JSObject* obj = js::CheckedUnwrapStatic(&v.toObject());
  if (!obj || JS::GetClass(obj) != &kEventClass) return nullptr;
  return JS::GetCompartment(obj) == js::GetContextCompartment(cx) ? nullptr : obj;
}
static int EventLeaf(JSObject* event) { return JS::GetReservedSlot(event, EVENT_IFACE).toInt32(); }

// The registry index of event interface `name`, or -1 for a name the JS adds (IDBVersionChangeEvent).
static int EventIfaceIndex(JSLinearString* name) {
  for (int k = 0; k < kEventCount; k++) {
    if (JS_LinearStringEqualsAscii(name, kEventNames[k])) return IFACE_Event + k;
  }
  return -1;
}

// Whether `event` implements the interface named by `iface`: an Int32 registry index, or a string (a
// registry name, or one the JS added to the record's `ifaces`).
static bool EventImplements(JSContext* cx, JS::HandleObject event, JS::HandleValue iface, bool* yes) {
  *yes = false;
  if (iface.isInt32()) {
    *yes = EventIfaceInherits(EventLeaf(event), iface.toInt32());
    return true;
  }
  if (!iface.isString()) return true;
  JSLinearString* name = JS_EnsureLinearString(cx, iface.toString());
  if (!name) return false;
  int i = EventIfaceIndex(name);
  if (i >= 0) {
    *yes = EventIfaceInherits(EventLeaf(event), i);
    return true;
  }
  JS::RootedObject record(cx, EventRecord(event));
  JS::RootedValue ifaces(cx), v(cx);
  if (!JS_GetProperty(cx, record, "ifaces", &ifaces)) return false;
  if (!ifaces.isObject()) return true;
  JS::RootedObject ifacesObj(cx, &ifaces.toObject());
  JS::RootedString key(cx, iface.toString());
  JS::RootedId id(cx);
  if (!JS_StringToId(cx, key, &id) || !JS_GetPropertyById(cx, ifacesObj, id, &v)) {
    return false;
  }
  *yes = v.isTrue();
  return true;
}

template <int I>
static bool EventInterface_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  // (an event of another compartment is not one here: EventFromValue)
  *yes = JS::GetClass(obj) == &kEventClass && JS::GetCompartment(obj) == js::GetContextCompartment(cx) &&
         EventIfaceInherits(EventLeaf(obj), I);
  return true;
}

// The record of `thisv` when it is an event implementing `iface`, else the TypeError a Firefox
// binding throws for `member` ("get type") and null.
static JSObject* EventStateChecked(JSContext* cx, JS::HandleValue thisv, JS::HandleValue iface, const char* member) {
  JS::RootedObject event(cx, EventFromValue(cx, thisv));
  bool yes = false;
  if (event && !EventImplements(cx, event, iface, &yes)) return nullptr;
  if (!yes) {
    JS::UniqueChars name;
    if (iface.isInt32()) {
      ThrowTypeError(cx, "'%s' called on an object that does not implement interface %s.", member, kEventNames[iface.toInt32() - IFACE_Event]);
    } else {
      JS::RootedString s(cx, iface.isString() ? iface.toString() : nullptr);
      name = s ? JS_EncodeStringToUTF8(cx, s) : nullptr;
      ThrowTypeError(cx, "'%s' called on an object that does not implement interface %s.", member, name ? name.get() : "");
    }
    return nullptr;
  }
  return EventRecord(event);
}

// The record of a member's receiver, which the trampoline has checked already.
static JSObject* ReceiverRecord(const JS::CallArgs& args) {
  JSObject* obj = &args.thisv().toObject();
  if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
  return EventRecord(obj);
}

// The interface of a member's receiver.
static int ReceiverLeaf(const JS::CallArgs& args) {
  JSObject* obj = &args.thisv().toObject();
  if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
  return EventLeaf(obj);
}

// The UTF-8 of the member's own name ("get type"), for messages.
static std::string CalleeLabel(JSContext* cx, JSObject* callee) {
  JS::RootedString fid(cx, JS_GetMaybePartialFunctionId(JS_GetObjectFunction(callee)));
  JS::UniqueChars s = fid ? JS_EncodeStringToUTF8(cx, fid) : nullptr;
  return s ? s.get() : "";
}

// ---- the record's members ----

static bool RecordGet(JSContext* cx, JS::HandleObject record, const char* key, JS::MutableHandleValue v) {
  return JS_GetProperty(cx, record, key, v);
}
static bool RecordSet(JSContext* cx, JS::HandleObject record, const char* key, JS::HandleValue v) {
  return JS_SetProperty(cx, record, key, v);
}
static bool RecordSetBool(JSContext* cx, JS::HandleObject record, const char* key, bool b) {
  JS::RootedValue v(cx, JS::BooleanValue(b));
  return JS_SetProperty(cx, record, key, v);
}
// JS truthiness of record member `key`
static bool RecordTruthy(JSContext* cx, JS::HandleObject record, const char* key, bool* yes) {
  JS::RootedValue v(cx);
  if (!JS_GetProperty(cx, record, key, &v)) return false;
  *yes = JS::ToBoolean(v);
  return true;
}

// ---- the tables ----

enum EventDefault : uint8_t { D_ZERO, D_NULL, D_FALSE, D_EMPTY, D_UNDEF, D_ARRAY, D_NUM, D_STR };
enum EventMemberKind : uint8_t { EM_END, EM_FIELD, EM_FN, EM_ACCESSOR, EM_CONST };

// A member of an event interface's prototype, in the order the prototype has its keys. A field is a
// record member of its name with a getter reading it; a constructor sets it from the dictionary
// member of its name (as it is, undefined giving the default).
struct EventMember {
  EventMemberKind kind;
  const char* name;
  JSNative op, setter;      // EM_FN: the operation; EM_ACCESSOR: getter and setter
  uint8_t length, required;  // EM_FN: the function's length, the arguments it requires
  EventDefault def;          // EM_FIELD
  double num;                // EM_FIELD D_NUM, EM_CONST
  const char* str;           // EM_FIELD D_STR
};
#define EV_FIELD(n, d) {EM_FIELD, n, nullptr, nullptr, 0, 0, d, 0, nullptr}
#define EV_FIELD_NUM(n, v) {EM_FIELD, n, nullptr, nullptr, 0, 0, D_NUM, v, nullptr}
#define EV_FIELD_STR(n, s) {EM_FIELD, n, nullptr, nullptr, 0, 0, D_STR, 0, s}
#define EV_FN(n, op, len, req) {EM_FN, n, op, nullptr, len, req, D_ZERO, 0, nullptr}
#define EV_ACCESSOR(n, g, s) {EM_ACCESSOR, n, g, s, 0, 0, D_ZERO, 0, nullptr}
#define EV_CONST(n, v) {EM_CONST, n, nullptr, nullptr, 0, 0, D_ZERO, v, nullptr}
#define EV_END {EM_END, nullptr, nullptr, nullptr, 0, 0, D_ZERO, 0, nullptr}

// The value of a field's default.
static bool FieldDefault(JSContext* cx, const EventMember& m, JS::MutableHandleValue v) {
  switch (m.def) {
    case D_ZERO: v.setInt32(0); return true;
    case D_NULL: v.setNull(); return true;
    case D_FALSE: v.setBoolean(false); return true;
    case D_EMPTY: v.setString(JS_GetEmptyString(cx)); return true;
    case D_UNDEF: v.setUndefined(); return true;
    case D_NUM: v.setNumber(m.num); return true;
    case D_STR: return NewString(cx, m.str, strlen(m.str), v);
    case D_ARRAY: {
      JSObject* a = JS::NewArrayObject(cx, 0);
      if (!a) return false;
      v.setObject(*a);
      return true;
    }
  }
  return true;
}

// ---- making an event ----

// The window's clock (prelude.js's clockNow through __mrt.now): an event's timeStamp.
static bool EventClockNow(JSContext* cx, JS::MutableHandleValue rval) {
  rval.setInt32(0);
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedValue mrt(cx), fn(cx);
  if (!JS_GetProperty(cx, global, "__mrt", &mrt) || !mrt.isObject()) return true;
  JS::RootedObject mrtObj(cx, &mrt.toObject());
  if (!JS_GetProperty(cx, mrtObj, "now", &fn) || !fn.isObject()) return true;
  return JS_CallFunctionValue(cx, mrtObj, fn, JS::HandleValueArray::empty(), rval);
}

// The WeakMap of the isTrusted getters by interface prototype, made in the page's realm on first use.
// It serves every compartment of the page: the prototype of a frame of another origin (its own
// compartment) is a key through its wrapper, and its getter a value through one (task 52a65; before,
// such a frame's events had no isTrusted).
static JSObject* EventTrustedGetters(JSContext* cx) {
  MrtJs* js = tJs;
  if (!js->eventTrustedGetters) {
    JSAutoRealm ar(cx, *js->global);
    JSObject* map = JS::NewWeakMapObject(cx);
    if (!map) return nullptr;
    js->eventTrustedGetters = std::make_unique<JS::PersistentRootedObject>(cx, map);
  }
  return *js->eventTrustedGetters;
}
// Prototype `proto`'s isTrusted getter, in the current compartment, or undefined.
static bool TrustedGetterOf(JSContext* cx, JS::HandleObject proto, JS::MutableHandleValue rval) {
  rval.setUndefined();
  JS::RootedObject map(cx, EventTrustedGetters(cx));
  if (!map) return false;
  {
    JSAutoRealm ar(cx, map);
    JS::RootedObject keyObj(cx, proto);
    if (!JS_WrapObject(cx, &keyObj)) return false;
    JS::RootedValue key(cx, JS::ObjectValue(*keyObj));
    if (!JS::GetWeakMapEntry(cx, map, key, rval)) return false;
  }
  return JS_WrapValue(cx, rval);
}

static bool EventIsTrusted_get(JSContext* cx, unsigned argc, JS::Value* vp);

// Prototype `proto`'s isTrusted getter, for interface `iface` (an index or a name), made if it has
// none yet.
static bool EnsureTrustedGetter(JSContext* cx, JS::HandleObject proto, JS::HandleValue iface) {
  JS::RootedValue have(cx);
  if (!TrustedGetterOf(cx, proto, &have)) return false;
  if (have.isObject()) return true;
  JSFunction* fun = js::NewFunctionWithReserved(cx, EventIsTrusted_get, 0, 0, "get isTrusted");
  if (!fun) return false;
  JS::RootedObject getter(cx, JS_GetFunctionObject(fun));
  js::SetFunctionNativeReserved(getter, 0, iface);
  JS::RootedObject map(cx, EventTrustedGetters(cx));
  if (!map) return false;
  JSAutoRealm ar(cx, map);
  JS::RootedObject keyObj(cx, proto);
  JS::RootedValue value(cx, JS::ObjectValue(*getter));
  if (!JS_WrapObject(cx, &keyObj) || !JS_WrapValue(cx, &value)) return false;
  JS::RootedValue key(cx, JS::ObjectValue(*keyObj));
  return JS::SetWeakMapEntry(cx, map, key, value);
}

// Defines `event`'s [LegacyUnforgeable] isTrusted accessor: the getter of the nearest prototype of
// `proto` that has one, else this window's Event's. (NewEventObject; the checkpoint loader's event.)
static bool DefineIsTrusted(JSContext* cx, JS::HandleObject event, JS::HandleObject proto) {
  JS::RootedValue getter(cx);
  JS::RootedObject p(cx, proto);
  while (p && getter.isUndefined()) {
    if (!TrustedGetterOf(cx, p, &getter) || !JS_GetPrototype(cx, p, &p)) return false;
  }
  if (!getter.isObject()) {
    JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx)), eventProto(cx), ctor(cx);
    if (!EnsureInterface(cx, global, IFACE_Event, &eventProto, &ctor) || !TrustedGetterOf(cx, eventProto, &getter)) return false;
  }
  if (!getter.isObject()) return true;
  JS::RootedObject getterObj(cx, &getter.toObject());
  JS::RootedObject none(cx);
  return JS_WrapObject(cx, &getterObj) &&
         JS_DefineProperty(cx, event, "isTrusted", getterObj, none, JSPROP_ENUMERATE | JSPROP_PERMANENT);
}

// A new event of the current realm with prototype `proto` and interface `leaf`: the record with
// Event's members, `bubbles`, `cancelable` and `composed` given, and its isTrusted accessor.
static bool NewEventObject(JSContext* cx, JS::HandleObject proto, int leaf, JS::HandleString type, bool bubbles,
                           bool cancelable, bool composed, JS::MutableHandleObject rval) {
  JS::RootedObject event(cx, JS_NewObjectWithGivenProto(cx, &kEventClass, proto));
  JS::RootedObject record(cx, event ? JS_NewObjectWithGivenProto(cx, nullptr, nullptr) : nullptr);
  if (!record) return false;
  JS::SetReservedSlot(event, EVENT_RECORD, JS::ObjectValue(*record));
  JS::SetReservedSlot(event, EVENT_IFACE, JS::Int32Value(leaf));
  JS::RootedValue v(cx), now(cx);
  if (!EventClockNow(cx, &now)) return false;
  auto put = [&](const char* key, JS::HandleValue value) { return JS_DefineProperty(cx, record, key, value, JSPROP_ENUMERATE); };
  auto putBool = [&](const char* key, bool b) {
    v.setBoolean(b);
    return put(key, v);
  };
  auto putArray = [&](const char* key) {
    JSObject* a = JS::NewArrayObject(cx, 0);
    if (!a) return false;
    v.setObject(*a);
    return put(key, v);
  };
  v.setString(type);
  if (!put("type", v)) return false;
  v.setNull();
  if (!put("target", v) || !put("currentTarget", v)) return false;
  v.setInt32(0);
  if (!put("eventPhase", v) || !putBool("bubbles", bubbles) || !putBool("cancelable", cancelable) ||
      !putBool("defaultPrevented", false) || !putBool("composed", composed) || !put("timeStamp", now) ||
      !putBool("isTrusted", false)) {
    return false;
  }
  v.setNull();
  // (the dispatch and initialized flags, DOM #dispatch-flag and #initialized-flag; the path and its
  // closed roots and closed trees' slots, filled while dispatching)
  if (!put("fixed", v) || !putBool("_trustedDispatch", false) || !putBool("_stop", false) || !putBool("_stopNow", false) ||
      !putBool("_dispatching", false) || !putBool("_initialized", true) || !putArray("_path") || !putArray("_closedRoot") ||
      !putArray("_closedSlot")) {
    return false;
  }
  v.setUndefined();
  if (!put("_legacyTarget", v) || !putBool("_exceptionWasRaised", false) || !put("_onErrorArgs", v)) return false;
  if (!DefineIsTrusted(cx, event, proto)) return false;
  rval.set(event);
  return true;
}

// ---- constructors ----

static const EventMember* EventMembersOf(int i);

// Web IDL's dictionary conversion of an event constructor's init: undefined and null are none.
// (Gecko's message names the argument only for EventInit itself: a derived dictionary converts its
// parent's part first, without the name.)
static bool EventInitDict(JSContext* cx, int i, JS::HandleValue v, const char* what, JS::MutableHandleObject rval) {
  rval.set(nullptr);
  if (v.isNullOrUndefined()) return true;
  if (!v.isObject()) return ThrowTypeError(cx, "%s: %s can't be converted to a dictionary.", what, i == IFACE_Event ? "Argument 2" : "Value");
  rval.set(&v.toObject());
  return true;
}
static bool InitMember(JSContext* cx, JS::HandleObject init, const char* key, JS::MutableHandleValue v) {
  v.setUndefined();
  return !init || JS_GetProperty(cx, init, key, v);
}

// Web IDL double?: undefined and null are null, anything not finite a TypeError.
static bool NullableDouble(JSContext* cx, JS::HandleValue v, const std::string& what, JS::MutableHandleValue rval) {
  if (v.isNullOrUndefined()) {
    rval.setNull();
    return true;
  }
  double d;
  if (!JS::ToNumber(cx, v, &d)) return false;
  if (!std::isfinite(d)) return ThrowTypeError(cx, "%s is not a finite floating-point value.", what.c_str());
  rval.setNumber(d);
  return true;
}

// DeviceOrientationEvent's members from `src` (the init dictionary, or the init method's arguments
// as an object): alpha, beta, gamma (double?) and absolute; `what(m)` names a member in messages.
template <typename What>
static bool OrientationFields(JSContext* cx, JS::HandleObject src, What what, JS::MutableHandleValueVector out) {
  JS::RootedValue v(cx), d(cx);
  for (const char* key : {"alpha", "beta", "gamma"}) {
    if (!InitMember(cx, src, key, &v) || !NullableDouble(cx, v, what(key), &d) || !out.append(d)) return false;
  }
  if (!InitMember(cx, src, "absolute", &v)) return false;
  return out.append(JS::BooleanValue(JS::ToBoolean(v)));
}

// DeviceAcceleration and DeviceRotationRate (LegacyNoInterfaceObject): objects of kDevicePartClass
// whose slots hold the kind and the three values.
enum { PART_KIND, PART_V0, PART_V1, PART_V2, PART_SLOTS };
static const JSClass kDevicePartClass = {"DevicePart", JSCLASS_HAS_RESERVED_SLOTS(PART_SLOTS)};

static bool NewDevicePart(JSContext* cx, int iface, JS::HandleValue dictValue, const std::string& what,
                          JS::MutableHandleValue rval) {
  static const char* const kAccelerationKeys[] = {"x", "y", "z"};
  static const char* const kRotationKeys[] = {"alpha", "beta", "gamma"};
  const char* const* keys = iface == IFACE_DEVICE_ACCELERATION ? kAccelerationKeys : kRotationKeys;
  JS::RootedObject dict(cx);
  if (dictValue.isObject()) dict = &dictValue.toObject();
  else if (!dictValue.isNullOrUndefined()) return ThrowTypeError(cx, "%s can't be converted to a dictionary.", what.c_str());
  JS::RootedValueArray<3> values(cx);
  JS::RootedValue v(cx);
  for (int k = 0; k < 3; k++) {
    if (!InitMember(cx, dict, keys[k], &v) || !NullableDouble(cx, v, what + "'s '" + keys[k] + "' member", values[k])) return false;
  }
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx)), proto(cx), ctor(cx);
  if (!EnsureInterface(cx, global, iface, &proto, &ctor)) return false;
  JS::RootedObject part(cx, JS_NewObjectWithGivenProto(cx, &kDevicePartClass, proto));
  if (!part) return false;
  JS::SetReservedSlot(part, PART_KIND, JS::Int32Value(iface));
  for (int k = 0; k < 3; k++) JS::SetReservedSlot(part, PART_V0 + k, values[k]);
  rval.setObject(*part);
  return true;
}

// DeviceMotionEvent's members from `src`: acceleration, accelerationIncludingGravity, rotationRate
// (each a new part from its dictionary) and interval (double?).
template <typename What>
static bool MotionFields(JSContext* cx, JS::HandleObject src, What what, JS::MutableHandleValueVector out) {
  JS::RootedValue v(cx), part(cx);
  const char* keys[] = {"acceleration", "accelerationIncludingGravity", "rotationRate"};
  for (int k = 0; k < 3; k++) {
    if (!InitMember(cx, src, keys[k], &v) ||
        !NewDevicePart(cx, k < 2 ? IFACE_DEVICE_ACCELERATION : IFACE_DEVICE_ROTATION_RATE, v, what(keys[k]), &part) ||
        !out.append(part)) {
      return false;
    }
  }
  if (!InitMember(cx, src, "interval", &v) || !NullableDouble(cx, v, what("interval"), &part)) return false;
  return out.append(part);
}

// Whether `obj` (unwrapped) is a StaticRange (native_ranges.h, included after this file).
static bool IsStaticRange(JSObject* obj);

// InputEventInit's targetRanges (sequence<StaticRange>, default empty), kept in the record as an
// array that getTargetRanges copies. The editor gives a beforeinput its ranges this way (bridge.js
// fireInput, the control service's keys); an event made by createEvent has none.
static bool InputEventTargetRanges(JSContext* cx, JS::HandleObject init, JS::HandleObject record) {
  JS::RootedValue ranges(cx);
  if (!InitMember(cx, init, "targetRanges", &ranges)) return false;
  JS::RootedValueVector items(cx);
  if (!ranges.isUndefined()) {
    JS::ForOfIterator it(cx);
    bool ok = ranges.isObject();
    if (ok && !it.init(ranges, JS::ForOfIterator::AllowNonIterable)) return false;
    if (!ok || !it.valueIsIterable()) {
      return ThrowTypeError(cx, "InputEvent constructor: 'targetRanges' member of InputEventInit can't be converted to a sequence.");
    }
    JS::RootedValue item(cx);
    for (bool done;;) {
      if (!it.next(&item, &done)) return false;
      if (done) break;
      JSObject* obj = item.isObject() ? js::CheckedUnwrapStatic(&item.toObject()) : nullptr;
      if (!obj || !IsStaticRange(obj)) {
        return ThrowTypeError(cx, "InputEvent constructor: Element of 'targetRanges' member of InputEventInit does not implement interface StaticRange.");
      }
      if (!items.append(item)) return false;
    }
  }
  JS::RootedObject array(cx, JS::NewArrayObject(cx, items));
  if (!array) return false;
  JS::RootedValue v(cx, JS::ObjectValue(*array));
  return JS_DefineProperty(cx, record, "targetRanges", v, 0);
}

// InputEvent.getTargetRanges(): a new array of the event's StaticRanges each call (Gecko's
// InputEvent::GetTargetRanges, mTargetRanges)
static bool InputEvent_getTargetRanges(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  JS::RootedValue ranges(cx);
  JS::RootedValueVector items(cx);
  {
    JSAutoRealm ar(cx, record);
    if (!RecordGet(cx, record, "targetRanges", &ranges)) return false;
    if (ranges.isObject()) {
      JS::RootedObject array(cx, &ranges.toObject());
      uint32_t n = 0;
      if (!JS::GetArrayLength(cx, array, &n)) return false;
      JS::RootedValue item(cx);
      for (uint32_t k = 0; k < n; k++) {
        if (!JS_GetElement(cx, array, k, &item) || !items.append(item)) return false;
      }
    }
  }
  for (size_t k = 0; k < items.length(); k++) {
    if (!JS_WrapValue(cx, items[k])) return false;
  }
  JS::RootedObject result(cx, JS::NewArrayObject(cx, items));
  if (!result) return false;
  args.rval().setObject(*result);
  return true;
}

// ---- what Gecko keeps of a mouse event ----

// Converts the member `name` of a MouseEventInit or PointerEventInit as Web IDL does: the coordinates
// (double), movementX and movementY (long), pressure (float) and pointerType (DOMString). The other
// members stay as they are. `what` names the constructor.
static bool ConvertMouseMember(JSContext* cx, const char* what, int i, const char* name, JS::MutableHandleValue v) {
  auto is = [&](std::initializer_list<const char*> names) {
    for (const char* n : names) if (!strcmp(name, n)) return true;
    return false;
  };
  if (i == IFACE_PointerEvent && is({"pointerType"})) {
    JSString* s = JS::ToString(cx, v);
    if (!s) return false;
    v.setString(s);
    return true;
  }
  if (i == IFACE_MouseEvent && is({"movementX", "movementY"})) {
    int32_t n;
    if (!JS::ToInt32(cx, v, &n)) return false;
    v.setInt32(n);
    return true;
  }
  bool pressure = i == IFACE_PointerEvent && is({"pressure"});
  if (!pressure && !(i == IFACE_MouseEvent && is({"clientX", "clientY", "screenX", "screenY"}))) return true;
  double d;
  if (!JS::ToNumber(cx, v, &d)) return false;
  if (pressure) d = static_cast<float>(d);
  if (!std::isfinite(d)) {
    return ThrowTypeError(cx, "%s: '%s' member of %sInit is not a finite floating-point value.", what, name, kEventNames[i - IFACE_Event]);
  }
  v.setNumber(d);
  return true;
}

// Whether the event's coordinates may have parts of pixels: only a PointerEvent's that is no click,
// auxclick or contextmenu (Gecko's WidgetMouseEventBase::DOMEventShouldUseFractionalCoords).
static bool UsesFractions(JSContext* cx, int leaf, JS::HandleString type, bool* yes) {
  *yes = false;
  if (!EventIfaceInherits(leaf, IFACE_PointerEvent)) return true;
  JSLinearString* s = JS_EnsureLinearString(cx, type);
  if (!s) return false;
  *yes = !JS_LinearStringEqualsAscii(s, "click") && !JS_LinearStringEqualsAscii(s, "auxclick") && !JS_LinearStringEqualsAscii(s, "contextmenu");
  return true;
}

// The rest of a new mouse event's record, once its members are there: whole coordinates where Gecko
// has them, and what mozPressure and mozInputSource give (a PointerEvent's pressure, and the source its
// pointerType names).
static bool FinishMouseEvent(JSContext* cx, int leaf, JS::HandleString type, JS::HandleObject record) {
  JS::RootedValue v(cx), pressure(cx, JS::Int32Value(0));
  bool fractions;
  if (!UsesFractions(cx, leaf, type, &fractions)) return false;
  if (!fractions) {
    for (const char* key : {"screenX", "screenY", "clientX", "clientY"}) {
      if (!JS_GetProperty(cx, record, key, &v)) return false;
      v.setNumber(std::floor(v.toNumber()));
      if (!JS_SetProperty(cx, record, key, v)) return false;
    }
  }
  int source = 0;
  if (EventIfaceInherits(leaf, IFACE_PointerEvent)) {
    if (!JS_GetProperty(cx, record, "pressure", &pressure) || !JS_GetProperty(cx, record, "pointerType", &v)) return false;
    JSLinearString* s = JS_EnsureLinearString(cx, v.toString());
    if (!s) return false;
    source = JS_LinearStringEqualsAscii(s, "mouse") ? 1 : JS_LinearStringEqualsAscii(s, "pen") ? 2 : JS_LinearStringEqualsAscii(s, "touch") ? 5 : 0;
  }
  v.setInt32(source);
  if (!JS_DefineProperty(cx, record, "mozPressure", pressure, JSPROP_ENUMERATE) ||
      !JS_DefineProperty(cx, record, "mozInputSource", v, JSPROP_ENUMERATE)) {
    return false;
  }
  v.setBoolean(fractions);
  return JS_DefineProperty(cx, record, "_fractions", v, JSPROP_ENUMERATE);
}

// DragEventInit's, InputEventInit's and initDragEvent's dataTransfer: a DataTransfer or null. `what` names it.
static bool CheckDataTransfer(JSContext* cx, JS::HandleValue v, const char* what) {
  if (v.isNullOrUndefined()) return true;
  if (!v.isObject()) return ThrowTypeError(cx, "%s is not an object.", what);
  JS::RootedValueArray<1> arg(cx);
  arg[0].set(v);
  JS::RootedValue yes(cx);
  if (!CallMrtHook(cx, "isDataTransfer", arg, &yes)) return false;
  return yes.isTrue() || ThrowTypeError(cx, "%s does not implement interface DataTransfer.", what);
}

// ClipboardEventInit's data and dataType (DOMString, default ""), and the record's clipboardData made
// from them: a new DataTransfer, never the page's own (Gecko's ClipboardEvent::Constructor).
static bool ClipboardEventData(JSContext* cx, JS::HandleObject init, JS::HandleObject record) {
  JS::RootedValueArray<2> args(cx);  // dataType, data
  JS::RootedValue v(cx), transfer(cx);
  // (in the order Web IDL reads them)
  for (int k : {1, 0}) {
    if (!InitMember(cx, init, k ? "data" : "dataType", &v)) return false;
    JSString* s = v.isUndefined() ? JS_GetEmptyString(cx) : JS::ToString(cx, v);
    if (!s) return false;
    args[k].setString(s);
  }
  return CallMrtHook(cx, "makeClipboardData", args, &transfer) &&
         JS_DefineProperty(cx, record, "clipboardData", transfer, JSPROP_ENUMERATE);
}

// Sets the record's members of interface `i`'s fields from `init` (each as it is; undefined: the
// default), as the JS constructors did.
static bool FillFields(JSContext* cx, int i, const char* what, JS::HandleObject init, JS::HandleObject record) {
  if (i == IFACE_ClipboardEvent) return ClipboardEventData(cx, init, record);
  const EventMember* m = EventMembersOf(i);
  JS::RootedValue v(cx);
  for (; m && m->kind != EM_END; m++) {
    if (m->kind != EM_FIELD) continue;
    if (!InitMember(cx, init, m->name, &v)) return false;
    if (v.isUndefined() && !FieldDefault(cx, *m, &v)) return false;
    // MessageEventInit's ports is a sequence<MessagePort>: any iterable, kept as a frozen array
    if (i == IFACE_MessageEvent && !strcmp(m->name, "ports") && init) {
      JS::RootedValue ports(cx);
      if (!JS_GetProperty(cx, init, "ports", &ports)) return false;
      if (!ports.isUndefined()) {
        JS::ForOfIterator it(cx);
        bool ok = ports.isObject();
        if (ok && !it.init(ports, JS::ForOfIterator::AllowNonIterable)) return false;
        if (!ok || !it.valueIsIterable()) {
          return ThrowTypeError(cx, "MessageEvent constructor: 'ports' member of MessageEventInit can't be converted to a sequence.");
        }
        JS::RootedValueVector items(cx);
        JS::RootedValue item(cx);
        for (bool done;;) {
          if (!it.next(&item, &done)) return false;
          if (done) break;
          if (!items.append(item)) return false;
        }
        JS::RootedObject array(cx, JS::NewArrayObject(cx, items));
        if (!array || !JS_FreezeObject(cx, array)) return false;
        v.setObject(*array);
      }
    }
    if ((i == IFACE_MouseEvent || i == IFACE_PointerEvent) && !ConvertMouseMember(cx, what, i, m->name, &v)) return false;
    if ((i == IFACE_DragEvent || i == IFACE_InputEvent) && !strcmp(m->name, "dataTransfer")) {
      std::string member = std::string(what) + ": 'dataTransfer' member of " + kEventNames[i - IFACE_Event] + "Init";
      if (!CheckDataTransfer(cx, v, member.c_str())) return false;
    }
    // PageSwapEventInit's activation is a NavigationActivation?, its and PageRevealEventInit's
    // viewTransition a ViewTransition?
    if (i == IFACE_PageRevealEvent || i == IFACE_PageSwapEvent) {
      const char* member = kEventNames[i - IFACE_Event];
      if (v.isNullOrUndefined()) {
        v.setNull();
      } else if (!v.isObject()) {
        return ThrowTypeError(cx, "%s: '%s' member of %sInit is not an object.", what, m->name, member);
      } else {
        const char* iface = strcmp(m->name, "activation") ? "ViewTransition" : "NavigationActivation";
        JS::RootedString name(cx, JS_NewStringCopyZ(cx, iface));
        if (!name) return false;
        JS::RootedValueArray<2> args(cx);
        args[0].set(v);
        args[1].setString(name);
        JS::RootedValue yes(cx);
        if (!CallMrtHook(cx, "implementsInterface", args, &yes)) return false;
        if (!yes.isTrue()) return ThrowTypeError(cx, "%s: '%s' member of %sInit does not implement interface %s.", what, m->name, member, iface);
      }
    }
    // MediaQueryListEventInit's media is a string, its matches a boolean
    if (i == IFACE_MediaQueryListEvent) {
      if (!strcmp(m->name, "matches")) {
        v.setBoolean(JS::ToBoolean(v));
      } else {
        JSString* s = JS::ToString(cx, v);
        if (!s) return false;
        v.setString(s);
      }
    }
    // CommandEventInit's and ToggleEventInit's source is an Element?, their other members a DOMString
    if (i == IFACE_CommandEvent || i == IFACE_ToggleEvent) {
      std::string source = std::string(what) + ": 'source' member of " + kEventNames[i - IFACE_Event] + "Init";
      if (strcmp(m->name, "source")) {
        JSString* s = JS::ToString(cx, v);
        if (!s) return false;
        v.setString(s);
      } else if (v.isNullOrUndefined()) {
        v.setNull();
      } else if (!v.isObject()) {
        return ThrowTypeError(cx, "%s is not an object.", source.c_str());
      } else {
        uint32_t id = NodeOf(v);
        if (!id || mrt_dom_kind(tJs->host, id) != KIND_ELEMENT) {
          return ThrowTypeError(cx, "%s does not implement interface Element.", source.c_str());
        }
      }
    }
    if (!JS_DefineProperty(cx, record, m->name, v, JSPROP_ENUMERATE)) return false;
  }
  if (i == IFACE_InputEvent && !InputEventTargetRanges(cx, init, record)) return false;
  return true;
}

// Constructs an event of interface `i` (the constructor's steps, for `new` and for createEvent):
// `type` already a string, `init` the dictionary or null, `proto` the new object's prototype.
static bool ConstructEvent(JSContext* cx, int i, const char* what, JS::HandleString type, JS::HandleObject init,
                           JS::HandleObject proto, JS::MutableHandleObject rval) {
  JS::RootedValue v(cx);
  // the members the JS constructors checked before Event's (UIEventInit's view a Window?,
  // the device events' members)
  if (EventIfaceInherits(i, IFACE_UIEvent)) {
    if (!InitMember(cx, init, "view", &v)) return false;
    bool ok = v.isNullOrUndefined();
    if (!ok && v.isObject()) {
      JS::RootedObject view(cx, &v.toObject());
      JS::RootedValue self(cx);
      if (!JS_GetProperty(cx, view, "window", &self)) return false;
      ok = self.isObject() && &self.toObject() == view;
    }
    if (!ok) return ThrowTypeError(cx, "%s: 'view' member of UIEventInit is not an object.", what);
  }
  // (FormDataEventInit's formData is required)
  if (i == IFACE_FormDataEvent) {
    if (!InitMember(cx, init, "formData", &v)) return false;
    if (v.isUndefined()) return ThrowTypeError(cx, "%s: Missing required 'formData' member of FormDataEventInit.", what);
    if (!v.isObject()) return ThrowTypeError(cx, "%s: 'formData' member of FormDataEventInit is not an object.", what);
    JS::RootedValueArray<1> arg(cx);
    arg[0].set(v);
    JS::RootedValue yes(cx);
    if (!CallMrtHook(cx, "isFormData", arg, &yes)) return false;
    if (!yes.isTrue()) return ThrowTypeError(cx, "%s: 'formData' member of FormDataEventInit does not implement interface FormData.", what);
  }
  JS::RootedValueVector special(cx);
  if (i == IFACE_DeviceOrientationEvent &&
      !OrientationFields(cx, init, [&](const char* m) { return std::string(what) + ": '" + m + "' member of DeviceOrientationEventInit"; },
                         &special)) {
    return false;
  }
  if (i == IFACE_DeviceMotionEvent &&
      !MotionFields(cx, init, [&](const char* m) { return std::string(what) + ": '" + m + "' member of DeviceMotionEventInit"; },
                    &special)) {
    return false;
  }
  bool flags[3];
  const char* flagKeys[] = {"bubbles", "cancelable", "composed"};
  for (int k = 0; k < 3; k++) {
    if (!InitMember(cx, init, flagKeys[k], &v)) return false;
    flags[k] = JS::ToBoolean(v);
  }
  JS::RootedObject event(cx);
  if (!NewEventObject(cx, proto, i, type, flags[0], flags[1], flags[2], &event)) return false;
  JS::RootedObject record(cx, EventRecord(event));
  // each interface's fields, Event's children first
  int chain[8], n = 0;
  for (int k = i; k > IFACE_Event && n < 8; k = EventParent(k)) chain[n++] = k;
  if (special.length()) {
    const EventMember* m = EventMembersOf(i);
    for (size_t k = 0; m->kind != EM_END; m++) {
      if (m->kind == EM_FIELD && !JS_DefineProperty(cx, record, m->name, special[k++], JSPROP_ENUMERATE)) return false;
    }
    n = 0;
  }
  while (n > 0) {
    if (!FillFields(cx, chain[--n], what, init, record)) return false;
  }
  if (EventIfaceInherits(i, IFACE_MouseEvent) && !FinishMouseEvent(cx, i, type, record)) return false;
  rval.set(event);
  return true;
}

// The prototype of `newTarget` (Web IDL's "create an object implementing the interface"): its
// "prototype" when that is an object, else interface `i`'s prototype of the current realm.
static bool EventPrototypeFor(JSContext* cx, int i, JS::HandleObject newTarget, JS::MutableHandleObject proto) {
  JS::RootedValue p(cx);
  if (!JS_GetProperty(cx, newTarget, "prototype", &p)) return false;
  if (p.isObject()) {
    proto.set(&p.toObject());
    return true;
  }
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx)), ctor(cx);
  return EnsureInterface(cx, global, i, proto, &ctor);
}

// new <Interface>(type, eventInitDict)
template <int I>
static bool EventConstructor(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  std::string what = std::string(kEventNames[I - IFACE_Event]) + " constructor";
  if (!args.isConstructing()) return ThrowTypeError(cx, "%s: 'new' is required", what.c_str());
  if (args.length() < 1) return ThrowTypeError(cx, "%s: At least 1 argument required, but only 0 passed", what.c_str());
  JS::RootedString type(cx, JS::ToString(cx, args[0]));
  JS::RootedObject init(cx), newTarget(cx, &args.newTarget().toObject()), proto(cx), event(cx);
  if (!type || !EventInitDict(cx, I, args.get(1), what.c_str(), &init) || !EventPrototypeFor(cx, I, newTarget, &proto) ||
      !ConstructEvent(cx, I, what.c_str(), type, init, proto, &event)) {
    return false;
  }
  args.rval().setObject(*event);
  return true;
}

// ---- Event's members ----

static bool Retarget(JSContext* cx, JS::HandleValue a, JS::HandleValue b, JS::MutableHandleValue rval);  // (native_dispatch.h)

// A field's getter: reserved slot 0 the member's name, 1 the interface (an index, or a name for an
// interface the JS defines, defineAttributes).
static bool EventField_get(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject callee(cx, &args.callee());
  JS::RootedValue iface(cx, js::GetFunctionNativeReserved(callee, 1));
  JS::RootedObject record(cx, EventStateChecked(cx, args.thisv(), iface, CalleeLabel(cx, callee).c_str()));
  if (!record) return false;
  JS::RootedString key(cx, js::GetFunctionNativeReserved(callee, 0).toString());
  JS::RootedId id(cx);
  if (!JS_StringToId(cx, key, &id) || !JS_GetPropertyById(cx, record, id, args.rval())) return false;
  // (CommandEvent::GetSource and ToggleEvent::GetSource: what the current target may see of a button in a shadow tree)
  if (iface.isInt32() && (iface.toInt32() == IFACE_CommandEvent || iface.toInt32() == IFACE_ToggleEvent) && args.rval().isObject()) {
    JS::RootedValue source(cx, args.rval()), current(cx);
    if (!RecordGet(cx, record, "currentTarget", &current) || !Retarget(cx, source, current, args.rval())) return false;
  }
  return JS_WrapValue(cx, args.rval());
}
static JSObject* NewFieldGetter(JSContext* cx, const char* name, JS::HandleValue iface) {
  std::string label = std::string("get ") + name;
  JSFunction* fun = js::NewFunctionWithReserved(cx, EventField_get, 0, 0, label.c_str());
  if (!fun) return nullptr;
  JSString* atom = JS_AtomizeString(cx, name);
  if (!atom) return nullptr;
  JSObject* obj = JS_GetFunctionObject(fun);
  js::SetFunctionNativeReserved(obj, 0, JS::StringValue(atom));
  js::SetFunctionNativeReserved(obj, 1, iface);
  return obj;
}

// [LegacyUnforgeable] isTrusted: reserved slot 0 the getter's interface.
static bool EventIsTrusted_get(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedValue iface(cx, js::GetFunctionNativeReserved(&args.callee(), 0));
  JS::RootedObject record(cx, EventStateChecked(cx, args.thisv(), iface, "get isTrusted"));
  return record && RecordGet(cx, record, "isTrusted", args.rval());
}

// The path as the current target may see it: without the nodes of closed shadow trees it is not in,
// from the closed roots and closed trees' slots marked when the path was built (DOM
// #dom-event-composedpath; Gecko's EventDispatcher::GetComposedPathFor).
static bool Event_composedPath(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  JS::RootedObject record(cx, ReceiverRecord(args));
  JS::RootedValue current(cx), pathValue(cx), rootsValue(cx), slotsValue(cx), v(cx);
  JS::RootedValueVector out(cx);
  if (!RecordGet(cx, record, "currentTarget", &current) || !RecordGet(cx, record, "_path", &pathValue) ||
      !RecordGet(cx, record, "_closedRoot", &rootsValue) || !RecordGet(cx, record, "_closedSlot", &slotsValue)) {
    return false;
  }
  uint32_t length = 0;
  JS::RootedObject path(cx, pathValue.isObject() ? &pathValue.toObject() : nullptr);
  if (path && !JS::GetArrayLength(cx, path, &length)) return false;
  if (JS::ToBoolean(current) && length > 0) {
    JS::RootedValueVector items(cx);
    std::vector<uint8_t> root(length), slot(length);
    JS::RootedObject roots(cx, rootsValue.isObject() ? &rootsValue.toObject() : nullptr);
    JS::RootedObject slots(cx, slotsValue.isObject() ? &slotsValue.toObject() : nullptr);
    for (uint32_t k = 0; k < length; k++) {
      if (!JS_GetElement(cx, path, k, &v) || !items.append(v)) return false;
      if (roots) {
        if (!JS_GetElement(cx, roots, k, &v)) return false;
        root[k] = v.isTrue();
      }
      if (slots) {
        if (!JS_GetElement(cx, slots, k, &v)) return false;
        slot[k] = v.isTrue();
      }
    }
    int at = 0, level = 0;
    for (int k = int(length) - 1; k >= 0; k--) {
      if (root[k]) level++;
      if (items[k] == current) {
        at = k;
        break;
      }
      if (slot[k]) level--;
      if (k == 0) level = 0;
    }
    JS::RootedValueVector before(cx);
    int max = level, cur = level;
    for (int k = at - 1; k >= 0; k--) {
      if (root[k]) cur++;
      if (cur <= max && !before.append(items[k])) return false;
      if (slot[k]) {
        cur--;
        if (cur < max) max = cur;
      }
    }
    for (size_t k = before.length(); k > 0; k--) {
      if (!out.append(before[k - 1])) return false;
    }
    if (!out.append(current)) return false;
    max = cur = level;
    for (int k = at + 1; k < int(length); k++) {
      if (slot[k]) cur++;
      if (cur <= max && !out.append(items[k])) return false;
      if (root[k]) {
        cur--;
        if (cur < max) max = cur;
      }
    }
  }
  for (size_t k = 0; k < out.length(); k++) {
    if (!JS_WrapValue(cx, out[k])) return false;
  }
  JSObject* array = JS::NewArrayObject(cx, out);
  if (!array) return false;
  args.rval().setObject(*array);
  return true;
}

static bool Event_stopPropagation(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  args.rval().setUndefined();
  return RecordSetBool(cx, record, "_stop", true);
}
static bool Event_stopImmediatePropagation(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  args.rval().setUndefined();
  return RecordSetBool(cx, record, "_stop", true) && RecordSetBool(cx, record, "_stopNow", true);
}

// Event::PreventDefaultInternal: nothing in a passive listener but a console warning once (the
// member's window's, prelude.js's __mrt.warnPassive)
static bool PreventDefault(JSContext* cx, JS::HandleObject callee, JS::HandleObject record) {
  bool passive, cancelable;
  if (!RecordTruthy(cx, record, "_inPassiveListener", &passive)) return false;
  if (passive) {
    JSAutoRealm ar(cx, callee);
    JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
    JS::RootedValue mrt(cx), fn(cx), ignored(cx);
    JS::RootedValueArray<1> hookArgs(cx);
    if (!JS_GetProperty(cx, global, "__mrt", &mrt) || !mrt.isObject()) return true;
    JS::RootedObject mrtObj(cx, &mrt.toObject());
    if (!JS_GetProperty(cx, mrtObj, "warnPassive", &fn) || !fn.isObject() || !RecordGet(cx, record, "type", hookArgs[0]) ||
        !JS_WrapValue(cx, hookArgs[0])) {
      return false;
    }
    return JS_CallFunctionValue(cx, mrtObj, fn, hookArgs, &ignored);
  }
  if (!RecordTruthy(cx, record, "cancelable", &cancelable)) return false;
  return !cancelable || RecordSetBool(cx, record, "defaultPrevented", true);
}
static bool Event_preventDefault(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args)), callee(cx, &args.callee());
  args.rval().setUndefined();
  return PreventDefault(cx, callee, record);
}

// What an init method makes `composed`: true for the types Gecko knows of the event's interface
// (WidgetEvent::SetDefaultComposed; a constructor takes it from its dictionary instead).
static bool DefaultComposed(JSContext* cx, int leaf, JS::HandleString type, bool* composed) {
  static const struct {
    int iface;   // the first one the event's inherits from decides
    std::initializer_list<const char*> types;
  } kComposed[] = {
      {IFACE_PointerEvent, {"pointerrawupdate", "pointermove", "click", "auxclick", "contextmenu", "pointerdown", "pointerup", "pointercancel",
                            "pointerover", "pointerout", "gotpointercapture", "lostpointercapture"}},
      {IFACE_WheelEvent, {"wheel"}},
      {IFACE_DragEvent, {"drag", "dragend", "dragenter", "dragexit", "dragleave", "dragover", "dragstart", "drop"}},
      {IFACE_MouseEvent, {"dblclick", "mousedown", "mouseup", "mouseover", "mouseout", "mousemove", "click", "auxclick", "contextmenu"}},
      {IFACE_KeyboardEvent, {"keydown", "keyup", "keypress"}},
      {IFACE_CompositionEvent, {"compositionstart", "compositionupdate", "compositionend"}},
      {IFACE_FocusEvent, {"blur", "focus", "focusout", "focusin"}},
      {IFACE_InputEvent, {"input", "beforeinput"}},
      {IFACE_TouchEvent, {"touchstart", "touchend", "touchmove", "touchcancel"}},
      {IFACE_TextEvent, {}},
      {IFACE_UIEvent, {"DOMFocusIn", "DOMFocusOut", "DOMActivate"}}};
  // (every type of a ClipboardEvent)
  *composed = EventIfaceInherits(leaf, IFACE_ClipboardEvent);
  if (*composed) return true;
  JSLinearString* s = JS_EnsureLinearString(cx, type);
  if (!s) return false;
  for (const auto& c : kComposed) {
    if (!EventIfaceInherits(leaf, c.iface)) continue;
    for (const char* t : c.types) if (JS_LinearStringEqualsAscii(s, t)) *composed = true;
    break;
  }
  return true;
}

// Event::InitEvent: nothing while the event is being dispatched; otherwise the type and flags anew,
// the stop and canceled flags cleared and the target forgotten. False with *done when dispatching.
static bool InitEventSteps(JSContext* cx, int leaf, JS::HandleObject record, JS::HandleValue type, JS::HandleValue bubbles,
                           JS::HandleValue cancelable) {
  bool dispatching;
  if (!RecordTruthy(cx, record, "_dispatching", &dispatching)) return false;
  if (dispatching) return true;
  JS::RootedValue v(cx);
  JS::RootedString typeString(cx, JS::ToString(cx, type));
  bool composed;
  if (!typeString || !DefaultComposed(cx, leaf, typeString, &composed)) return false;
  v.setString(typeString);
  if (!RecordSetBool(cx, record, "_initialized", true) || !RecordSetBool(cx, record, "composed", composed) || !RecordSet(cx, record, "type", v) ||
      !RecordSetBool(cx, record, "bubbles", JS::ToBoolean(bubbles)) ||
      !RecordSetBool(cx, record, "cancelable", JS::ToBoolean(cancelable)) ||
      !RecordSetBool(cx, record, "defaultPrevented", false) || !RecordSetBool(cx, record, "_stop", false) ||
      !RecordSetBool(cx, record, "_stopNow", false)) {
    return false;
  }
  // (a click that activated something and so activates nothing any more: bridge.js, setClickFlag)
  bool consumed;
  if (!RecordTruthy(cx, record, "_consumed", &consumed) || (consumed && !RecordSetBool(cx, record, "_consumed", false))) return false;
  v.setNull();
  return RecordSet(cx, record, "target", v);
}
static bool Event_initEvent(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  args.rval().setUndefined();
  return InitEventSteps(cx, ReceiverLeaf(args), record, args.get(0), args.get(1), args.get(2));
}

// Whether the event is being dispatched (the init methods do nothing then).
static bool Dispatching(JSContext* cx, JS::HandleObject record, bool* yes) { return RecordTruthy(cx, record, "_dispatching", yes); }

// Event.webidl's legacy and Gecko members (GAPS B237): srcElement, returnValue, cancelBubble,
// originalTarget and explicitOriginalTarget (the target before retargeting: the path's first node
// while it has one)
static bool Event_getSrcElement(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  return RecordGet(cx, record, "target", args.rval()) && JS_WrapValue(cx, args.rval());
}
static bool Event_getReturnValue(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  bool prevented;
  if (!RecordTruthy(cx, record, "defaultPrevented", &prevented)) return false;
  args.rval().setBoolean(!prevented);
  return true;
}
static bool Event_setReturnValue(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args)), callee(cx, &args.callee());
  bool value = JS::ToBoolean(args.get(0));
  args.rval().setUndefined();
  return value || PreventDefault(cx, callee, record);
}
static bool Event_getCancelBubble(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  return RecordGet(cx, record, "_stop", args.rval());
}
static bool Event_setCancelBubble(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  bool value = JS::ToBoolean(args.get(0));
  args.rval().setUndefined();
  return !value || RecordSetBool(cx, record, "_stop", true);
}
static bool Event_getOriginalTarget(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  JS::RootedValue path(cx);
  uint32_t length = 0;
  if (!RecordGet(cx, record, "_path", &path)) return false;
  JS::RootedObject pathObj(cx, path.isObject() ? &path.toObject() : nullptr);
  if (pathObj && !JS::GetArrayLength(cx, pathObj, &length)) return false;
  if (length ? !JS_GetElement(cx, pathObj, 0, args.rval()) : !RecordGet(cx, record, "target", args.rval())) return false;
  return JS_WrapValue(cx, args.rval());
}

static const NativeConst kEventConsts[] = {{"NONE", 0},     {"CAPTURING_PHASE", 1}, {"AT_TARGET", 2},  {"BUBBLING_PHASE", 3},
                                           {"ALT_MASK", 1}, {"CONTROL_MASK", 2},    {"SHIFT_MASK", 4}, {"META_MASK", 8},
                                           {nullptr, 0}};
static const EventMember kEventMembers[] = {
    EV_FN("composedPath", Event_composedPath, 0, 0),
    EV_FN("stopPropagation", Event_stopPropagation, 0, 0),
    EV_FN("stopImmediatePropagation", Event_stopImmediatePropagation, 0, 0),
    EV_FN("preventDefault", Event_preventDefault, 0, 0),
    EV_FN("initEvent", Event_initEvent, 1, 1),
    EV_FIELD("type", D_EMPTY), EV_FIELD("target", D_NULL), EV_FIELD("currentTarget", D_NULL), EV_FIELD("eventPhase", D_ZERO),
    EV_FIELD("bubbles", D_FALSE), EV_FIELD("cancelable", D_FALSE), EV_FIELD("defaultPrevented", D_FALSE),
    EV_FIELD("composed", D_FALSE), EV_FIELD("timeStamp", D_ZERO),
    EV_ACCESSOR("srcElement", Event_getSrcElement, nullptr),
    EV_ACCESSOR("returnValue", Event_getReturnValue, Event_setReturnValue),
    EV_ACCESSOR("cancelBubble", Event_getCancelBubble, Event_setCancelBubble),
    EV_ACCESSOR("originalTarget", Event_getOriginalTarget, nullptr),
    EV_ACCESSOR("explicitOriginalTarget", Event_getOriginalTarget, nullptr),
    EV_CONST("NONE", 0), EV_CONST("CAPTURING_PHASE", 1), EV_CONST("AT_TARGET", 2), EV_CONST("BUBBLING_PHASE", 3),
    EV_CONST("ALT_MASK", 1), EV_CONST("CONTROL_MASK", 2), EV_CONST("SHIFT_MASK", 4), EV_CONST("META_MASK", 8),
    EV_END};

// ---- the init methods ----

// Number(v) | 0, undefined giving `dflt`
static bool Int32Arg(JSContext* cx, JS::HandleValue v, int32_t dflt, JS::MutableHandleValue rval) {
  int32_t n = dflt;
  if (!v.isUndefined() && !JS::ToInt32(cx, v, &n)) return false;
  rval.setInt32(n);
  return true;
}
static JS::Value OrNull(JS::HandleValue v) { return v.isUndefined() ? JS::NullValue() : v.get(); }

// CustomEvent::InitCustomEvent (a Gecko-specific deprecated method)
static bool CustomEvent_initCustomEvent(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  args.rval().setUndefined();
  bool dispatching;
  if (!Dispatching(cx, record, &dispatching)) return false;
  if (dispatching) return true;
  JS::RootedValue detail(cx, OrNull(args.get(3)));
  return InitEventSteps(cx, ReceiverLeaf(args), record, args.get(0), args.get(1), args.get(2)) && RecordSet(cx, record, "detail", detail);
}

// UIEvent::InitUIEvent: the WebIDL long argument ToInt32
static bool InitUIEventSteps(JSContext* cx, JS::HandleObject record, const JS::CallArgs& args, JS::HandleValue detailArg) {
  JS::RootedValue view(cx, OrNull(args.get(3))), detail(cx);
  return Int32Arg(cx, detailArg, 0, &detail) && InitEventSteps(cx, ReceiverLeaf(args), record, args.get(0), args.get(1), args.get(2)) &&
         RecordSet(cx, record, "view", view) && RecordSet(cx, record, "detail", detail);
}
static bool UIEvent_initUIEvent(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  args.rval().setUndefined();
  bool dispatching;
  if (!Dispatching(cx, record, &dispatching)) return false;
  return dispatching || InitUIEventSteps(cx, record, args, args.get(4));
}

// Whether the event is a click with no position (Gecko's mIsPositionless: element.click()'s, set by
// bridge.js's click()), whose coordinates are all 0, also once a script has initialized it anew.
static bool Positionless(JSContext* cx, JS::HandleObject record, bool* yes) { return RecordTruthy(cx, record, "_positionless", yes); }

// MouseEvent::InitMouseEvent (button a short)
static bool InitMouseEventSteps(JSContext* cx, JS::HandleObject record, const JS::CallArgs& args) {
  if (!InitUIEventSteps(cx, record, args, args.get(4))) return false;
  JS::RootedValue v(cx);
  const char* coords[] = {"screenX", "screenY", "clientX", "clientY"};
  bool positionless;
  if (!Positionless(cx, record, &positionless)) return false;
  for (int k = 0; k < 4; k++) {
    if (!Int32Arg(cx, args.get(5 + k), 0, &v)) return false;
    if (positionless) v.setInt32(0);
    if (!RecordSet(cx, record, coords[k], v)) return false;
  }
  const char* keys[] = {"ctrlKey", "altKey", "shiftKey", "metaKey"};
  for (int k = 0; k < 4; k++) {
    if (!RecordSetBool(cx, record, keys[k], JS::ToBoolean(args.get(9 + k)))) return false;
  }
  if (!Int32Arg(cx, args.get(13), 0, &v)) return false;
  v.setInt32(int16_t(v.toInt32()));
  if (!RecordSet(cx, record, "button", v)) return false;
  v.set(OrNull(args.get(14)));
  if (!RecordSet(cx, record, "relatedTarget", v) || !RecordGet(cx, record, "type", &v)) return false;
  JS::RootedString type(cx, v.toString());
  bool fractions;
  if (!UsesFractions(cx, ReceiverLeaf(args), type, &fractions) || !RecordSetBool(cx, record, "_fractions", fractions)) return false;
  // (a tab's value of what the getters compute from the members above no longer holds. Its pageX and
  // pageY do: Gecko keeps the page point of an event it dispatched, MouseEvent::DuplicatePrivateData)
  if (!RecordGet(cx, record, "fixed", &v)) return false;
  if (!v.isObject()) return true;
  JS::RootedObject fixed(cx, &v.toObject());
  for (const char* key : {"x", "y", "offsetX", "offsetY", "which"}) {
    if (!JS_DeleteProperty(cx, fixed, key)) return false;
  }
  return true;
}
static bool MouseEvent_initMouseEvent(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  args.rval().setUndefined();
  bool dispatching;
  if (!Dispatching(cx, record, &dispatching)) return false;
  return dispatching || InitMouseEventSteps(cx, record, args);
}
// initNSMouseEvent: initMouseEvent with the first 15 arguments, then the pressure (a float) and the
// input source (an unsigned short). The pointerType of an event the browser made (`_widget`, bridge.js)
// follows the source; a script's keeps the one it was given.
static bool MouseEvent_initNSMouseEvent(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  args.rval().setUndefined();
  double pressure = 0;
  int32_t source = 0;
  if (!args.get(15).isUndefined() && !JS::ToNumber(cx, args.get(15), &pressure)) return false;
  pressure = static_cast<float>(pressure);
  if (!std::isfinite(pressure)) return ThrowTypeError(cx, "MouseEvent.initNSMouseEvent: Argument 16 is not a finite floating-point value.");
  if (!args.get(16).isUndefined() && !JS::ToInt32(cx, args.get(16), &source)) return false;
  source = uint16_t(source);
  bool dispatching, widget;
  if (!Dispatching(cx, record, &dispatching)) return false;
  if (dispatching) return true;
  JS::RootedValue v(cx, JS::NumberValue(pressure));
  if (!InitMouseEventSteps(cx, record, args) || !RecordSet(cx, record, "mozPressure", v)) return false;
  bool pointer = EventIfaceInherits(ReceiverLeaf(args), IFACE_PointerEvent);
  if (pointer && !RecordSet(cx, record, "pressure", v)) return false;
  v.setInt32(source);
  if (!RecordSet(cx, record, "mozInputSource", v) || !RecordTruthy(cx, record, "_widget", &widget)) return false;
  if (!pointer || !widget) return true;
  JSString* s = JS_NewStringCopyZ(cx, source == 1 ? "mouse" : source == 2 ? "pen" : source == 5 ? "touch" : "");
  if (!s) return false;
  v.setString(s);
  return RecordSet(cx, record, "pointerType", v);
}

// KeyboardEvent::InitKeyboardEventJS (the location an unsigned long)
static bool KeyboardEvent_initKeyboardEvent(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  args.rval().setUndefined();
  bool dispatching;
  if (!Dispatching(cx, record, &dispatching)) return false;
  if (dispatching) return true;
  if (!InitUIEventSteps(cx, record, args, JS::UndefinedHandleValue)) return false;
  JS::RootedValue v(cx);
  JS::RootedString key(cx, args.get(4).isUndefined() ? JS_GetEmptyString(cx) : JS::ToString(cx, args.get(4)));
  if (!key) return false;
  v.setString(key);
  uint32_t location = 0;
  if (!RecordSet(cx, record, "key", v) || (!args.get(5).isUndefined() && !JS::ToUint32(cx, args.get(5), &location))) return false;
  v.setNumber(location);
  if (!RecordSet(cx, record, "location", v)) return false;
  const char* keys[] = {"ctrlKey", "altKey", "shiftKey", "metaKey"};
  for (int k = 0; k < 4; k++) {
    if (!RecordSetBool(cx, record, keys[k], JS::ToBoolean(args.get(6 + k)))) return false;
  }
  return true;
}

// CompositionEvent::InitCompositionEvent (its data a DOMString?, null by default)
static bool CompositionEvent_initCompositionEvent(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  args.rval().setUndefined();
  bool dispatching;
  if (!Dispatching(cx, record, &dispatching)) return false;
  if (dispatching) return true;
  if (!InitUIEventSteps(cx, record, args, JS::UndefinedHandleValue)) return false;
  JS::RootedValue data(cx, JS::NullValue());
  if (!args.get(4).isNullOrUndefined()) {
    JSString* s = JS::ToString(cx, args[4]);
    if (!s) return false;
    data.setString(s);
  }
  return RecordSet(cx, record, "data", data);
}

static bool DragEvent_initDragEvent(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  args.rval().setUndefined();
  if (!CheckDataTransfer(cx, args.get(15), "DragEvent.initDragEvent: Argument 16")) return false;
  bool dispatching;
  if (!Dispatching(cx, record, &dispatching)) return false;
  if (dispatching) return true;
  JS::RootedValue dataTransfer(cx, OrNull(args.get(15)));
  return InitMouseEventSteps(cx, record, args) && RecordSet(cx, record, "dataTransfer", dataTransfer);
}

// TextEvent's initTextEvent (its data defaults to the string "undefined", TextEvent.webidl)
static bool TextEvent_initTextEvent(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  args.rval().setUndefined();
  bool dispatching;
  if (!Dispatching(cx, record, &dispatching)) return false;
  if (dispatching) return true;
  if (!InitUIEventSteps(cx, record, args, JS::UndefinedHandleValue)) return false;
  JS::RootedString data(cx, args.get(4).isUndefined() ? JS_NewStringCopyZ(cx, "undefined") : JS::ToString(cx, args.get(4)));
  if (!data) return false;
  JS::RootedValue v(cx, JS::StringValue(data));
  return RecordSet(cx, record, "data", v);
}

// BeforeUnloadEvent's own DOMString returnValue (an onbeforeunload handler's string result goes into
// it, prelude.js's _beforeUnload)
static bool BeforeUnloadEvent_getReturnValue(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  return RecordGet(cx, record, "returnValue", args.rval());
}
static bool BeforeUnloadEvent_setReturnValue(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  if (args.length() < 1) {
    return ThrowTypeError(cx, "BeforeUnloadEvent.returnValue setter: At least 1 argument required, but only 0 passed");
  }
  JS::RootedString s(cx, JS::ToString(cx, args[0]));
  if (!s) return false;
  JS::RootedValue v(cx, JS::StringValue(s));
  args.rval().setUndefined();
  return RecordSet(cx, record, "returnValue", v);
}

// The device events' init methods: the generated ones (InitEvent, then the members; orientation's
// even while dispatching)
static bool AssignFields(JSContext* cx, int i, JS::HandleObject record, JS::HandleValueVector values) {
  const EventMember* m = EventMembersOf(i);
  for (size_t k = 0; m->kind != EM_END; m++) {
    if (m->kind == EM_FIELD && !RecordSet(cx, record, m->name, values[k++])) return false;
  }
  return true;
}
// The init method's arguments 3.. as an object with the members' names, for the shared conversion
static JSObject* ArgsObject(JSContext* cx, const JS::CallArgs& args, std::initializer_list<const char*> keys) {
  JS::RootedObject o(cx, JS_NewPlainObject(cx));
  if (!o) return nullptr;
  unsigned k = 3;
  for (const char* key : keys) {
    if (!JS_DefineProperty(cx, o, key, args.get(k++), JSPROP_ENUMERATE)) return nullptr;
  }
  return o;
}
static bool DeviceOrientationEvent_init(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  args.rval().setUndefined();
  JS::RootedObject src(cx, ArgsObject(cx, args, {"alpha", "beta", "gamma", "absolute"}));
  JS::RootedValueVector values(cx);
  if (!src || !OrientationFields(cx, src, [](const char* m) { return std::string("DeviceOrientationEvent.initDeviceOrientationEvent: '") + m + "'"; },
                                 &values)) {
    return false;
  }
  return InitEventSteps(cx, ReceiverLeaf(args), record, args.get(0), args.get(1), args.get(2)) &&
         AssignFields(cx, IFACE_DeviceOrientationEvent, record, values);
}
static bool DeviceMotionEvent_init(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  JS::RootedObject record(cx, ReceiverRecord(args));
  args.rval().setUndefined();
  JS::RootedObject src(cx, ArgsObject(cx, args, {"acceleration", "accelerationIncludingGravity", "rotationRate", "interval"}));
  JS::RootedValueVector values(cx);
  if (!src || !MotionFields(cx, src, [](const char* m) { return std::string("DeviceMotionEvent.initDeviceMotionEvent: '") + m + "'"; },
                            &values)) {
    return false;
  }
  bool dispatching;
  if (!Dispatching(cx, record, &dispatching)) return false;
  if (dispatching) return true;
  return InitEventSteps(cx, ReceiverLeaf(args), record, args.get(0), args.get(1), args.get(2)) && AssignFields(cx, IFACE_DeviceMotionEvent, record, values);
}

// ---- UIEvent's and MouseEvent's computed members ----
//
// The rest of UIEvent.webidl and MouseEvent.webidl as Gecko has them (B237): which, layerX/layerY
// (the page point for a trusted event, 0 for a script's), rangeParent/rangeOffset, pageX/pageY (the
// client point plus the view's scroll position), x/y, offsetX/offsetY (from the target's padding box
// as it is now), mozPressure, mozInputSource, getModifierState. A trusted input event may carry
// the tab's values of these (setFields' `fixed`), which the getters return instead (offsetX and offsetY
// only where layout has no answer).

// The receiver's `fixed` value of `key`, if it has one.
static bool FixedValue(JSContext* cx, const JS::CallArgs& args, const char* key, bool* found) {
  *found = false;
  JS::RootedObject record(cx, ReceiverRecord(args));
  JS::RootedValue fixed(cx);
  if (!RecordGet(cx, record, "fixed", &fixed)) return false;
  if (!fixed.isObject()) return true;
  JS::RootedObject fixedObj(cx, &fixed.toObject());
  if (!JS_HasProperty(cx, fixedObj, key, found)) return false;
  return !*found || (JS_GetProperty(cx, fixedObj, key, args.rval()) && JS_WrapValue(cx, args.rval()));
}

// a + b with JS's + (a string on either side concatenates)
static bool JsAdd(JSContext* cx, JS::HandleValue a, JS::HandleValue b, JS::MutableHandleValue rval) {
  if (a.isString() || b.isString()) {
    JS::RootedString sa(cx, JS::ToString(cx, a)), sb(cx, sa ? JS::ToString(cx, b) : nullptr);
    JSString* s = sb ? JS_ConcatStrings(cx, sa, sb) : nullptr;
    if (!s) return false;
    rval.setString(s);
    return true;
  }
  double x, y;
  if (!JS::ToNumber(cx, a, &x) || !JS::ToNumber(cx, b, &y)) return false;
  rval.setNumber(x + y);
  return true;
}
static bool GetMember(JSContext* cx, JS::HandleValue obj, const char* key, JS::MutableHandleValue rval) {
  rval.setUndefined();
  if (!obj.isObject()) return true;
  JS::RootedObject o(cx, &obj.toObject());
  return JS_GetProperty(cx, o, key, rval);
}

// A computed coordinate as Gecko gives it: rounded, unless the event's may have parts of pixels.
static bool RoundPoint(JSContext* cx, JS::HandleObject record, JS::MutableHandleValue rval) {
  bool fractions;
  if (!RecordTruthy(cx, record, "_fractions", &fractions)) return false;
  if (!fractions && rval.isDouble()) rval.setNumber(std::floor(rval.toDouble() + 0.5));
  return true;
}

// page(e, axis): e.clientX + the view's scrollX (the view when it has one, else the member's window);
// 0 for a click with no position
static bool PagePoint(JSContext* cx, const JS::CallArgs& args, bool x, JS::MutableHandleValue rval) {
  JS::RootedObject record(cx, ReceiverRecord(args));
  bool positionless;
  if (!Positionless(cx, record, &positionless)) return false;
  if (positionless) {
    rval.setInt32(0);
    return true;
  }
  JS::RootedValue client(cx), view(cx), scroll(cx);
  if (!GetMember(cx, args.thisv(), x ? "clientX" : "clientY", &client) || !GetMember(cx, args.thisv(), "view", &view)) return false;
  bool useView = false;
  if (JS::ToBoolean(view)) {
    if (!GetMember(cx, view, "scrollX", &scroll)) return false;
    useView = !scroll.isUndefined();
  }
  if (!useView) view.setObject(*JS::CurrentGlobalOrNull(cx));
  return GetMember(cx, view, x ? "scrollX" : "scrollY", &scroll) && JsAdd(cx, client, scroll, rval) && RoundPoint(cx, record, rval);
}

template <bool X>
static bool MouseEvent_getPage(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  bool found;
  if (!FixedValue(cx, args, X ? "pageX" : "pageY", &found)) return false;
  return found || PagePoint(cx, args, X, args.rval());
}
template <bool X>
static bool UIEvent_getLayer(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  bool found;
  if (!FixedValue(cx, args, X ? "layerX" : "layerY", &found)) return false;
  if (found) return true;
  JS::RootedValue trusted(cx);
  if (!GetMember(cx, args.thisv(), "isTrusted", &trusted)) return false;
  if (!JS::ToBoolean(trusted)) {
    args.rval().setInt32(0);
    return true;
  }
  return PagePoint(cx, args, X, args.rval());
}
// mozPressure and mozInputSource: the record's, set as the event was made or initialized
template <bool Pressure>
static bool MouseEvent_getSource(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject record(cx, ReceiverRecord(args));
  return RecordGet(cx, record, Pressure ? "mozPressure" : "mozInputSource", args.rval());
}
// a getter returning a constant, unless the event has a fixed value
template <int Kind>
static bool UIEvent_getConstant(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  static const char* const kKeys[] = {"which", "rangeParent", "rangeOffset"};
  bool found;
  if (!FixedValue(cx, args, kKeys[Kind], &found)) return false;
  if (!found) {
    if (Kind == 1) args.rval().setNull();
    else args.rval().setInt32(0);
  }
  return true;
}
// MouseEvent::Which: button + 1
static bool MouseEvent_getWhich(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  bool found;
  if (!FixedValue(cx, args, "which", &found)) return false;
  if (found) return true;
  JS::RootedValue button(cx), one(cx, JS::Int32Value(1));
  return GetMember(cx, args.thisv(), "button", &button) && JsAdd(cx, button, one, args.rval());
}
template <bool X>
static bool MouseEvent_getXY(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  bool found;
  if (!FixedValue(cx, args, X ? "x" : "y", &found)) return false;
  return found || GetMember(cx, args.thisv(), X ? "clientX" : "clientY", args.rval());
}

// Event::GetOffsetCoords: from the target's padding box as layout has it now (mrt_layout's
// GetOffsetCoords), or the page point while the event has no target; 0 for a target without a box and
// for a click with no position.
//
// The tab's value (`fixed`) is right also where the runtime's layout is not the tab's, as in a box only
// the tab scrolled. It is moved by what layout has moved since the event came (`offsetBaseX` and
// `offsetBaseY`, bridge.js's keepOffsetBase), and kept where layout cannot tell.
template <bool X>
static bool MouseEvent_getOffset(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  JS::RootedObject record(cx, ReceiverRecord(args));
  bool positionless;
  if (!Positionless(cx, record, &positionless)) return false;
  JS::RootedValue target(cx), clientX(cx), clientY(cx);
  if (!GetMember(cx, args.thisv(), "target", &target)) return false;
  if (!positionless && target.isNullOrUndefined()) return PagePoint(cx, args, X, args.rval());
  args.rval().setInt32(0);
  uint32_t node = positionless ? 0 : NodeOf(target);
  if (!node) return true;
  double x, y;
  if (!GetMember(cx, args.thisv(), "clientX", &clientX) || !GetMember(cx, args.thisv(), "clientY", &clientY) || !JS::ToNumber(cx, clientX, &x) ||
      !JS::ToNumber(cx, clientY, &y)) {
    return false;
  }
  char point[64];
  snprintf(point, sizeof point, "%.17g %.17g", x, y);
  const char* out = nullptr;
  size_t len = 0;
  mrt_dom_computed_style(tJs->host, node, 12, "", 0, point, strlen(point), &out, &len);
  std::string offset(out, len);
  if (offset == "none") return true;
  size_t space = offset.find(' ');
  bool measured = space != std::string::npos, fromTab, hasBase = false;
  double now = measured ? strtod(offset.c_str() + (X ? 0 : space + 1), nullptr) : X ? x : y;
  if (!FixedValue(cx, args, X ? "offsetX" : "offsetY", &fromTab)) return false;
  if (fromTab) {
    double tab, base = 0;
    if (!JS::ToNumber(cx, args.rval(), &tab)) return false;
    if (measured) {
      if (!FixedValue(cx, args, X ? "offsetBaseX" : "offsetBaseY", &hasBase)) return false;
      if (hasBase && !JS::ToNumber(cx, args.rval(), &base)) return false;
    }
    JS::RootedValue rounded(cx, JS::DoubleValue(base));
    if (!RoundPoint(cx, record, &rounded)) return false;
    // (where layout agreed with the tab, its own value has the parts of pixels a rounded one lost)
    if (!hasBase || now == base) now = tab;
    else if (std::fabs(rounded.toNumber() - tab) > 0.02) now = tab + now - base;
  }
  args.rval().setNumber(now);
  return RoundPoint(cx, record, args.rval());
}

// getModifierState over the four modifier flags
static bool MouseEvent_getModifierState(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedString key(cx, JS::ToString(cx, args[0]));
  if (!key) return false;
  static const char* const kModifiers[][2] = {{"Alt", "altKey"}, {"Control", "ctrlKey"}, {"Shift", "shiftKey"}, {"Meta", "metaKey"}};
  JSLinearString* linear = JS_EnsureLinearString(cx, key);
  if (!linear) return false;
  args.rval().setBoolean(false);
  for (auto& m : kModifiers) {
    if (JS_LinearStringEqualsAscii(linear, m[0])) {
      JS::RootedValue v(cx);
      if (!GetMember(cx, args.thisv(), m[1], &v)) return false;
      args.rval().setBoolean(JS::ToBoolean(v));
    }
  }
  return true;
}

// ---- the subclasses' members ----

static const NativeConst kUIEventConsts[] = {{"SCROLL_PAGE_UP", -32768}, {"SCROLL_PAGE_DOWN", 32768}, {nullptr, 0}};
static const NativeConst kMouseEventConsts[] = {{"MOZ_SOURCE_UNKNOWN", 0}, {"MOZ_SOURCE_MOUSE", 1},  {"MOZ_SOURCE_PEN", 2},
                                                {"MOZ_SOURCE_ERASER", 3},  {"MOZ_SOURCE_CURSOR", 4}, {"MOZ_SOURCE_TOUCH", 5},
                                                {"MOZ_SOURCE_KEYBOARD", 6}, {nullptr, 0}};

static const EventMember kCustomEventMembers[] = {EV_FN("initCustomEvent", CustomEvent_initCustomEvent, 1, 1), EV_FIELD("detail", D_NULL),
                                                  EV_END};
static const EventMember kUIEventMembers[] = {
    EV_FIELD("view", D_NULL), EV_FIELD("detail", D_ZERO), EV_FN("initUIEvent", UIEvent_initUIEvent, 1, 1),
    EV_ACCESSOR("which", UIEvent_getConstant<0>, nullptr), EV_ACCESSOR("layerX", UIEvent_getLayer<true>, nullptr),
    EV_ACCESSOR("layerY", UIEvent_getLayer<false>, nullptr), EV_ACCESSOR("rangeParent", UIEvent_getConstant<1>, nullptr),
    EV_ACCESSOR("rangeOffset", UIEvent_getConstant<2>, nullptr), EV_CONST("SCROLL_PAGE_UP", -32768),
    EV_CONST("SCROLL_PAGE_DOWN", 32768), EV_END};
static const EventMember kMouseEventMembers[] = {
    EV_FIELD("clientX", D_ZERO), EV_FIELD("clientY", D_ZERO), EV_FIELD("screenX", D_ZERO), EV_FIELD("screenY", D_ZERO),
    EV_FIELD("button", D_ZERO), EV_FIELD("buttons", D_ZERO), EV_FIELD("ctrlKey", D_FALSE), EV_FIELD("shiftKey", D_FALSE),
    EV_FIELD("altKey", D_FALSE), EV_FIELD("metaKey", D_FALSE), EV_FIELD("relatedTarget", D_NULL), EV_FIELD("movementX", D_ZERO),
    EV_FIELD("movementY", D_ZERO), EV_FN("initMouseEvent", MouseEvent_initMouseEvent, 1, 1),
    EV_ACCESSOR("which", MouseEvent_getWhich, nullptr), EV_ACCESSOR("pageX", MouseEvent_getPage<true>, nullptr),
    EV_ACCESSOR("pageY", MouseEvent_getPage<false>, nullptr), EV_ACCESSOR("x", MouseEvent_getXY<true>, nullptr),
    EV_ACCESSOR("y", MouseEvent_getXY<false>, nullptr), EV_ACCESSOR("offsetX", MouseEvent_getOffset<true>, nullptr),
    EV_ACCESSOR("offsetY", MouseEvent_getOffset<false>, nullptr), EV_ACCESSOR("mozPressure", MouseEvent_getSource<true>, nullptr),
    EV_ACCESSOR("mozInputSource", MouseEvent_getSource<false>, nullptr),
    EV_FN("getModifierState", MouseEvent_getModifierState, 1, 1), EV_FN("initNSMouseEvent", MouseEvent_initNSMouseEvent, 15, 1),
    EV_CONST("MOZ_SOURCE_UNKNOWN", 0), EV_CONST("MOZ_SOURCE_MOUSE", 1), EV_CONST("MOZ_SOURCE_PEN", 2),
    EV_CONST("MOZ_SOURCE_ERASER", 3), EV_CONST("MOZ_SOURCE_CURSOR", 4), EV_CONST("MOZ_SOURCE_TOUCH", 5),
    EV_CONST("MOZ_SOURCE_KEYBOARD", 6), EV_END};
static const EventMember kPointerEventMembers[] = {
    EV_FIELD("pointerId", D_ZERO), EV_FIELD_NUM("width", 1), EV_FIELD_NUM("height", 1), EV_FIELD("pressure", D_ZERO),
    EV_FIELD("tangentialPressure", D_ZERO), EV_FIELD("tiltX", D_ZERO), EV_FIELD("tiltY", D_ZERO), EV_FIELD("twist", D_ZERO),
    EV_FIELD_NUM("altitudeAngle", M_PI / 2), EV_FIELD("azimuthAngle", D_ZERO), EV_FIELD("pointerType", D_EMPTY),
    EV_FIELD("isPrimary", D_FALSE), EV_END};
static const EventMember kKeyboardEventMembers[] = {
    EV_FIELD("key", D_EMPTY), EV_FIELD("code", D_EMPTY), EV_FIELD("location", D_ZERO), EV_FIELD("keyCode", D_ZERO),
    EV_FIELD("charCode", D_ZERO), EV_FIELD("which", D_ZERO), EV_FIELD("ctrlKey", D_FALSE), EV_FIELD("shiftKey", D_FALSE),
    EV_FIELD("altKey", D_FALSE), EV_FIELD("metaKey", D_FALSE), EV_FIELD("repeat", D_FALSE), EV_FIELD("isComposing", D_FALSE),
    EV_FN("initKeyboardEvent", KeyboardEvent_initKeyboardEvent, 1, 1), EV_END};
static const EventMember kFocusEventMembers[] = {EV_FIELD("relatedTarget", D_NULL), EV_END};
static const EventMember kCompositionEventMembers[] = {
    EV_FIELD("data", D_EMPTY), EV_FN("initCompositionEvent", CompositionEvent_initCompositionEvent, 1, 1), EV_END};
static const EventMember kMessageEventMembers[] = {EV_FIELD("data", D_NULL),   EV_FIELD("origin", D_EMPTY),
                                                   EV_FIELD("lastEventId", D_EMPTY), EV_FIELD("source", D_NULL),
                                                   EV_FIELD("ports", D_ARRAY), EV_END};
static const EventMember kCloseEventMembers[] = {EV_FIELD("wasClean", D_FALSE), EV_FIELD("code", D_ZERO), EV_FIELD("reason", D_EMPTY),
                                                 EV_END};
static const EventMember kErrorEventMembers[] = {EV_FIELD("message", D_EMPTY), EV_FIELD("filename", D_EMPTY), EV_FIELD("lineno", D_ZERO),
                                                 EV_FIELD("colno", D_ZERO), EV_FIELD("error", D_UNDEF), EV_END};
static const EventMember kPopStateEventMembers[] = {EV_FIELD("state", D_NULL), EV_END};
// (the defaults the JS glue gave: 0 for a member it had no default for)
static const EventMember kStorageEventMembers[] = {EV_FIELD("key", D_NULL), EV_FIELD("oldValue", D_NULL), EV_FIELD("newValue", D_NULL),
                                                   EV_FIELD("url", D_EMPTY), EV_FIELD("storageArea", D_NULL), EV_END};
static const EventMember kProgressEventMembers[] = {EV_FIELD("loaded", D_ZERO), EV_FIELD("total", D_ZERO),
                                                    EV_FIELD("lengthComputable", D_ZERO), EV_END};
static const EventMember kPageTransitionEventMembers[] = {EV_FIELD("persisted", D_ZERO), EV_END};
static const EventMember kHashChangeEventMembers[] = {EV_FIELD("oldURL", D_ZERO), EV_FIELD("newURL", D_ZERO), EV_END};
static const EventMember kAnimationEventMembers[] = {EV_FIELD("animationName", D_EMPTY), EV_FIELD("elapsedTime", D_ZERO),
                                                     EV_FIELD("pseudoElement", D_EMPTY), EV_END};
static const EventMember kTransitionEventMembers[] = {EV_FIELD("propertyName", D_EMPTY), EV_FIELD("elapsedTime", D_ZERO),
                                                      EV_FIELD("pseudoElement", D_EMPTY), EV_END};
static const EventMember kWheelEventMembers[] = {EV_FIELD("deltaX", D_ZERO), EV_FIELD("deltaY", D_ZERO), EV_FIELD("deltaZ", D_ZERO),
                                                 EV_FIELD("deltaMode", D_ZERO), EV_END};
static const EventMember kDragEventMembers[] = {EV_FIELD("dataTransfer", D_NULL), EV_FN("initDragEvent", DragEvent_initDragEvent, 1, 1),
                                                EV_END};
static const EventMember kTouchEventMembers[] = {EV_FIELD("touches", D_ZERO), EV_END};
static const EventMember kInputEventMembers[] = {EV_FIELD("data", D_NULL), EV_FIELD("dataTransfer", D_NULL), EV_FIELD("inputType", D_EMPTY),
                                                 EV_FIELD("isComposing", D_FALSE),
                                                 EV_FN("getTargetRanges", InputEvent_getTargetRanges, 0, 0), EV_END};
static const EventMember kSubmitEventMembers[] = {EV_FIELD("submitter", D_ZERO), EV_END};
static const EventMember kFormDataEventMembers[] = {EV_FIELD("formData", D_NULL), EV_END};
static const EventMember kPromiseRejectionEventMembers[] = {EV_FIELD("promise", D_ZERO), EV_FIELD("reason", D_EMPTY), EV_END};
static const EventMember kTrackEventMembers[] = {EV_FIELD("track", D_NULL), EV_END};
static const EventMember kAnimationPlaybackEventMembers[] = {EV_FIELD("currentTime", D_NULL), EV_FIELD("timelineTime", D_NULL), EV_END};
static const EventMember kToggleEventMembers[] = {EV_FIELD("oldState", D_EMPTY), EV_FIELD("newState", D_EMPTY), EV_FIELD("source", D_NULL), EV_END};
static const EventMember kSecurityPolicyViolationEventMembers[] = {
    EV_FIELD("documentURI", D_EMPTY), EV_FIELD("referrer", D_EMPTY), EV_FIELD("blockedURI", D_EMPTY),
    EV_FIELD("violatedDirective", D_EMPTY), EV_FIELD("effectiveDirective", D_EMPTY), EV_FIELD("originalPolicy", D_EMPTY),
    EV_FIELD("sourceFile", D_EMPTY), EV_FIELD("sample", D_EMPTY), EV_FIELD_STR("disposition", "enforce"),
    EV_FIELD("statusCode", D_ZERO), EV_FIELD("lineNumber", D_ZERO), EV_FIELD("columnNumber", D_ZERO), EV_END};
static const EventMember kTextEventMembers[] = {EV_FIELD("data", D_EMPTY), EV_FN("initTextEvent", TextEvent_initTextEvent, 1, 1), EV_END};
static const EventMember kBeforeUnloadEventMembers[] = {
    EV_ACCESSOR("returnValue", BeforeUnloadEvent_getReturnValue, BeforeUnloadEvent_setReturnValue), EV_END};
static const EventMember kDeviceOrientationEventMembers[] = {
    EV_FIELD("alpha", D_NULL), EV_FIELD("beta", D_NULL), EV_FIELD("gamma", D_NULL), EV_FIELD("absolute", D_FALSE),
    EV_FN("initDeviceOrientationEvent", DeviceOrientationEvent_init, 1, 1), EV_END};
static const EventMember kDeviceMotionEventMembers[] = {
    EV_FIELD("acceleration", D_NULL), EV_FIELD("accelerationIncludingGravity", D_NULL), EV_FIELD("rotationRate", D_NULL),
    EV_FIELD("interval", D_NULL), EV_FN("initDeviceMotionEvent", DeviceMotionEvent_init, 1, 1), EV_END};

static const EventMember kCommandEventMembers[] = {EV_FIELD("command", D_EMPTY), EV_FIELD("source", D_NULL), EV_END};

// (made by ClipboardEventData: a page's init dictionary has no clipboardData)
static const EventMember kClipboardEventMembers[] = {EV_FIELD("clipboardData", D_NULL), EV_END};
static const EventMember kPageRevealEventMembers[] = {EV_FIELD("viewTransition", D_NULL), EV_END};
static const EventMember kPageSwapEventMembers[] = {EV_FIELD("activation", D_NULL), EV_FIELD("viewTransition", D_NULL), EV_END};
static const EventMember kMediaQueryListEventMembers[] = {EV_FIELD("media", D_EMPTY), EV_FIELD("matches", D_FALSE), EV_END};

static const EventMember* const kEventMemberTables[] = {
#define MRT_EVENT_MEMBERS(name, parent, consts, constructible) k##name##Members,
    MRT_EVENT_INTERFACES(MRT_EVENT_MEMBERS)
#undef MRT_EVENT_MEMBERS
};
static const EventMember* EventMembersOf(int i) { return kEventMemberTables[i - IFACE_Event]; }

// Interface `i`'s prototype members, in its table's order (the registry's defineMembers).
static bool DefineEventMembers(JSContext* cx, JS::HandleObject proto, int i) {
  int slot = kNativeSlotBase + i;
  JS::RootedValue iface(cx, JS::Int32Value(i));
  for (const EventMember* m = EventMembersOf(i); m->kind != EM_END; m++) {
    JS::RootedObject getter(cx), setter(cx);
    switch (m->kind) {
      case EM_FIELD:
        if (!(getter = NewFieldGetter(cx, m->name, iface)) ||
            !JS_DefineProperty(cx, proto, m->name, getter, setter, JSPROP_ENUMERATE)) {
          return false;
        }
        break;
      case EM_FN: {
        JS::RootedObject fun(cx, NewTrampoline(cx, m->op, m->length, m->name, slot, m->required));
        if (!fun || !JS_DefineProperty(cx, proto, m->name, fun, JSPROP_ENUMERATE)) return false;
        break;
      }
      case EM_ACCESSOR: {
        std::string label = std::string("get ") + m->name;
        if (!(getter = NewTrampoline(cx, m->op, 0, label.c_str(), slot, 0))) return false;
        if (m->setter) {
          label[0] = 's';
          if (!(setter = NewTrampoline(cx, m->setter, 1, label.c_str(), slot, 0))) return false;
        }
        if (!JS_DefineProperty(cx, proto, m->name, getter, setter, JSPROP_ENUMERATE)) return false;
        break;
      }
      case EM_CONST:
        if (!JS_DefineProperty(cx, proto, m->name, m->num, JSPROP_ENUMERATE | JSPROP_READONLY | JSPROP_PERMANENT)) return false;
        break;
      case EM_END:
        break;
    }
  }
  return EnsureTrustedGetter(cx, proto, iface);
}

// ---- DeviceAcceleration and DeviceRotationRate ----

template <int I>
static bool DevicePart_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kDevicePartClass && JS::GetReservedSlot(obj, PART_KIND).toInt32() == I;
  return true;
}
template <int Slot>
static bool DevicePart_get(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* obj = &args.thisv().toObject();
  if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
  args.rval().set(JS::GetReservedSlot(obj, Slot));
  return true;
}
static const JSPropertySpec kDeviceAccelerationProps[] = {JS_PSG("x", DevicePart_get<PART_V0>, JSPROP_ENUMERATE),
                                                          JS_PSG("y", DevicePart_get<PART_V1>, JSPROP_ENUMERATE),
                                                          JS_PSG("z", DevicePart_get<PART_V2>, JSPROP_ENUMERATE), JS_PS_END};
static const JSPropertySpec kDeviceRotationRateProps[] = {JS_PSG("alpha", DevicePart_get<PART_V0>, JSPROP_ENUMERATE),
                                                          JS_PSG("beta", DevicePart_get<PART_V1>, JSPROP_ENUMERATE),
                                                          JS_PSG("gamma", DevicePart_get<PART_V2>, JSPROP_ENUMERATE), JS_PS_END};

// ---- the adapters (__mrtEvents) ----
//
// What the JS that keeps using events calls: record(e) (the record, or undefined), state(e, iface,
// member) (the record, or the receiver check's TypeError), implements(e, iface), addInterface(e,
// iface) (an event the JS makes as a subclass's: the registry interface when it inherits from the
// event's, else a name in the record's ifaces), defineAttributes(proto, iface, names) (field getters
// for an interface the JS writes), create(iface, type, init) (createEvent's uninitialized event and
// the runtime's own events of an interface without a constructor).

static bool EventsRecord(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* event = EventFromValue(cx, args.get(0));
  if (!event) {
    args.rval().setUndefined();
    return true;
  }
  args.rval().setObject(*EventRecord(event));
  return JS_WrapValue(cx, args.rval());
}
static bool EventsState(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedString member(cx, JS::ToString(cx, args.get(2)));
  JS::UniqueChars label = member ? JS_EncodeStringToUTF8(cx, member) : nullptr;
  if (!label) return false;
  JSObject* record = EventStateChecked(cx, args.get(0), args.get(1), label.get());
  if (!record) return false;
  args.rval().setObject(*record);
  return JS_WrapValue(cx, args.rval());
}
static bool EventsImplements(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject event(cx, EventFromValue(cx, args.get(0)));
  bool yes = false;
  if (event && !EventImplements(cx, event, args.get(1), &yes)) return false;
  args.rval().setBoolean(yes);
  return true;
}
static bool EventsAddInterface(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JS::RootedObject event(cx, EventFromValue(cx, args.get(0)));
  if (!event || !args.get(1).isString()) return true;
  JSLinearString* name = JS_EnsureLinearString(cx, args[1].toString());
  if (!name) return false;
  int i = EventIfaceIndex(name);
  if (i >= 0) {
    if (EventIfaceInherits(i, EventLeaf(event))) JS::SetReservedSlot(event, EVENT_IFACE, JS::Int32Value(i));
    return true;
  }
  JS::RootedObject record(cx, EventRecord(event));
  JS::RootedValue ifaces(cx);
  JSAutoRealm ar(cx, record);
  if (!JS_GetProperty(cx, record, "ifaces", &ifaces)) return false;
  if (!ifaces.isObject()) {
    JSObject* o = JS_NewObjectWithGivenProto(cx, nullptr, nullptr);
    if (!o) return false;
    ifaces.setObject(*o);
    if (!JS_DefineProperty(cx, record, "ifaces", ifaces, JSPROP_ENUMERATE)) return false;
  }
  JS::RootedObject ifacesObj(cx, &ifaces.toObject());
  JS::RootedString key(cx, args[1].toString());
  JS::RootedId id(cx);
  JS::RootedValue yes(cx, JS::TrueValue());
  return JS_StringToId(cx, key, &id) && JS_SetPropertyById(cx, ifacesObj, id, yes);
}
static bool EventsDefineAttributes(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  if (!args.get(0).isObject() || !args.get(1).isString() || !args.get(2).isObject()) return ThrowTypeError(cx, "defineAttributes: bad arguments");
  JS::RootedObject proto(cx, &args[0].toObject()), names(cx, &args[2].toObject());
  JS::RootedValue iface(cx, args[1]), name(cx);
  if (!EnsureTrustedGetter(cx, proto, iface)) return false;
  uint32_t length;
  if (!JS::GetArrayLength(cx, names, &length)) return false;
  for (uint32_t k = 0; k < length; k++) {
    if (!JS_GetElement(cx, names, k, &name)) return false;
    JS::RootedString s(cx, JS::ToString(cx, name));
    JS::UniqueChars chars = s ? JS_EncodeStringToUTF8(cx, s) : nullptr;
    if (!chars) return false;
    JS::RootedObject getter(cx, NewFieldGetter(cx, chars.get(), iface)), none(cx);
    if (!getter || !JS_DefineProperty(cx, proto, chars.get(), getter, none, JSPROP_ENUMERATE)) return false;
  }
  return true;
}
// An event of interface i in the current realm, as its constructor makes it, with what createEvent
// gives the interfaces without one (BeforeUnloadEvent's returnValue, DeviceMotionEvent's null members).
static bool MakeEvent(JSContext* cx, int i, JS::HandleValue typeValue, JS::HandleValue initValue, JS::MutableHandleObject event) {
  JS::RootedString type(cx, typeValue.isUndefined() ? JS_GetEmptyString(cx) : JS::ToString(cx, typeValue));
  JS::RootedObject init(cx), global(cx, JS::CurrentGlobalOrNull(cx)), proto(cx), ctor(cx);
  std::string what = std::string(kEventNames[i - IFACE_Event]) + " constructor";
  if (!type || !EventInitDict(cx, i, initValue, what.c_str(), &init) || !EnsureInterface(cx, global, i, &proto, &ctor) ||
      !ConstructEvent(cx, i, what.c_str(), type, init, proto, event)) {
    return false;
  }
  JS::RootedObject record(cx, EventRecord(event));
  JS::RootedValue v(cx);
  if (i == IFACE_BeforeUnloadEvent) {
    v.setString(JS_GetEmptyString(cx));
    if (!JS_DefineProperty(cx, record, "returnValue", v, JSPROP_ENUMERATE) ||
        !JS_DefineProperty(cx, record, "_beforeUnload", JS::TrueHandleValue, JSPROP_ENUMERATE)) {
      return false;
    }
  } else if (i == IFACE_DeviceMotionEvent) {
    // (createEvent's has its members null)
    for (const char* key : {"acceleration", "accelerationIncludingGravity", "rotationRate"}) {
      if (!JS_DefineProperty(cx, record, key, JS::NullHandleValue, JSPROP_ENUMERATE)) return false;
    }
  }
  return true;
}
static bool EventsCreate(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSLinearString* name = args.get(0).isString() ? JS_EnsureLinearString(cx, args[0].toString()) : nullptr;
  int i = name ? EventIfaceIndex(name) : -1;
  if (i < 0) return ThrowTypeError(cx, "create: no event interface");
  JS::RootedObject event(cx);
  if (!MakeEvent(cx, i, args.get(1), args.get(2), &event)) return false;
  args.rval().setObject(*event);
  return true;
}

// Document.createEvent(interface) (Document::CreateEvent over EventDispatcher::CreateEvent's table):
// an uninitialized event of the interface the name stands for, compared ASCII case-insensitively, in
// the document's window's realm (no longer forwarded there by bridge.js, task c395e); dispatching it
// before an init*Event call throws. A UIEvent's view is the document's defaultView. TextEvent is a
// TextEvent (dom.events.textevent.enabled is on in release); "touchevent" only where the window has
// touch events (bridge.js names TouchEvent only then). NotSupportedError for any other name.
// (native_interfaces.h: whether the glue named interface i on `global`)
static bool InterfaceNamed(JSContext* cx, JS::HandleObject global, int i);
static const struct { const char* name; int iface; } kCreateEventNames[] = {
    {"mouseevent", IFACE_MouseEvent}, {"mouseevents", IFACE_MouseEvent}, {"dragevent", IFACE_DragEvent},
    {"keyboardevent", IFACE_KeyboardEvent}, {"compositionevent", IFACE_CompositionEvent}, {"textevent", IFACE_TextEvent},
    {"deviceorientationevent", IFACE_DeviceOrientationEvent}, {"devicemotionevent", IFACE_DeviceMotionEvent},
    {"uievent", IFACE_UIEvent}, {"uievents", IFACE_UIEvent}, {"event", IFACE_Event}, {"events", IFACE_Event},
    {"htmlevents", IFACE_Event}, {"svgevents", IFACE_Event}, {"messageevent", IFACE_MessageEvent},
    {"beforeunloadevent", IFACE_BeforeUnloadEvent}, {"hashchangeevent", IFACE_HashChangeEvent},
    {"customevent", IFACE_CustomEvent}, {"storageevent", IFACE_StorageEvent}, {"focusevent", IFACE_FocusEvent},
    {"touchevent", IFACE_TouchEvent}};
NATIVE(Document_createEvent) {
  THIS_NODE;
  if (args.length() < 1) return ThrowTypeError(cx, "Document.createEvent: At least 1 argument required, but only 0 passed");
  JS::RootedString nameStr(cx, JS::ToString(cx, args[0]));
  JS::UniqueChars name = nameStr ? JS_EncodeStringToUTF8(cx, nameStr) : nullptr;
  if (!name) return false;
  std::string lower(name.get());
  for (char& c : lower) if (c >= 'A' && c <= 'Z') c = char(c - 'A' + 'a');
  // (rooted: MakeEvent allocates, and a compacting GC may move the document's reflector before its
  // defaultView is read below; task 52a65 found the unrooted pointer crashing under GC pressure)
  JS::RootedObject self_(cx, js::CheckedUnwrapStatic(&args.thisv().toObject()));
  JS::RootedObject global(cx, JS::GetNonCCWObjectGlobal(self_));
  int i = -1;
  for (const auto& e : kCreateEventNames) {
    if (lower != e.name) continue;
    if (e.iface == IFACE_TouchEvent && !InterfaceNamed(cx, global, IFACE_TouchEvent)) break;
    i = e.iface;
    break;
  }
  if (i < 0) return ThrowNativeDOMException(cx, "NotSupportedError", "Operation is not supported");
  JS::RootedObject event(cx);
  {
    JSAutoRealm ar(cx, global);
    if (!MakeEvent(cx, i, JS::UndefinedHandleValue, JS::UndefinedHandleValue, &event)) return false;
    JS::RootedObject record(cx, EventRecord(event));
    if (!RecordSetBool(cx, record, "_initialized", false)) return false;
    if (i != IFACE_Event && EventIfaceInherits(i, IFACE_UIEvent)) {
      JS::RootedValue view(cx);
      if (!JS_GetProperty(cx, self_, "defaultView", &view)) return false;
      if (view.isUndefined()) view.setNull();
      if (!JS_WrapValue(cx, &view) || !RecordSet(cx, record, "view", view)) return false;
    }
  }
  args.rval().setObject(*event);
  return JS_WrapValue(cx, args.rval());
}

static const JSFunctionSpec kEventAdapters[] = {
    JS_FN("record", EventsRecord, 1, 0),
    JS_FN("state", EventsState, 3, 0),
    JS_FN("implements", EventsImplements, 2, 0),
    JS_FN("addInterface", EventsAddInterface, 2, 0),
    JS_FN("defineAttributes", EventsDefineAttributes, 3, 0),
    JS_FN("create", EventsCreate, 3, 0),
    JS_FS_END};

