// EventTarget.prototype.dispatchEvent in C++ (DOM #concept-event-dispatch as Gecko's
// EventDispatcher::Dispatch does it), task c925a checkpoint 3d (A27 native bindings stage 3).
// Included once, by native_interfaces.h, after native_listeners.h and native_events.h.
//
// The propagation path is the target and its parents: a slotted node's slot, a shadow root's host
// (not for an event that is not composed and started in that tree), the document's window except for
// a load event; a target that is not a node names its parent with _eventTargetParent() (IndexedDB).
// `target` is retargeted against each entry, as the path is built. A MouseEvent's or FocusEvent's
// relatedTarget is retargeted against each content entry (an entry with none keeps the nearest inner
// one's), and the path ends below an entry that is its own retargeted relatedTarget; nothing is
// dispatched when the target is (and is not the relatedTarget itself). After dispatch the flags are
// cleared, and the target and relatedTarget are null if, when the path was built, the last ones were
// in a shadow tree (ShouldClearTargets).
//
// The event's state stays its record (native_events.h), read and written here. What stays JS, through
// the dispatching window's __mrt: an event handler's run (runHandlerEntry for a handler's place in the
// list, runHandler for a handler the runtime's own objects keep as an own data property: the handler
// table, onerror's and onbeforeunload's rules), placeUnseen (a content attribute's handler no one read
// takes its place before a target's bubbling listeners), and click activation, bridge.js's wrapper
// around this dispatchEvent.

// ---- the nodes ----

// The node of `v`, 0 for anything that is not one.
static uint32_t DispatchNode(JS::HandleValue v) { return NodeOf(v); }
static uint32_t ShadowHostOf(uint32_t id) { return id ? mrt_dom_link(tJs->host, id, LINK_HOST) : 0; }
// getRootNode() (not composed)
static uint32_t RootOfNode(uint32_t id) {
  for (uint32_t p; (p = mrt_dom_link(tJs->host, id, LINK_PARENT)); ) id = p;
  return id;
}
// A is a shadow-including inclusive ancestor of B
static bool ShadowIncludingContains(uint32_t a, uint32_t b) {
  for (uint32_t n = b; n;) {
    if (n == a) return true;
    uint32_t p = mrt_dom_link(tJs->host, n, LINK_PARENT);
    n = p ? p : ShadowHostOf(n);
  }
  return false;
}
static bool IsClosedShadowRoot(uint32_t id) {
  return id && mrt_dom_kind(tJs->host, id) == KIND_SHADOW_ROOT && ShadowHostOf(id) && (mrt_dom_shadow_flags(tJs->host, id) & SR_CLOSED);
}
// a node in a shadow tree, the shadow root included (nsINode::IsInShadowTree)
static bool NodeInShadowTree(uint32_t id) { return id && ShadowHostOf(RootOfNode(id)); }
// a node in a shadow tree other than a shadow root or fragment (GetEventTargetParent's
// mItemInShadowTree): its listeners set no window.event
static bool ItemInShadowTree(uint32_t id) {
  if (!id) return false;
  int32_t kind = mrt_dom_kind(tJs->host, id);
  return kind != KIND_FRAGMENT && kind != KIND_SHADOW_ROOT && NodeInShadowTree(id);
}
// a node other than a document or an attribute (retargets the relatedTarget as the path is built)
static bool IsContentNode(uint32_t id) { return id && mrt_dom_kind(tJs->host, id) != KIND_DOCUMENT; }

// retarget(A, B): A, or the host of the shadow tree that hides it from B
static bool Retarget(JSContext* cx, JS::HandleValue a, JS::HandleValue b, JS::MutableHandleValue rval) {
  rval.set(a);
  uint32_t id = DispatchNode(a), bid = DispatchNode(b);
  if (!id) return true;
  for (;;) {
    uint32_t root = RootOfNode(id), host = ShadowHostOf(root);
    if (!host || (bid && ShadowIncludingContains(root, bid))) break;
    id = host;
  }
  if (id == DispatchNode(a)) return true;
  return Wrap(cx, id, rval);
}

// ---- the record ----

static bool RecordBool(JSContext* cx, JS::HandleObject record, const char* key, bool* yes) { return RecordTruthy(cx, record, key, yes); }

// ---- window.event ----

