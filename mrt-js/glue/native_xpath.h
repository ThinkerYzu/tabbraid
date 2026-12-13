// XPathEvaluator, XPathExpression, XPathResult and Document's XPathEvaluatorMixin in C++ (A27 native
// bindings stage 7, task 5bd41, checkpoint 7c; NATIVE-DOM-BINDINGS.md "Stage 7"). Included once, by
// mrt_js.cpp, after the XPath engine's glue (the expression and result-watch classes, the
// resolver's call), with the registry already defined; native_interfaces.h and native_nodes.h
// declare what their tables name. Not a header of its own.
//
// These were bridge.js's piece "traversal" (Gecko's dom/xslt/xpath bindings): JS objects whose
// state was a shared WeakMap entry. Here an XPathExpression is a native object owning its compiled
// expression (mrt_xpath::Expression) and the evaluator's document (a node id, 0 for a constructed
// evaluator's); an XPathResult one holding its type, its value or its nodes (an array of the nodes
// and Attrs) and its position, and owning its watch record (tJs->xpathResults: an iterator result
// observes its first node's document, as Gecko's XPathResult does). Gecko's engine parses and
// evaluates, as before.

// ---- the objects ----

// XE_SOURCE and XE_NAMESPACES are what a persistent checkpoint saves (task 67c73): the expression's
// text, and the resolver's answers in the order the parser asked, [[prefix, uri or null]...]
// (undefined without a resolver), so a restore compiles it again without calling the page's resolver.
enum XPathExpressionSlot { XE_EXPRESSION, XE_DOCUMENT, XE_SOURCE, XE_NAMESPACES, XE_SLOTS };
enum XPathResultSlot { XR_TYPE, XR_VALUE, XR_NODES, XR_POSITION, XR_WATCH, XR_SLOTS };

static void DeleteXPathResultWatch(XPathResultWatch* w) {
  if (!w) return;
  if (tJs) {
    std::vector<XPathResultWatch*>& table = tJs->xpathResults;
    XPathResultWatch* last = table.back();
    table[w->index] = last;
    last->index = w->index;
    table.pop_back();
  }
  delete w;
}
static void NativeXPathExpression_finalize(JS::GCContext* gcx, JSObject* obj) {
  mrt_xpath::Free(JS::GetMaybePtrFromReservedSlot<mrt_xpath::Expression>(obj, XE_EXPRESSION));
}
static void XPathResult_finalize(JS::GCContext* gcx, JSObject* obj) {
  DeleteXPathResultWatch(JS::GetMaybePtrFromReservedSlot<XPathResultWatch>(obj, XR_WATCH));
}
static const JSClassOps kNativeXPathExpressionOps = {nullptr, nullptr, nullptr, nullptr, nullptr,
                                                     nullptr, NativeXPathExpression_finalize, nullptr, nullptr, nullptr};
static const JSClass kNativeXPathExpressionClass = {"XPathExpression", JSCLASS_HAS_RESERVED_SLOTS(XE_SLOTS) | JSCLASS_FOREGROUND_FINALIZE,
                                                    &kNativeXPathExpressionOps};
static const JSClassOps kXPathResultOps = {nullptr, nullptr, nullptr, nullptr, nullptr, nullptr, XPathResult_finalize, nullptr, nullptr, nullptr};
static const JSClass kXPathResultClass = {"XPathResult", JSCLASS_HAS_RESERVED_SLOTS(XR_SLOTS) | JSCLASS_FOREGROUND_FINALIZE, &kXPathResultOps};
static const JSClass kXPathEvaluatorClass = {"XPathEvaluator", 0};

static bool XPathEvaluator_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kXPathEvaluatorClass;
  return true;
}
static bool XPathExpression_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kNativeXPathExpressionClass;
  return true;
}
static bool XPathResult_implements(JSContext* cx, JS::HandleObject obj, bool* yes) {
  *yes = JS::GetClass(obj) == &kXPathResultClass;
  return true;
}
// An XPathResult `v` is (seen through a permitted wrapper), or null.
static JSObject* XPathResultObject(JS::HandleValue v) {
  if (!v.isObject()) return nullptr;
  JSObject* obj = &v.toObject();
  if (js::IsCrossCompartmentWrapper(obj)) obj = js::CheckedUnwrapStatic(obj);
  return obj && JS::GetClass(obj) == &kXPathResultClass ? obj : nullptr;
}

