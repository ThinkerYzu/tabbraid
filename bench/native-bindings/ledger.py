"""The native-binding migration ledger (A27 stage 1, task acbdb; NATIVE-DOM-BINDINGS.md).

Every member a window, a same-origin frame window and a dedicated worker expose, what implements it
now, where its JS is, and the stage that moves it (or the JS piece it stays in); plus every JS function
a bare frame window instantiates, by section of the assembled prelude.js and bridge.js, and the
generated inputs. Fails (exit 1) when anything has no destination.

usage: python3 -S bench/native-bindings/ledger.py PROBE_LOG FRAME_LCOV OUT_DIR
  PROBE_LOG   the console log of pages/probe-shapes.html run with MRT_BINDINGS_PROBE=1 (README.md)
  FRAME_LCOV  the bare frame realm's .info file of pages/f1.html run with JS_CODE_COVERAGE_OUTPUT_DIR
  OUT_DIR     gets ledger.json, key-order.json, functions.json and LEDGER.md
"""
import collections
import hashlib
import json
from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[2]
GLUE = ROOT / "mrt-js" / "glue"

STAGES = {
    "2": ("8cf71", "registry, conversions, DOMException pilot"),
    "3": ("c925a", "Event, EventTarget, dispatch, abort"),
    "4": ("13f40", "Node, Document, Element, CharacterData and mixins"),
    "5": ("e9dce", "collections, Attr, NamedNodeMap, DOMTokenList"),
    "6": ("bd9f6", "HTML reflection and element members, CSSStyleDeclaration"),
    "7": ("5bd41", "ranges, traversal, XPath, XSLT"),
    "8": ("c395e", "remove replaced JS bootstrap; remaining JS made into pieces"),
}

# Interfaces by the stage that moves them (NATIVE-DOM-BINDINGS.md "Stages"). First match wins.
IFACE_STAGE = [
    ("2", r"DOMException|QuotaExceededError"),
    ("3", r"Event|EventTarget|AbortController|AbortSignal|CustomEvent|[A-Za-z]+Event"),
    ("4", r"Node|Document|HTMLDocument|XMLDocument|Element|CharacterData|Text|Comment|CDATASection|ProcessingInstruction|"
          r"DocumentType|DocumentFragment|ShadowRoot|DOMImplementation|DOMParser|XMLSerializer|MutationObserver|"
          r"MutationRecord|CustomElementRegistry"),
    ("5", r"HTMLCollection|NodeList|RadioNodeList|HTMLFormControlsCollection|HTMLOptionsCollection|HTMLAllCollection|"
          r"Attr|NamedNodeMap|DOMTokenList|DOMStringMap"),
    ("6", r"HTML[A-Za-z]*Element|SVG[A-Za-z]*Element|Image|Option|Audio|CSSStyleDeclaration|CSSStyleProperties|"
          r"ValidityState"),
    ("7", r"Range|StaticRange|AbstractRange|NodeIterator|TreeWalker|NodeFilter|XPathEvaluator|XPathExpression|XPathResult|"
          r"XSLTProcessor|Selection"),
]

# Stages done: an interface of one whose constructor and members are all native now is "native-now",
# with its data members (constants, length, name); one with JS left keeps its stage, which then fails
# the stage's own check.
DONE_STAGES = {"2", "4", "5", "6", "7"}  # stage 4 13f40: its members native, or with another destination (MEMBER_DEST); stage 5 e9dce; stage 6 bd9f6; stage 7 5bd41
# The interfaces a stage still in progress has moved, by checkpoint (stage 3 c925a runs as ordered
# checkpoints): each is native-now on the same terms as a done stage's.
DONE_IFACES = {"AbortSignal", "AbortController"}  # stage 3a
DONE_IFACES |= {  # stage 3b: the event interfaces (native_events.h)
    "Event", "CustomEvent", "UIEvent", "MouseEvent", "PointerEvent", "KeyboardEvent", "FocusEvent", "CompositionEvent", "MessageEvent",
    "CloseEvent", "ErrorEvent", "PopStateEvent", "StorageEvent", "ProgressEvent", "PageTransitionEvent", "HashChangeEvent",
    "AnimationEvent", "TransitionEvent", "WheelEvent", "DragEvent", "TouchEvent", "InputEvent", "SubmitEvent", "PromiseRejectionEvent",
    "TrackEvent", "AnimationPlaybackEvent", "ToggleEvent", "SecurityPolicyViolationEvent", "TextEvent", "BeforeUnloadEvent",
    "DeviceOrientationEvent", "DeviceMotionEvent"}

# stage 4 (13f40), by checkpoint (native_nodes.h): 4a, Text (splitText, wholeText)
DONE_IFACES |= {"Text"}
# 4b, CharacterData and DocumentType (ChildNode's before, after and replaceWith)
DONE_IFACES |= {"CharacterData", "DocumentType"}
# 4c, DOMImplementation (a registry interface)
DONE_IFACES |= {"DOMImplementation"}
# 4d, XMLSerializer (a registry interface)
DONE_IFACES |= {"XMLSerializer"}
# 4e, DOMParser (a registry interface)
DONE_IFACES |= {"DOMParser"}

# stage 5 (e9dce), by checkpoint: 5a, NodeList and HTMLCollection (registry interfaces, native_lists.h)
DONE_IFACES |= {"NodeList", "HTMLCollection"}
# 5b, HTMLFormControlsCollection, RadioNodeList, HTMLOptionsCollection and DOMStringMap (registry interfaces)
DONE_IFACES |= {"HTMLFormControlsCollection", "RadioNodeList", "HTMLOptionsCollection", "DOMStringMap"}
# 5c, HTMLAllCollection (a registry interface; document.all native)
DONE_IFACES |= {"HTMLAllCollection"}
# 5d, DOMTokenList (a registry interface; classList and part native)
DONE_IFACES |= {"DOMTokenList"}
# 5e, Attr and NamedNodeMap (registry interfaces; Element's attribute-node members native)
DONE_IFACES |= {"Attr", "NamedNodeMap"}
# stage 6 bd9f6, checkpoint 6a: CSSStyleDeclaration and CSSStyleProperties (registry interfaces, native_style.h;
# element.style and getComputedStyle native)
DONE_IFACES |= {"CSSStyleDeclaration", "CSSStyleProperties"}
# 6e: ValidityState (a registry interface, native_html.h)
DONE_IFACES |= {"ValidityState"}
# stage 7 5bd41, checkpoint 7a: AbstractRange, StaticRange and Range (registry interfaces, native_ranges.h)
DONE_IFACES |= {"AbstractRange", "StaticRange", "Range"}
# 7b: NodeFilter (a callback interface object), TreeWalker and NodeIterator (native_traversal.h)
DONE_IFACES |= {"NodeFilter", "TreeWalker", "NodeIterator"}
# 7c: XPathResult, XPathExpression and XPathEvaluator, and Document's XPathEvaluatorMixin (native_xpath.h)
DONE_IFACES |= {"XPathResult", "XPathExpression", "XPathEvaluator"}
# 7d: XSLTProcessor (native_xslt.h; the engine's host stays JS, the piece xslt-host)
DONE_IFACES |= {"XSLTProcessor"}
# 7e: Selection (native_selection.h); stage 7 is done (DONE_STAGES)
DONE_IFACES |= {"Selection"}