// The window whose window.event a listener `callback` sets: the window of the callback's realm (a
// function's own realm, seen through wrappers: a bound function is the realm that called bind), else
// the dispatching window; none in a shadow tree (`shadow`) or a worker.
static JSObject* EventWindowOf(JSContext* cx, JS::HandleValue callback, bool shadow) {
  JSObject* current = JS::CurrentGlobalOrNull(cx);
  if (shadow || !current || IsWorkerGlobalObject(current)) return nullptr;
  if (callback.isObject()) {
    JSObject* obj = &callback.toObject();
    if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
    if (obj) {
      JSObject* g = JS::GetNonCCWObjectGlobal(obj);
      if (g && JS::GetClass(g) == &kGlobalClass) return g;
    }
  }
  return current;
}
// Sets `win`'s window.event to `event`, into *old the one it had.
static bool SwapCurrentEvent(JSContext* cx, JS::HandleObject win, JS::HandleValue event, JS::MutableHandleValue old) {
  old.set(JS::GetReservedSlot(win, SLOT_CURRENT_EVENT));
  JS::RootedValue v(cx, event);
  {
    JSAutoRealm ar(cx, win);
    if (!JS_WrapValue(cx, &v)) return false;
  }
  JS::SetReservedSlot(win, SLOT_CURRENT_EVENT, v);
  return JS_WrapValue(cx, old);
}
// window.event's getter and [Replaceable] setter (an assignment makes an own data property)
static bool Window_getEvent(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSObject* win = JS::GetNonCCWObjectGlobal(&args.callee());
  args.rval().set(JS::GetReservedSlot(win, SLOT_CURRENT_EVENT));
  return JS_WrapValue(cx, args.rval());
}
static bool Window_setEvent(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JS::RootedObject win(cx, JS::GetNonCCWObjectGlobal(&args.callee()));
  JSAutoRealm ar(cx, win);
  JS::RootedValue v(cx, args.get(0));
  args.rval().setUndefined();
  return JS_WrapValue(cx, &v) && JS_DefineProperty(cx, win, "event", v, JSPROP_ENUMERATE);
}
// swapEventFor(callback, shadow, event): prelude.js's runHandler: sets the window.event of
// `callback`'s window (EventWindowOf) and returns the old one; undefined, doing nothing, when there
// is none
static bool Events_swapEventFor(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  JS::RootedObject win(cx, EventWindowOf(cx, args.get(0), JS::ToBoolean(args.get(1))));
  return !win || SwapCurrentEvent(cx, win, args.get(2), args.rval());
}

// ---- the dispatching window's JS ----

static bool CallDispatchHook(JSContext* cx, const char* hook, const JS::HandleValueArray& hookArgs) {
  JS::RootedValue ignored(cx);
  return CallListenerHook(cx, hook, hookArgs, &ignored);
}

// The incumbents of the listeners being called, innermost last (prelude.js's INCUMBENTS, which
// bridge.js's postMessageFrom reads), given by prelude.js (setIncumbents).
static bool PushIncumbent(JSContext* cx, JS::HandleValue v) {
  if (!tJs->incumbents) return true;
  JS::RootedObject a(cx, *tJs->incumbents);
  JSAutoRealm ar(cx, a);
  JS::RootedValue item(cx, v);
  uint32_t n;
  return JS_WrapValue(cx, &item) && JS::GetArrayLength(cx, a, &n) && JS_SetElement(cx, a, n, item);
}
static bool PopIncumbent(JSContext* cx) {
  if (!tJs->incumbents) return true;
  JS::RootedObject a(cx, *tJs->incumbents);
  JSAutoRealm ar(cx, a);
  uint32_t n;
  return JS::GetArrayLength(cx, a, &n) && (n == 0 || JS::SetArrayLength(cx, a, n - 1));
}

// ---- invoke ----

// DOM's legacy event types (#concept-event-listener-invoke step 8; Gecko's GetLegacyEventMessage):
// a trusted event of the first type that no listener of a target has runs that target's listeners of
// the second, with that type.
static const char* const kLegacyEventTypes[][2] = {{"transitionend", "webkitTransitionEnd"},
                                                    {"animationstart", "webkitAnimationStart"},
                                                    {"animationend", "webkitAnimationEnd"},
                                                    {"animationiteration", "webkitAnimationIteration"}};