static bool IsSnapshotType(int t) { return t == 6 || t == 7; }
static bool IsIteratorType(int t) { return t == 4 || t == 5; }
static bool IsNodeResultType(int t) { return t == 8 || t == 9; }
static bool XPathResultInvalid(JSObject* result) {
  auto* w = JS::GetMaybePtrFromReservedSlot<XPathResultWatch>(result, XR_WATCH);
  return w && w->invalid;
}

// An XPCOM Exception (Gecko's dom/bindings/Exceptions.cpp), made by bridge.js's geckoException in
// `global` (the adapter __mrt.geckoException); false, for the native to return.
static bool ThrowGeckoException(JSContext* cx, JS::HandleObject global, const char* name, uint32_t result, const char* defaultMessage,
                                JS::HandleValue message = JS::UndefinedHandleValue) {
  JS::RootedValue mrt(cx), fn(cx), rval(cx);
  JSAutoRealm ar(cx, global);
  if (!JS_GetProperty(cx, global, "__mrt", &mrt) || !mrt.isObject()) return ThrowTypeError(cx, "%s", defaultMessage);
  JS::RootedObject mrtObj(cx, &mrt.toObject());
  if (!JS_GetProperty(cx, mrtObj, "geckoException", &fn)) return false;
  if (!fn.isObject()) return ThrowTypeError(cx, "%s", defaultMessage);
  JS::RootedValueArray<4> a(cx);
  if (!NewString(cx, name, strlen(name), a[0]) || !NewString(cx, defaultMessage, strlen(defaultMessage), a[2])) return false;
  a[1].setNumber(result);
  a[3].set(message.isUndefined() ? JS_GetEmptyStringValue(cx) : message.get());
  if (!JS_WrapValue(cx, a[3])) return false;
  if (!JS_CallFunctionValue(cx, mrtObj, fn, a, &rval)) return false;
  JS_SetPendingException(cx, rval);
  return false;
}

// ---- the resolver: XPathNSResolver as a callback interface ----
//
// XPathNSResolver.lookupNamespaceURI as the parser calls it (Web IDL's call a user object's
// operation, Gecko's CallbackInterface with eReportExceptions): a callable resolver is called,
// otherwise its lookupNamespaceURI, read at each call; what it throws is reported at the resolver's
// window and the prefix is unknown (null).
struct NativeXPathResolverCall {
  JSContext* cx;
  JS::HandleObject resolver;
  bool failed;  // (out of memory only: an exception the resolver throws is reported)
  JS::HandleObject answers;  // each answer appended as [prefix, uri or null] (XE_NAMESPACES)
};
// Appends the answer for `prefix` (null: unknown) to the call's answers; false only on OOM.
static bool RecordXPathAnswer(NativeXPathResolverCall* call, JS::HandleValue prefix, const std::u16string* uri) {
  JSContext* cx = call->cx;
  JS::RootedValueArray<2> pair(cx);
  pair[0].set(prefix);
  if (!uri) pair[1].setNull();
  else if (!NewUTF16(cx, *uri, pair[1])) return false;
  JS::RootedObject entry(cx, JS::NewArrayObject(cx, pair));
  uint32_t length;
  if (!entry || !JS::GetArrayLength(cx, call->answers, &length)) return false;
  JS::RootedValue v(cx, JS::ObjectValue(*entry));
  return JS_DefineElement(cx, call->answers, length, v, JSPROP_ENUMERATE);
}
static bool NativeXPathResolve(void* aClosure, const std::u16string* aPrefix, std::u16string& aURI) {
  auto* call = static_cast<NativeXPathResolverCall*>(aClosure);
  if (call->failed) return false;
  JSContext* cx = call->cx;
  JS::RootedValue prefix(cx), rval(cx), f(cx, JS::ObjectValue(*call->resolver)), thisv(cx);
  if (!NewUTF16(cx, *aPrefix, &prefix)) {
    call->failed = true;
    return false;
  }
  bool ok = true;
  if (!JS::IsCallable(call->resolver)) {
    thisv.setObject(*call->resolver);
    ok = JS_GetProperty(cx, call->resolver, "lookupNamespaceURI", &f);
    if (ok && (!f.isObject() || !JS::IsCallable(&f.toObject()))) ok = ThrowTypeError(cx, "'lookupNamespaceURI' member of XPathNSResolver is not callable.");
  }
  ok = ok && JS::Call(cx, thisv, f, JS::HandleValueArray(prefix), &rval);
  if (ok && rval.isNullOrUndefined()) {
    if (!RecordXPathAnswer(call, prefix, nullptr)) call->failed = true;
    return false;
  }
  if (ok) {
    JS::RootedString s(cx, JS::ToString(cx, rval));
    if (s) {
      rval.setString(s);
      if (ArgUTF16(cx, rval, aURI)) {
        if (!RecordXPathAnswer(call, prefix, &aURI)) {
          call->failed = true;
          return false;
        }
        return true;
      }
    }
  }
  JS::RootedValue exn(cx);
  if (!JS_GetPendingException(cx, &exn)) {
    call->failed = true;
    return false;
  }
  JS_ClearPendingException(cx);
  ReportExceptionAt(cx, call->resolver, exn, nullptr, "uncaught exception in an XPathNSResolver:");
  if (!RecordXPathAnswer(call, prefix, nullptr)) call->failed = true;
  return false;
}

