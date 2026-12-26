// EventTarget's listener storage in C++ (DOM #concept-event-listener; Gecko's EventListenerManager),
// task c925a checkpoint 3c (A27 native bindings stage 3). Included once, by native_interfaces.h,
// after native_abort.h.
//
// A target's listeners are a ListenerList owned by a kListenerListClass object, kept as the target's
// own property under one symbol per context (the listeners key, `@@listeners`): defining it on a
// node's reflector preserves the reflector (its addProperty hook), as a listener keeps a Gecko
// wrapper alive, and the list lives exactly as long as its target. Each entry holds its type (an
// atomized property key), its callback, its flags (CAPTURE, ONCE, HANDLER, PASSIVE), the window whose
// script added it (its incumbent global: window.event and a bound postMessage's caller) and, for a
// listener added with a signal, the signal and its abort follower. An event handler's place among the
// listeners is an entry with HANDLER and no callback (GAPS B71); its value stays in prelude.js's
// handler table.
//
// Dispatch (native_dispatch.h) takes the listeners of one type at a target as an array
// (SnapshotListeners), which this file keeps on its dispatch stack so that a listener removed
// meanwhile is marked REMOVED there (DOM's listener "removed" flag), until DoneListeners.

enum : uint32_t { LF_CAPTURE = 1, LF_ONCE = 2, LF_HANDLER = 4, LF_PASSIVE = 8, LF_REMOVED = 16 };

struct ListenerEntry {
  JS::Heap<JS::PropertyKey> type;
  JS::Heap<JS::Value> callback;  // undefined for a handler's place
  JS::Heap<JSObject*> incumbent;
  JS::Heap<JSObject*> signal;
  uint32_t flags;
  uint32_t follower;  // the abort follower's id, 0 for none
  uint32_t id;        // the entry's id in its list (the follower finds it by this)
};

struct ListenerList {
  std::vector<ListenerEntry> entries;
  uint32_t nextId = 0;
  size_t accounted = 0;
  size_t Bytes() const { return sizeof(*this) + entries.capacity() * sizeof(ListenerEntry); }
};

// Live lists and their allocated bytes, every thread's (the native_bindings report).
static std::atomic<size_t> sListenerListsLive{0}, sListenerListBytes{0};

static void AccountListenerList(ListenerList* l) {
  size_t b = l->Bytes();
  sListenerListBytes += b;
  sListenerListBytes -= l->accounted;
  l->accounted = b;
}

static void ListenerList_trace(JSTracer* trc, JSObject* obj) {
  auto* l = JS::GetMaybePtrFromReservedSlot<ListenerList>(obj, 0);
  if (!l) return;
  for (auto& e : l->entries) {
    JS::TraceEdge(trc, &e.type, "listener type");
    JS::TraceEdge(trc, &e.callback, "listener callback");
    JS::TraceEdge(trc, &e.incumbent, "listener incumbent");
    JS::TraceEdge(trc, &e.signal, "listener signal");
  }
}
static void ListenerList_finalize(JS::GCContext* gcx, JSObject* obj) {
  auto* l = JS::GetMaybePtrFromReservedSlot<ListenerList>(obj, 0);
  if (!l) return;
  sListenerListsLive--;
  sListenerListBytes -= l->accounted;
  delete l;
}
static const JSClassOps kListenerListOps = {nullptr, nullptr, nullptr, nullptr, nullptr,
                                            nullptr, ListenerList_finalize, nullptr, nullptr, ListenerList_trace};
static const JSClass kListenerListClass = {"ListenerList", JSCLASS_HAS_RESERVED_SLOTS(1) | JSCLASS_FOREGROUND_FINALIZE,
                                           &kListenerListOps};

static ListenerList* ListOf(JSObject* listObj) { return JS::GetMaybePtrFromReservedSlot<ListenerList>(listObj, 0); }

// Whether `obj` is a worker's global (defined after the worker classes, in mrt_js.cpp).
static bool IsWorkerGlobalObject(JSObject* obj);

// The listeners key of this context, made on first use (a symbol described "listeners").
static JS::Symbol* ListenersKey(JSContext* cx) {
  MrtJs* js = tJs;
  if (!js->listenersKey) {
    JS::RootedString desc(cx, JS_NewStringCopyZ(cx, "listeners"));
    JS::Symbol* sym = desc ? JS::NewSymbol(cx, desc) : nullptr;
    if (!sym) return nullptr;
    js->listenersKey = std::make_unique<JS::PersistentRooted<JS::Symbol*>>(cx, sym);
  }
  return *js->listenersKey;
}