# The temporary adapters: JS a native member still calls (or C++ that JS calls) until the stage that
# owns the code on the other side moves it. (hook, where, used by, owner: the stage that removes it)
# Stage 8 c395e, 8a: the natives kept only for the window's key order (unused since stages 4-7:
# __mrtSetDataRanged, __mrtMoveBefore, __mrtLiveBoundary, the XPath and XSLT engine natives, ...),
# __mrtAttrState, __mrtTokenList, __mrtNamedSetterObject and the worker's Attr stub are removed, and a
# frame's window no longer has __mrtShared (GAPS B345); the key-order fixture lost those names.
# 8c: the receiver checks and names find native members by the function's flags
# (__mrtIsNativeFunction), not a per-window WeakSet of them; dispatchEvent checks its receiver natively.
# 8d: the WebDriver input block (bridge.js, made only with env.testDriver) is the piece `webdriver`.
# 8e: prelude.js has pieces too; the streams group's maker is the piece `streams`.
# 8f: the animations and Trusted Types groups' makers are the pieces `animations` and `trusted-types`.
# 8g: the scheduler's interfaces are a lazy group whose maker is the piece `scheduler`.
# 8h: SubtleCrypto and CryptoKey (secure contexts) are a lazy group, the piece `subtle-crypto`; crypto.subtle makes it.
# 8i: Lock and LockManager are a lazy group, the piece `locks` (the hub link stays eager); the hub's maker is the piece `lock-hub`.
# 8j: Document.createEvent is native (native_events.h); REALM_FACTORIES no longer forwards it. Engine functions
# (self-hosted ones too) count as native.
# 8k: XMLSerializer, DOMParser and ValidityState have @@toStringTag, CSSStyleProperties' interface object length
# before name, NodeFilter's name before its constants, as Firefox's (the key-order fixture changed on purpose).
ADAPTERS = [
    ("__mrt.clickDispatch", "bridge.js (activation)", "click activation around the native dispatchEvent", "stage6 bd9f6 (activation)"),
    ("__mrt.runHandlerEntry, runHandler, placeUnseen", "prelude.js (event handlers)", "native_dispatch.h's invoke", "kept JS (c395e decision: the handler table, its compile with its scope chain and form owner, and the reports stay prelude.js's; about 27 functions, 7 KB a window; one table for all windows)"),
    ("__mrt.reflectURL", "bridge.js (reflected attributes)", "native_html.h's URL attributes (6c): resolving against the page's URL (bridge.js's pageURL and the JS URL resolver)",
     "piece:window (the page's URL and the URL parser stay JS)"),
    ("__mrt.pieceMember and the pieces html-members, html-numbers, html-text, tables (6d); forms-textarea, forms-selection, forms-input, forms-options, forms-validation, forms-form, forms-labels, forms-submit, images, media, canvas, html-misc (6e)", "bridge.js",
     "native_html.h's lazy members (6d): the implementations of the HTML members with JS state or JS services, made when a window first calls one",
     "stays JS (made on first use, charged to the windows that call them)"),
    ("__mrt.handlerAccess", "prelude.js (event handlers)", "native_html.h's event handler accessors of the node interfaces (6b): the target (body/frameset forwarding) and the handler table",
     "kept JS (c395e decision: the handler table, its compile with its scope chain and form owner, and the reports stay prelude.js's; about 27 functions, 7 KB a window; one table for all windows)"),
    ("__mrt.now, warnPassive, isEventTarget, listenerAdding", "prelude.js", "native_events.h, native_listeners.h", "kept JS (c395e decision: the clock, the console warning and the content attribute handler lookup are services of prelude.js)"),
    ("__mrt.fireAbort, handlerGet, handlerSet", "prelude.js", "native_abort.h (abort event, onabort)", "kept JS (c395e decision: the abort event goes through the JS handler table and dispatch hooks)"),
    ("__mrt.events.setFields, trust", "prelude.js (event record)", "bridge.js's event readers", "kept JS (c395e decision: the runtime's own events, which bridge.js's services fire)"),
    ("__mrtAbort, __mrtEvents", "C++ natives", "the scheduler's TaskSignal, Web Locks, IDBVersionChangeEvent", "their pieces"),
    ("__mrt.insertedScript, insertedLink", "prelude.js, bridge.js (scripts, link sheets)",
     "native_nodes.h's insertion steps (WithInsertionSteps), the textContent setter", "the scripts and sheets services' pieces (stay JS)"),
    ("__mrt.preventExecution", "prelude.js (scripts)", "native_nodes.h's fragment parsing (innerHTML, outerHTML, insertAdjacentHTML)", "the scripts service (stays JS)"),
    ("__mrt.parserScript, writtenDocumentClosed", "bridge.js, prelude.js (scripts, the load events)",
     "native_nodes.h's document.write (a written script) and close (the written document's end)", "the scripts and window services (stay JS)"),
    ("__mrt.scriptNesting, ignoreWrites", "prelude.js (two lines over __mrtWriteParser ops 6 and 7)",
     "bridge.js's script runner, moving the C++ write state", "the scripts service (stays JS)"),
    ("__mrtList op 0 (bridge.js's liveList)", "C++ native, taken by bridge.js",
     "the lists whose query is still JS: a form's elements, a select's options and selectedOptions, labels, a table's rows and cells, "
     "a datalist's options, radio lists, the window's named elements, styleSheets; since 5b the form controls' and options' queries and the form's named controls (formControlNamed) for the native HTMLFormControlsCollection, RadioNodeList and HTMLOptionsCollection", "stage6 bd9f6 (forms, selects, tables, labels), piece:window, piece:cssom"),
    ("__mrt.geckoException (bridge.js's geckoException)", "bridge.js", "native_xpath.h's XPCOM Exceptions (an Attr context without its element, the engine's failures)", "kept JS (c395e decision: one function, made for the XPath engine's rare failures; Firefox's XPCOM Exception interface is not exposed to pages)"),
    ("__mrt.xsltHost (bridge.js's piece xslt-host)", "bridge.js", "native_xslt.h: the XSLT engine's calls back (xsl:import/include's synchronous load through XMLHttpRequest, EXSLT's regular expressions, URL resolution, xsl:sort's collation) and a compile's two URIs (the page's URL, the document's)", "stays JS (made on a window's first compile, charged to it)"),
    ("__mrtNewSelection", "C++ native, taken by bridge.js", "bridge.js's window's Selection object, made at setup (the input code sets it through Selection.prototype._set)", "stays (stage 8 decides _set's place)"),
    ("__mrt.animatedStyle (prelude.js's animatedStyle)", "prelude.js (Element.animate)", "native_style.h's computed declarations: an animation's value of a property",
     "the animations piece (stays JS)"),
    ("__mrt.makeDeclaration (C++ native, __mrtMakeDeclaration)", "bridge.js (CSSOM of sheets)", "a CSS rule's style: a native declaration over the CSSOM piece's JS backend object",
     "piece:cssom (stays JS)"),
    ("REALM_FACTORIES' wrapper of HTMLCanvasElement.getContext", "bridge.js (prelude.js's forwardToReceiverRealm)", "a frame's getContext call on another window's canvas: that window's native stand-in", "kept (c395e decision: the canvas piece's getContext, createImageData and getImageData make their objects from bridge.js's closures; forwarded until the canvas code is native)"),
    ("WeakRef and WeakMap named in bridge.js's lists section and prelude.js's DOMTokenList section", "bridge.js, prelude.js",
     "nothing: where the engine puts two lazily resolved ECMAScript classes on a frame's global, which the key-order fixture pins", "kept (stage8 c395e, 8a: not a binding; Firefox resolves them where its own code names them)"),
]