// The resolver a restored expression is compiled with (task 67c73): the saved answers, in the order
// the source's parser asked; a prefix asked out of that order fails the compile (`failed`).
struct XPathReplay {
  std::vector<std::pair<std::u16string, std::optional<std::u16string>>> answers;
  size_t next = 0;
  bool failed = false;
};
static bool XPathReplayResolve(void* aClosure, const std::u16string* aPrefix, std::u16string& aURI) {
  auto* replay = static_cast<XPathReplay*>(aClosure);
  if (replay->failed || replay->next >= replay->answers.size() || replay->answers[replay->next].first != *aPrefix) {
    replay->failed = true;
    return false;
  }
  const auto& answer = replay->answers[replay->next++].second;
  if (!answer) return false;
  aURI = *answer;
  return true;
}

// ---- making and evaluating ----

// XPathEvaluator::CreateExpression in `global`'s realm: `document` is the evaluator's (0 for a
// constructed one).
static bool CreateXPathExpression(JSContext* cx, JS::HandleObject global, JS::HandleString expression, JS::HandleObject resolver,
                                  uint32_t document, JS::MutableHandleObject rval) {
  std::u16string text;
  JS::RootedValue ev(cx, JS::StringValue(expression));
  if (!ArgUTF16(cx, ev, text)) return false;
  JS::RootedObject answers(cx, resolver ? JS::NewArrayObject(cx, 0) : nullptr);
  if (resolver && !answers) return false;
  NativeXPathResolverCall call{cx, resolver, false, answers};
  bool caseSensitive = !document || (mrt_dom_node_flags(tJs->host, document) & 1);
  mrt_xpath::SetHost(tJs->host);
  mrt_xpath::CompileError error;
  mrt_xpath::Expression* compiled = mrt_xpath::Compile(text, resolver ? NativeXPathResolve : nullptr, &call, caseSensitive, &error);
  if (call.failed) {
    mrt_xpath::Free(compiled);
    return false;
  }
  if (!compiled) {
    if (error == 1) return ThrowNamedDOMException(cx, "SyntaxError", "The expression is not a legal expression");
    return ThrowNamedDOMException(cx, "NamespaceError",
                                  "An attempt was made to create or change an object in a way which is incorrect with regard to namespaces");
  }
  JS::RootedObject proto(cx), ctor(cx);
  if (!EnsureInterface(cx, global, IFACE_XPATH_EXPRESSION, &proto, &ctor)) {
    mrt_xpath::Free(compiled);
    return false;
  }
  {
    JSAutoRealm ar(cx, global);
    rval.set(JS_NewObjectWithGivenProto(cx, &kNativeXPathExpressionClass, proto));
  }
  if (!rval) {
    mrt_xpath::Free(compiled);
    return false;
  }
  JS::SetReservedSlot(rval, XE_EXPRESSION, JS::PrivateValue(compiled));
  JS::SetReservedSlot(rval, XE_DOCUMENT, JS::Int32Value(int32_t(document)));
  JS::SetReservedSlot(rval, XE_SOURCE, JS::StringValue(expression));
  JS::SetReservedSlot(rval, XE_NAMESPACES, answers ? JS::ObjectValue(*answers) : JS::UndefinedValue());
  return true;
}