// The object a listener list belongs to: `v` unwrapped (a permitted wrapper, a WindowProxy's window),
// or null.
static JSObject* ListenerTargetOf(JS::HandleValue v) {
  if (!v.isObject()) return nullptr;
  JSObject* obj = &v.toObject();
  if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
  return obj ? js::ToWindowIfWindowProxy(obj) : nullptr;
}

// `target`'s list object (target unwrapped; entered in its realm by the caller), made when `create`;
// null when it has none and `create` is false.
static bool ListObjectOf(JSContext* cx, JS::HandleObject target, bool create, JS::MutableHandleObject rval) {
  rval.set(nullptr);
  JS::Symbol* sym = ListenersKey(cx);
  if (!sym) return false;
  JS::RootedId key(cx, JS::PropertyKey::Symbol(sym));
  JS::Rooted<mozilla::Maybe<JS::PropertyDescriptor>> desc(cx);
  if (!JS_GetOwnPropertyDescriptorById(cx, target, key, &desc)) return false;
  if (desc.isSome() && desc->hasValue() && desc->value().isObject()) {
    JSObject* obj = &desc->value().toObject();
    if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
    if (obj && JS::GetClass(obj) == &kListenerListClass) {
      rval.set(obj);
      return true;
    }
  }
  if (!create) return true;
  JS::RootedObject listObj(cx, JS_NewObjectWithGivenProto(cx, &kListenerListClass, nullptr));
  if (!listObj) return false;
  auto* l = new ListenerList();
  JS::SetReservedSlot(listObj, 0, JS::PrivateValue(l));
  sListenerListsLive++;
  AccountListenerList(l);
  // (as prelude.js's define: writable, configurable, not enumerable)
  JS::RootedValue v(cx, JS::ObjectValue(*listObj));
  if (!JS_DefinePropertyById(cx, target, key, v, 0)) return false;
  rval.set(listObj);
  return true;
}

// ---- the dispatch stack ----

// A dispatch's copy of a list's listeners of one type (invoke): [callback, flags,
// incumbent] per listener, in the caller's compartment.
struct ListenerDispatch {
  JS::PersistentRootedObject list, now;
  JS::PersistentRooted<JS::PropertyKey> type;
  ListenerDispatch(JSContext* cx, JSObject* l, JSObject* n, JS::PropertyKey t) : list(cx, l), now(cx, n), type(cx, t) {}
};
static thread_local std::vector<std::unique_ptr<ListenerDispatch>> tListenerDispatches;

// Whether callbacks `a` and `b` (any compartments) are one object.
static bool SameCallback(const JS::Value& a, const JS::Value& b) {
  if (!a.isObject() || !b.isObject()) return a == b;
  return js::UncheckedUnwrap(&a.toObject()) == js::UncheckedUnwrap(&b.toObject());
}

// Removes entry `i` of `listObj`'s list, as RemoveEventListenerInternal destroys a Listener: its
// signal follower is disconnected, so a later abort removes nothing (not a listener added again with
// the same callback), and a dispatch in progress that has not reached it does not call it.
static bool RemoveListenerEntry(JSContext* cx, JS::HandleObject listObj, size_t i) {
  ListenerList* l = ListOf(listObj);
  // (rooted copies: the dispatch marks below can run a GC)
  JS::RootedValue callback(cx, l->entries[i].callback);
  JS::RootedId type(cx, l->entries[i].type);
  uint32_t flags = l->entries[i].flags, follower = l->entries[i].follower;
  JSObject* signal = l->entries[i].signal ? js::CheckedUnwrapStatic(l->entries[i].signal) : nullptr;
  l->entries.erase(l->entries.begin() + i);
  AccountListenerList(l);
  if (signal && follower && JS::GetClass(signal) == &kAbortSignalClass) AbortUnfollow(signal, follower);
  JS::RootedValue v(cx);
  for (size_t k = 0; k < tListenerDispatches.size(); k++) {
    ListenerDispatch* d = tListenerDispatches[k].get();
    if (d->list.get() != listObj.get() || d->type.get() != type.get()) continue;
    JSAutoRealm ar(cx, d->now);
    uint32_t length;
    if (!JS::GetArrayLength(cx, d->now, &length)) return false;
    for (uint32_t j = 0; j + 1 < length; j += 3) {
      if (!JS_GetElement(cx, d->now, j, &v)) return false;
      if (!SameCallback(v, callback)) continue;
      if (!JS_GetElement(cx, d->now, j + 1, &v)) return false;
      uint32_t nowFlags = v.isInt32() ? uint32_t(v.toInt32()) : 0;
      if (!!(nowFlags & LF_CAPTURE) != !!(flags & LF_CAPTURE)) continue;
      v.setInt32(int32_t(nowFlags | LF_REMOVED));
      if (!JS_SetElement(cx, d->now, j + 1, v)) return false;
    }
  }
  return true;
}