# Members of a stage's interfaces whose JS belongs to code another stage or a service owns (stage 4
# 13f40, checkpoint 4f): (interface regex, member regex, destination, why). The member gets that
# destination instead of its interface's stage, with the service as its adapter; an interface whose
# JS members all have one counts as done for its own stage (with its data members).
MEMBER_DEST = [
    (r"HTMLCanvasElement", r"getContext", "stage8",
     "realm forwarding (bridge.js's REALM_FACTORIES wraps the native stand-in so a frame's call reaches the canvas's window; stage 8 removes the forwarding)"),
    (r"Document|Element|ShadowRoot", r"on[a-z]+", "stage6", "event handler IDL attributes: the handler table stage 3 kept as JS (HTML's)"),
    (r"Element|Document|ShadowRoot", r"role|aria[A-Za-z]+|slot|requestFullscreen|mozRequestFullScreen|requestPointerLock|setCapture|"
     r"releaseCapture|hasPointerCapture|checkVisibility|mozMatchesSelector|getHTML|setHTMLUnsafe|setHTML|ariaNotify|scrollTopMax|"
     r"scrollLeftMax|currentCSSZoom|customElementRegistry|focus|blur|body|title", "stage6", "HTML's reflection and element and document members"),
    (r"Node|Element|Document|DocumentFragment|MutationRecord", r"childNodes|children|classList|part|attributes|getAttributeNode(NS)?|"
     r"setAttributeNode(NS)?|removeAttributeNode|removeAttribute(NS)?|toggleAttribute|querySelectorAll|getElementsByTagName(NS)?|"
     r"getElementsByClassName|getElementsByName|forms|images|links|scripts|embeds|plugins|anchors|all|addedNodes|removedNodes",
     "stage5", "collections, Attr and NamedNodeMap (their objects)"),
    (r"Document", r"createRange|createNodeIterator|createTreeWalker|createExpression|createNSResolver|evaluate", "stage7",
     "ranges, traversal and XPath (their objects)"),
    (r"Document", r"createEvent", "stage8", "the event factory over the native events (stage 3 left it to the bootstrap)"),
    (r"Element|Document|ShadowRoot|ProcessingInstruction", r"getClientRects|client(Width|Height|Top|Left)|scroll(Width|Height|Top|Left)?|"
     r"scrollTo|scrollBy|scrollIntoView|setPointerCapture|releasePointerCapture|elementFromPoint|elementsFromPoint|sheet|adoptedStyleSheets|styleSheets",
     "piece:cssom", "CSSOM View and style sheets: layout and the sheets service"),
    (r"Element|Document", r"animate|getAnimations", "piece:animations", "Web Animations"),
    (r"Document|Node", r"location|URL|documentURI|domain|referrer|readyState|cookie|currentScript|hasFocus|hidden|visibilityState|"
     r"baseURI|activeElement|defaultView|scrollingElement|fonts|hasStorageAccess|getSelection|queryCommand[A-Za-z]+|"
     r"execCommand|designMode", "piece:window", "the window's and the load's state, focus, editing (bridge.js's window code)"),
]

# What stays in JS, as a piece made on first use (stage 8 c395e isolates any not yet a piece). An
# interface goes here by name, or because every JS member of it is written in a section of that group.
IFACE_GROUP = [
    ("network", r"Request|Response|Headers|FormData|XMLHttpRequest[A-Za-z]*|WebSocket"),
    ("url", r"URL|URLSearchParams"),
    ("encoding-streams", r"(Readable|Writable|Transform)Stream[A-Za-z]*|[A-Za-z]+QueuingStrategy|TextEncoder[A-Za-z]*|"
                         r"TextDecoder[A-Za-z]*|CompressionStream|DecompressionStream"),
    # (DOMStringList: IndexedDB's own class, made with the IndexedDB piece; stage 5 e9dce, checkpoint 5b)
    ("storage", r"Storage|StorageManager|IDB[A-Za-z]+|DOMStringList"),
    ("media", r"MediaError|MediaMetadata|MediaSource|SourceBuffer[A-Za-z]*|TextTrack[A-Za-z]*|VTTCue|TimeRanges"),
    ("canvas-webgl", r"Canvas[A-Za-z0-9]*|OffscreenCanvas|Path2D|ImageData|TextMetrics|WebGL[A-Za-z0-9]*"),
    ("crypto", r"Crypto|CryptoKey|SubtleCrypto"),
    ("scheduler", r"Scheduler|TaskController|TaskSignal"),
    ("locks", r"Lock|LockManager"),
    ("permissions", r"Permissions|PermissionStatus"),
    ("geolocation", r"Geolocation[A-Za-z]*"),
    ("notification", r"Notification"),
    ("workers-messaging", r"Worker|SharedWorker|MessagePort|MessageChannel|BroadcastChannel|WorkerGlobalScope|"
                          r"DedicatedWorkerGlobalScope|WorkerLocation|WorkerNavigator"),
    ("files", r"Blob|File|FileReader|FileReaderSync"),
    ("observers", r"ResizeObserver[A-Za-z]*|IntersectionObserver[A-Za-z]*|PerformanceObserver"),
    ("performance", r"Performance[A-Za-z]*"),
    ("geometry", r"DOM(Rect|Point|Quad|Matrix)[A-Za-z]*"),
    ("cssom", r"CSS|CSSNestedDeclarations|CSS[A-Za-z]*Rule|CSSRuleList|CSSStyleSheet|StyleSheet|StyleSheetList|MediaList"),
    ("animations", r"Animation|CSSAnimation|CSSTransition|KeyframeEffect"),
    ("trusted-types", r"Trusted[A-Za-z]+"),
    ("window", r"Window|Navigator|Location|History|Screen|MimeType|MimeTypeArray|Plugin|PluginArray"),
]