// The document of a node or an Attr (its own for a document).
static uint32_t XPathDocumentOf(JS::HandleValue v) {
  if (uint32_t id = NodeOf(v)) return mrt_dom_kind(tJs->host, id) == KIND_DOCUMENT ? id : mrt_dom_node_document(tJs->host, id);
  if (JSObject* attr = AttrObject(v)) return AttrDocumentId(attr);
  return 0;
}

// XPathExpression::EvaluateWithContext, and XPathResult::SetExprResult on a new or reused result
// (`inResult`, any window's XPathResult; another object is ignored); the new one in `global`'s realm.
static bool EvaluateXPathExpression(JSContext* cx, JS::HandleObject global, JS::HandleObject expression, JS::HandleValue contextValue,
                                    uint16_t type, JS::HandleValue inResult, const char* what, JS::MutableHandleValue rval) {
  JS::RootedObject reused(cx, XPathResultObject(inResult));
  if (type > 9) return ThrowNamedDOMException(cx, "NotSupportedError", "Operation is not supported");
  uint32_t document = uint32_t(JS::GetReservedSlot(expression, XE_DOCUMENT).toInt32());
  if (document && document != XPathDocumentOf(contextValue)) {
    return ThrowNamedDOMException(cx, "WrongDocumentError", "Node cannot be used in a document other than the one in which it was created");
  }
  // txXPathNativeNode::createXPathNode: an Attr is its element and its index there
  uint32_t node = NodeOf(contextValue);
  int64_t attrIndex = -1;
  int nodeType = node ? NodeTypeOf(node) : 2;
  if (nodeType == 3 || nodeType == 4) {
    if (TextData(node).empty()) return ThrowNamedDOMException(cx, "NotSupportedError", "Operation is not supported");
  } else if (nodeType != 9 && nodeType != 1 && nodeType != 2 && nodeType != 8 && nodeType != 7) {
    return ThrowNamedDOMException(cx, "NotSupportedError", "Operation is not supported");
  }
  if (nodeType == 2) {
    JSObject* attr = AttrObject(contextValue);
    uint32_t el = attr ? AttrElement(attr) : 0;
    if (el) {
      std::string ns, local;
      std::optional<std::string> prefix;
      if (!AttrNames(cx, attr, ns, prefix, local)) return false;
      attrIndex = AttrIndexByNS(el, ns, local);
    }
    if (attrIndex < 0) return ThrowGeckoException(cx, global, "NS_ERROR_FAILURE", 0x80004005, "Failure");
    node = el;
  }
  mrt_xpath::Node context{node, attrIndex >= 0 ? uint32_t(attrIndex)
                                : mrt_dom_kind(tJs->host, node) == KIND_DOCUMENT ? mrt_xpath::kDocument
                                                                                : mrt_xpath::kContent};
  mrt_xpath::SetHost(tJs->host);
  mrt_xpath::Result result;
  mrt_xpath::EvaluateError error;
  auto* compiled = JS::GetMaybePtrFromReservedSlot<mrt_xpath::Expression>(expression, XE_EXPRESSION);
  if (!mrt_xpath::Evaluate(compiled, context, type, result, error)) {
    if (error.mTypeMismatch) return ThrowTypeError(cx, "%s: Result type mismatch", what);
    bool failure = uint32_t(error.mResult) == 0x80004005;
    return ThrowGeckoException(cx, global, failure ? "NS_ERROR_FAILURE" : "", uint32_t(error.mResult), failure ? "Failure" : "<unknown>");
  }
  // the result's nodes, an Attr as its element's attribute's Attr
  JS::RootedObject nodes(cx);
  if (result.mResultType >= mrt_xpath::UNORDERED_NODE_ITERATOR_TYPE) {
    if (!(nodes = JS::NewArrayObject(cx, result.mResultNodes.size()))) return false;
    JS::RootedValue n(cx);
    for (size_t i = 0; i < result.mResultNodes.size(); i++) {
      const mrt_xpath::Node& r = result.mResultNodes[i];
      if (r.mIndex < mrt_xpath::kContent ? !AttrAt(cx, r.mNode, r.mIndex, &n) : !Wrap(cx, r.mNode, &n)) return false;
      if (!JS_SetElement(cx, nodes, i, n)) return false;
    }
  }
  JS::RootedObject out(cx, reused);
  if (!out) {
    JS::RootedObject proto(cx), ctor(cx);
    if (!EnsureInterface(cx, global, IFACE_XPATH_RESULT, &proto, &ctor)) return false;
    JSAutoRealm ar(cx, global);
    if (!(out = JS_NewObjectWithGivenProto(cx, &kXPathResultClass, proto))) return false;
  }
  JS::RootedValue value(cx);
  switch (result.mResultType) {
    case mrt_xpath::NUMBER_TYPE: value.setNumber(result.mNumberResult); break;
    case mrt_xpath::STRING_TYPE: if (!NewUTF16(cx, result.mStringResult, &value)) return false; break;
    case mrt_xpath::BOOLEAN_TYPE: value.setBoolean(result.mBooleanResult); break;
    default: value.setUndefined(); break;
  }
  if (nodes && !JS_WrapObject(cx, &nodes)) return false;
  DeleteXPathResultWatch(JS::GetMaybePtrFromReservedSlot<XPathResultWatch>(out, XR_WATCH));
  JS::SetReservedSlot(out, XR_WATCH, JS::UndefinedValue());
  JS::SetReservedSlot(out, XR_TYPE, JS::Int32Value(result.mResultType));
  JS::SetReservedSlot(out, XR_VALUE, value);
  JS::SetReservedSlot(out, XR_NODES, nodes ? JS::ObjectValue(*nodes) : JS::UndefinedValue());
  JS::SetReservedSlot(out, XR_POSITION, JS::Int32Value(0));
  if (IsIteratorType(result.mResultType) && !result.mResultNodes.empty()) {
    // If we support the document() function in DOM-XPath we need to observe all documents that we
    // have resultnodes in (Gecko's comment).
    uint32_t first = result.mResultNodes[0].mNode;
    uint32_t doc = mrt_dom_kind(tJs->host, first) == KIND_DOCUMENT ? first : mrt_dom_node_document(tJs->host, first);
    auto* w = new XPathResultWatch{doc, nodeType == 2 ? 0 : node, false, tJs->xpathResults.size()};
    tJs->xpathResults.push_back(w);
    JS::SetReservedSlot(out, XR_WATCH, JS::PrivateValue(w));
  }
  rval.setObject(*out);
  return JS_WrapValue(cx, rval);
}