// The index of the listener (type, callback, capture) in `l`, or -1 (handlers' places excluded:
// their callback is undefined, which no page passes).
static ptrdiff_t FindListener(ListenerList* l, JS::PropertyKey type, const JS::Value& callback, bool capture) {
  for (size_t i = 0; i < l->entries.size(); i++) {
    const ListenerEntry& e = l->entries[i];
    if (e.type.get() == type && !(e.flags & LF_HANDLER) && SameCallback(e.callback, callback) &&
        !!(e.flags & LF_CAPTURE) == capture) {
      return ptrdiff_t(i);
    }
  }
  return -1;
}

// ListenerSignalFollower: the abort removes its entry. Reserved slot 0 the list object, 1 the entry's
// id.
static bool ListenerAbortFollower(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject listObj(cx, &js::GetFunctionNativeReserved(&args.callee(), 0).toObject());
  uint32_t id = uint32_t(js::GetFunctionNativeReserved(&args.callee(), 1).toNumber());
  args.rval().setUndefined();
  ListenerList* l = ListOf(listObj);
  for (size_t i = 0; i < l->entries.size(); i++) {
    if (l->entries[i].id == id) {
      // (the follower is being run: nothing to unfollow)
      l->entries[i].follower = 0;
      JSAutoRealm ar(cx, listObj);
      return RemoveListenerEntry(cx, listObj, i);
    }
  }
  return true;
}

// ---- the JS hooks of the member's window ----

// Calls prelude.js's __mrt[hook](args...) of the current realm's window into `rval`.
static bool CallListenerHook(JSContext* cx, const char* hook, const JS::HandleValueArray& hookArgs, JS::MutableHandleValue rval) {
  rval.setUndefined();
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  JS::RootedValue mrt(cx), fn(cx);
  if (!JS_GetProperty(cx, global, "__mrt", &mrt) || !mrt.isObject()) return true;
  JS::RootedObject mrtObj(cx, &mrt.toObject());
  if (!JS_GetProperty(cx, mrtObj, hook, &fn) || !fn.isObject()) return true;
  return JS_CallFunctionValue(cx, mrtObj, fn, hookArgs, rval);
}

// Whether `self` (the member's `this`, wrapped as given) implements EventTarget: the C++ layer's
// targets here, the JS layer's (its brands) through prelude.js's __mrt.isEventTarget.
static bool IsListenerTarget(JSContext* cx, JS::HandleValue self, bool* yes) {
  *yes = false;
  JSObject* obj = ListenerTargetOf(self);
  if (!obj) return true;
  const JSClass* clasp = JS::GetClass(obj);
  if (ReflectorNode(obj) || clasp == &kGlobalClass || clasp == &kEventTargetClass || clasp == &kAbortSignalClass ||
      IsWorkerGlobalObject(obj)) {
    *yes = true;
    return true;
  }
  JS::RootedValueArray<1> hookArgs(cx);
  hookArgs[0].set(self);
  JS::RootedValue rv(cx);
  if (!CallListenerHook(cx, "isEventTarget", hookArgs, &rv)) return false;
  *yes = rv.isTrue();
  return true;
}

// `this` of a listener member: the window for undefined or null (a bare addEventListener(...) in a
// script), else an EventTarget, else the member's TypeError.
static bool ListenerReceiver(JSContext* cx, const JS::CallArgs& args, const char* member, JS::MutableHandleValue self) {
  self.set(args.thisv());
  if (self.isNullOrUndefined()) {
    self.setObject(*js::ToWindowProxyIfWindow(JS::CurrentGlobalOrNull(cx)));
    return true;
  }
  bool yes;
  if (!IsListenerTarget(cx, self, &yes)) return false;
  if (!yes) return ThrowTypeError(cx, "'%s' called on an object that does not implement interface EventTarget.", member);
  return true;
}