# Sections of the assembled files: the group of the code written there. A group in CORE is binding
# code a stage replaces; any other group is a JS service. Matched against the section's header text.
SECTIONS = [
    # prelude.js
    ("receiver checks (Web IDL", "bootstrap"), ("realms (Web IDL", "bootstrap"),
    ("event handler content attributes", "events"), ("---- events ----", "events"),
    ("function names (Web IDL", "bootstrap"), ("interface objects (Web IDL", "bootstrap"),
    ("dispatch (the C++ layer", "events"), ("timers, on the real clock", "timers"),
    ("CSSStyleDeclaration, CSSStyleProperties", "style"), ("classList, and the ChildNode", "dom"),
    ("URLs: one resolved", "url"), ("module scripts", "scripts"), ("windows and frames", "window"),
    ("Trusted Types (Gecko", "trusted-types"), ("what the driver calls", "driver"),
    # bridge.js
    ("the bridge ----", "driver"), ("URL and URLSearchParams", "url"), ("the page's address", "window"),
    ("the load event", "document-load"), ("base64 and text encoding", "encoding-streams"),
    ("fetch and XMLHttpRequest", "network"), ("the encodings XMLHttpRequest", "network"), ("WebSocket", "network"),
    ("---- storage ----", "storage"), ("script loading", "scripts"), ("reflected attributes", "reflection"),
    ("DOM APIs written in JS", "dom"), ("document.all", "collections"), ("window.external", "window"),
    ("screenX, screenY", "window"), ("reportError", "window"), ("tables:", "reflection"),
    ("editing commands", "editing"), ("MessagePort and MessageChannel", "workers-messaging"),
    ("form constraint validation", "forms"), ("text tracks", "media"), ("ranges and traversal", "ranges"), ("TextMetrics and <canvas>", "canvas-webgl"),
    ("DOMRectReadOnly", "geometry"), ("DOMPointReadOnly", "geometry"), ("ResizeObserver", "observers"),
    ("IntersectionObserver", "observers"), ("Media Source Extensions", "media"),
    ("navigation of the top-level document", "navigation"), ("hyperlinks and form submission", "forms"),
    ("activation target", "events"), ("Web Crypto", "crypto"), ("AbortSignal, AbortController", "abort"),
    ("Prioritized task scheduling", "scheduler"), ("Web Locks", "locks"), ("navigator.permissions", "permissions"),
    ("navigator.geolocation", "geolocation"), ("---- Notification", "notification"), ("Blob and File", "files"),
    ("FileReader and FileReaderSync", "files"), ("Images (Gecko", "images"), ("IndexedDB", "storage"),
    ("Trusted Types at the sinks", "reflection"), ("the missing-API log", "driver"),
    ("The bridge tab as the page's screen", "interactive"), ("Media in the bridge tab", "interactive"),
    ("WebDriver input", "webdriver"), ("cross-origin frames", "frames"), ("top-level windows of other runtimes", "frames"),
    ("frames by name", "window"), ("dedicated workers", "workers-messaging"),
    ("function names (GAPS B148) and receiver checks", "bootstrap"), ("the window's own members", "window"),
]
# Parts of the broad sections, by the comment that starts them (a top-level "  // " line): a part runs
# to the next part or section. The sections above are coarse where one header covers several interfaces.
SUBSECTIONS = [
    ("prelude.js", "DOMException, as Web IDL defines it", "DOMException, QuotaExceededError", "exception"),
    ("prelude.js", "Gecko: dom/base/nsDOMTokenList.cpp", "DOMTokenList", "collections"),
    ("prelude.js", "DOMParser (dom/base/DOMParser.cpp)", "DOMParser", "dom"),
    ("prelude.js", "Interfaces made on first use, as a Firefox window", "lazy globals (streams, encoders, ...)", "lazy-globals"),
    ("prelude.js", "The runtime's own KeyframeEffect and Animation", "Web Animations", "animations"),
    ("prelude.js", "DOM's \"list of elements with qualified name\"", "getElementsBy* lists", "collections"),
    ("prelude.js", "CSSOM #serialize-an-identifier", "CSS.escape", "cssom"),
    ("prelude.js", "CharacterData's editing methods", "CharacterData editing", "dom"),
    ("bridge.js", "XMLSerializer (nsDOMSerializer", "serialization, innerHTML, insertAdjacent", "dom"),
    ("bridge.js", "Attr (Attr.webidl)", "Attr", "collections"),
    ("bridge.js", "DOM #concept-element-attributes-set", "attribute setting", "dom"),
    ("bridge.js", "Element.attributes: Gecko's nsDOMAttributeMap", "NamedNodeMap", "collections"),
    ("bridge.js", "DOM #dom-element-toggleattribute", "toggleAttribute", "dom"),
    ("bridge.js", "The CSSOM of style sheets", "CSSOM of sheets", "cssom"),
    ("bridge.js", "DOM \"convert nodes into a node\"", "ChildNode/ParentNode, tree checks, comparisons", "dom"),
    ("bridge.js", "Document::CreateEvent over", "createEvent", "events"),
    ("bridge.js", "NodeList, HTMLCollection and DOMRectList as Gecko's bindings", "lists and collections", "collections"),
]

# Pseudo-sections for the files put into bridge.js and prelude.js at their markers
INCLUDES = {"html_interfaces.js": "reflection", "clone_codec.js": "clone", "worker_names.js": "workers-messaging",
            "webgl.js": "canvas-webgl", "canvas2d.js": "canvas-webgl",
            "event_attribute_names.js": "trusted-types", "dom_arity.js": "bootstrap"}
CORE = {"exception": "2", "bootstrap": "8", "events": "3", "abort": "3", "dom": "4", "document-load": "4", "editing": "4",
        "collections": "5", "reflection": "6", "style": "6", "forms": "6", "images": "6", "ranges": "7"}