// ---- XPathResult (XPathResult.webidl) ----

#define XPATH_RESULT_MEMBER                          \
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);  \
  JSAutoRealm ar(cx, &args.callee());                \
  JS::RootedObject result(cx, RangeThis(args));      \
  int type = JS::GetReservedSlot(result, XR_TYPE).toInt32()

NATIVE(XPathResult_resultType) {
  XPATH_RESULT_MEMBER;
  args.rval().setInt32(type);
  return true;
}
// numberValue, stringValue, booleanValue: the value of a result of `Type`
template <int Type>
static bool XPathResult_value(JSContext* cx, unsigned argc, JS::Value* vp) {
  XPATH_RESULT_MEMBER;
  static const char* kWhat[] = {nullptr, "XPathResult.numberValue getter: Result is not a number",
                                "XPathResult.stringValue getter: Result is not a string",
                                "XPathResult.booleanValue getter: Result is not a boolean"};
  if (type != Type) return ThrowTypeError(cx, "%s", kWhat[Type]);
  args.rval().set(JS::GetReservedSlot(result, XR_VALUE));
  return true;
}
// The node at `index` of the result's nodes, or null.
static bool XPathResultNode(JSContext* cx, JS::HandleObject result, uint32_t index, JS::MutableHandleValue rval) {
  JS::Value nodesValue = JS::GetReservedSlot(result, XR_NODES);
  rval.setNull();
  if (!nodesValue.isObject()) return true;
  JS::RootedObject nodes(cx, &nodesValue.toObject());
  uint32_t length;
  if (!JS::GetArrayLength(cx, nodes, &length)) return false;
  if (index >= length) return true;
  return JS_GetElement(cx, nodes, index, rval) && JS_WrapValue(cx, rval);
}
NATIVE(XPathResult_singleNodeValue) {
  XPATH_RESULT_MEMBER;
  if (!IsNodeResultType(type)) return ThrowTypeError(cx, "XPathResult.singleNodeValue getter: Result is not a node");
  return XPathResultNode(cx, result, 0, args.rval());
}
NATIVE(XPathResult_invalidIteratorState) {
  XPATH_RESULT_MEMBER;
  args.rval().setBoolean(IsIteratorType(type) && XPathResultInvalid(result));
  return true;
}
NATIVE(XPathResult_snapshotLength) {
  XPATH_RESULT_MEMBER;
  if (!IsSnapshotType(type)) return ThrowTypeError(cx, "XPathResult.snapshotLength getter: Result is not a snapshot");
  JS::RootedObject nodes(cx, &JS::GetReservedSlot(result, XR_NODES).toObject());
  uint32_t length;
  if (!JS::GetArrayLength(cx, nodes, &length)) return false;
  args.rval().setNumber(length);
  return true;
}
NATIVE(XPathResult_iterateNext) {
  XPATH_RESULT_MEMBER;
  if (!IsIteratorType(type)) return ThrowTypeError(cx, "XPathResult.iterateNext: Result is not an iterator");
  if (XPathResultInvalid(result)) {
    return ThrowNamedDOMException(cx, "InvalidStateError", "The document has been mutated since the result was returned");
  }
  int32_t position = JS::GetReservedSlot(result, XR_POSITION).toInt32();
  JS::SetReservedSlot(result, XR_POSITION, JS::Int32Value(position + 1));
  return XPathResultNode(cx, result, uint32_t(position), args.rval());
}
NATIVE(XPathResult_snapshotItem) {
  XPATH_RESULT_MEMBER;
  uint32_t index;
  if (!JS::ToUint32(cx, args.get(0), &index)) return false;
  if (!IsSnapshotType(type)) return ThrowTypeError(cx, "XPathResult.snapshotItem: Result is not a snapshot");
  return XPathResultNode(cx, result, index, args.rval());
}