// ---- EventTarget's members ----

static bool IsDictionaryValue(JS::HandleValue v) { return v.isObject(); }

// Web IDL's conversion of the nullable EventListener callback interface argument (argument 2, after
// the type and before the options): an object or null/undefined; anything else is a TypeError.
static bool CheckListenerArgument(JSContext* cx, JS::HandleValue callback, const char* method) {
  if (callback.isObject() || callback.isNullOrUndefined()) return true;
  return ThrowTypeError(cx, "EventTarget.%s: Argument 2 is not an object.", method);
}

// addEventListener(type, callback, options): the options are Web IDL's AddEventListenerOptions or a
// boolean, the dictionary's members read in its order (capture, then once, passive, signal); a signal
// that is not an AbortSignal, null too, is the binding's TypeError. The listener remembers the window
// whose script added it (the scripted caller's global; none in a worker).
static bool EventTarget_addEventListener(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* callerGlobal = JS::GetScriptedCallerGlobal(cx);
  JSAutoRealm ar(cx, &args.callee());
  JS::RootedValue self(cx);
  if (!ListenerReceiver(cx, args, "addEventListener", &self)) return false;
  if (args.length() < 2) {
    return ThrowTypeError(cx, "EventTarget.addEventListener: At least 2 arguments required, but only %u passed", args.length());
  }
  JS::RootedString typeString(cx, JS::ToString(cx, args[0]));
  if (!typeString) return false;
  if (!CheckListenerArgument(cx, args[1], "addEventListener")) return false;
  // (the binding converts every argument before the call: the options are read for a null callback)
  bool capture = false, once = false;
  JS::RootedValue passive(cx), signalValue(cx), v(cx);
  JS::RootedObject signal(cx);
  JS::HandleValue options = args.get(2);
  if (IsDictionaryValue(options)) {
    JS::RootedObject o(cx, &options.toObject());
    if (!JS_GetProperty(cx, o, "capture", &v)) return false;
    capture = JS::ToBoolean(v);
    if (!JS_GetProperty(cx, o, "once", &v)) return false;
    once = JS::ToBoolean(v);
    if (!JS_GetProperty(cx, o, "passive", &passive) || !JS_GetProperty(cx, o, "signal", &signalValue)) return false;
    if (!signalValue.isUndefined()) {
      const char* member = "EventTarget.addEventListener: 'signal' member of AddEventListenerOptions";
      if (!signalValue.isObject()) return ThrowTypeError(cx, "%s is not an object.", member);
      signal = AbortSignalFromValue(cx, signalValue);
      if (!signal) return ThrowTypeError(cx, "%s does not implement interface AbortSignal.", member);
    }
  } else {
    capture = JS::ToBoolean(options);
  }
  args.rval().setUndefined();
  JS::HandleValue callback = args[1];
  if (callback.isNullOrUndefined()) return true;
  // (AddEventListenerInternal: an aborted signal adds nothing)
  if (signal && AbortStateOf(signal)->aborted) return true;
  // the window's side of it (prelude.js): a content attribute's handler takes its place first, the
  // animation events start, a window's resize watch; and the default passive value
  JS::RootedValueArray<2> hookArgs(cx);
  hookArgs[0].set(self);
  hookArgs[1].setString(typeString);
  JS::RootedValue defaultPassive(cx);
  if (!CallListenerHook(cx, "listenerAdding", hookArgs, &defaultPassive)) return false;
  bool isPassive = passive.isUndefined() ? defaultPassive.isTrue() : JS::ToBoolean(passive);
  JS::RootedObject target(cx, ListenerTargetOf(self));
  if (!target) return ThrowTypeError(cx, "'addEventListener' called on an object that does not implement interface EventTarget.");
  JS::RootedObject incumbent(cx);
  if (callerGlobal && !IsWorkerGlobalObject(callerGlobal) && !IsWorkerGlobalObject(target)) {
    incumbent = js::ToWindowProxyIfWindow(callerGlobal);
  }
  JSAutoRealm tr(cx, target);
  JS::RootedValue cb(cx, callback);
  JS::RootedId type(cx);
  JS::RootedObject listObj(cx), signalInList(cx, signal);
  if (!JS_WrapValue(cx, &cb) || (incumbent && !JS_WrapObject(cx, &incumbent)) || (signalInList && !JS_WrapObject(cx, &signalInList)) ||
      !JS_StringToId(cx, typeString, &type) || !ListObjectOf(cx, target, true, &listObj)) {
    return false;
  }
  ListenerList* l = ListOf(listObj);
  if (FindListener(l, type, cb, capture) >= 0) return true;
  ListenerEntry e;
  e.type = type;
  e.callback = cb;
  e.incumbent = incumbent;
  e.signal = signalInList;
  e.flags = (capture ? LF_CAPTURE : 0) | (once ? LF_ONCE : 0) | (isPassive ? LF_PASSIVE : 0);
  e.follower = 0;
  e.id = ++l->nextId;
  uint32_t id = e.id;
  l->entries.push_back(std::move(e));
  AccountListenerList(l);
  if (signal) {
    JSFunction* fun = js::NewFunctionWithReserved(cx, ListenerAbortFollower, 0, 0, nullptr);
    if (!fun) return false;
    JS::RootedObject fn(cx, JS_GetFunctionObject(fun));
    js::SetFunctionNativeReserved(fn, 0, JS::ObjectValue(*listObj));
    js::SetFunctionNativeReserved(fn, 1, JS::NumberValue(id));
    uint32_t follower;
    if (!AbortFollow(cx, signal, fn, &follower)) return false;
    l = ListOf(listObj);
    for (auto& entry : l->entries) {
      if (entry.id == id) entry.follower = follower;
    }
  }
  return true;
}