# The eager code of the core groups that stays JS after its stage (stage 8 c395e): by file and the
# start of its section's title, where it goes and why it stays. A core section a bare frame
# instantiates that has no entry here is unexplained, and the ledger fails.
KEPT_SECTIONS = [
    ("prelude.js", "(top of file)", "kept:bootstrap",
     "the file's own setup: the built-ins it captured, the state the windows share, its define helpers"),
    ("prelude.js", "receiver checks", "kept:bootstrap",
     "the receiver checks of the interfaces still written in JS (the pieces' and services')"),
    ("prelude.js", "realms", "kept:bootstrap",
     "the realm records of the JS interfaces: their prototypes by name, the brands, the lazy groups' makers"),
    ("prelude.js", "function names", "kept:bootstrap", "the Web IDL names of the JS interfaces' members"),
    ("prelude.js", "interface objects", "kept:bootstrap", "the Web IDL shape of the JS interfaces' objects"),
    ("prelude.js", "event handler content attributes", "kept:handlers",
     "the event handler table (stage 8 decision: one table for all windows, about 7 KB a window)"),
    ("prelude.js", "events", "kept:handlers", "the event handler accessors over the table, and the runtime's own events"),
    ("prelude.js", "dispatch", "kept:handlers", "a handler's call from the native dispatch (runHandler)"),
    ("bridge.js", "(top of file)", "kept:bootstrap", "the file's own setup: the bridge, its captured built-ins and helpers"),
    ("bridge.js", "function names", "kept:bootstrap", "the end of the file: the JS interfaces guarded, forwarded and named"),
    ("bridge.js", "the load event", "kept:window", "the document's load: what blocks it, the load events, readyState"),
    ("bridge.js", "reflected attributes", "kept:reflection",
     "the reflection specs native_html.h takes where they are defined, and the loaders of its pieces"),
    ("bridge.js", "DOM APIs written in JS over the native ones", "kept:scripts",
     "the hooks the native members call (ceReactions, the missing-API log, the html-text piece's loader)"),
    ("bridge.js", "tables:", "kept:reflection", "the tables piece's loader"),
    ("bridge.js", "editing commands", "kept:editing", "execCommand and the other editing commands: no editor yet (GAPS B55)"),
    ("bridge.js", "form constraint validation", "kept:forms", "the forms service the native form members call"),
    ("bridge.js", "ranges and traversal", "kept:xslt-host", "the XSLT engine host's piece loader"),
    ("bridge.js", "hyperlinks and form submission", "kept:navigation", "following links and submitting forms"),
    ("bridge.js", "a click's activation target", "kept:activation", "a click's activation behavior around the native dispatch"),
    ("bridge.js", "AbortSignal, AbortController", "kept:scheduler", "a signal's follow for the scheduler and Web Locks"),
    ("bridge.js", "Images", "kept:images", "image loading: the images piece's state and decode"),
    ("bridge.js", "Trusted Types at the sinks", "kept:trusted-types", "the policies' checks at the sinks"),
]


# The generated inputs: what reads each now, and where its data goes
GENERATED = {
    "dom_arity.js": ("tools/gen_dom_arity.py from WPT's pinned dom.idl; prelude.js shapeInterface",
                     "C++ required-argument tables in the registry, from the first stage whose members have required arguments (stage 3 c925a; stage 2 8cf71 had none); the JS file stays while a JS member reads it, removed in c395e"),
    "html_interfaces.js": ("tools/gen_html_interfaces.py; bridge.js, the HTML element interfaces' members and reflection",
                           "registry entries and reflected-attribute tables (stage 6 bd9f6)"),
    "event_attribute_names.js": ("tools/gen_event_attribute_names.py; prelude.js Trusted Types' event handler attributes",
                                 "native event handler attribute table (stage 3 c925a), Trusted Types sink check (stage 6 bd9f6)"),
    "css_properties.h": ("tools/gen_css_properties.py; native_style.h, CSSStyleProperties' accessors (C++ since stage 6a bd9f6)",
                         "native CSSStyleProperties property table (done, stage 6a bd9f6)"),
    "worker_names.js": ("tools/gen_worker_names.py; bridge.js worker globals' key order", "stays JS, worker piece (c395e)"),
    "webgl_idl.js": ("tools/gen_webgl_idl.py; the WebGL piece", "stays JS (WebGL piece)"),
    "clone_codec.js": ("hand-written, shared with bench/idb_bridge.js; structured clone", "stays JS (IndexedDB/messaging adapter)"),
    "webgl.js": ("hand-written; the WebGL piece", "stays JS (WebGL piece)"),
    "canvas2d.js": ("hand-written; the 2d context", "stays JS (canvas piece, c395e)"),
}


def assemble():
    """prelude.js and bridge.js as lib.rs assembles them, each line tagged with its include file."""
    def put(text, marker, insert, name, tags):
        at = text.find(marker)
        assert at >= 0, marker
        line = text.count("\n", 0, at)
        n_old = marker.count("\n")
        n_new = insert.count("\n")
        tags[line:line + n_old + 1] = [name] * (n_new + 1)
        return text.replace(marker, insert, 1)

    pre = (GLUE / "prelude.js").read_text()
    ptags = [None] * (pre.count("\n") + 1)
    for marker, f in [("  // @EVENT_ATTRIBUTE_NAMES@", "event_attribute_names.js"),
                      ("  // @DOM_ARITY@", "dom_arity.js")]:
        pre = put(pre, marker, (GLUE / f).read_text(), f, ptags)
    idl = (GLUE / "webgl_idl.js").read_text()
    start = idl.find("const WEBGL_GLOBALS = ")
    end = start + idl[start:].find("\n") + 1
    line = idl[start:end]
    prefs = []
    for name in line.split('"')[1::2]:
        at = idl.find(f'\n  "{name}": ')
        if at < 0:
            continue
        entry = idl[at + 1:at + 1 + idl[at + 1:].find("\n")]
        p = entry.rfind('"pref":"')
        if p >= 0:
            v = entry[p + 8:]
            prefs.append(f'"{name}": "{v[:v.find(chr(34))]}"')
    globals_ = f"  {line}  const WEBGL_GLOBAL_PREFS = {{ {', '.join(prefs)} }};\n"
    webgl = (GLUE / "webgl.js").read_text().replace("  // @WEBGL_GLOBALS@\n", globals_, 1).replace("  // @WEBGL_IDL@\n", idl[end:], 1)
    br = (GLUE / "bridge.js").read_text()
    btags = [None] * (br.count("\n") + 1)
    for marker, insert, f in [("// @HTML_INTERFACES@", (GLUE / "html_interfaces.js").read_text(), "html_interfaces.js"),
                              ("// @CLONE_CODEC@", (GLUE / "clone_codec.js").read_text(), "clone_codec.js"),
                              ("// @WORKER_NAMES@", (GLUE / "worker_names.js").read_text(), "worker_names.js"),
                              ("  // @WEBGL@\n", webgl, "webgl.js"), ("  // @CANVAS2D@\n", (GLUE / "canvas2d.js").read_text(), "canvas2d.js")]:
        br = put(br, marker, insert, f, btags)
    return {"prelude.js": (pre, ptags), "bridge.js": (br, btags)}