static const NativeConst kXPathResultConsts[] = {
    {"ANY_TYPE", 0}, {"NUMBER_TYPE", 1}, {"STRING_TYPE", 2}, {"BOOLEAN_TYPE", 3}, {"UNORDERED_NODE_ITERATOR_TYPE", 4},
    {"ORDERED_NODE_ITERATOR_TYPE", 5}, {"UNORDERED_NODE_SNAPSHOT_TYPE", 6}, {"ORDERED_NODE_SNAPSHOT_TYPE", 7},
    {"ANY_UNORDERED_NODE_TYPE", 8}, {"FIRST_ORDERED_NODE_TYPE", 9}, {nullptr, 0}};

// The prototype's members after its constructor, in the JS glue's order: the constants first.
static bool DefineXPathResultMembers(JSContext* cx, JS::HandleObject proto, int i) {
  int slot = kNativeSlotBase + i;
  // (the interface object's constants too: its entry has none, since this file comes after the table)
  JS::RootedValue ctor(cx);
  if (!JS_GetProperty(cx, proto, "constructor", &ctor) || !ctor.isObject()) return false;
  JS::RootedObject ctorObj(cx, &ctor.toObject());
  if (!DefineNativeConsts(cx, ctorObj, kXPathResultConsts) || !DefineNativeConsts(cx, proto, kXPathResultConsts)) return false;
  struct Attr_ {
    const char* name;
    const char* getterName;
    JSNative get;
  };
  static const Attr_ kAttrs[] = {{"resultType", "get resultType", XPathResult_resultType},
                                 {"numberValue", "get numberValue", XPathResult_value<1>},
                                 {"stringValue", "get stringValue", XPathResult_value<2>},
                                 {"booleanValue", "get booleanValue", XPathResult_value<3>},
                                 {"singleNodeValue", "get singleNodeValue", XPathResult_singleNodeValue},
                                 {"invalidIteratorState", "get invalidIteratorState", XPathResult_invalidIteratorState},
                                 {"snapshotLength", "get snapshotLength", XPathResult_snapshotLength}};
  JS::RootedObject g(cx);
  for (const Attr_& a : kAttrs) {
    if (!(g = NewTrampoline(cx, a.get, 0, a.getterName, slot, 0)) || !JS_DefineProperty(cx, proto, a.name, g, nullptr, JSPROP_ENUMERATE)) {
      return false;
    }
  }
  return (g = NewTrampoline(cx, XPathResult_iterateNext, 0, "iterateNext", slot, 0)) &&
         JS_DefineProperty(cx, proto, "iterateNext", g, JSPROP_ENUMERATE) &&
         (g = NewTrampoline(cx, XPathResult_snapshotItem, 1, "snapshotItem", slot, 1)) &&
         JS_DefineProperty(cx, proto, "snapshotItem", g, JSPROP_ENUMERATE);
}