// Runs `target`'s listeners for `event` (record `record`) in one phase: `capturePhase` true runs the
// capture listeners, false the others and the handlers; `shadow`: the target is an item in a shadow
// tree (no window.event).
static bool InvokeListeners(JSContext* cx, JS::HandleValue targetValue, JS::HandleValue event, JS::HandleObject record,
                            bool capturePhase, bool shadow) {
  JS::RootedValue typeValue(cx), v(cx);
  if (!RecordGet(cx, record, "type", &typeValue)) return false;
  JS::RootedString type(cx, JS::ToString(cx, typeValue));
  if (!type) return false;
  // (a content attribute's handler no read or listener found yet goes last)
  if (!capturePhase) {
    JS::RootedValueArray<2> hookArgs(cx);
    hookArgs[0].set(targetValue);
    hookArgs[1].setString(type);
    if (!CallDispatchHook(cx, "placeUnseen", hookArgs)) return false;
  }
  JS::RootedObject target(cx, ListenerTargetOf(targetValue)), now(cx);
  if (!target) return true;
  if (!SnapshotListeners(cx, target, type, &now)) return false;
  uint32_t length;
  if (!JS::GetArrayLength(cx, now, &length)) {
    DoneListeners(now);
    return false;
  }
  // (no listener of the type at all, in either phase: the legacy type's, under that type)
  if (length == 0) {
    bool trusted;
    if (!RecordBool(cx, record, "isTrusted", &trusted)) {
      DoneListeners(now);
      return false;
    }
    JSLinearString* linear = trusted ? JS_EnsureLinearString(cx, type) : nullptr;
    for (auto& pair : kLegacyEventTypes) {
      if (!linear || !JS_LinearStringEqualsAscii(linear, pair[0])) continue;
      DoneListeners(now);
      JS::RootedValue legacy(cx);
      if (!NewString(cx, pair[1], strlen(pair[1]), &legacy) || !RecordSet(cx, record, "type", legacy)) return false;
      bool ok = InvokeListeners(cx, targetValue, event, record, capturePhase, shadow);
      JS::AutoSaveExceptionState saved(cx);
      v.setString(type);
      if (!RecordSet(cx, record, "type", v)) return false;
      return ok;
    }
  }
  bool ok = RecordSet(cx, record, "currentTarget", targetValue);
  JS::RootedValue callback(cx), incumbent(cx), handlerArgs(cx);
  for (uint32_t i = 0; ok && i < length; i += 3) {
    bool stopNow;
    if (!(ok = RecordBool(cx, record, "_stopNow", &stopNow)) || stopNow) break;
    if (!(ok = JS_GetElement(cx, now, i, &callback) && JS_GetElement(cx, now, i + 1, &v) && JS_GetElement(cx, now, i + 2, &incumbent))) break;
    uint32_t flags = v.isInt32() ? uint32_t(v.toInt32()) : 0;
    if (flags & LF_REMOVED) continue;
    if (flags & LF_HANDLER) {
      // (a handler runs in the bubbling and target phases only)
      if (!capturePhase) {
        JS::RootedValueArray<4> hookArgs(cx);
        hookArgs[0].set(targetValue);
        hookArgs[1].set(event);
        hookArgs[2].setBoolean(flags & LF_PASSIVE);
        hookArgs[3].setBoolean(shadow);
        ok = CallDispatchHook(cx, "runHandlerEntry", hookArgs);
      }
      continue;
    }
    if (!!(flags & LF_CAPTURE) != capturePhase) continue;
    if (flags & LF_ONCE) {
      JSAutoRealm tr(cx, target);
      JS::RootedObject listObj(cx);
      JS::RootedId typeId(cx);
      JS::RootedValue cb(cx, callback);
      if (!(ok = ListObjectOf(cx, target, false, &listObj) && JS_StringToId(cx, type, &typeId) && JS_WrapValue(cx, &cb))) break;
      if (listObj) {
        ptrdiff_t k = FindListener(ListOf(listObj), typeId, cb, flags & LF_CAPTURE);
        if (k >= 0 && !(ok = RemoveListenerEntry(cx, listObj, size_t(k)))) break;
      }
    }
    // the listener's realm's window's event while it runs
    JS::RootedObject win(cx, EventWindowOf(cx, callback, shadow));
    JS::RootedValue old(cx);
    if (win && !(ok = SwapCurrentEvent(cx, win, event, &old))) break;
    tJs->callbackDepth++;
    // (HandleEventSingleListener sets mInPassiveListener around the call; WidgetEvent::mFlags.
    // mExceptionWasRaised: IndexedDB aborts a transaction on it)
    bool reported = false;
    ok = RecordSetBool(cx, record, "_inPassiveListener", flags & LF_PASSIVE) && PushIncumbent(cx, incumbent);
    if (ok) {
      ok = CallListenerReporting(cx, callback, targetValue, event, "uncaught exception in a listener:", &reported);
      JS::AutoSaveExceptionState saved(cx);
      if (!PopIncumbent(cx)) ok = false;
    }
    if (ok && reported) ok = RecordSetBool(cx, record, "_exceptionWasRaised", true);
    if (ok) ok = RecordSetBool(cx, record, "_inPassiveListener", false);
    // the checkpoint with window.event still this event (nsAutoMicroTask's scope ends before
    // HandleEventSingleListener puts the old one back)
    {
      JS::AutoSaveExceptionState saved(cx);
      MrtJs* js = tJs;
      if (js->callbackDepth > 0 && --js->callbackDepth == 0) MicrotaskCheckpoint(js);
      JS::RootedValue ignored(cx);
      if (win && !SwapCurrentEvent(cx, win, old, &ignored)) ok = false;
    }
  }
  DoneListeners(now);
  if (!ok) return false;
  // A handler the runtime's own objects keep as an own data property (TextTrack's oncuechange),
  // which has no place in the list: after the listeners. Only an own property is read.
  bool stopNow;
  if (capturePhase || !RecordBool(cx, record, "_stopNow", &stopNow) || stopNow) return !JS_IsExceptionPending(cx);
  std::string name = "on";
  {
    JS::UniqueChars t = JS_EncodeStringToUTF8(cx, type);
    if (!t) return false;
    name += t.get();
  }
  JS::Rooted<mozilla::Maybe<JS::PropertyDescriptor>> desc(cx);
  JS::RootedObject targetObj(cx, &targetValue.toObject());
  if (!JS_GetOwnPropertyDescriptor(cx, targetObj, name.c_str(), &desc)) return false;
  if (desc.isNothing() || !desc->hasValue()) return true;
  JS::RootedValueArray<5> hookArgs(cx);
  hookArgs[0].set(targetValue);
  hookArgs[1].set(event);
  hookArgs[2].set(desc->value());
  hookArgs[3].setBoolean(false);
  hookArgs[4].setBoolean(shadow);
  return CallDispatchHook(cx, "runHandler", hookArgs);
}