// removeEventListener(type, callback, options): the options' capture only
static bool EventTarget_removeEventListener(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  JS::RootedValue self(cx);
  if (!ListenerReceiver(cx, args, "removeEventListener", &self)) return false;
  if (args.length() < 2) {
    return ThrowTypeError(cx, "EventTarget.removeEventListener: At least 2 arguments required, but only %u passed", args.length());
  }
  JS::RootedString typeString(cx, JS::ToString(cx, args[0]));
  if (!typeString) return false;
  if (!CheckListenerArgument(cx, args[1], "removeEventListener")) return false;
  bool capture;
  JS::HandleValue options = args.get(2);
  if (IsDictionaryValue(options)) {
    JS::RootedObject o(cx, &options.toObject());
    JS::RootedValue v(cx);
    if (!JS_GetProperty(cx, o, "capture", &v)) return false;
    capture = JS::ToBoolean(v);
  } else {
    capture = JS::ToBoolean(options);
  }
  args.rval().setUndefined();
  JS::RootedObject target(cx, ListenerTargetOf(self));
  if (!target) return true;
  JSAutoRealm tr(cx, target);
  JS::RootedObject listObj(cx);
  JS::RootedId type(cx);
  JS::RootedValue cb(cx, args[1]);
  if (!ListObjectOf(cx, target, false, &listObj)) return false;
  if (!listObj) return true;
  if (!JS_WrapValue(cx, &cb) || !JS_StringToId(cx, typeString, &type)) return false;
  ptrdiff_t i = FindListener(ListOf(listObj), type, cb, capture);
  return i < 0 || RemoveListenerEntry(cx, listObj, size_t(i));
}

// ---- the natives prelude.js calls (__mrtEvents) ----

// The listeners of `typeString` at `target` (unwrapped) as dispatch reaches it: a new array of the
// current compartment, [callback, flags, incumbent] per listener, kept on the dispatch stack (a
// listener removed meanwhile is marked REMOVED in it) until DoneListeners.
static bool SnapshotListeners(JSContext* cx, JS::HandleObject target, JS::HandleString typeString, JS::MutableHandleObject now) {
  now.set(JS::NewArrayObject(cx, 0));
  if (!now) return false;
  JS::RootedObject listObj(cx);
  JS::RootedId type(cx);
  {
    JSAutoRealm tr(cx, target);
    if (!ListObjectOf(cx, target, false, &listObj)) return false;
  }
  if (!listObj) return true;
  if (!JS_StringToId(cx, typeString, &type)) return false;
  ListenerList* l = ListOf(listObj);
  JS::RootedValueVector items(cx);
  for (const auto& e : l->entries) {
    if (e.type.get() != type) continue;
    if (!items.append(e.callback) || !items.append(JS::Int32Value(int32_t(e.flags))) ||
        !items.append(e.incumbent ? JS::ObjectValue(*e.incumbent) : JS::UndefinedValue())) {
      return false;
    }
  }
  for (size_t k = 0; k < items.length(); k++) {
    if (!JS_WrapValue(cx, items[k]) || !JS_SetElement(cx, now, uint32_t(k), items[k])) return false;
  }
  tListenerDispatches.push_back(std::make_unique<ListenerDispatch>(cx, listObj, now, type));
  return true;
}
static void DoneListeners(JSObject* now) {
  for (size_t i = tListenerDispatches.size(); i > 0; i--) {
    if (tListenerDispatches[i - 1]->now == now) {
      tListenerDispatches.erase(tListenerDispatches.begin() + (i - 1));
      break;
    }
  }
}