// ---- XPathExpression (XPathExpression.webidl; evaluateWithContext is ChromeOnly) ----

// Web IDL's object? (null for undefined and null)
static bool ArgObjectOrNull(JSContext* cx, const JS::CallArgs& args, unsigned i, const char* what) {
  if (args.get(i).isNullOrUndefined() || args.get(i).isObject()) return true;
  return ThrowTypeError(cx, "%s: Argument %u is not an object.", what, i + 1);
}
// A node argument (any window's node or an Attr)
static bool ArgXPathNode(JSContext* cx, const JS::CallArgs& args, unsigned i, const char* what) {
  if (NodeOf(args.get(i)) || AttrObject(args.get(i))) return true;
  return ThrowTypeError(cx, "%s: Argument %u does not implement interface Node.", what, i + 1);
}

NATIVE(XPathExpression_evaluate) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  JS::RootedObject expression(cx, RangeThis(args)), global(cx, MemberGlobal(args));
  uint16_t type;
  if (!ArgXPathNode(cx, args, 0, "XPathExpression.evaluate") || !JS::ToUint16(cx, args.get(1), &type) ||
      !ArgObjectOrNull(cx, args, 2, "XPathExpression.evaluate")) {
    return false;
  }
  return EvaluateXPathExpression(cx, global, expression, args[0], type, args.get(2), "XPathExpression.evaluate", args.rval());
}
static bool DefineXPathExpressionMembers(JSContext* cx, JS::HandleObject proto, int i) {
  JS::RootedObject f(cx, NewTrampoline(cx, XPathExpression_evaluate, 1, "evaluate", kNativeSlotBase + i, 1));
  return f && JS_DefineProperty(cx, proto, "evaluate", f, JSPROP_ENUMERATE);
}

// ---- XPathEvaluatorMixin: on XPathEvaluator and on Document ----
//
// Document's is the document's own evaluator (Document::XPathEvaluator), which checks that the
// context node is in it; a constructed XPathEvaluator's has no document. The objects it makes are in
// the member's window.

// The evaluator's document: the receiver, a Document, or 0 for an XPathEvaluator.
static uint32_t EvaluatorDocument(const JS::CallArgs& args) { return NodeOf(args.thisv()); }
// createExpression(expression, resolver = null) of `iface`
template <bool OnDocument>
static bool XPathMixin_createExpression(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  const char* what = OnDocument ? "Document.createExpression" : "XPathEvaluator.createExpression";
  JS::RootedString expression(cx, JS::ToString(cx, args.get(0)));
  if (!expression || !ArgObjectOrNull(cx, args, 1, what)) return false;
  JS::RootedObject resolver(cx, args.get(1).isObject() ? &args[1].toObject() : nullptr), global(cx, MemberGlobal(args)), e(cx);
  if (!CreateXPathExpression(cx, global, expression, resolver, OnDocument ? EvaluatorDocument(args) : 0, &e)) return false;
  args.rval().setObject(*e);
  return true;
}
// createNSResolver(nodeResolver): the node itself
template <bool OnDocument>
static bool XPathMixin_createNSResolver(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  if (!ArgXPathNode(cx, args, 0, OnDocument ? "Document.createNSResolver" : "XPathEvaluator.createNSResolver")) return false;
  args.rval().set(args[0]);
  return true;
}
// evaluate(expression, contextNode, resolver = null, type = 0, result = null)
template <bool OnDocument>
static bool XPathMixin_evaluate(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  const char* what = OnDocument ? "Document.evaluate" : "XPathEvaluator.evaluate";
  JS::RootedString expression(cx, JS::ToString(cx, args.get(0)));
  uint16_t type;
  if (!expression || !ArgXPathNode(cx, args, 1, what) || !ArgObjectOrNull(cx, args, 2, what) || !JS::ToUint16(cx, args.get(3), &type) ||
      !ArgObjectOrNull(cx, args, 4, what)) {
    return false;
  }
  JS::RootedObject resolver(cx, args.get(2).isObject() ? &args[2].toObject() : nullptr), global(cx, MemberGlobal(args)), e(cx);
  if (!CreateXPathExpression(cx, global, expression, resolver, OnDocument ? EvaluatorDocument(args) : 0, &e)) return false;
  return EvaluateXPathExpression(cx, global, e, args[1], type, args.get(4), what, args.rval());
}