// ---- dispatchEvent ----

struct DispatchPath {
  JS::RootedValueVector values;
  std::vector<uint32_t> ids;
  std::vector<uint8_t> closedRoot, closedSlot;
  explicit DispatchPath(JSContext* cx) : values(cx) {}
  bool push(JS::HandleValue v, uint32_t id, bool root, bool slot) {
    ids.push_back(id);
    closedRoot.push_back(root);
    closedSlot.push_back(slot);
    return values.append(v);
  }
};

// "get the parent" of node `id` (value `n`): a slotted node's slot, a shadow root's host (not for an
// event that is not composed and started in that tree), the window after the window's document,
// except for a load event (Document::GetEventTargetParent, bug 335251); undefined for none.
static bool ParentInPath(JSContext* cx, uint32_t id, uint32_t firstRoot, bool composed, bool load, uint32_t ownDocument,
                         JS::MutableHandleValue rval, uint32_t* parentId) {
  rval.setUndefined();
  *parentId = 0;
  if (!id) return true;
  uint32_t host = ShadowHostOf(id);
  if (host) {
    if (!composed && id == firstRoot) return true;
    *parentId = host;
    return Wrap(cx, host, rval);
  }
  uint32_t slot = mrt_dom_link(tJs->host, id, LINK_ASSIGNED_SLOT);
  if (slot) {
    *parentId = slot;
    return Wrap(cx, slot, rval);
  }
  uint32_t p = mrt_dom_link(tJs->host, id, LINK_PARENT);
  if (p) {
    *parentId = p;
    return Wrap(cx, p, rval);
  }
  if (id == ownDocument && !load) rval.setObject(*js::ToWindowProxyIfWindow(JS::CurrentGlobalOrNull(cx)));
  return true;
}

static bool IsHTMLFormElement(uint32_t id) {
  if (!id || mrt_dom_kind(tJs->host, id) != KIND_ELEMENT) return false;
  const char* s;
  size_t len;
  return mrt_dom_name(tJs->host, id, &s, &len) == NS_HTML && std::string_view(s, len) == "form";
}

// Whether an event of this type gives a text control its editor when it reaches one (Gecko's
// TextControlElement::NeedToInitializeEditorForEvent): not a MouseEvent, of no derived class, that
// tells of the pointer's moves.
static bool MakesTextEditor(JSContext* cx, JS::HandleValue event, JSString* type, bool* yes) {
  *yes = true;
  JSObject* obj = js::CheckedUnwrapStatic(&event.toObject());
  if (!obj || JS::GetClass(obj) != &kEventClass || EventLeaf(obj) != IFACE_MouseEvent) return true;
  JSLinearString* linear = JS_EnsureLinearString(cx, type);
  if (!linear) return false;
  for (const char* quiet : {"mousemove", "mouseover", "mouseout"}) {
    if (JS_LinearStringEqualsAscii(linear, quiet)) *yes = false;
  }
  return true;
}