def section_map(files):
    """For each assembled file, a list giving each line (1-based) its (section header, group)."""
    out = {}
    for name, (text, tags) in files.items():
        lines = text.split("\n")
        cur = ("(top of file)", "bootstrap")
        per = [None]
        pieces, piece = {}, None
        for i, l in enumerate(lines):
            s = l.strip()
            tag = tags[i] if i < len(tags) else None
            if not tag and s.startswith("// ---- ") and l.startswith("  // ----"):
                group = next((g for key, g in SECTIONS if key in s), None)
                if group is None:
                    raise SystemExit(f"{name}:{i + 1}: section with no group in SECTIONS: {s}")
                cur = (s[8:].rstrip("- ").strip(), group)
            elif not tag and l.startswith("  // "):
                sub = next((x for x in SUBSECTIONS if x[0] == name and l[5:].startswith(x[1])), None)
                if sub:
                    cur = (cur[0].split(" / ")[0] + " / " + sub[2], sub[3])
            m = re.match(r"\s*// @PIECE (\S+)", l)
            if m:
                piece = m.group(1)
            if tag:
                per.append((f"[{tag}]", INCLUDES[tag], piece))
            else:
                per.append((cur[0], cur[1], piece))
            if re.match(r"\s*// @END (\S+)", l):
                piece = None
        out[name] = per
    return out


def impl_of(kind):
    """'native' (C++ or engine), 'guard+js', 'js' or 'bound' for a probe kind string."""
    if kind in ("native", "trampoline"):
        return "native"
    if kind.startswith("guard:"):
        inner = impl_of(kind[6:])
        return "guard+" + inner if inner != "native" else "guard+native"
    if kind.startswith("bound:"):
        return "bound+" + impl_of(kind[6:])
    if kind.startswith("script:"):
        return "js"
    return kind or "none"


def where_of(kind, sections):
    """(file, line, section, group, piece) of a JS function's source, else None."""
    m = re.search(r"script:([^:]+):(\d+)$", kind)
    if not m:
        return None
    f, line = m.group(1), int(m.group(2))
    if f not in sections:
        return (f, line, f"[{f}]", "page" if f != "self-hosted" else "engine", None)
    sec = sections[f][line] if line < len(sections[f]) else ("?", None, None)
    return (f, line, sec[0], sec[1], sec[2])


def is_engine(mem):
    """Whether a member's functions are all the engine's own (Array.prototype's forEach, values: a
    native list's iterable members, Web IDL #es-iterable), which no binding script instantiates."""
    return bool(mem["where"]) and all(w and w[3] == "engine" for w in mem["where"])


def comment_above(text, line):
    """The comment lines just above `line` (1-based), joined: what a side table holds."""
    lines = text.split("\n")
    out = []
    i = line - 2
    while i >= 0 and lines[i].strip().startswith("//"):
        out.insert(0, lines[i].strip()[2:].strip())
        i -= 1
    tail = lines[line - 1].split("//", 1)
    if len(tail) > 1:
        out.append(tail[1].strip())
    return " ".join(out)[:300]


def match(table, name):
    return next((dest for dest, pat in table if re.fullmatch(pat, name)), None)