// new XPathEvaluator(): new.target's prototype (a subclass's), its realm's
static bool XPathEvaluator_constructor(JSContext* cx, unsigned argc, JS::Value* vp) {
  JS::CallArgs args = JS::CallArgsFromVp(argc, vp);
  JSAutoRealm ar(cx, &args.callee());
  if (!args.isConstructing()) return ThrowTypeError(cx, "XPathEvaluator constructor: 'new' is required");
  JS::RootedObject newTarget(cx, &args.newTarget().toObject()), proto(cx);
  if (!NewTargetPrototype(cx, newTarget, IFACE_XPATH_EVALUATOR, &proto)) return false;
  JSObject* obj = JS_NewObjectWithGivenProto(cx, &kXPathEvaluatorClass, proto);
  if (!obj) return false;
  args.rval().setObject(*obj);
  return true;
}
static bool DefineXPathEvaluatorMembers(JSContext* cx, JS::HandleObject proto, int i) {
  int slot = kNativeSlotBase + i;
  JS::RootedObject f(cx);
  return (f = NewTrampoline(cx, XPathMixin_createExpression<false>, 1, "createExpression", slot, 1)) &&
         JS_DefineProperty(cx, proto, "createExpression", f, JSPROP_ENUMERATE) &&
         (f = NewTrampoline(cx, XPathMixin_createNSResolver<false>, 1, "createNSResolver", slot, 1)) &&
         JS_DefineProperty(cx, proto, "createNSResolver", f, JSPROP_ENUMERATE) &&
         (f = NewTrampoline(cx, XPathMixin_evaluate<false>, 2, "evaluate", slot, 2)) &&
         JS_DefineProperty(cx, proto, "evaluate", f, JSPROP_ENUMERATE);
}
// Document's (kNodeMembers)
static bool Document_createExpression(JSContext* cx, unsigned argc, JS::Value* vp) { return XPathMixin_createExpression<true>(cx, argc, vp); }
static bool Document_createNSResolver(JSContext* cx, unsigned argc, JS::Value* vp) { return XPathMixin_createNSResolver<true>(cx, argc, vp); }
static bool Document_evaluate(JSContext* cx, unsigned argc, JS::Value* vp) { return XPathMixin_evaluate<true>(cx, argc, vp); }

// ---- for XSLTProcessor (native_xslt.h) ----

// XPathResult::Clone of `value` (an XPathResult), a copy in `global`'s realm that observes no
// document (Gecko's copy constructor does not add it as a mutation observer), so it stays valid
static bool CloneXPathResult(JSContext* cx, JS::HandleObject global, JS::HandleValue from, JS::MutableHandleObject clone) {
  JS::RootedObject result(cx, XPathResultObject(from));
  if (!result) return ThrowTypeError(cx, "not an XPathResult");
  JS::RootedObject proto(cx), ctor(cx), nodes(cx);
  if (!EnsureInterface(cx, global, IFACE_XPATH_RESULT, &proto, &ctor)) return false;
  {
    JSAutoRealm ar(cx, global);
    clone.set(JS_NewObjectWithGivenProto(cx, &kXPathResultClass, proto));
  }
  if (!clone) return false;
  JS::Value nodesValue = JS::GetReservedSlot(result, XR_NODES);
  if (nodesValue.isObject()) {
    JS::RootedObject from(cx, &nodesValue.toObject());
    uint32_t length;
    JS::RootedValue v(cx);
    if (!JS::GetArrayLength(cx, from, &length) || !(nodes = JS::NewArrayObject(cx, length))) return false;
    for (uint32_t k = 0; k < length; k++) {
      if (!JS_GetElement(cx, from, k, &v) || !JS_WrapValue(cx, &v) || !JS_SetElement(cx, nodes, k, v)) return false;
    }
  }
  JS::RootedValue value(cx, JS::GetReservedSlot(result, XR_VALUE));
  if (!JS_WrapValue(cx, &value)) return false;
  JS::SetReservedSlot(clone, XR_TYPE, JS::GetReservedSlot(result, XR_TYPE));
  JS::SetReservedSlot(clone, XR_VALUE, value);
  JS::SetReservedSlot(clone, XR_NODES, nodes ? JS::ObjectValue(*nodes) : JS::UndefinedValue());
  JS::SetReservedSlot(clone, XR_POSITION, JS::GetReservedSlot(result, XR_POSITION));
  return true;
}