// The dispatch proper, after the record's dispatch flag is set (`EventTarget_dispatchEvent` clears
// it whatever happens here).
static bool DispatchAlongPath(JSContext* cx, JS::HandleValue targetValue, JS::HandleValue event, JS::HandleObject record,
                              JS::MutableHandleValue lastTarget, JS::MutableHandleValue lastRelated, bool* clearTargets,
                              bool* hasRelated) {
  JS::RootedObject global(cx, JS::CurrentGlobalOrNull(cx));
  uint32_t targetId = DispatchNode(targetValue);
  DispatchPath path(cx);
  if (!path.push(targetValue, targetId, IsClosedShadowRoot(targetId), false)) return false;
  // the relatedTarget each entry set, when the event has one that is a node
  JS::RootedValue related(cx, JS::NullValue()), r(cx), v(cx);
  if (!JS_HasProperty(cx, record, "relatedTarget", hasRelated)) return false;
  if (*hasRelated && !RecordGet(cx, record, "relatedTarget", &related)) return false;
  bool relatedIsNode = DispatchNode(related) != 0;
  JS::RootedValueVector relatedAt(cx);
  std::vector<uint8_t> relatedSet;
  bool skip = false;
  if (relatedIsNode) {
    if (!Retarget(cx, related, targetValue, &r)) return false;
    if (r.get() == targetValue.get() && r.get() != related.get()) skip = true;
    else {
      if (!relatedAt.append(r)) return false;
      relatedSet.push_back(1);
    }
  }
  bool composed, load = false, makesTextEditor = true;
  if (!RecordBool(cx, record, "composed", &composed)) return false;
  {
    JS::RootedValue type(cx);
    if (!RecordGet(cx, record, "type", &type)) return false;
    if (type.isString()) {
      JSLinearString* linear = JS_EnsureLinearString(cx, type.toString());
      if (!linear) return false;
      load = JS_LinearStringEqualsAscii(linear, "load");
      if (!MakesTextEditor(cx, event, type.toString(), &makesTextEditor)) return false;
    }
  }
  if (skip) {
    // (the target cannot handle it: no path)
  } else if (targetId) {
    uint32_t firstRoot = RootOfNode(targetId);
    // the window's document, the one node whose parent is the window
    uint32_t ownDocument = 0;
    if (!IsWorkerGlobalObject(global)) {
      if (!JS_GetProperty(cx, global, "document", &v)) return false;
      ownDocument = DispatchNode(v);
    }
    JS::RootedValue n(cx), known(cx), last(cx);
    uint32_t id;
    if (!ParentInPath(cx, targetId, firstRoot, composed, load, ownDocument, &n, &id)) return false;
    while (!n.isUndefined()) {
      if (relatedIsNode && IsContentNode(id)) {
        last.set(path.values[path.values.length() - 1]);
        if (!Retarget(cx, related, n, &r) || !Retarget(cx, targetValue, last, &known)) return false;
        uint32_t knownId = DispatchNode(known);
        if (!(knownId && ShadowIncludingContains(RootOfNode(knownId), id)) && n.get() == r.get()) break;
        while (relatedSet.size() < path.ids.size()) {
          if (!relatedAt.append(JS::UndefinedValue())) return false;
          relatedSet.push_back(0);
        }
        if (!relatedAt.append(r)) return false;
        relatedSet.push_back(1);
      }
      uint32_t prev = path.ids.back();
      bool viaSlot = !ShadowHostOf(prev) && prev && mrt_dom_link(tJs->host, prev, LINK_ASSIGNED_SLOT) == id && id;
      uint32_t slotRoot = id ? RootOfNode(id) : 0;
      bool closedSlot = viaSlot && slotRoot && mrt_dom_kind(tJs->host, slotRoot) == KIND_SHADOW_ROOT &&
                        (mrt_dom_shadow_flags(tJs->host, slotRoot) & SR_CLOSED);
      if (!path.push(n, id, IsClosedShadowRoot(id), closedSlot)) return false;
      if (!id) break;  // (the window: its parent is none)
      if (!ParentInPath(cx, id, firstRoot, composed, load, ownDocument, &n, &id)) return false;
    }
  } else if (targetValue.isObject()) {
    // targets that are not nodes name their parent as Gecko's GetEventTargetParent does (an
    // IndexedDB request's events go on to its transaction, then its database)
    JS::RootedValue n(cx, targetValue), fn(cx);
    for (;;) {
      if (!n.isObject()) break;
      JS::RootedObject o(cx, &n.toObject());
      if (!JS_GetProperty(cx, o, "_eventTargetParent", &fn)) return false;
      if (!fn.isObject() || !JS::IsCallable(&fn.toObject())) break;
      if (!JS_CallFunctionValue(cx, o, fn, JS::HandleValueArray::empty(), &n)) return false;
      if (!JS::ToBoolean(n)) break;
      if (!path.push(n, DispatchNode(n), false, false)) return false;
    }
  }
  size_t len = path.values.length();
  // the relatedTarget at entry i: the nearest one set at or inside it
  auto relatedOf = [&](size_t i, JS::MutableHandleValue out) {
    out.set(related);
    if (!relatedIsNode) return;
    for (size_t j = std::min(i + 1, relatedSet.size()); j > 0; j--) {
      if (relatedSet[j - 1]) {
        out.set(relatedAt[j - 1]);
        return;
      }
    }
  };
  auto setRelated = [&](size_t i) {
    if (!*hasRelated) return true;
    JS::RootedValue rv(cx);
    relatedOf(i, &rv);
    return RecordSet(cx, record, "relatedTarget", rv);
  };
  JS::RootedValue legacyTarget(cx);
  if (!RecordGet(cx, record, "_legacyTarget", &legacyTarget)) return false;
  if (skip) {
    lastTarget.set(targetValue);
    lastRelated.set(related);
  } else {
    JS::RootedValue lastEntry(cx, path.values[len - 1]);
    if (JS::ToBoolean(legacyTarget)) lastTarget.set(legacyTarget);
    else if (!Retarget(cx, targetValue, lastEntry, lastTarget)) return false;
    relatedOf(len - 1, lastRelated);
  }
  *clearTargets = NodeInShadowTree(DispatchNode(lastTarget)) || NodeInShadowTree(DispatchNode(lastRelated));
  if (skip) return true;
  // (before the first listener, which may set the control's value)
  if (makesTextEditor) mrt_dom_event_reaches(tJs->host, path.ids.data(), path.ids.size());
  // each entry's retargeted target, as the path was built (DOM's shadow-adjusted target), so a
  // listener that moves nodes changes neither; and whether it is an item in a shadow tree
  JS::RootedValueVector adjusted(cx);
  std::vector<uint8_t> shadowAt(len);
  for (size_t i = 0; i < len; i++) {
    JS::RootedValue entry(cx, path.values[i]), a(cx);
    if (!Retarget(cx, targetValue, entry, &a) || !adjusted.append(a)) return false;
    shadowAt[i] = ItemInShadowTree(path.ids[i]);
  }
  // the path and its closed roots and closed trees' slots (composedPath)
  {
    JS::RootedObject pathArray(cx, JS::NewArrayObject(cx, path.values));
    JS::RootedObject rootsArray(cx, JS::NewArrayObject(cx, len)), slotsArray(cx, JS::NewArrayObject(cx, len));
    if (!pathArray || !rootsArray || !slotsArray) return false;
    for (size_t i = 0; i < len; i++) {
      if (!JS_SetElement(cx, rootsArray, uint32_t(i), path.closedRoot[i] ? JS::TrueHandleValue : JS::FalseHandleValue) ||
          !JS_SetElement(cx, slotsArray, uint32_t(i), path.closedSlot[i] ? JS::TrueHandleValue : JS::FalseHandleValue)) {
        return false;
      }
    }
    v.setObject(*pathArray);
    if (!RecordSet(cx, record, "_path", v)) return false;
    v.setObject(*rootsArray);
    if (!RecordSet(cx, record, "_closedRoot", v)) return false;
    v.setObject(*slotsArray);
    if (!RecordSet(cx, record, "_closedSlot", v)) return false;
  }
  auto stopped = [&](bool* yes) { return RecordBool(cx, record, "_stop", yes); };
  bool stop;
  JS::RootedValue entry(cx), phase(cx);
  // A host the target was retargeted to is at the target too: eventPhase 2 there in both passes, and
  // its non-capture listeners run even for a non-bubbling event (Gecko's Event::EventPhase is
  // AT_TARGET when currentTarget is target; HandleEventTargetChain runs an item with a new target
  // whether or not the event bubbles).
  for (size_t i = len - 1; i > 0; i--) {
    if (!stopped(&stop)) return false;
    if (stop) break;
    entry.set(path.values[i]);
    phase.setInt32(adjusted[i] == entry.get() ? 2 : 1);
    if (!RecordSet(cx, record, "eventPhase", phase) || !RecordSet(cx, record, "target", adjusted[i]) || !setRelated(i) ||
        !InvokeListeners(cx, entry, event, record, true, shadowAt[i])) {
      return false;
    }
  }
  // At the target, its capture listeners first, then the others (HandleEventTargetChain calls the
  // target item twice); a capture listener that stops propagation there keeps the others from running.
  if (!stopped(&stop)) return false;
  if (!stop) {
    phase.setInt32(2);
    JS::RootedValue t(cx, JS::ToBoolean(legacyTarget) ? legacyTarget.get() : targetValue.get());
    if (!RecordSet(cx, record, "eventPhase", phase) || !RecordSet(cx, record, "target", t) || !setRelated(0) ||
        !InvokeListeners(cx, targetValue, event, record, true, shadowAt[0]) || !stopped(&stop)) {
      return false;
    }
    if (!stop && !InvokeListeners(cx, targetValue, event, record, false, shadowAt[0])) return false;
  }
  // A submit or reset event stops at an HTML form that is not its target, before that form's
  // listeners (Gecko's HTMLFormElement::WillHandleEvent)
  bool formEvent = false, bubbles;
  {
    JS::RootedValue type(cx);
    if (!RecordGet(cx, record, "type", &type)) return false;
    if (type.isString()) {
      JSLinearString* linear = JS_EnsureLinearString(cx, type.toString());
      if (!linear) return false;
      formEvent = JS_LinearStringEqualsAscii(linear, "submit") || JS_LinearStringEqualsAscii(linear, "reset");
    }
  }
  for (size_t i = 1; i < len; i++) {
    if (!stopped(&stop)) return false;
    if (stop) break;
    entry.set(path.values[i]);
    bool atTarget = adjusted[i] == entry.get();
    if (!RecordBool(cx, record, "bubbles", &bubbles)) return false;
    if (!atTarget && !bubbles) continue;
    if (formEvent && entry.get() != targetValue.get() && IsHTMLFormElement(path.ids[i])) {
      if (!RecordSetBool(cx, record, "_stop", true)) return false;
      break;
    }
    phase.setInt32(atTarget ? 2 : 3);
    if (!RecordSet(cx, record, "eventPhase", phase) || !RecordSet(cx, record, "target", adjusted[i]) || !setRelated(i) ||
        !InvokeListeners(cx, entry, event, record, false, shadowAt[i])) {
      return false;
    }
  }
  return true;
}