def main():
    probe_log, lcov, out_dir = Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3])
    out_dir.mkdir(parents=True, exist_ok=True)
    files = assemble()
    sections = section_map(files)
    recs = []
    for line in probe_log.read_text().splitlines():
        i = line.find("NBPROBE {")
        if i >= 0:
            recs.append(json.loads(line[i + 8:]))

    def iface_dest(name, members):
        """The destination of an interface: its stage, or the JS piece it stays in."""
        groups = set()
        for m in members:
            for w in m.get("where", []):
                if w and w[3] is not None:
                    groups.add(w[3])
        js_groups = {g for g in groups if g not in ("engine",)}
        stage = match(IFACE_STAGE, name)
        group = match(IFACE_GROUP, name)
        if stage and js_groups and all(g not in CORE for g in js_groups) and not group:
            # an Event subclass written entirely inside one service (IDBVersionChangeEvent in IndexedDB)
            only = sorted(js_groups)
            if stage == "3" and len(only) == 1:
                return f"piece:{only[0]}"
        if stage:
            return "stage" + stage
        if group:
            return "piece:" + group
        if js_groups and all(g not in CORE for g in js_groups) and len(js_groups) == 1:
            return "piece:" + next(iter(js_groups))
        return None

    ledger = {"interfaces": {}, "objects": {}, "globals": {}, "unclassified": [], "unexplained": []}
    keyorder = {}
    for r in recs:
        w = r.get("where")
        if r["t"] == "keys":
            keyorder.setdefault(w, {}).setdefault("global", {})[r["phase"]] = r["keys"]
        elif r["t"] in ("iface", "object"):
            items = (r["statics"] + (r["proto"] or [])) if r["t"] == "iface" else r["own"]
            ko = keyorder.setdefault(w, {}).setdefault(r["t"] + "s", {})
            key = r["name"] if r["name"] not in ko else r["name"] + "#2"
            ko[key] = ({"statics": [m[0] for m in r["statics"]], "proto": [m[0] for m in (r["proto"] or [])]}
                       if r["t"] == "iface" else [m[0] for m in r["own"]])
            members = []
            for part, lst in ((("static", r["statics"]), ("proto", r["proto"] or [])) if r["t"] == "iface" else (("own", r["own"]),)):
                for m in lst:
                    fns = [x for x in m[3:] if isinstance(x, list)]
                    kinds = [x[0] for x in fns]
                    mem = {"part": part, "key": m[0], "kind": m[1], "attrs": m[2],
                           "impl": sorted({impl_of(k) for k in kinds}) or ["data"],
                           "fn": [[x[1], x[2]] for x in fns],
                           "where": [where_of(k, sections) for k in kinds]}
                    members.append(mem)
            entry = {"where": w, "parent": r.get("parent"), "protoParent": r.get("protoParent"), "members": members}
            if r["t"] == "iface":
                entry["ctor"] = r["ctor"]
                entry["ctor_impl"] = impl_of(r["ctor"][0]) if r["ctor"] else None
                entry["ctor_where"] = where_of(r["ctor"][0], sections) if r["ctor"] else None
                dest = iface_dest(r["name"], members + ([{"where": [entry["ctor_where"]]}] if entry["ctor_where"] else []))
            else:
                n = r["name"]
                inner = re.sub(r"^\[global proto |\]$|^\[", "", n).split(".")[0].rstrip("]")
                dest = (iface_dest(inner[:1].upper() + inner[1:], members) or iface_dest(r.get("parent") or "", members)
                        or ("stage8" if n.startswith("[global") or n == "console" else None))
            # (a member another stage's or a service's code owns: MEMBER_DEST)
            for mem in members:
                ov = None
                if r["t"] == "iface" and dest and mem["impl"] not in (["native"], ["data"]):
                    for iface_re, key_re, d, _ in MEMBER_DEST:
                        if re.fullmatch(iface_re, r["name"]) and re.fullmatch(key_re, mem["key"]):
                            ov = d
                            break
                mem["_override"] = ov
            if (r["t"] == "iface" and dest and (dest[5:] in DONE_STAGES or r["name"] in DONE_IFACES) and entry.get("ctor_impl") == "native"
                    and all(m["impl"] in (["native"], ["data"]) or m["_override"] or is_engine(m) for m in members)):
                dest = "native-now"
            entry["dest"] = dest
            for mem in members:
                gs = [x[3] for x in mem["where"] if x]
                svc = sorted({g for g in gs if g not in CORE and g not in ("engine", "page")})
                ov = mem.pop("_override")
                if ov and mem["impl"] != ["native"]:
                    mem["dest"] = ov
                    if svc:
                        mem["adapter"] = svc
                elif mem["impl"] == ["native"] or dest == "native-now" or is_engine(mem):
                    # (an engine function, self-hosted ones too: Object.prototype's valueOf, __proto__)
                    mem["dest"] = "native-now"
                elif dest and dest.startswith("stage"):
                    mem["dest"] = dest
                    if svc:
                        mem["adapter"] = svc
                elif dest:
                    mem["dest"] = dest
                else:
                    mem["dest"] = None
                if mem["dest"] is None:
                    ledger["unclassified"].append([w, r["name"], mem["key"]])
            if dest is None:
                ledger["unclassified"].append([w, r["name"], "(interface)"])
            bucket = ledger["interfaces" if r["t"] == "iface" else "objects"].setdefault(w, {})
            bucket[r["name"] if r["name"] not in bucket else r["name"] + "#2"] = entry
        elif r["t"] == "global":
            m = r["d"]
            fns = [x for x in m[3:] if isinstance(x, list)]
            kinds = [x[0] for x in fns]
            ledger["globals"].setdefault(w, {})[r["name"]] = {"kind": m[1], "attrs": m[2],
                                                             "impl": sorted({impl_of(k) for k in kinds}) or ["data"],
                                                             "where": [where_of(k, sections) for k in kinds]}
        elif r["t"] == "error":
            ledger.setdefault("probe_errors", []).append(r)

    # a global's destination: an interface object follows its interface; a lazy accessor its piece;
    # any other member by where its JS is written
    for w, gl in ledger["globals"].items():
        ifaces = ledger["interfaces"].get(w, {})
        for name, g in gl.items():
            if name in ifaces:
                g["dest"] = ifaces[name]["dest"]
                g["role"] = "interface object" + (" (lazy accessor now)" if g["kind"] == "accessor" else "")
                continue
            groups = sorted({x[3] for x in g["where"] if x})
            if g["impl"] == ["native"]:
                g["dest"] = "native-now"
            elif g["impl"] == ["data"]:
                g["dest"] = "stage8"
                g["role"] = "the window's own data property (constants, [Replaceable] values)"
            elif groups and all(x in CORE for x in groups):
                g["dest"] = "stage" + CORE[groups[0]]
            elif groups:
                g["dest"] = "piece:" + groups[0] if len(groups) == 1 else "stage8"
            else:
                g["dest"] = None
                ledger["unclassified"].append([w, "[global]", name])

    # the bare frame's instantiated JS functions, by section (LCOV of the frame realm)
    fns, cur = [], None
    run_at = {}
    for line in lcov.read_text().splitlines():
        if line.startswith("SF:"):
            cur = line[3:]
        elif line.startswith("FN:"):
            ln, name = line[3:].split(",", 1)
            fns.append([cur, int(ln), name])
        elif line.startswith("FNDA:"):
            cnt, name = line[5:].split(",", 1)
            run_at[(cur, name)] = run_at.get((cur, name), 0) + int(cnt)
    by_section = collections.OrderedDict()
    functions = []
    for f, ln, name in fns:
        if f not in sections:
            continue
        sec = sections[f][ln] if ln < len(sections[f]) else ("?", "bootstrap", None)
        ran = run_at.get((f, name), 0)
        group = sec[1]
        dest = ("stage" + CORE[group]) if group in CORE else "piece:" + group
        kept = next((k for k in KEPT_SECTIONS if k[0] == f and sec[0].startswith(k[1])), None) if group in CORE else None
        if kept:
            dest = kept[2]
        key = (f, sec[0])
        e = by_section.setdefault(key, {"file": f, "section": sec[0], "group": group, "dest": dest,
                                        "first_line": ln, "instantiated": 0, "ran_at_load": 0, "pieces_inside": set()})
        e["first_line"] = min(e["first_line"], ln)
        e["instantiated"] += 1
        e["ran_at_load"] += 1 if ran else 0
        if sec[2]:
            e["pieces_inside"].add(sec[2])
        functions.append([f, ln, name, sec[0], group, ran])
    sec_rows = []
    for e in sorted(by_section.values(), key=lambda e: (e["file"] != "prelude.js", e["first_line"])):
        e["pieces_inside"] = sorted(e["pieces_inside"])
        kept = next((k for k in KEPT_SECTIONS if k[0] == e["file"] and e["section"].startswith(k[1])), None)
        e["why"] = (kept[3] + "; " if kept else "") + ("in the file's eager stencil; part runs during the window's setup" if e["ran_at_load"]
                    else "in the file's eager stencil; none runs in a bare frame")
        if e["dest"].startswith("stage"):
            ledger["unexplained"].append([e["file"], e["section"]])
        sec_rows.append(e)

    # what a bare frame window instantiates and is not in any piece: the eager code
    eager = sum(e["instantiated"] for e in sec_rows)

    # per-window JS side tables (top-level Maps and Sets): the state a stage must give one owner
    side = []
    for f, (text, _) in files.items():
        for i, l in enumerate(text.split("\n"), 1):
            m = re.match(r"^  (?:const|let|var) (\w+) = new (WeakMap|Map|WeakSet|Set)\b", l)
            if m:
                sec = sections[f][i]
                group = sec[1]
                side.append({"file": f, "line": i, "name": m.group(1), "type": m.group(2), "section": sec[0], "group": group,
                             "owner": ("stage" + CORE[group]) if group in CORE else "piece:" + group,
                             "comment": comment_above(text, i)})

    counts = collections.Counter()
    for kind in ("interfaces", "objects"):
        for w, ifs in ledger[kind].items():
            for name, e in ifs.items():
                for m in e["members"]:
                    counts[(w, m["dest"], "+".join(m["impl"]))] += 1
    summary = collections.defaultdict(lambda: collections.defaultdict(dict))
    for (w, dest, impl), n in sorted(counts.items(), key=lambda kv: (kv[0][0], str(kv[0][1]), kv[0][2])):
        summary[w][str(dest)][impl] = n

    sources = {f: hashlib.sha256((GLUE / f).read_bytes()).hexdigest() for f in
               ["prelude.js", "bridge.js", "mrt_js.cpp"] + list(GENERATED)}
    result = {
        "stages": STAGES, "core_groups": CORE, "generated_inputs": GENERATED, "source_sha256": sources,
        "assembled_lines": {f: t.count("\n") + 1 for f, (t, _) in files.items()},
        "member_summary": summary, "sections": sec_rows, "side_tables": side, "bare_frame_functions": eager,
        "interfaces": ledger["interfaces"], "objects": ledger["objects"], "globals": ledger["globals"],
        "probe_errors": ledger.get("probe_errors", []), "unclassified": ledger["unclassified"],
        "adapters": [dict(zip(("hook", "where", "used_by", "owner"), a)) for a in ADAPTERS],
    }
    def compact(o):
        """The ledger as written: a JS source place as [file, line, group, piece] (the section is in
        functions.json and LEDGER.md), one interface per line."""
        if isinstance(o, dict):
            return {k: compact(v) for k, v in o.items()}
        if isinstance(o, list):
            if len(o) == 5 and isinstance(o[0], str) and isinstance(o[1], int) and o[0].endswith(".js"):
                return [o[0], o[1], o[3], o[4]]
            return [compact(x) for x in o]
        return o
    out = compact(result)
    cols = ["part", "key", "kind", "attrs", "impl", "fn", "where", "dest", "adapter"]
    out["member_columns"] = cols
    for kind in ("interfaces", "objects"):
        for w in out[kind].values():
            for e in w.values():
                e["members"] = [[m.get(c) for c in cols] for m in e["members"]]
    with open(out_dir / "ledger.json", "w") as f:
        f.write("{\n")
        keys = list(out)
        for i, k in enumerate(keys):
            v = out[k]
            if k in ("interfaces", "objects", "globals"):
                f.write(json.dumps(k) + ": {\n")
                wheres = list(v)
                for j, w in enumerate(wheres):
                    f.write(" " + json.dumps(w) + ": {\n")
                    names = list(v[w])
                    for n, name in enumerate(names):
                        f.write("  " + json.dumps(name) + ": " + json.dumps(v[w][name], separators=(",", ":"))
                                + ("," if n < len(names) - 1 else "") + "\n")
                    f.write(" }" + ("," if j < len(wheres) - 1 else "") + "\n")
                f.write("}")
            else:
                f.write(json.dumps(k) + ": " + json.dumps(v, separators=(",", ":")))
            f.write(",\n" if i < len(keys) - 1 else "\n")
        f.write("}\n")
    (out_dir / "key-order.json").write_text(json.dumps(keyorder, indent=0) + "\n")
    (out_dir / "functions.json").write_text(json.dumps({"columns": ["file", "line", "name", "section", "group", "ran_at_load"],
                                                         "rows": functions}, indent=0) + "\n")
    write_md(out_dir / "LEDGER.md", result)
    print(f"interfaces: " + ", ".join(f"{w} {len(v)}" for w, v in ledger["interfaces"].items()))
    print(f"bare frame: {eager} JS functions instantiated in {len(sec_rows)} sections")
    print(f"unclassified: {len(ledger['unclassified'])}")
    # (stage 8: the core sections a bare frame instantiates whose stage is done have a KEPT_SECTIONS entry)
    print(f"unexplained eager core sections: {len(ledger['unexplained'])}")
    for u in ledger["unexplained"]:
        print("  ", u)
    if ledger["unclassified"] or ledger["unexplained"]:
        for u in ledger["unclassified"][:40]:
            print("  ", u)
        sys.exit(1)