// placeHandler(target, type, active, passive): an event handler's place (Gecko's SetEventHandler):
// the first non-null value adds it at the end of the list, a new value keeps its place, null removes it
static bool Listeners_placeHandler(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JS::RootedObject target(cx, ListenerTargetOf(args.get(0)));
  JS::RootedString typeString(cx, args.get(1).isString() ? args[1].toString() : nullptr);
  if (!target || !typeString) return true;
  bool active = JS::ToBoolean(args.get(2)), passive = JS::ToBoolean(args.get(3));
  JSAutoRealm tr(cx, target);
  JS::RootedObject listObj(cx);
  JS::RootedId type(cx);
  if (!JS_StringToId(cx, typeString, &type) || !ListObjectOf(cx, target, active, &listObj)) return false;
  if (!listObj) return true;
  ListenerList* l = ListOf(listObj);
  size_t i = 0;
  while (i < l->entries.size() && !(l->entries[i].type.get() == type && (l->entries[i].flags & LF_HANDLER))) i++;
  if (active && i == l->entries.size()) {
    ListenerEntry e;
    e.type = type;
    e.flags = LF_HANDLER | (passive ? LF_PASSIVE : 0);
    e.follower = 0;
    e.id = ++l->nextId;
    l->entries.push_back(std::move(e));
    AccountListenerList(l);
  } else if (!active && i < l->entries.size()) {
    return RemoveListenerEntry(cx, listObj, i);
  }
  return true;
}
// Whether args[0] has a listener (or handler) of type args[1], one that is passive only if `allowed` is
// LF_PASSIVE.
static bool HasListener(JSContext* cx, const JS::CallArgs& args, uint32_t allowed) {
  args.rval().setBoolean(false);
  JS::RootedObject target(cx, ListenerTargetOf(args.get(0)));
  JS::RootedString typeString(cx, args.get(1).isString() ? args[1].toString() : nullptr);
  if (!target || !typeString) return true;
  JS::RootedObject listObj(cx);
  JS::RootedId type(cx);
  {
    JSAutoRealm tr(cx, target);
    if (!ListObjectOf(cx, target, false, &listObj)) return false;
  }
  if (!listObj) return true;
  if (!JS_StringToId(cx, typeString, &type)) return false;
  for (const auto& e : ListOf(listObj)->entries) {
    if (e.type.get() == type && !(e.flags & LF_PASSIVE & ~allowed)) {
      args.rval().setBoolean(true);
      break;
    }
  }
  return true;
}
// hasActiveListener(target, type): whether `target` has a listener (or handler) of `type` that is
// not passive (the WebDriver executor's cancelability of a trusted wheel or touch event)
static bool Listeners_hasActiveListener(JSContext* cx, unsigned argc, JS::Value* vp) {
  return HasListener(cx, JS::CallArgsFromVp(argc, vp), 0);
}
// hasListener(target, type): whether `target` has a listener (or handler) of `type`
static bool Listeners_hasListener(JSContext* cx, unsigned argc, JS::Value* vp) {
  return HasListener(cx, JS::CallArgsFromVp(argc, vp), LF_PASSIVE);
}
// listenersKey(): the symbol the lists are kept under
static bool Listeners_key(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::Symbol* sym = ListenersKey(cx);
  if (!sym) return false;
  args.rval().setSymbol(sym);
  return true;
}

static const JSFunctionSpec kListenerAdapters[] = {
    JS_FN("placeHandler", Listeners_placeHandler, 4, 0),
    JS_FN("hasActiveListener", Listeners_hasActiveListener, 2, 0),
    JS_FN("hasListener", Listeners_hasListener, 2, 0),
    JS_FN("listenersKey", Listeners_key, 0, 0),
    JS_FN("addEventListener", EventTarget_addEventListener, 2, 0),
    JS_FN("removeEventListener", EventTarget_removeEventListener, 2, 0),
    JS_FS_END};