// dispatchEvent(event): DOM's dispatch; true unless the event was canceled. `this` undefined or null
// is the window (a bare dispatchEvent(...) in a script).
static bool EventTarget_dispatchEvent(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  // (the receiver check first, as Web IDL's operation steps have it: the window for undefined or
  // null, else an EventTarget; a worker's dispatchEvent had it from prelude.js's guard until c395e)
  JS::RootedValue targetValue(cx);
  if (!ListenerReceiver(cx, args, "dispatchEvent", &targetValue)) return false;
  // An event of another compartment that this one may use (document.domain) is dispatched too, as
  // Gecko's binding unwraps it: its record is read and written through a wrapper (task 52a65: Gmail
  // dispatches a frame's load event at the frame element).
  JS::RootedObject record(cx);
  if (JSObject* eventObj = EventFromValue(cx, args.get(0))) {
    record = EventRecord(eventObj);
  } else if (JSObject* other = EventOfOtherCompartment(cx, args.get(0))) {
    record = EventRecord(other);
    if (!JS_WrapObject(cx, &record)) return false;
  } else {
    if (args.length() < 1) return ThrowTypeError(cx, "EventTarget.dispatchEvent: At least 1 argument required, but only 0 passed");
    return ThrowTypeError(cx, "EventTarget.dispatchEvent: Argument 1 does not implement interface Event.");
  }
  JS::RootedValue event(cx, args[0]);
  if (!JS_WrapValue(cx, &event)) return false;
  bool dispatching, initialized, trustedDispatch;
  if (!RecordBool(cx, record, "_dispatching", &dispatching) || !RecordBool(cx, record, "_initialized", &initialized)) return false;
  // (NS_ERROR_DOM_INVALID_STATE_ERR, domerr.msg's text)
  if (dispatching || !initialized) {
    return ThrowNativeDOMException(cx, "InvalidStateError", "An attempt was made to use an object that is not, or is no longer, usable");
  }
  if (!RecordBool(cx, record, "_trustedDispatch", &trustedDispatch)) return false;
  if (!RecordSetBool(cx, record, trustedDispatch ? "_trustedDispatch" : "isTrusted", false) ||
      !RecordSetBool(cx, record, "_dispatching", true)) {
    return false;
  }
  JS::RootedValue lastTarget(cx, JS::NullValue()), lastRelated(cx, JS::NullValue());
  bool clearTargets = false, hasRelated = false;
  bool ok = DispatchAlongPath(cx, targetValue, event, record, &lastTarget, &lastRelated, &clearTargets, &hasRelated);
  {
    // (the flags are cleared whatever happened)
    JS::AutoSaveExceptionState saved(cx);
    JS::RootedValue v(cx, clearTargets ? JS::NullValue() : lastTarget.get());
    bool cleaned = RecordSet(cx, record, "target", v);
    if (cleaned && hasRelated) {
      v.set(clearTargets ? JS::NullValue() : lastRelated.get());
      cleaned = RecordSet(cx, record, "relatedTarget", v);
    }
    v.setInt32(0);
    cleaned = cleaned && RecordSet(cx, record, "eventPhase", v);
    v.setNull();
    cleaned = cleaned && RecordSet(cx, record, "currentTarget", v);
    for (const char* key : {"_path", "_closedRoot", "_closedSlot"}) {
      JSObject* a = cleaned ? JS::NewArrayObject(cx, 0) : nullptr;
      if (!a) {
        cleaned = false;
        break;
      }
      v.setObject(*a);
      cleaned = RecordSet(cx, record, key, v);
    }
    cleaned = cleaned && RecordSetBool(cx, record, "_dispatching", false) && RecordSetBool(cx, record, "_stop", false) &&
              RecordSetBool(cx, record, "_stopNow", false);
    if (!cleaned) {
      ok = false;
      saved.drop();
    }
  }
  if (!ok) return false;
  bool prevented;
  if (!RecordBool(cx, record, "defaultPrevented", &prevented)) return false;
  args.rval().setBoolean(!prevented);
  return true;
}