def write_md(path, r):
    L = ["# Native-binding migration ledger (generated)", "",
         "Generated by `ledger.py` from the probe run and the bare frame's coverage; do not edit by hand. "
         "See `README.md` beside it for how it is made and NATIVE-DOM-BINDINGS.md (project docs) for the stages.", ""]
    L += ["## Members by destination and current implementation", "",
          "Own properties of every interface object and prototype, and of the instances and namespaces with own members "
          "(the global, document, location, CSS, console, ...).", "",
          "`native` = C++ (MemberTrampoline, spec arrays) or engine; `guard+js` = JS member behind a native receiver guard; "
          "`js` = JS function; `data` = a data property. `piece:<group>` stays JS, made on first use.", ""]
    for w, dests in r["member_summary"].items():
        L += [f"### {w}", "", "| destination | " + " | ".join(["native", "guard+js", "js", "data", "other"]) + " | total |",
              "|---|---:|---:|---:|---:|---:|---:|"]
        for dest, impls in sorted(dests.items()):
            row = [impls.get(k, 0) for k in ("native", "guard+js", "js", "data")]
            other = sum(v for k, v in impls.items() if k not in ("native", "guard+js", "js", "data"))
            L.append(f"| {dest} | " + " | ".join(str(x) for x in row + [other]) + f" | {sum(row) + other} |")
        L.append("")
    L += ["## Interfaces (window)", "", "| interface | parent | destination | members | native | JS |", "|---|---|---|---:|---:|---:|"]
    for name, e in sorted(r["interfaces"].get("window", {}).items()):
        n = len(e["members"])
        nat = sum(1 for m in e["members"] if m["dest"] == "native-now")
        L.append(f"| {name} | {e['parent'] or ''} | {e['dest']} | {n} | {nat} | {n - nat} |")
    L += ["", "## What a bare frame window instantiates, by section", "",
          f"{r['bare_frame_functions']} JS functions of prelude.js and bridge.js, from the frame realm's coverage on the baseline build. "
          "Every one is a JSFunction and a (lazy) BaseScript per window; `ran` ran during the window's setup.", "",
          "| file | section | group | destination | functions | ran | why |", "|---|---|---|---|---:|---:|---|"]
    for e in r["sections"]:
        L.append(f"| {e['file']} | {e['section'][:70]} | {e['group']} | {e['dest']} | {e['instantiated']} | {e['ran_at_load']} | {e['why']} |")
    L += ["", "## Per-window JS side tables", "",
          "Top-level Maps and Sets of the assembled files: state with one owner per window. A stage that moves the "
          "interfaces reading one moves the table, or records an adapter. The C++ tables (wrapper cache, custom elements, "
          "mutation observers, live boundaries, frame windows) are DESIGN's \"Page state outside the arena\".", "",
          "| file:line | name | type | section | owner | holds |", "|---|---|---|---|---|---|"]
    for t in r["side_tables"]:
        L.append(f"| {t['file']}:{t['line']} | `{t['name']}` | {t['type']} | {t['section'][:50]} | {t['owner']} | {t['comment'][:160].replace('|', '/')} |")
    L += ["", "## Temporary adapters", "",
          "JS that a native member still calls, or natives kept for JS, until the stage that owns the other side moves it "
          "(`ADAPTERS` in ledger.py).", "", "| hook | where | used by | removed by |", "|---|---|---|---|"]
    for a in r["adapters"]:
        L.append(f"| `{a['hook']}` | {a['where']} | {a['used_by']} | {a['owner']} |")
    L += ["", "## Generated inputs", "", "| file | made by, read by | destination |", "|---|---|---|"]
    for f, (by, dest) in r["generated_inputs"].items():
        L.append(f"| {f} | {by} | {dest} |")
    L += ["", f"Unclassified members: {len(r['unclassified'])}.", ""]
    path.write_text("\n".join(L))


if __name__ == "__main__":
    main()