// setIncumbents(array): prelude.js's INCUMBENTS, which the listener calls push and pop
static bool Events_setIncumbents(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  args.rval().setUndefined();
  if (!args.get(0).isObject()) return ThrowTypeError(cx, "setIncumbents: not an array");
  if (!tJs->incumbents) tJs->incumbents = std::make_unique<JS::PersistentRootedObject>(cx, &args[0].toObject());
  return true;
}

static const JSFunctionSpec kDispatchAdapters[] = {
    JS_FN("dispatchEvent", EventTarget_dispatchEvent, 1, 0),
    JS_FN("swapEventFor", Events_swapEventFor, 3, 0),
    JS_FN("setIncumbents", Events_setIncumbents, 1, 0),
    JS_FS_END};

// window.event's accessors for prelude.js, named as Web IDL names them
static bool DefineWindowEventAccessors(JSContext* cx, JS::HandleObject adapters) {
  // (each rooted before the next allocation, which may move it)
  JSFunction* get = JS_NewFunction(cx, Window_getEvent, 0, 0, "get event");
  if (!get) return false;
  JS::RootedValue g(cx, JS::ObjectValue(*JS_GetFunctionObject(get)));
  JSFunction* set = JS_NewFunction(cx, Window_setEvent, 1, 0, "set event");
  if (!set) return false;
  JS::RootedValue s(cx, JS::ObjectValue(*JS_GetFunctionObject(set)));
  return JS_DefineProperty(cx, adapters, "eventGetter", g, 0) && JS_DefineProperty(cx, adapters, "eventSetter", s, 0);
}

// __mrtEvents on `global`: the events' natives (native_events.h), the listeners' (native_listeners.h)
// and dispatch's; prelude.js takes it and deletes the name.
static bool DefineEventAdapters(JSContext* cx, JS::HandleObject global) {
  JS::RootedObject adapters(cx, JS_NewPlainObject(cx));
  return adapters && JS_DefineFunctions(cx, adapters, kEventAdapters) && JS_DefineFunctions(cx, adapters, kListenerAdapters) &&
         JS_DefineFunctions(cx, adapters, kDispatchAdapters) && DefineWindowEventAccessors(cx, adapters) &&
         JS_DefineProperty(cx, global, "__mrtEvents", adapters, 0);
}
