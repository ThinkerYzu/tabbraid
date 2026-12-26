//! The DOM bindings, case by case: each case is a page whose script logs with console.log, and the
//! lines it must log. Run with `cargo test --release --offline` (no test harness, see Cargo.toml).

use mrt_js::mrt_style::mrt_dom::Dom;
use mrt_js::{FrameGlobalRelation, GlobalOptions, Page};

/// (name, body markup with a script, expected console lines)
const CASES: &[(&str, &str, &[&str])] = &[
    (
        "unhandled rejections",
        // Gecko's rules: a rejection handled within the task (here in a later microtask) is never
        // reported; one still unhandled after the task's microtasks is reported on the console,
        // then gets unhandledrejection (cancelable), and rejectionhandled once a later task handles it
        r#"<script>
        addEventListener("unhandledrejection", e => console.log("unhandledrejection", e.reason, e.cancelable, e.promise === late));
        addEventListener("rejectionhandled", e => console.log("rejectionhandled", e.reason));
        const late = Promise.reject("late");
        Promise.reject("caught").catch(() => {});
        const p = Promise.reject("in a microtask");
        Promise.resolve().then(() => p.catch(() => {}));
        setTimeout(() => late.catch(() => {}), 100);
        // handled by a timer already due when the event's task runs: reported, but no event
        const late0 = Promise.reject("late0");
        setTimeout(() => late0.catch(() => {}), 0);
        </script>"#,
        // the order release Firefox 157 gives for this page (event listeners log into the title there)
        &["uncaught (in promise): late", "uncaught (in promise): late0", "unhandledrejection late true true", "rejectionhandled late"],
    ),
    (
        "element.style as Gecko's declaration block",
        // the expected lines are release Firefox 157's for the same script
        r#"<script>
        const d = document.createElement("div");
        d.setAttribute("style", "opacity:.55;margin:1px 2px");
        console.log(d.style.opacity, d.style.marginLeft, d.style.margin, d.style.length, d.style[0]);
        d.style.color = "RED";
        console.log(d.style.color, d.getAttribute("style"));
        d.style.width = "bogus";
        console.log(JSON.stringify(d.style.width), d.style.cssFloat === "", d.style.notAProperty);
        d.style.setProperty("top", "5px", "important");
        console.log(d.style.getPropertyPriority("top"), d.style.cssText);
        console.log(d.style.removeProperty("opacity"), d.style.opacity === "", "transition" in d.style, "notAProperty" in d.style, d.style === d.style);
        d.style.cssText = "background:none; padding:0 1px";
        console.log(d.getAttribute("style"));
        </script>"#,
        &[
            "0.55 2px 1px 2px 5 opacity",
            "red opacity: 0.55; margin: 1px 2px; color: red;",
            "\"\" true undefined",
            "important opacity: 0.55; margin: 1px 2px; color: red; top: 5px !important;",
            "0.55 true true false true",
            "background: none; padding: 0px 1px;",
        ],
    ),
    (
        "an SVG element's style",
        // SVGElement includes ElementCSSInlineStyle (YouTube styles its SVG icons, task f03f2); the
        // expected lines are release Firefox 157's
        r#"<script>
        const NS = "http://www.w3.org/2000/svg";
        const svg = document.createElementNS(NS, "svg");
        svg.style.pointerEvents = "none";
        svg.style.height = "12px";
        console.log(typeof svg.style, svg.style === svg.style, svg.getAttribute("style"), "style" in SVGElement.prototype);
        const path = svg.appendChild(document.createElementNS(NS, "path"));
        path.setAttribute("style", "fill: red");
        console.log(path.style.fill, path.style.cssText);
        path.style = "opacity: 0.5";
        console.log(path.getAttribute("style"), path.style.opacity);
        </script>"#,
        &["object true pointer-events: none; height: 12px; true", "red fill: red;", "opacity: 0.5; 0.5"],
    ),
    (
        "doctype and compatMode",
        r#"<script>
        const t = document.doctype;
        console.log(t === document.firstChild, t.name, t.nodeName, JSON.stringify(t.publicId), document.compatMode, t instanceof DocumentType);
        </script>"#,
        &["true html html \"\" CSS1Compat true"],
    ),
    (
        "console format strings",
        // Gecko's ProcessArguments; the expected lines are what release Firefox 157 stores for each
        // call (its console event's arguments joined with spaces)
        r#"<script>
        console.log("%c styled", "color: red");
        console.log("a %s b %d c %i %.2f %%", "x", 4.7, "12", 3.14159, "rest");
        console.log("%o and", 5);
        console.log(String(new CustomEvent("x")), Object.prototype.toString.call(new Event("y")));
        </script>"#,
        &[" styled", "a x b 4 c 12 3.14 % rest", "5  and", "[object CustomEvent] [object Event]"],
    ),
    (
        "window security properties",
        // a page from localhost, as Firefox's test harness loads them: a secure context, not
        // cross-origin isolated, so no SharedArrayBuffer constructor
        r#"<script>console.log(isSecureContext, crossOriginIsolated, typeof SharedArrayBuffer);</script>"#,
        &["true false undefined"],
    ),
    (
        "tree",
        r#"<div id=a>x<b>y</b><!--c--></div><script>
        const a = document.getElementById("a");
        console.log(a.nodeName, a.childNodes.length, a.children.length, a.firstChild.nodeType, a.lastChild.nodeType);
        console.log(a.firstChild.nextSibling.tagName, a.lastChild.previousSibling.firstChild.data);
        console.log(a.parentNode === document.body, document.body.parentNode === document.documentElement);
        console.log(document.documentElement.parentNode === document, document.parentNode);
        console.log(a.textContent, document.textContent, a.ownerDocument === document);
        </script>"#,
        &["DIV 3 1 3 8", "B y", "true true", "true null", "xy null true"],
    ),
    (
        "identity and expandos",
        r#"<p id=p></p><script>
        const p = document.getElementById("p");
        p.mark = 7;
        console.log(p === document.querySelector("p"), document.body.firstChild === p, p.mark);
        </script>"#,
        &["true true 7"],
    ),
    (
        "mutation",
        r#"<ul id=l><li>1</li><li>3</li></ul><script>
        const l = document.getElementById("l");
        const two = document.createElement("LI");
        two.appendChild(document.createTextNode("2"));
        l.insertBefore(two, l.lastChild);
        console.log(l.textContent, two.tagName, two.parentElement === l);
        l.appendChild(l.firstChild);
        console.log(l.textContent);
        l.removeChild(two);
        console.log(l.textContent, two.parentNode, two.isConnected, l.isConnected);
        try { l.removeChild(two); } catch (e) { console.log(e instanceof DOMException || e instanceof TypeError ? e.name : "plain " + e); }
        try { two.appendChild(document.documentElement); two.appendChild(two); } catch (e) { console.log(e instanceof DOMException || e instanceof TypeError ? e.name : "plain " + e); }
        l.textContent = "";
        console.log(l.childNodes.length, l.hasChildNodes());
        </script>"#,
        &["123 LI true", "231", "31 null false true", "NotFoundError", "HierarchyRequestError", "0 false"],
    ),
    (
        // task 54dce: what a native or the prelude throws is the realm's TypeError or a DOMException
        // (Web IDL #js-exceptions, #idl-DOMException), not a plain Error named in its message
        "exception types",
        r#"<div id=d></div><script>
        const d = document.getElementById("d");
        const kind = f => {
          try { f(); return "none"; } catch (e) {
            return e instanceof DOMException ? `${e.name} ${e.code}` : e.constructor === TypeError ? "TypeError"
              : e.constructor === RangeError ? "RangeError" : "plain " + e;
          }
        };
        console.log(kind(() => d.appendChild(null)), kind(() => Node.prototype.appendChild.call({}, d)), kind(() => DOMException()));
        console.log(kind(() => d.removeChild(document.createElement("p"))), kind(() => d.appendChild(d)), kind(() => d.querySelector("[")), kind(() => document.createElement("")));
        const e = new DOMException("m", "InUseAttributeError");
        console.log(Object.getPrototypeOf(DOMException) === Function.prototype, Object.getPrototypeOf(DOMException.prototype) === Error.prototype, Object.getOwnPropertyNames(e).length, e.code, DOMException.INUSE_ATTRIBUTE_ERR, String(e), Object.prototype.toString.call(e), Error.isError(e), typeof e.stack);
        console.log(kind(() => Object.getOwnPropertyDescriptor(DOMException.prototype, "name").get.call({})), new DOMException().name, new DOMException(undefined, "x").message === "");
        const q = new QuotaExceededError("full", {quota: 5, requested: 7});
        console.log(q instanceof DOMException, q.name, q.code, q.quota, q.requested, new QuotaExceededError().quota, kind(() => new QuotaExceededError("", {quota: 9, requested: 1})));
        </script>"#,
        &[
            "TypeError TypeError TypeError",
            "NotFoundError 8 HierarchyRequestError 3 SyntaxError 12 InvalidCharacterError 5",
            "true true 0 10 10 InUseAttributeError: m [object DOMException] true string",
            "TypeError Error true",
            "true QuotaExceededError 22 5 7 null RangeError",
        ],
    ),
    (
        // task 8cf71: DOMException and QuotaExceededError as native interfaces (native_interfaces.h):
        // their shape, the conversions in Web IDL's order, what the C++ layer throws once the page
        // deleted window.DOMException (bench/bridge-cases/dom-exception.html has the frames and the
        // structured clone). Firefox 160 gives the same lines except a lone surrogate in a message,
        // which it stores as UTF-8 (65533); Web IDL's DOMString keeps it (55296), as the runtime did.
        "native DOMException",
        r#"<script>
const kind = f => { try { f(); return "none"; } catch (e) { return e instanceof DOMException ? e.name : e.constructor.name + ": " + e.message; } };
const D = DOMException, Q = QuotaExceededError;
const g = Object.getOwnPropertyDescriptor(window, "DOMException");
const nameDesc = Object.getOwnPropertyDescriptor(D.prototype, "name");
console.log(Object.getOwnPropertyNames(D).slice(0, 3).join(), D.length, Q.length, g.writable, g.enumerable, g.configurable, Object.getPrototypeOf(Q) === D, Object.getPrototypeOf(Q.prototype) === D.prototype);
console.log(typeof nameDesc.get, nameDesc.set, nameDesc.enumerable, nameDesc.configurable, nameDesc.get.name, nameDesc.get.length, /\[native code\]/.test(String(D)), Object.keys(Q.prototype).join());
const order = [];
const e1 = new D({ toString() { order.push("m"); return "M"; } }, { toString() { order.push("n"); return "N"; } });
console.log(order.join(), e1.message, e1.name, e1.code, kind(() => new D(Symbol())), new D("\uD800").message.charCodeAt(0), new D(null, 1).message, new D("", "SyntaxError").code);
const qo = [];
const q1 = new Q("q", { get requested() { qo.push("r"); return 4; }, get quota() { qo.push("q"); return "3"; } });
console.log(qo.join(), q1.quota, q1.requested, q1.code, new Q("x", null).requested, kind(() => new Q("", "x")), kind(() => new Q("", { quota: -1 })), kind(() => new Q("", { quota: NaN })));
console.log(kind(() => Object.getOwnPropertyDescriptor(Q.prototype, "quota").get.call(new D())), kind(() => Q("")), Error.isError(q1), Object.getOwnPropertyNames(q1).length);
class MyErr extends D { constructor() { super("a", "b"); } }
const my = new MyErr();
console.log(my instanceof MyErr, my instanceof D, my.name, my.message, Object.prototype.toString.call(my), /prelude/.test(new D().stack));
delete window.DOMException;
const thrown = (() => { try { document.createElement(""); } catch (e) { return e; } })();
console.log(typeof window.DOMException, "DOMException" in window, thrown instanceof D, thrown.name, thrown.code);
</script>"#,
        &[
            "length,name,prototype 0 0 true false true true true",
            "function undefined true true get name 0 true quota,requested",
            "m,n M N 0 TypeError: can't convert symbol to string 55296 null 12",
            "q,r 3 4 22 null TypeError: QuotaExceededError constructor: Argument 2 can't be converted to a dictionary. RangeError: QuotaExceededError constructor: quota must not be negative TypeError: QuotaExceededError constructor: 'quota' member of QuotaExceededErrorOptions is not a finite floating-point value.",
            "TypeError: 'get quota' called on an object that does not implement interface QuotaExceededError. TypeError: QuotaExceededError constructor: 'new' is required true 0",
            "true true b a [object DOMException] false",
            "undefined false true InvalidCharacterError 5",
        ],
    ),
    (
        // task c925a (A27 native bindings stage 3a): AbortSignal and AbortController are native
        // (native_abort.h): their shape, the abort steps' order (a dependent marked aborted before
        // any abort event, the reason made once and shared), a listener's signal (an unfollowed one
        // removes nothing), the bindings' errors, a subclass, deleted globals, and many signals made and
        // dropped. (This harness has no frames and no scheduler: a realsite page checked a frame's
        // AbortSignal and TaskController over the native objects.)
        "native AbortSignal",
        r#"<script>
const kind = f => { try { f(); return "none"; } catch (e) { return e instanceof DOMException ? e.name : e.constructor.name + ": " + e.message; } };
const S = AbortSignal, C = AbortController;
console.log(Object.getOwnPropertyNames(S).join(), Reflect.ownKeys(S.prototype).map(String).join(), Object.getPrototypeOf(S) === EventTarget, Object.getPrototypeOf(S.prototype) === EventTarget.prototype, S.timeout.length, S.any.length, /\[native code\]/.test(String(S.any)));
const c = new C(), s = c.signal, log = [];
s.addEventListener("abort", e => log.push("l:" + e.isTrusted + ":" + (window.event === e)));
s.onabort = e => log.push("h");
const other = new EventTarget();
other.addEventListener("x", () => log.push("never"), { signal: s });
c.abort("r1");
c.abort("r2");
other.dispatchEvent(new Event("x"));
let thrown;
try { s.throwIfAborted(); } catch (e) { thrown = e; }
console.log(log.join(), s.aborted, s.reason, c.signal === s, thrown, typeof s.onabort);
const a = new C(), b = new C(), dep = S.any([a.signal, b.signal]), dep2 = S.any([dep]), order = [];
dep.onabort = () => order.push("dep:" + dep2.aborted);
dep2.onabort = () => order.push("dep2");
a.signal.onabort = () => order.push("a:" + dep.aborted);
a.abort();
console.log(order.join(), dep.reason === a.signal.reason, dep.reason.name, dep2.reason === dep.reason, b.signal.aborted);
console.log(kind(() => S.any()), kind(() => S.any(5)), kind(() => S.any([{}])), kind(() => S.any([null])), kind(() => S.timeout(-1)), kind(() => S.timeout(NaN)));
console.log(kind(() => new S()), kind(() => C()), kind(() => S.prototype.throwIfAborted.call(c)), kind(() => Object.getOwnPropertyDescriptor(C.prototype, "signal").get.call(s)));
class MyC extends C {}
const my = new MyC();
const fs = S.abort("x");
console.log(my instanceof MyC, my.signal instanceof S, Object.getPrototypeOf(my) === MyC.prototype, S.prototype.throwIfAborted.call(new C().signal), Object.getPrototypeOf(fs) === S.prototype, fs.reason);
delete window.AbortSignal;
delete window.AbortController;
const thrown2 = kind(() => S.prototype.throwIfAborted.call(fs));
console.log(typeof window.AbortSignal, typeof window.AbortController, new C().signal instanceof S, thrown2);
const t2 = new EventTarget(), c3 = new C(), seen = [];
const cb = () => seen.push(1);
t2.addEventListener("y", cb, { signal: c3.signal });
t2.removeEventListener("y", cb);
t2.addEventListener("y", cb);
c3.abort();
t2.dispatchEvent(new Event("y"));
for (let i = 0; i < 2000; i++) { const cc = new C(); t2.addEventListener("z" + i, () => {}, { signal: cc.signal }); if (i % 2) cc.abort(); }
console.log(seen.length, "churn ok");
</script>"#,
        &[
            "length,name,prototype,abort,timeout,any throwIfAborted,aborted,reason,onabort,constructor,Symbol(Symbol.toStringTag) true true 1 1 true",
            "l:true:true,h true r1 true r1 function",
            "a:true,dep:true,dep2 true AbortError true false",
            "TypeError: AbortSignal.any: At least 1 argument required, but only 0 passed TypeError: AbortSignal.any: Argument 1 can't be converted to a sequence. TypeError: AbortSignal.any: Element of argument 1 does not implement interface AbortSignal. TypeError: AbortSignal.any: Element of argument 1 is not an object. TypeError: AbortSignal.timeout: Argument 1 is out of range for unsigned long long. TypeError: AbortSignal.timeout: Argument 1 is not a finite value, so is out of range for unsigned long long.",
            "TypeError: Illegal constructor. TypeError: AbortController constructor: 'new' is required TypeError: 'throwIfAborted' called on an object that does not implement interface AbortSignal. TypeError: 'get signal' called on an object that does not implement interface AbortController.",
            "true true true undefined true x",
            "undefined undefined true String: undefined",
            "1 churn ok",
        ],
    ),
    (
        // task c925a checkpoint 3b: Event and CustomEvent are native objects (native_events.h): the
        // prototypes' keys in the pinned order, the receiver checks, the [LegacyUnforgeable]
        // isTrusted (one getter per interface prototype), a page subclass, the record the dispatch
        // reads (phase, targets, composedPath, initEvent ignored while dispatching), and many events
        // made and dropped
        "native Event",
        r#"<div id=d><span id=s></span></div><script>
const kind = f => { try { f(); return "none"; } catch (e) { return e.constructor.name + ": " + e.message; } };
console.log(Reflect.ownKeys(Event.prototype).map(String).join(), Object.getOwnPropertyNames(Event).join(), Reflect.ownKeys(CustomEvent.prototype).map(String).join(), Event.length, /\[native code\]/.test(String(Event)));
const e = new Event("a", { bubbles: 1, cancelable: true }), d1 = Object.getOwnPropertyDescriptor(e, "isTrusted");
console.log(Reflect.ownKeys(e).join(), d1.configurable, d1.enumerable, e.isTrusted, e.bubbles, e.cancelable, e.composed, e.eventPhase, typeof e.timeStamp, Object.prototype.toString.call(e));
console.log(kind(() => Event()), kind(() => new Event()), kind(() => new Event("x", 5)), kind(() => Event.prototype.preventDefault.call({})), kind(() => Object.getOwnPropertyDescriptor(Event.prototype, "type").get.call({})), kind(() => d1.get.call({})), kind(() => e.initEvent()));
e.preventDefault(); e.cancelBubble = true;
console.log(e.defaultPrevented, e.returnValue, e.cancelBubble, e.srcElement, e.originalTarget, e.composedPath().length);
class My extends CustomEvent { constructor() { super("my", { detail: 7 }); } }
const m = new My(), c = new CustomEvent("c");
console.log(m.detail, m.type, m instanceof Event, Object.getPrototypeOf(m) === My.prototype, Object.getOwnPropertyDescriptor(m, "isTrusted").get === Object.getOwnPropertyDescriptor(c, "isTrusted").get, d1.get === Object.getOwnPropertyDescriptor(c, "isTrusted").get, c.detail);
c.initCustomEvent("c2", true, false, 9);
console.log(c.type, c.bubbles, c.detail, kind(() => CustomEvent.prototype.initCustomEvent.call(e, "z")));
const dv = document.getElementById("d"), sp = document.getElementById("s"), seen = [];
dv.addEventListener("q", ev => { seen.push(ev.eventPhase, ev.target === sp, ev.currentTarget === dv, ev.composedPath().length, ev.originalTarget === sp); ev.initEvent("z"); seen.push(ev.type); ev.stopPropagation(); });
document.addEventListener("q", () => seen.push("never"));
const q = new Event("q", { bubbles: true });
console.log(sp.dispatchEvent(q), seen.join(), q.eventPhase, q.currentTarget, q.target === sp, q.composedPath().length);
let n = 0;
for (let i = 0; i < 3000; i++) { const x = new CustomEvent("t" + i, { detail: i }); n += x.detail === i ? 1 : 0; }
console.log(n);
</script>"#,
        &[
            "constructor,composedPath,stopPropagation,stopImmediatePropagation,preventDefault,initEvent,type,target,currentTarget,eventPhase,bubbles,cancelable,defaultPrevented,composed,timeStamp,srcElement,returnValue,cancelBubble,originalTarget,explicitOriginalTarget,NONE,CAPTURING_PHASE,AT_TARGET,BUBBLING_PHASE,ALT_MASK,CONTROL_MASK,SHIFT_MASK,META_MASK,Symbol(Symbol.toStringTag) length,name,prototype,NONE,CAPTURING_PHASE,AT_TARGET,BUBBLING_PHASE,ALT_MASK,CONTROL_MASK,SHIFT_MASK,META_MASK constructor,initCustomEvent,detail,Symbol(Symbol.toStringTag) 1 true",
            "isTrusted false true false true true false 0 number [object Event]",
            "TypeError: Event constructor: 'new' is required TypeError: Event constructor: At least 1 argument required, but only 0 passed TypeError: Event constructor: Argument 2 can't be converted to a dictionary. TypeError: 'preventDefault' called on an object that does not implement interface Event. TypeError: 'get type' called on an object that does not implement interface Event. TypeError: 'get isTrusted' called on an object that does not implement interface Event. TypeError: Event.initEvent: At least 1 argument required, but only 0 passed",
            "true false true null null 0",
            "7 my true true true false null",
            "c2 true 9 TypeError: 'initCustomEvent' called on an object that does not implement interface CustomEvent.",
            "true 3,true,true,6,true,q 0 null true 0",
            "3000",
        ],
    ),
    (
        // task c925a checkpoint 3c: listener storage is native (native_listeners.h): order across
        // phases, duplicates, once, a listener object, the options read in Web IDL's order, the
        // errors, removal and addition during dispatch, the signal option (an abort during dispatch,
        // a removed listener's follower ended), the default passive value, a
        // bare call on the window, the list kept under one symbol, and many listeners added and removed
        "native listeners",
        r#"<div id=a><div id=b><span id=c></span></div></div><script>
const k = f => { try { return String(f()); } catch (e) { return e.constructor.name + ": " + e.message; } };
const a = document.getElementById("a"), b = document.getElementById("b"), c = document.getElementById("c"), seen = [];
const mk = n => function (e) { seen.push(n + ":" + e.eventPhase + (this === e.currentTarget ? "" : "!")); };
const f1 = mk("f1"), f2 = mk("f2"), f3 = mk("f3");
a.addEventListener("x", f1, true); a.addEventListener("x", f1, true); a.addEventListener("x", f1); b.addEventListener("x", f2);
c.addEventListener("x", f3, { once: true }); c.addEventListener("x", { handleEvent() { seen.push("obj"); } });
c.dispatchEvent(new Event("x", { bubbles: true })); c.dispatchEvent(new Event("x", { bubbles: true }));
console.log(seen.join());
const r = [], o = new Proxy({}, { get(t, p) { r.push(String(p)); return undefined; } });
a.addEventListener("y", () => {}, o); a.removeEventListener("y", () => {}, o); a.addEventListener("y", null, o);
console.log(r.join());
console.log([k(() => a.addEventListener("z")), k(() => EventTarget.prototype.addEventListener.call({}, "x", f1)), k(() => a.addEventListener("z", f1, { signal: null })), k(() => a.addEventListener("z", f1, { signal: {} })), k(() => EventTarget.prototype.removeEventListener.call(5, "x", f1))].join(" | "));
{ const t = new EventTarget(), r = []; const g2 = () => r.push("g2"); const g1 = () => { r.push("g1"); t.removeEventListener("q", g2); t.addEventListener("q", () => r.push("late")); };
  t.addEventListener("q", g1); t.addEventListener("q", g2); t.dispatchEvent(new Event("q")); console.log(r.join()); }
{ const t = new EventTarget(), r = [], ac = new AbortController(); const h = () => r.push("h");
  t.addEventListener("q", h, { signal: ac.signal }); t.dispatchEvent(new Event("q")); ac.abort(); t.dispatchEvent(new Event("q"));
  const ac2 = new AbortController(); t.addEventListener("w", () => { r.push("h1"); ac2.abort(); }, { signal: ac2.signal }); t.addEventListener("w", () => r.push("h2"), { signal: ac2.signal });
  t.dispatchEvent(new Event("w"));
  const ac3 = new AbortController(); const h3 = () => r.push("h3"); t.addEventListener("v", h3, { signal: ac3.signal }); t.removeEventListener("v", h3); t.addEventListener("v", h3); ac3.abort(); t.dispatchEvent(new Event("v"));
  console.log(r.join()); }
{ const r = [], h = e => { e.preventDefault(); r.push(e.defaultPrevented); }; document.body.addEventListener("wheel", h); b.addEventListener("wheel", h);
  document.body.dispatchEvent(new Event("wheel", { cancelable: true })); b.dispatchEvent(new Event("wheel", { cancelable: true })); console.log(r.join()); }
{ const r = []; addEventListener("bare", () => r.push("w")); dispatchEvent(new Event("bare"));
  console.log(r.join(), Object.getOwnPropertySymbols(a).map(String).join(), Object.getOwnPropertySymbols(a)[0] === Object.getOwnPropertySymbols(window)[0]); }
{ const t = new EventTarget(); let n = 0; const fs = [];
  for (let i = 0; i < 3000; i++) { const f = () => n++; fs.push(f); t.addEventListener("t", f); if (i % 3) t.removeEventListener("t", f); }
  t.dispatchEvent(new Event("t")); console.log(n, EventTarget.prototype.addEventListener.length, /\[native code\]/.test(String(EventTarget.prototype.removeEventListener))); }
</script>"#,
        &[
            "f1:1,f3:2,obj,f2:3,f1:3,f1:1,obj,f2:3,f1:3",
            "capture,once,passive,signal,capture,capture,once,passive,signal",
            "TypeError: EventTarget.addEventListener: At least 2 arguments required, but only 1 passed | TypeError: 'addEventListener' called on an object that does not implement interface EventTarget. | TypeError: EventTarget.addEventListener: 'signal' member of AddEventListenerOptions is not an object. | TypeError: EventTarget.addEventListener: 'signal' member of AddEventListenerOptions does not implement interface AbortSignal. | TypeError: 'removeEventListener' called on an object that does not implement interface EventTarget.",
            "g1",
            "h,h1,h3",
            "Ignoring ‘preventDefault()’ call on event of type ‘wheel’ from a listener registered as ‘passive’.",
            "false,true",
            "w Symbol(listeners) true",
            "1000 2 true",
        ],
    ),
    (
        // task c925a checkpoint 3d: dispatch is native (native_dispatch.h): the path through a closed
        // shadow tree and a slot, the retargeted target and composedPath at each entry, phases,
        // window.event (none in a shadow tree), cleared targets after, the stop flags, the state errors,
        // many dispatches
        "native dispatch",
        r##"<div id=host><span id=lt>light</span></div><script>
const name = n => n === window ? "W" : n === document ? "D" : n && n.nodeType === 11 ? "SR" : n && n.id ? n.id : n && n.nodeName ? n.nodeName : String(n);
const host = document.getElementById("host"), lt = document.getElementById("lt");
const sr = host.attachShadow({ mode: "closed" }), inner = document.createElement("div"), deep = document.createElement("b");
inner.id = "inner"; deep.id = "deep"; inner.appendChild(document.createElement("slot")); inner.appendChild(deep); sr.appendChild(inner);
let trace = [];
for (const n of [window, document, document.body, host, lt, sr, inner, deep]) for (const cap of [true, false])
  n.addEventListener("t", e => trace.push(name(n) + (cap ? "c" : "b") + e.eventPhase + ":" + name(e.target) + ":" + e.composedPath().length + (e.relatedTarget !== undefined ? ":r=" + name(e.relatedTarget) : "") + (window.event === e ? "+" : "-")), cap);
for (const [t, c] of [[deep, true], [deep, false], [lt, true]]) { trace = []; const ev = new Event("t", { composed: c, bubbles: true }); t.dispatchEvent(ev); console.log(name(t), c, trace.join(" "), name(ev.target), ev.eventPhase, ev.composedPath().length); }
{ const t = new EventTarget(), r = []; t.addEventListener("s", e => { r.push(1); e.stopImmediatePropagation(); }); t.addEventListener("s", () => r.push(2)); t.dispatchEvent(new Event("s"));
  const e = new Event("x"); let st; document.body.addEventListener("x", () => { try { document.body.dispatchEvent(e); } catch (x) { st = x.name; } }); document.body.dispatchEvent(e);
  let st3; try { document.dispatchEvent({}); } catch (x) { st3 = x.message; }
  console.log(r.join(), st, st3); }
{ const t = new EventTarget(); let n = 0; t.addEventListener("c", () => n++); for (let i = 0; i < 3000; i++) t.dispatchEvent(new Event("c")); console.log(n, /\[native code\]/.test(String(EventTarget.prototype.dispatchEvent))); }
</script>"##,
        &[
            "deep true Wc1:host:5+ Dc1:host:5+ BODYc1:host:5+ hostc2:host:5+ SRc1:deep:8+ innerc1:deep:8- deepc2:deep:8- deepb2:deep:8- innerb3:deep:8- SRb3:deep:8+ hostb2:host:5+ BODYb3:host:5+ Db3:host:5+ Wb3:host:5+ host 0 0",
            "deep false SRc1:deep:3+ innerc1:deep:3- deepc2:deep:3- deepb2:deep:3- innerb3:deep:3- SRb3:deep:3+ null 0 0",
            "lt true Wc1:lt:6+ Dc1:lt:6+ BODYc1:lt:6+ hostc1:lt:6+ SRc1:lt:9+ innerc1:lt:9- ltc2:lt:6+ ltb2:lt:6+ innerb3:lt:9- SRb3:lt:9+ hostb3:lt:6+ BODYb3:lt:6+ Db3:lt:6+ Wb3:lt:6+ lt 0 0",
            "1 InvalidStateError EventTarget.dispatchEvent: Argument 1 does not implement interface Event.",
            "3000 true",
        ],
    ),
    (
        // task 13f40 checkpoint 4a: Node, CharacterData and Text members native (native_nodes.h):
        // their shapes, the receiver and argument checks, CharacterData edits with their records,
        // splitText (a CDATASection's too), wholeText, normalize, remove (a page's
        // removeChild not called, a custom element's disconnected reaction run) and a fragment's
        // getElementById
        "native nodes",
        r##"<div id=box></div><script>
const box = document.getElementById("box"), kind = f => { try { const v = f(); return "ok:" + v; } catch (e) { return e.name + ":" + e.message; } };
const d = Object.getOwnPropertyDescriptor(CharacterData.prototype, "appendData"), w = Object.getOwnPropertyDescriptor(Text.prototype, "wholeText");
console.log(d.enumerable, d.writable, d.configurable, d.value.length, d.value.name, /\[native code\]/.test(String(d.value)), w.get.name, w.set,
  Reflect.ownKeys(CharacterData.prototype).filter(k => typeof k === "string").join(), kind(() => CharacterData.prototype.appendData.call(box, "x")), kind(() => box.firstChild));
const t = box.appendChild(document.createTextNode("hello world")); const mo = new MutationObserver(() => {}); mo.observe(box, { characterData: true, characterDataOldValue: true, subtree: true, childList: true });
t.appendData("!"); t.insertData(0, ">>"); t.deleteData(1, 3); t.replaceData(2, 4, "XYZW1");
console.log(t.data, t.substringData(1, 3), kind(() => t.substringData(99, 1)), kind(() => t.insertData(1)), mo.takeRecords().map(x => x.oldValue).join("|"));
t.data = "abcdef"; const t2 = t.splitText(2); box.appendChild(document.createComment("c"));
console.log(t.data, t2.data, box.childNodes.length, t.wholeText, mo.takeRecords().map(x => x.type).join());
const x = document.implementation.createDocument(null, "r").createCDATASection("abcd"); console.log(x.splitText(1).nodeName, x.data);
const add = (p, ...xs) => xs.forEach(v => p.appendChild(typeof v === "string" ? document.createTextNode(v) : v));
const n = document.createElement("div"); add(n, "a", "", "b", document.createElement("i"), "c", "d"); add(n.childNodes[3], "x", "", "y");
n.normalize(); console.log(n.childNodes.length, n.textContent, n.childNodes[1].childNodes.length);
let disc = 0; customElements.define("x-rm", class extends HTMLElement { disconnectedCallback() { disc++; } });
const saved = Node.prototype.removeChild; let called = 0; Node.prototype.removeChild = function () { called++; return saved.apply(this, arguments); };
const ce = document.body.appendChild(document.createElement("x-rm")); ce.remove(); t2.remove(); document.doctype.remove(); Node.prototype.removeChild = saved;
console.log(disc, called, ce.parentNode, t2.parentNode, document.doctype);
const f = document.createDocumentFragment(); add(f, document.createElement("p")); add(f.firstChild, document.createElement("b")); f.firstChild.firstChild.id = "q"; console.log(f.getElementById("q").nodeName, f.getElementById(""), kind(() => f.getElementById()));
</script>"##,
        &[
            "true true true 1 appendData true get wholeText undefined data,length,nextElementSibling,previousElementSibling,constructor,remove,substringData,appendData,insertData,deleteData,replaceData TypeError:'appendData' called on an object that does not implement interface CharacterData. ok:null",
            ">lXYZW1orld! lXY IndexSizeError:Index or size is negative or greater than the allowed amount TypeError:CharacterData.insertData: At least 2 arguments required, but only 1 passed hello world|hello world!|>>hello world!|>llo world!",
            "ab cdef 3 abcdef characterData,childList,characterData,childList",
            "#cdata-section a",
            "3 abxycd 1",
            "1 0 null null null",
            "B null TypeError:DocumentFragment.getElementById: At least 1 argument required, but only 0 passed",
        ],
    ),
    (
        // task 13f40 checkpoint 4b: appendChild, insertBefore, removeChild, contains and the textContent
        // setter native with the insertion steps (native_nodes.h's WithInsertionSteps); a Node member's
        // receiver checked before its argument count
        "native insertions",
        r##"<div id=box></div><script>
const box = document.getElementById("box"), kind = f => { try { const v = f(); return "ok:" + (v && v.nodeName || v); } catch (e) { return e.name + ":" + e.message; } };
const names = n => Array.prototype.map.call(n.childNodes, c => c.nodeName).join("|");
const a = box.appendChild(document.createElement("a")), b = box.insertBefore(document.createElement("b"), a);
console.log(names(box), box.contains(a), box.contains(null), box.contains(document.body), kind(() => box.removeChild(document.body)), box.removeChild(a) === a, names(box));
console.log(kind(() => Node.prototype.appendChild.call({})), kind(() => Node.prototype.insertBefore.call({}, b)), kind(() => box.insertBefore(b)), kind(() => box.appendChild(box)), kind(() => box.appendChild(5)));
const f = document.createDocumentFragment(); f.appendChild(document.createElement("i")); f.appendChild(document.createElement("u")); box.appendChild(f);
const before = names(box); box.textContent = "t"; console.log(before, names(box), f.childNodes.length, /\[native code\]/.test(String(Node.prototype.appendChild)));
</script>"##,
        &[
            "B|A true false false NotFoundError:The node to be removed is not a child of this node true B",
            "TypeError:'appendChild' called on an object that does not implement interface Node. TypeError:'insertBefore' called on an object that does not implement interface Node. TypeError:Node.insertBefore: At least 2 arguments required, but only 1 passed HierarchyRequestError:Node cannot be inserted at the specified point in the hierarchy TypeError:argument 1 is not a Node",
            "B|I|U #text 0 true",
        ],
    ),
    (
        // task 13f40 checkpoint 4c: DOMImplementation native (native_nodes.h): one per document, its
        // factories, receiver checks and argument errors
        "native DOMImplementation",
        r##"<script>
const kind = f => { try { const v = f(); return "ok:" + (v && v.nodeName || v); } catch (e) { return e.name + ":" + e.message; } };
const i = document.implementation, x = i.createDocument("http://www.w3.org/2000/svg", "svg", i.createDocumentType("svg", "p", "s"));
console.log(i === document.implementation, Object.prototype.toString.call(i), x.contentType, x.firstChild.nodeName, x.documentElement.namespaceURI, x.implementation !== i, x.implementation === x.implementation);
const h = i.createHTMLDocument("T"); console.log(h.querySelector("title").textContent, h.doctype.name, i.hasFeature(), kind(() => new DOMImplementation()), kind(() => DOMImplementation.prototype.hasFeature.call({})), kind(() => i.createDocument("urn:x")), kind(() => i.createDocument("urn:x", "x", {})), kind(() => i.createDocumentType("a b", "", "")));
console.log(Reflect.ownKeys(DOMImplementation.prototype).filter(k => typeof k === "string").join(), /\[native code\]/.test(String(i.createDocument)));
</script>"##,
        &[
            "true [object DOMImplementation] image/svg+xml svg http://www.w3.org/2000/svg true true",
            "T html true TypeError:Illegal constructor. TypeError:'hasFeature' called on an object that does not implement interface DOMImplementation. TypeError:DOMImplementation.createDocument: At least 2 arguments required, but only 1 passed TypeError:DOMImplementation.createDocument: Argument 3 does not implement interface DocumentType. InvalidCharacterError:String contains an invalid character",
            "constructor,createDocumentType,createDocument,createHTMLDocument,hasFeature true",
        ],
    ),
    (
        // task 13f40 checkpoint 4e: document.open/write/writeln/close and DOMParser native
        // (native_nodes.h): a windowless document written and closed, an XML document's
        // InvalidStateError, DOMParser's types, errors and NewTarget's fallback prototype
        "native document.write and DOMParser",
        r##"<script>
const kind = f => { try { const v = f(); return "ok:" + (v && v.nodeName || v); } catch (e) { return e.name + ":" + e.message; } };
const h = document.implementation.createHTMLDocument("t"); h.open(); h.write("<p id=a>", "x"); h.writeln("</p>"); h.close();
console.log(h.childNodes.length, h.getElementById("a").textContent, h.body.childNodes.length, kind(() => h.write(Symbol())), kind(() => document.implementation.createDocument(null, "r").write("x")));
const dp = new DOMParser(), d = dp.parseFromString("<p>q</p>", "text/html"), x = dp.parseFromString("<r/>", "text/xml");
const bad = function () {}; bad.prototype = 7;
console.log(d.querySelector("p").textContent, Object.prototype.toString.call(x), kind(() => dp.parseFromString("x", "text/plain")), kind(() => dp.parseFromString("x")), kind(() => DOMParser()), Object.getPrototypeOf(Reflect.construct(DOMParser, [], bad)) === DOMParser.prototype);
const outer = document.createElement("iframe");
document.body.appendChild(outer);
const frameDoc = outer.contentDocument;
frameDoc.open();
frameDoc.write('<iframe id="written"></iframe>');
const written = frameDoc.getElementById("written");
console.log(written.isConnected, written.contentWindow === outer.contentWindow.frames[0], !!written.contentDocument);
frameDoc.close();
</script>"##,
        &[
            "1 x 2 TypeError:can't convert symbol to string InvalidStateError:The operation is not supported on an XML document",
            "q [object XMLDocument] TypeError:DOMParser.parseFromString: 'text/plain' (value of argument 2) is not a valid value for enumeration SupportedType. TypeError:DOMParser.parseFromString: At least 2 arguments required, but only 1 passed TypeError:DOMParser constructor: 'new' is required true",
            "true true true",
        ],
    ),
    (
        // A27 stage 5a (e9dce): NodeList and HTMLCollection as native legacy platform objects
        // (native_lists.h): live members, named properties hidden by the prototype, refused index and
        // name definitions, [SameObject] and cached lists, receiver checks, static lists, records
        "native lists",
        r##"<div id=r><p id=a name=n class="x y">t</p><span id=b class=x></span></div><script>
const kind = f => { try { const v = f(); return "ok:" + v; } catch (e) { return e.constructor.name + ":" + e.message; } };
const r = document.getElementById("r"), cn = r.childNodes, ch = r.children, cl = document.getElementsByClassName("x"), q = r.querySelectorAll("*");
const p = document.createElement("i"); p.className = "x"; r.appendChild(p);
console.log(cn.length, ch.length, cl.length, q.length, cn === r.childNodes, cl === document.getElementsByClassName("x"), q === r.querySelectorAll("*"), Object.prototype.toString.call(cn), Array.isArray(cn));
console.log(ch.a.id, ch.n.id, ch.namedItem("b").id, ch.namedItem("zz"), Object.keys(ch).join(), Object.getOwnPropertyNames(ch).join(), ch.item(9), [...cn.keys()].join());
console.log(kind(() => Object.defineProperty(cn, "0", { value: 1 })), kind(() => Object.defineProperty(ch, "a", { value: 1 })), kind(() => Object.preventExtensions(cn)), delete cn[0], delete cn[9]);
cn.foo = 1;
console.log(r.childNodes.foo, kind(() => Object.getPrototypeOf(cn).item.call(ch, 0)), kind(() => r.childNodes.item()), document.getElementsByTagName("P").length, document.getElementsByTagName("p")[0].id);
new MutationObserver(recs => console.log(Object.prototype.toString.call(recs[0].addedNodes), recs[0].addedNodes === recs[0].addedNodes, recs[0].addedNodes[0].nodeName)).observe(r, { childList: true });
r.appendChild(document.createElement("b"));
</script>"##,
        &[
            "3 3 3 2 true true false [object NodeList] false",
            "a a b null 0,1,2 0,1,2,a,n,b null 0,1,2",
            "TypeError:NodeList doesn't have an indexed property setter for '0' TypeError:HTMLCollection doesn't have a named property setter for '\"a\"' TypeError:can't prevent extensions on this object false true",
            "1 TypeError:'item' called on an object that does not implement interface NodeList. TypeError:NodeList.item: At least 1 argument required, but only 0 passed 1 a",
            "[object NodeList] true B",
        ],
    ),
    (
        // A27 stage 6a (bd9f6): CSSStyleDeclaration and CSSStyleProperties as registry interfaces
        // (native_style.h): interface objects inherit their parent's (GAPS B344), per-property native
        // accessors, the indexed getter's refusals, [PutForwards=cssText] through Get(this, "style"),
        // computed style's refusals, getComputedStyle's checks (a rule's declaration needs bridge.js:
        // compare_bridge rule-style)
        "native style declarations",
        r##"<div id=d style="color: red"></div><script>
const kind = f => { try { const v = f(); return "ok:" + v; } catch (e) { return e.constructor.name + ":" + (e.name === "NoModificationAllowedError" ? e.name : e.message); } };
const d = document.getElementById("d"), st = d.style, color = Object.getOwnPropertyDescriptor(CSSStyleProperties.prototype, "color");
console.log(Object.getPrototypeOf(CSSStyleProperties) === CSSStyleDeclaration, color.get.name, color.set.length, st === d.style, st[0], st[1], Reflect.preventExtensions(st), Reflect.defineProperty(st, "0", { value: 1 }), delete st[0], delete st[5]);
d.style = "opacity: 0.5"; st.expando = 1;
console.log(d.getAttribute("style"), d.style.expando, kind(() => color.get.call({})), kind(() => st.getPropertyValue()));
const cs = getComputedStyle(d);
console.log(cs.opacity, kind(() => { cs.color = "red"; }), kind(() => getComputedStyle(document)), kind(() => getComputedStyle()), cs.parentRule);
</script>"##,
        &[
            "true get color 1 true color undefined false false false true",
            "opacity: 0.5; 1 TypeError:'get color' called on an object that does not implement interface CSSStyleProperties. TypeError:CSSStyleDeclaration.getPropertyValue: At least 1 argument required, but only 0 passed",
            "0.5 DOMException:NoModificationAllowedError TypeError:Window.getComputedStyle: Argument 1 does not implement interface Element. TypeError:Window.getComputedStyle: At least 1 argument required, but only 0 passed null",
        ],
    ),
    (
        // task 299d9: attributes have a namespace and prefix (DOM #concept-attribute), setAttribute and
        // removeAttribute take the first by qualified name, the names are validated; selector
        // matching for :empty, :lang, :enabled/:disabled and :target; required arguments; a NUL in
        // a string argument; class names that are not identifiers; DOMTokenList as an iterable
        "namespaced attributes and selectors",
        r##"<div id=d></div><fieldset disabled><legend><input id=l></legend><input id=f></fieldset><p id=e><!-- c --></p><div lang=en-AU><b id=g></b></div><script>
        const d = document.getElementById("d");
        const kind = f => { try { f(); return "none"; } catch (e) { return e instanceof DOMException ? e.name : e.constructor.name; } };
        const mo = new MutationObserver(() => {});
        mo.observe(d, { attributes: true, attributeOldValue: true });
        d.setAttributeNS("http://example.org/", "p:x", "1");
        d.setAttribute("p:x", "2");
        d.setAttributeNS("http://example.org/", "q:x", "3");
        console.log(d.getAttributeNames().join(), d.getAttributeNS("http://example.org/", "x"), d.getAttribute("p:x"), d.getAttributeNS("", "x"));
        d.removeAttribute("p:x");
        console.log(d.getAttributeNames().join(), d.hasAttributeNS("http://example.org/", "x"));
        d.removeAttributeNS("http://example.org/", "x");
        console.log(mo.takeRecords().map(r => `${r.attributeName}|${r.attributeNamespace}|${r.oldValue}`).join(" "));
        console.log(kind(() => d.setAttributeNS(null, "a:b", "")), kind(() => d.setAttributeNS("x", "xml:b", "")), kind(() => d.setAttributeNS("x", "b:", "")), kind(() => d.setAttribute("", "")), kind(() => d.setAttributeNS("http://www.w3.org/2000/xmlns/", "a", "")));
        console.log(kind(() => d.matches()), kind(() => d.closest()), kind(() => document.querySelector()), kind(() => d.getAttributeNS("x")), kind(() => d.setAttribute("a")));
        console.log(document.getElementById("e").matches(":empty"), document.getElementById("g").matches(":lang(en)"), document.getElementById("g").matches(":lang(e)"),
          document.getElementById("l").matches(":enabled"), document.getElementById("f").matches(":disabled"), d.matches(":enabled, :disabled"));
        // (a NUL is kept; in a selector it is U+FFFD, CSS Syntax #input-preprocessing)
        d.setAttribute("id", "a\0b");
        d.setAttribute("class", "b,a");
        console.log(d.id.length, d.matches("#a\0b"), document.getElementsByClassName(["b", "a"]).length, d.matches("[x]"));
        const cl = d.classList;
        d.className = "x y";
        console.log(cl === d.classList, cl[1], cl.forEach === Array.prototype.forEach, cl[Symbol.iterator] === Array.prototype.values, [...cl].join(), kind(() => new DOMTokenList()), kind(() => cl.supports("x")));
        </script>"##,
        &[
            "id,p:x 3 3 null",
            "id false",
            "x|http://example.org/|null x|http://example.org/|1 x|http://example.org/|2 x|http://example.org/|3",
            "NamespaceError NamespaceError InvalidCharacterError InvalidCharacterError NamespaceError",
            "TypeError TypeError TypeError TypeError TypeError",
            "true true false true true false",
            "3 false 1 false",
            "true y true true x,y TypeError TypeError",
        ],
    ),
    (
        // createElementNS keeps any namespace (none too) and the prefix (GAPS B18): tagName,
        // prefix, the interface, getElementsByTagName by qualified name, '|div' and cloneNode
        // (bridge.js's parts are in bench/bridge-cases/element-namespaces.html)
        "element namespaces and prefixes",
        r##"<div id=d></div><script>
        const d = document.getElementById("d");
        const x = document.createElementNS("http://example.org/", "e:Abc");
        const h = document.createElementNS("http://www.w3.org/1999/xhtml", "h:Abc");
        const n = document.createElementNS(null, "div");
        const s = document.createElementNS("http://www.w3.org/2000/svg", "svg:rect");
        console.log(x.namespaceURI, x.prefix, x.localName, x.tagName, x.nodeName, h.tagName, h.prefix, n.namespaceURI, n.prefix, s.tagName, s.localName);
        console.log(Object.getPrototypeOf(x) === Element.prototype, Object.getPrototypeOf(n) === Element.prototype, h instanceof HTMLUnknownElement, s instanceof SVGElement);
        for (const c of [x, h, n, s]) d.appendChild(c); // (append is bridge.js's)
        console.log(document.getElementsByTagName("e:Abc").length, document.getElementsByTagName("Abc").length, document.getElementsByTagName("h:Abc").length,
          document.getElementsByTagName("H:ABC").length, document.getElementsByTagName("div").length, d.querySelectorAll("|div").length, d.querySelector("|div") === n);
        const c = x.cloneNode(true);
        console.log(c.tagName, c.namespaceURI, c.prefix, document.importNode(h).tagName);
        </script>"##,
        &[
            "http://example.org/ e Abc e:Abc e:Abc H:ABC h null null svg:rect rect",
            "true true true true",
            "1 0 0 0 2 1 true",
            "e:Abc http://example.org/ e H:ABC",
        ],
    ),
    (
        // An SVG <svg> is an SVGSVGElement under SVGGraphicsElement (task 3caa0: TikTok's sprite
        // store tests `instanceof SVGSVGElement` on a parsed and a DOMParser-made root while its app
        // starts; the missing interface threw and the app never mounted). Its own members are GAPS B281;
        // innerHTML-made ones (bridge.js) are in bench/bridge-cases/svg-element.html.
        "SVGSVGElement",
        r##"<svg id=s><rect id=r /></svg><script>
        const SVG = "http://www.w3.org/2000/svg";
        const s = document.getElementById("s"), r = document.getElementById("r");
        console.log(typeof SVGSVGElement, Object.getPrototypeOf(SVGSVGElement.prototype) === SVGGraphicsElement.prototype,
          SVGSVGElement.prototype.constructor === SVGSVGElement);
        const parsed = new DOMParser().parseFromString('<svg xmlns="' + SVG + '"></svg>', "image/svg+xml").documentElement;
        console.log(s instanceof SVGSVGElement, document.createElementNS(SVG, "svg") instanceof SVGSVGElement,
document.createElementNS(SVG, "x:svg") instanceof SVGSVGElement, parsed instanceof SVGSVGElement);
        console.log(r instanceof SVGSVGElement, document.createElement("svg") instanceof SVGSVGElement, s instanceof SVGGraphicsElement, s instanceof SVGElement);
        try { new SVGSVGElement(); console.log("constructed"); } catch (e) { console.log(e.name); }
        </script>"##,
        &[
            "function true true",
            "true true true true",
            "false false true true",
            "TypeError",
        ],
    ),
    (
        // CharacterData's editing methods (GAPS B115): UTF-16 offsets, clamped counts,
        // IndexSizeError past the length, argument conversion and errors, one characterData
        // record per edit with the old value
        "character data editing",
        r##"<p id=p>abc</p><script>
        const t = document.getElementById("p").firstChild, c = document.createComment("xyz");
        const records = [];
        new MutationObserver(l => { for (const r of l) records.push(r.oldValue); }).observe(t, { characterData: true, characterDataOldValue: true });
        t.appendData("def"); t.insertData(0, "_"); t.deleteData(1, 2); t.replaceData(2, 100, "\u{1F600}!"); t.appendData(null);
        console.log(t.data, t.length, t.substringData(2, 2) === "\u{1F600}", t.substringData(1, 99), t.substringData(-4294967295, 1));
        c.insertData(3, "!"); c.deleteData(0, 4294967296);
        console.log(c.data, c.substringData(4, 1) === "");
        const err = f => { try { f(); return "none"; } catch (e) { return e.name + (e.code ? e.code : ""); } };
        console.log(err(() => t.substringData(99, 1)), err(() => t.insertData(99, "")), err(() => c.deleteData(5, 0)), err(() => t.substringData(1)),
          err(() => CharacterData.prototype.appendData.call(document.body, "x")), err(() => t.replaceData(0, 1n, "")));
        const d = Object.getOwnPropertyDescriptor(CharacterData.prototype, "replaceData");
        console.log(d.enumerable, d.writable, d.configurable, ["substringData", "appendData", "insertData", "deleteData", "replaceData"].map(n => CharacterData.prototype[n].length).join());
        queueMicrotask(() => console.log(records.join("|")));
        </script>"##,
        &[
            "_c\u{1F600}!null 9 true c\u{1F600}!null c",
            "xyz! true",
            "IndexSizeError1 IndexSizeError1 IndexSizeError1 TypeError TypeError TypeError",
            "true true true 2,1,2,2,3",
            "abc|abcdef|_abcdef|_cdef|_c\u{1F600}!",
        ],
    ),
    (
        "documents and node factories",
        r##"<p id=p>ab</p><script>
        const err = f => { try { f(); return "none"; } catch (e) { return e.name; } };
        const impl = document.implementation;
        const t = impl.createDocumentType("svg:svg", "p", "s");
        console.log(t.name, t.publicId, t.systemId, impl === document.implementation, err(() => new DOMImplementation()));
        const x = impl.createDocument("http://www.w3.org/2000/svg", "svg:svg", t);
        console.log(x instanceof XMLDocument, x.contentType, x.doctype === t, t.ownerDocument === x, x.documentElement.prefix, x.documentElement.tagName);
        const nd = new Document();
        console.log(nd instanceof XMLDocument, nd.contentType, nd.childNodes.length, nd.createElement("aB").namespaceURI, nd.createElement("aB").tagName);
        const pi = x.createProcessingInstruction("t", "d"), cd = x.createCDATASection("c<");
        console.log(pi.nodeType, pi.nodeName, pi.target, pi instanceof ProcessingInstruction, cd.nodeType, cd.nodeName, cd instanceof CDATASection, cd instanceof Text);
        console.log(err(() => document.createCDATASection("a")), err(() => x.createCDATASection("]]>")), err(() => x.createProcessingInstruction("1", "")),
          err(() => x.createProcessingInstruction("t", "?>")), err(() => impl.createDocumentType("a b", "", "")), err(() => impl.createDocument(null, "x:y")));
        x.documentElement.appendChild(pi); x.documentElement.appendChild(cd);
        const xc = x.cloneNode(true), kids = xc.documentElement.childNodes;
        console.log(xc instanceof XMLDocument, xc.doctype.systemId, kids[0].target, kids[1].nodeType, kids[1].ownerDocument === xc, kids[1].data);
        const h = impl.createHTMLDocument("T"), c = h.cloneNode(true);
        console.log(c.nodeType, c.contentType, c.doctype.name, c.documentElement.ownerDocument === c, c.documentElement.tagName, c.title === undefined || c.title === "T");
        const tx = new Text("abc"), cm = new Comment("m"), fr = new DocumentFragment();
        console.log(tx.ownerDocument === document, cm.data, fr.nodeName, err(() => Text()));
        const p = document.getElementById("p"), first = p.firstChild, second = first.splitText(1);
        console.log(first.data, second.data, p.childNodes.length, first.wholeText, err(() => first.splitText(9)));
        for (const n of ["", "c", document.createComment("z"), "d"]) p.appendChild(typeof n === "string" ? new Text(n) : n);
        p.normalize();
        console.log(p.childNodes.length, p.firstChild.data, p.lastChild.data, first.data, first.wholeText);
        </script>"##,
        &[
            "svg:svg p s true TypeError",
            "true image/svg+xml true true svg svg:svg",
            "false application/xml 0 null aB",
            "7 t t true 4 #cdata-section true true",
            "NotSupportedError InvalidCharacterError InvalidCharacterError InvalidCharacterError InvalidCharacterError NamespaceError",
            "true s t 4 true c<",
            "9 text/html html true HTML true",
            "true m #document-fragment TypeError",
            "a b 2 ab IndexSizeError",
            "3 abc d abc abc",
        ],
    ),
    (
        "XML documents",
        r##"<script>
        const src = "<?xml version='1.0'?><!DOCTYPE r PUBLIC 'p' 's' [<!ENTITY e '<b TITLE=\"t\">E</b>'>]><?pi d?>" +
          "<r xmlns='http://www.w3.org/1999/xhtml' xmlns:q='urn:q'><P q:a='1'>x&e;<![CDATA[<c>]]></P><q:z/></r>";
        const x = new DOMParser().parseFromString(src, "application/xml");
        const r = x.documentElement, P = r.firstChild;
        console.log(x instanceof XMLDocument, x.contentType, x.doctype.publicId, x.doctype.systemId, x.childNodes[1].target, x.childNodes[1].data);
        console.log(r.tagName, P.tagName, P.namespaceURI, P.getAttributeNS("urn:q", "a"), r.lastChild.prefix, r.lastChild.namespaceURI);
        console.log(P.childNodes.length, P.childNodes[1].getAttribute("TITLE"), P.lastChild.nodeName, P.lastChild.data);
        console.log(x.getElementsByTagName("P").length, x.getElementsByTagName("p").length, x.querySelectorAll("[title]").length, x.querySelectorAll("[TITLE]").length);
        const bad = new DOMParser().parseFromString("<a><b></a>", "text/xml").documentElement;
        console.log(bad.localName, bad.namespaceURI, bad.firstChild.data.split("\n")[0], bad.lastChild.textContent.split("\n")[1]);
        window.ran = 0;
        const s = document.createElement("script"); s.textContent = "window.ran++";
        const nd = new Document(); nd.appendChild(nd.createElement("r")).appendChild(s);
        console.log(window.ran, s.isConnected);
        </script>"##,
        &[
            "true application/xml p s pi d",
            "r P http://www.w3.org/1999/xhtml 1 q urn:q",
            "3 t #cdata-section <c>",
            "1 0 0 1",
            "parsererror http://www.mozilla.org/newlayout/xml/parsererror.xml XML Parsing Error: mismatched tag. Expected: </b>. --------^",
            "0 true",
        ],
    ),
    (
        // DOM/Web IDL stage 5 (888ed): the runtime's live boundary table under the native
        // mutations and the CharacterData, splitText and normalize steps, through the native
        // Range and NodeIterator that own its records (A27 stage 7, 5bd41); the pre-insertion
        // checks of a document's children. (bench/bridge-cases/ranges-traversal.html has more)
        "live ranges: the boundary table",
        r##"<div id=d><p id=a>abcdef</p><p id=b>gh</p></div><script>
        // (native members bridge.js puts in place, through prelude.js; these cases do not run bridge.js)
        __mrt.brands.nativeNodeMember("Document", "createRange"); __mrt.brands.nativeNodeMember("Document", "createNodeIterator");
        __mrt.brands.nativeNodeMember("Node", "replaceChild");
        const d = document.getElementById("d"), a = document.getElementById("a"), t = a.firstChild;
        const name = n => n.nodeType === 3 ? `"${n.data}"` : n.nodeName;
        const at = h => `${name(h.startContainer)}:${h.startOffset}-${name(h.endContainer)}:${h.endOffset}`;
        const err = f => { try { f(); return "none"; } catch (e) { return e.name; } };
        const range = (sc, so, ec, eo) => { const x = document.createRange(); x.setStart(sc, so); x.setEnd(ec, eo); return x; };
        const r = range(t, 2, d, 2), s = range(d, 1, d, 2);
        d.insertBefore(document.createElement("hr"), a);
        const l1 = `${at(r)} ${at(s)}`;
        d.removeChild(a);
        const l2 = `${at(r)} ${at(s)}`;
        d.insertBefore(a, d.lastChild);
        r.setStart(t, 4); r.setEnd(t, 6);
        t.insertData(1, "XY"); const l3 = at(r);
        t.deleteData(0, 5); const l4 = at(r);
        t.appendData("!"); const l5 = at(r);
        t.data = "abcdef"; const l6 = at(r);
        r.setStart(t, 4); r.setEnd(a, 1);
        const tail = t.splitText(3); const l7 = `${at(r)} ${name(tail)}`;
        a.normalize(); const l8 = `${at(r)} ${a.childNodes.length}`;
        console.log(`${l1} | ${l2} | ${l3} | ${l4} | ${l5} | ${l6} | ${l7} | ${l8}`);
        // (innerHTML is bridge.js's)
        while (d.firstChild) d.removeChild(d.firstChild);
        for (const n of "123") d.appendChild(document.createElement("p")).appendChild(document.createTextNode(n));
        // an iterator over d whose reference is `ref`, after it (nextNode) or before it (then previousNode)
        const iterator = (ref, before) => {
          const x = document.createNodeIterator(d);
          while (x.nextNode() !== ref) {}
          if (before) x.previousNode();
          return x;
        };
        const ref = x => `${name(x.referenceNode)}${+x.pointerBeforeReferenceNode}`;
        let it = iterator(d.childNodes[2], false);
        d.removeChild(d.childNodes[1]);
        const i1 = ref(it);
        it = iterator(d.childNodes[0], true);
        d.removeChild(d.childNodes[0]);
        const i2 = ref(it);
        it = iterator(d.firstChild.firstChild, true);
        d.removeChild(d.firstChild);
        const i3 = ref(it);
        console.log(`${i1} | ${i2} | ${i3}`);
        const doc = document.implementation.createHTMLDocument("t");
        console.log([err(() => doc.appendChild(doc.createElement("x"))), err(() => doc.appendChild(doc.createTextNode("x"))), err(() => doc.body.appendChild(doc.doctype)),
          err(() => doc.insertBefore(doc.createComment("x"), doc.doctype)), err(() => doc.insertBefore(document.implementation.createDocumentType("h", "", ""), null)),
          err(() => doc.replaceChild(doc.createElement("html"), doc.documentElement)), err(() => doc.replaceChild(doc.createElement("x"), doc.doctype)),
          doc.childNodes.length].join());
        </script>"##,
        &[
            "\"abcdef\":2-DIV:3 DIV:2-DIV:3 | DIV:1-DIV:2 DIV:1-DIV:2 | \"aXYbcdef\":6-\"aXYbcdef\":8 | \"def\":1-\"def\":3 | \"def!\":1-\"def!\":3 | \"abcdef\":0-\"abcdef\":0 | \"def\":1-P:2 \"def\" | \"abcdef\":4-P:1 1",
            "P0 | P1 | DIV0",
            "HierarchyRequestError,HierarchyRequestError,HierarchyRequestError,none,HierarchyRequestError,none,HierarchyRequestError,3",
        ],
    ),
    (
        // DOM/Web IDL stage 7 (d0272): the native move (ParentNode.moveBefore, DOM
        // #concept-node-move): its checks, a childList record for each parent, live boundaries
        // moved as by a removal and an insertion, custom element callbacks, and the pre-insertion
        // check order. (bench/bridge-cases/node-tree.html has more)
        "moveBefore: the native move",
        r##"<div id=a><p id=p>xy</p><i></i></div><div id=b><u></u></div><script>
        const a = document.getElementById("a"), b = document.getElementById("b"), p = document.getElementById("p");
        const err = f => { try { f(); return "none"; } catch (e) { return e.name; } };
        const name = n => n.nodeType === 3 ? `"${n.data}"` : n.nodeName;
        // (native members bridge.js puts in place, through prelude.js; these cases do not run bridge.js)
        for (const iface of ["Element", "Document"]) __mrt.brands.nativeNodeMember(iface, "moveBefore");
        __mrt.brands.nativeNodeMember("Document", "createRange");
        const detached = document.createElement("div");
        console.log([err(() => b.moveBefore(detached, null)), err(() => detached.moveBefore(p, null)), err(() => p.moveBefore(a, null)),
          err(() => b.moveBefore(p, a)), err(() => b.moveBefore(document.createDocumentFragment(), null)),
          err(() => document.moveBefore(p.firstChild, null)), err(() => document.moveBefore(p, null)),
          err(() => b.insertBefore(document.implementation.createHTMLDocument(""), detached))].join());
        const mo = new MutationObserver(() => {});
        mo.observe(document.body, { childList: true, subtree: true });
        const r = document.createRange(); r.setStart(p.firstChild, 1); r.setEnd(a, 2);
        b.moveBefore(p, b.firstChild);
        const recs = mo.takeRecords().map(x => `${x.target.id}+${x.addedNodes.length}-${x.removedNodes.length}:${x.previousSibling && x.previousSibling.nodeName}/${x.nextSibling && x.nextSibling.nodeName}`);
        console.log(`${recs.join(" ")} | ${name(r.startContainer)}:${r.startOffset}-${name(r.endContainer)}:${r.endOffset} | ${[...b.childNodes].map(name).join(" ")}`);
        const calls = [];
        customElements.define("m-a", class extends HTMLElement { connectedCallback() { calls.push("c"); } disconnectedCallback() { calls.push("d"); } connectedMoveCallback() { calls.push("m"); } });
        customElements.define("m-b", class extends HTMLElement { connectedCallback() { calls.push("C"); } disconnectedCallback() { calls.push("D"); } });
        const ea = document.createElement("m-a"), eb = document.createElement("m-b");
        a.appendChild(ea); a.appendChild(eb);
        b.moveBefore(ea, null); b.moveBefore(eb, null);
        console.log(calls.join(""));
        </script>"##,
        &[
            "HierarchyRequestError,HierarchyRequestError,HierarchyRequestError,NotFoundError,HierarchyRequestError,HierarchyRequestError,HierarchyRequestError,NotFoundError",
            "a+0-1:null/I b+1-0:null/U | DIV:0-DIV:1 | P U",
            "cCmDC",
        ],
    ),
    (
        "attributes",
        r#"<div id=d class="a b" data-x=1></div><script>
        const d = document.getElementById("d");
        console.log(d.getAttribute("DATA-X"), d.hasAttribute("title"), d.getAttribute("title"), d.className);
        d.setAttribute("title", "t"); d.id = "e"; d.className = "c";
        console.log(d.getAttribute("title"), d.id, document.getElementById("e") === d, document.getElementById("d"));
        d.removeAttribute("data-x");
        console.log(d.hasAttribute("data-x"), d.classList.contains("c"), d.classList.toggle("z"), d.className);
        </script>"#,
        &["1 false null a b", "t e true null", "false true true c z"],
    ),
    (
        "selectors",
        r#"<div class=r><span class=c>a</span><span>b</span></div><div class=r><span class=c>c</span></div><script>
        console.log(document.querySelectorAll(".r > .c").length, document.querySelector("div:nth-child(2) span").textContent);
        const r = document.querySelector(".r");
        console.log(r.querySelectorAll("span").length, r.querySelector(":not(.c)").textContent, document.getElementsByClassName("c").length);
        try { document.querySelector("!!"); } catch (e) { console.log(e instanceof DOMException || e instanceof TypeError ? e.name : "plain " + e); }
        const c = document.querySelector(".c"), lone = document.createElement("p");
        lone.className = "x";
        console.log(c.matches(".r > span"), c.matches("div"), c.closest(".r") === r, c.closest("table"), lone.matches("p.x"), lone.closest("p") === lone);
        try { c.matches("!!"); } catch (e) { console.log(e instanceof DOMException || e instanceof TypeError ? e.name : "plain " + e); }
        </script>"#,
        &["2 c", "2 b 2", "SyntaxError", "true false true null true true", "SyntaxError"],
    ),
    (
        // GAPS B233: names that are not type selectors (YouTube's iframe API scans for 'yt:player')
        "getElementsByTagName by qualified name",
        r#"<div id=d><yt:player id=p></yt:player><svg><clipPath id=c></clipPath><rect/></svg><span></span></div><script>
        const n = s => document.getElementsByTagName(s).length;
        console.log(n("yt:player"), n("YT:PLAYER"), n("svg:rect"), n("1x"), n("a b"), n("[x]"), n(""));
        console.log(n("DIV"), n("Span"), n("clipPath"), n("clippath"), n("CLIPPATH"), n("*") === document.querySelectorAll("*").length);
        const d = document.getElementById("d");
        console.log(d.getElementsByTagName("yt:player")[0].id, d.getElementsByTagName("*").length, d.getElementsByTagName("div").length);
        </script>"#,
        &["1 1 0 0 0 0 0", "1 1 1 0 0 true", "p 5 0"],
    ),
    (
        "style and layout reads",
        r#"<div id=b style="width:100px">x</div><script>
        const b = document.getElementById("b");
        console.log(b.offsetWidth, b.style.width);
        b.style.width = "250px"; b.style.paddingLeft = "5px";
        console.log(b.getAttribute("style"), b.offsetWidth);
        const r = b.getBoundingClientRect();
        console.log(r.width, r.left, r.top);
        </script>"#,
        &["100 100px", "width: 250px; padding-left: 5px; 255", "255 8 8"],
    ),
    (
        // the boxes read from the layout thread as they are asked for (task 9caa0): the same element
        // twice in one DOM generation, an element without a frame, and each after a change
        "layout reads of single elements",
        r#"<div id=a style="width:100px;height:40px">x</div><div id=n style="display:none;height:10px">y</div>
        <div id=s style="width:50px;height:30px"></div><script>
        const a = document.getElementById("a"), n = document.getElementById("n"), s = document.getElementById("s");
        console.log(a.getBoundingClientRect().width, a.getBoundingClientRect().top, a.offsetHeight);
        console.log(n.getBoundingClientRect().width, n.getBoundingClientRect().height, s.getBoundingClientRect().top);
        a.style.height = "60px";
        console.log(a.getBoundingClientRect().height, s.getBoundingClientRect().top);
        n.style.display = "block";
        console.log(n.getBoundingClientRect().top, n.getBoundingClientRect().height, s.getBoundingClientRect().top);
        </script>"#,
        &["100 8 40", "0 0 48", "60 68", "68 10 78"],
    ),
    (
        // a <style> added, given new text, moved and removed after the first layout: the stylist keeps its
        // other sheets and restyles what the change can match (task 9caa0), including a sheet put
        // before the one it overrides, an element matched only by the new sheet's selector, and one
        // its rules no longer match
        "page sheets changed after layout",
        r##"<style>.w { width: 50px }</style><div id=a class=w>a</div><div id=b>b</div><p id=c>c</p><script>
        const w = id => document.getElementById(id).getBoundingClientRect().width;
        console.log(w("a"), w("b") > 100, w("c") > 100);
        const s = document.createElement("style");
        s.textContent = "#b { width: 70px } p { width: 30px }";
        document.head.appendChild(s);
        console.log(w("a"), w("b"), w("c"));
        const first = document.createElement("style");
        first.textContent = ".w { width: 90px } #b { width: 10px }";
        document.head.insertBefore(first, document.head.firstChild);
        console.log(w("a"), w("b"), w("c"));
        s.textContent = "p { width: 40px }";
        console.log(w("a"), w("b"), w("c"));
        // moved: the sheets in a new order, none added or removed (the later rule wins); the first
        // <style> is in the body, after the head's
        const orig = document.body.querySelector("style");
        document.head.insertBefore(orig, first);
        console.log(w("a"), w("b"), w("c"));
        document.body.appendChild(orig);
        console.log(w("a"), w("b"), w("c"));
        document.head.lastChild.remove();
        first.remove();
        console.log(w("a"), w("b") > 100, w("c") > 100);
        </script>"##,
        &["50 true true", "50 70 30", "50 70 30", "50 10 40", "90 10 40", "50 10 40", "50 true true"],
    ),
    (
        // two <style> elements with the same text share one parsed sheet: one of them added, then both
        // removed (task 9caa0: the stylist had the sheet once and was asked to remove it twice)
        "page sheets with the same text",
        r##"<style>#d { width: 60px }</style><div id=d>d</div><script>
        const w = () => document.getElementById("d").getBoundingClientRect().width;
        console.log(w());
        const twin = document.createElement("style");
        twin.textContent = "#d { width: 60px }";
        document.head.appendChild(twin);
        console.log(w());
        twin.remove();
        document.body.querySelector("style").remove();
        console.log(w() > 100);
        </script>"##,
        &["60", "60", "true"],
    ),
    (
        // reads between attribute changes that do not change style or frames keep the last layout
        // (task dcb24: no flush for them), and a change that does still shows: a class a rule
        // matches, an attribute selector, an img's width, then the data attribute last again
        "reads after attribute changes that change nothing",
        r##"<style>.wide { width: 80px } [data-big=y] { width: 120px }</style><div id=d style="width:40px">d</div><img id=i width=10 height=5><script>
        const d = document.getElementById("d"), i = document.getElementById("i");
        const w = () => [d.getBoundingClientRect().width, getComputedStyle(d).width, i.offsetWidth].join(" ");
        console.log(w());
        d.setAttribute("data-x", "1"); console.log(w());
        d.setAttribute("aria-label", "a"); console.log(w());
        d.removeAttribute("style"); d.className = "wide"; d.setAttribute("data-y", "2"); console.log(w());
        d.setAttribute("data-big", "y"); console.log(w());
        i.setAttribute("width", "30"); console.log(w());
        d.setAttribute("data-x", "2"); console.log(w());
        </script>"##,
        &["40 40px 10", "40 40px 10", "40 40px 10", "80 80px 10", "120 120px 10", "120 120px 30", "120 120px 30"],
    ),
    (
        // the same skipped flush, then a computed style read of an element with no style yet (in a
        // display:none subtree) that has an attribute with a name the page never used before: the
        // style query matches its attributes by name (task fa72f, B223: the layout thread did not
        // know the new name and panicked)
        "computed style after an attribute with a new name",
        r##"<div style="display:none"><span id=t></span></div><script>
        const t = document.getElementById("t");
        console.log(document.body.offsetHeight >= 0);
        t.setAttribute("data-fa72f-never-seen-name", "1");
        console.log(getComputedStyle(t).color);
        t.setAttribute("data-fa72f-another-new-name", "2");
        console.log(getComputedStyle(t).display, getComputedStyle(t.parentNode).display);
        </script>"##,
        &["true", "rgb(0, 0, 0)", "inline none"],
    ),
    (
        // restyles that need no layout keep the frames and give them the new style (task 8facd; the
        // hit test is bridge.js elementFromPoint's, not defined here):
        // z-index, pointer-events and visibility as hit testing sees them, also on the text frames
        // inside, a sheet that restyles everything, the root's view-transition-name (a repaint in Gecko), and
        // the boxes unchanged throughout
        "restyles without layout change keep the frames",
        r##"<style>#a,#b{position:absolute;left:0;top:0;width:100px;height:50px} .up{z-index:2} .np{pointer-events:none} .hid{visibility:hidden}</style><div id=a style="z-index:1">a text</div><div id=b>b</div><script>
        try {
        const a = document.getElementById("a"), b = document.getElementById("b");
        const at = () => { const e = __mrtNodesFromPoint(document, 10, 10, false)[0]; return (e ? e.id || e.tagName : "null") + " " + a.getBoundingClientRect().width + " " + b.offsetHeight; };
        console.log(at());
        b.className = "up"; console.log(at());
        b.classList.add("np"); console.log(at());
        a.classList.add("hid"); console.log(at());
        const s = document.createElement("style");
        s.textContent = ":root { --x: 1 } div { color: green }";
        document.head.appendChild(s);
        console.log(at());
        a.classList.remove("hid"); console.log(at());
        a.style.zIndex = "3"; b.classList.remove("np"); console.log(at());
        document.documentElement.style.viewTransitionName = "none"; console.log(at());
        document.documentElement.style.viewTransitionName = ""; console.log(at());
        } catch (e) { console.log("ERR " + e + " " + e.stack); }
        </script>"##,
        &["a 100 50", "b 100 50", "a 100 50", "HTML 100 50", "HTML 100 50", "a 100 50", "a 100 50", "a 100 50", "a 100 50"],
    ),
    (
        // the same through an {ib} split: an inline with a block inside, its parts restyled in place
        "restyles without layout change in an inline with a block inside",
        r##"<style>.hid{pointer-events:none} .c{color:red}</style><span id=s>t<div id=d style="height:20px">block</div>u</span><script>
        const s = document.getElementById("s"), d = document.getElementById("d");
        const at = () => { const r = d.getBoundingClientRect(), e = __mrtNodesFromPoint(document, r.left + 5, r.top + 10, false)[0]; return (e ? e.id || e.tagName : "null") + " " + r.height; };
        console.log(at());
        s.className = "c"; console.log(at());
        s.className = "hid"; console.log(at());
        s.className = ""; console.log(at());
        </script>"##,
        &["d 20", "d 20", "BODY 20", "d 20"],
    ),
    (
        // and through generated content: a ::before's frames and its text restyled in place
        "restyles without layout change of a ::before",
        r##"<style>#g::before{content:"before text"} .hid{pointer-events:none} .c::before{color:red}</style><div id=g></div><script>
        const g = document.getElementById("g");
        const at = () => { const r = g.getBoundingClientRect(), e = __mrtNodesFromPoint(document, r.left + 5, r.top + 5, false)[0]; return (e ? e.id || e.tagName : "null") + " " + (r.height > 0); };
        console.log(at());
        g.className = "c"; console.log(at());
        g.className = "c hid"; console.log(at());
        g.className = ""; console.log(at());
        </script>"##,
        &["g true", "g true", "BODY true", "g true"],
    ),
    (
        // and on a frame that stands in for a class not ported (a form control made inline-block)
        "restyles without layout change of a form control",
        r##"<style>.hid{pointer-events:none}</style><input id=m><script>
        const m = document.getElementById("m");
        const at = () => { const r = m.getBoundingClientRect(), e = __mrtNodesFromPoint(document, r.left + 3, r.top + 3, false)[0]; return (e ? e.id || e.tagName : "null") + " " + (r.width > 0); };
        console.log(at());
        m.className = "hid"; console.log(at());
        m.className = ""; console.log(at());
        </script>"##,
        &["m true", "BODY true", "m true"],
    ),
    (
        // class and id selectors compared with the attribute's text (task 9caa0): exact in a
        // standards-mode document, ASCII case-insensitive in a quirks-mode one (a DOMParser document
        // without a doctype), through querySelectorAll, querySelector, matches and closest
        "class and id selectors by case",
        r##"<div id=Box class="a  Foo b"><span class=foo id=s>x</span></div><script>
        const n = l => Array.from(l, e => e.id).join("/");
        console.log(n(document.querySelectorAll(".Foo")), n(document.querySelectorAll(".foo")), n(document.querySelectorAll(".FOO")));
        console.log(n(document.querySelectorAll("#Box")), n(document.querySelectorAll("#box")), document.querySelector("div.b > .foo").id);
        const s = document.getElementById("s");
        console.log(s.matches(".foo"), s.matches(".Foo"), s.closest(".Foo").id, s.closest("#box"));
        const q = new DOMParser().parseFromString('<div id=Box class="a Foo"><span class=foo id=s></span></div>', "text/html");
        console.log(q.compatMode, n(q.querySelectorAll(".FOO")), n(q.querySelectorAll("#box")), q.querySelector("#S").id);
        const qs = q.querySelector("span");
        console.log(qs.matches(".FOO"), qs.closest("#BOX").id);
        </script>"##,
        &["Box s ", "Box  s", "true false Box null", "BackCompat Box/s Box s", "true Box"],
    ),
    (
        // the root element's primary frame (nsCSSFrameConstructor::ConstructDocElementFrame); release
        // Firefox prints the same line
        "the root element's box",
        r#"<div style="height:300px">x</div><script>
        const h = document.documentElement, r = h.getBoundingClientRect();
        console.log(h.offsetHeight, h.offsetTop, r.top, r.height, document.body.offsetHeight, document.compatMode);
        </script>"#,
        &["316 0 0 316 300 CSS1Compat"],
    ),
    (
        // translated nsDOMMutationObserver; release Firefox prints the same lines
        "mutation observers: records",
        r##"<div id=d><p id=p>x</p><i id=i></i></div><div id=e></div><script>
const d = document.getElementById("d"), p = document.getElementById("p"), i = document.getElementById("i"), e = document.getElementById("e");
const name = n => n ? (n.id || n.nodeName) : "null";
const fmt = r => [r.type, name(r.target), "+" + Array.from(r.addedNodes).map(name).join("/"), "-" + Array.from(r.removedNodes).map(name).join("/"), name(r.previousSibling), name(r.nextSibling), r.attributeName, r.attributeNamespace, JSON.stringify(r.oldValue)].join(",");
const log = recs => recs.map(fmt).join(" | ");
const mo = new MutationObserver(recs => console.log("d: " + log(recs)));
mo.observe(d, { childList: true, attributes: true, attributeOldValue: true, attributeFilter: ["title", "class"], characterData: true, characterDataOldValue: true, subtree: true });
const me = new MutationObserver(recs => console.log("e: " + log(recs)));
me.observe(e, { childList: true });
d.setAttribute("title", "t1"); d.setAttribute("title", "t2"); d.setAttribute("data-x", "1"); d.removeAttribute("missing"); d.removeAttribute("title");
p.firstChild.data = "y"; p.firstChild.textContent = "z";
const s = document.createElement("span"); s.id = "s"; d.insertBefore(s, i);
e.appendChild(p);
const f = document.createDocumentFragment(); const a = document.createElement("a"); a.id = "a"; const b = document.createElement("b"); b.id = "b";
f.appendChild(a); f.appendChild(b);
const mf = new MutationObserver(recs => console.log("f: " + log(recs)));
mf.observe(f, { childList: true });
d.appendChild(f);
d.textContent = "plain";
e.textContent = "";
d.insertBefore(document.createTextNode("t"), d.firstChild);
console.log("sync " + log(mo.takeRecords()));
</script>"##,
        &["sync attributes,d,+,-,null,null,title,,null | attributes,d,+,-,null,null,title,,\"t1\" | attributes,d,+,-,null,null,title,,\"t2\" | characterData,#text,+,-,null,null,,,\"x\" | characterData,#text,+,-,null,null,,,\"y\" | childList,d,+s,-,p,i,,,null | childList,d,+,-p,null,s,,,null | childList,d,+a/b,-,i,null,,,null | childList,d,+#text,-s/i/a/b,null,null,,,null | childList,d,+#text,-,null,#text,,,null", "e: childList,e,+p,-,null,null,,,null | childList,e,+,-p,null,null,,,null", "f: childList,#document-fragment,+,-a/b,null,null,,,null"],
    ),
    (
        // translated nsDOMMutationObserver; release Firefox prints the same lines
        "mutation observers: transient receivers and errors",
        r##"<div id=d><section id=s><b id=b>x</b></section></div><script>
const d = document.getElementById("d"), s = document.getElementById("s"), b = document.getElementById("b");
const name = n => n ? (n.id || n.nodeName) : "null";
const fmt = r => [r.type, name(r.target), "+" + Array.from(r.addedNodes).map(name).join("/"), "-" + Array.from(r.removedNodes).map(name).join("/"), r.attributeName].join(",");
const mo = new MutationObserver(recs => {
  console.log("cb " + recs.map(fmt).join(" | "));
  if (!window.done) { window.done = 1; b.setAttribute("title", "after"); s.appendChild(document.createElement("u")); Promise.resolve().then(() => console.log("after-delivery microtask")); }
});
mo.observe(d, { childList: true, subtree: true, attributes: true });
d.removeChild(s);
b.setAttribute("title", "removed");
s.appendChild(document.createElement("em"));
const mo2 = new MutationObserver(recs => console.log("cb2 " + recs.map(fmt).join(" | ")));
mo2.observe(b, { attributes: true });
b.setAttribute("class", "c");
mo2.disconnect();
b.setAttribute("lang", "en");
const sr = document.createElement("div"); d.appendChild(sr); const root = sr.attachShadow({ mode: "open" }); root.appendChild(document.createElement("q"));
try { mo.observe(d, {}); } catch (e) { console.log(e.name + ": " + e.message); }
try { mo.observe(d, { attributeOldValue: true, attributes: false }); } catch (e) { console.log(e.name + ": " + e.message); }
try { mo.observe(null, { childList: true }); } catch (e) { console.log(e.name + ": " + e.message); }
try { MutationObserver(() => {}); } catch (e) { console.log(e.name + ": " + e.message); }
try { new MutationObserver(1); } catch (e) { console.log(e.name + ": " + e.message); }
</script>"##,
        &["TypeError: MutationObserver.observe: One of 'childList', 'attributes', 'characterData' must not be false.", "TypeError: MutationObserver.observe: One of 'childList', 'attributes', 'characterData' must not be false.", "TypeError: MutationObserver.observe: Argument 1 is not an object.", "TypeError: MutationObserver constructor: 'new' is required", "TypeError: MutationObserver constructor: Argument 1 is not an object.", "cb childList,d,+,-s, | attributes,b,+,-,title | childList,s,+EM,-, | attributes,b,+,-,class | attributes,b,+,-,lang | childList,d,+DIV,-,", "after-delivery microtask"],
    ),
    (
        // translated nsDOMMutationObserver; release Firefox prints the same lines
        "mutation observers: delivery order",
        r##"<div id=d></div><script>
const d = document.getElementById("d");
const order = [];
const m1 = new MutationObserver(() => { order.push("m1"); });
const m2 = new MutationObserver(() => { order.push("m2"); });
const m3 = new MutationObserver(() => { order.push("m3"); });
m3.observe(d, { attributes: true }); m2.observe(d, { attributes: true }); m1.observe(d, { attributes: true });
Promise.resolve().then(() => order.push("p1"));
d.setAttribute("x", "1");
Promise.resolve().then(() => order.push("p2"));
// Polymer's microtask queue: a text node whose data changes
const t = document.createTextNode(""); let n = 0;
new MutationObserver(() => { order.push("text" + n); }).observe(t, { characterData: true });
t.textContent = String(++n);
setTimeout(() => {
  console.log(order.join(" "));
  const r = new MutationObserver(() => {}); console.log(Object.prototype.toString.call(r), typeof MutationRecord, r instanceof MutationObserver);
  r.observe(d, { attributes: true }); d.setAttribute("y", "2"); const recs = r.takeRecords();
  console.log(recs.length, recs[0] instanceof MutationRecord, recs[0].addedNodes === recs[0].addedNodes, recs[0].addedNodes.length, Object.keys(recs[0]).length, "type" in recs[0]);
}, 0);
</script>"##,
        &["p1 m1 m2 m3 text1 p2", "[object MutationObserver] function true", "1 true true 0 0 true"],
    ),
    (
        // translated nsDOMMutationObserver; release Firefox prints the same lines (with innerHTML and replaceChildren, whose
        // batches the mini runtime's bridge.js calls as natives)
        "mutation observers: innerHTML and replaceChildren batches, slotchange",
        r##"<div id=d><p id=p></p><q id=q></q></div><div id=h></div><script>
const d = document.getElementById("d"), h = document.getElementById("h");
const name = n => n ? (n.id || n.nodeName) : "null";
const fmt = r => [r.type, name(r.target), "+" + Array.from(r.addedNodes).map(name).join("/"), "-" + Array.from(r.removedNodes).map(name).join("/"), name(r.previousSibling), name(r.nextSibling)].join(",");
const log = [];
const mo = new MutationObserver(recs => log.push("mo " + recs.map(fmt).join(" | ")));
mo.observe(d, { childList: true });
// (innerHTML's native setter, which bridge.js puts in place; these cases do not run bridge.js)
__mrt.brands.nativeNodeMember("Element", "innerHTML");
d.innerHTML = '<a id="a"></a><b id="b"></b>';
const x = document.createElement("x"); x.id = "x"; const y = document.createElement("y"); y.id = "y";
{ const f = document.createDocumentFragment(); f.appendChild(x); f.appendChild(y); __mrtReplaceChildren(d, f); }
__mrtReplaceChildren(d, x);
__mrtReplaceChildren(d, null);
const root = h.attachShadow({ mode: "open" }); root.appendChild(document.createElement("slot"));
root.firstChild.addEventListener("slotchange", () => log.push("slotchange"));
const mh = new MutationObserver(() => log.push("mh"));
mh.observe(h, { childList: true });
h.appendChild(document.createElement("span"));
setTimeout(() => console.log(log.join(" ; ")), 0);
</script>"##,
        &["mo childList,d,+a/b,-p/q,null,null | childList,d,+x/y,-a/b,null,null | childList,d,+x,-x/y,null,null | childList,d,+,-x,null,null ; mh ; slotchange"],
    ),
    (
        // nsDOMTokenList over the class attribute, never className (a Polymer element can shadow
        // className with an accessor that reads undefined); release Firefox prints the same lines
        "classList",
        r#"<div id=a class="x  y x"></div><div id=b></div><script>
        const a = document.getElementById("a"), b = document.getElementById("b");
        console.log(a.classList.length, a.classList.value, a.classList[1], a.classList.item(5), a.classList === a.classList, a.classList instanceof DOMTokenList);
        b.classList.remove("q"); console.log(b.hasAttribute("class"));
        console.log(b.classList.toggle("t"), b.getAttribute("class"), b.classList.toggle("t"), JSON.stringify(b.getAttribute("class")));
        a.classList.add("z", "x"); console.log(a.getAttribute("class"));
        console.log(a.classList.replace("y", "z"), a.getAttribute("class"), a.classList.replace("nope", "w"));
        try { a.classList.add("a b"); } catch (e) { console.log(e.name); }
        try { a.classList.add(""); } catch (e) { console.log(e.name); }
        Object.defineProperty(b, "className", { get() { return undefined; } });
        b.setAttribute("class", "p q"); console.log(b.classList.length, b.classList.contains("q"), [...b.classList].join(","));
        </script>"#,
        &[
            "2 x  y x y null true true",
            "false",
            "true t false \"\"",
            "x y z",
            "true x z false",
            "InvalidCharacterError",
            "SyntaxError",
            "2 true p,q",
        ],
    ),
    (
        "attribute names: case and the parser's prefixes",
        r##"<div id=d DATA-X=1></div><svg id=s xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 24 24"><use xlink:href="#p" xml:lang="en"/></svg><script>
        const d = document.getElementById("d"), s = document.getElementById("s"), u = s.firstElementChild;
        console.log(JSON.stringify(s.getAttributeNames()), JSON.stringify(u.getAttributeNames()));
        console.log(s.getAttribute("viewBox"), s.getAttribute("viewbox"), s.getAttribute("xmlns"), s.getAttribute("xmlns:xlink"));
        console.log(u.getAttribute("xlink:href"), u.getAttribute("href"), u.hasAttribute("xml:lang"), u.getAttribute("XLINK:HREF"));
        s.setAttribute("viewBox", "0 0 10 10"); s.setAttribute("xlink:href", "#q");
        console.log(JSON.stringify(s.getAttributeNames()), s.getAttribute("viewBox"), s.getAttribute("xlink:href"));
        u.setAttribute("xlink:href", "#r"); console.log(u.getAttribute("xlink:href"), JSON.stringify(u.getAttributeNames()));
        s.removeAttribute("xmlns:xlink"); s.removeAttribute("VIEWBOX"); console.log(JSON.stringify(s.getAttributeNames()));
        d.setAttribute("Foo", "1"); console.log(JSON.stringify(d.getAttributeNames()), d.getAttribute("FOO"), d.getAttribute("data-x"), d.hasAttribute("DATA-X"));
        </script>"##,
        &[
            "[\"id\",\"xmlns\",\"xmlns:xlink\",\"viewBox\"] [\"xlink:href\",\"xml:lang\"]",
            "0 0 24 24 null http://www.w3.org/2000/svg http://www.w3.org/1999/xlink",
            "#p null true null",
            "[\"id\",\"xmlns\",\"xmlns:xlink\",\"viewBox\",\"xlink:href\"] 0 0 10 10 #q",
            "#r [\"xlink:href\",\"xml:lang\"]",
            "[\"id\",\"xmlns\",\"viewBox\",\"xlink:href\"]",
            "[\"id\",\"data-x\",\"foo\"] 1 1 true",
        ],
    ),
    (
        "createElementNS",
        r##"<div id=d></div><script>
        const d = document.getElementById("d");
        const SVG = "http://www.w3.org/2000/svg", XHTML = "http://www.w3.org/1999/xhtml";
        const c = document.createElementNS(SVG, "clipPath"), m = document.createElementNS("http://www.w3.org/1998/Math/MathML", "mi");
        console.log(c.tagName, c.localName, c.namespaceURI, m.tagName, m.namespaceURI);
        const h = document.createElementNS(XHTML, "DIV"), n = document.createElementNS(null, "Foo");
        console.log(h.tagName, h.localName, h.namespaceURI, h instanceof HTMLElement, n.tagName, n.namespaceURI);
        const s = document.createElementNS(SVG, "svg"); s.appendChild(c); c.appendChild(document.createElementNS(SVG, "rect")); d.appendChild(s);
        console.log([...d.querySelectorAll("*")].map(e => e.tagName).join(","), d.querySelectorAll("clipPath").length, d.getElementsByTagName("rect").length);
        for (const [ns, q] of [[SVG, ""], [SVG, "1a"], [SVG, "a b"], [null, "x:y"], [SVG, "xmlns"], [SVG, "xml:a"], ["http://www.w3.org/2000/xmlns/", "x"], [SVG, ":a"], [SVG, "a:"]]) {
          try { document.createElementNS(ns, q); console.log("ok", q); } catch (e) { console.log(e.name, JSON.stringify(q)); }
        }
        </script>"##,
        &[
            "clipPath clipPath http://www.w3.org/2000/svg mi http://www.w3.org/1998/Math/MathML",
            "DIV DIV http://www.w3.org/1999/xhtml true Foo null",
            "svg,clipPath,rect 1 1",
            "InvalidCharacterError \"\"",
            "InvalidCharacterError \"1a\"",
            "InvalidCharacterError \"a b\"",
            "NamespaceError \"x:y\"",
            "NamespaceError \"xmlns\"",
            "NamespaceError \"xml:a\"",
            "NamespaceError \"x\"",
            "InvalidCharacterError \":a\"",
            "InvalidCharacterError \"a:\"",
        ],
    ),
    (
        "events",
        r#"<div id=o><p id=i>x</p></div><script>
        const o = document.getElementById("o"), i = document.getElementById("i"), log = [];
        o.addEventListener("ping", e => log.push("o-capture-" + e.eventPhase), true);
        o.addEventListener("ping", e => log.push("o-bubble-" + e.eventPhase));
        i.addEventListener("ping", e => { log.push("i-" + e.eventPhase + "-" + (e.target === i)); });
        window.addEventListener("ping", () => log.push("window"));
        i.dispatchEvent(new Event("ping", { bubbles: true }));
        i.dispatchEvent(new Event("ping"));
        console.log(log.join(" "));
        const once = []; o.addEventListener("x", () => once.push(1), { once: true });
        o.dispatchEvent(new CustomEvent("x", { detail: 1 })); o.dispatchEvent(new CustomEvent("x"));
        console.log(once.length);
        </script>"#,
        &["o-capture-1 i-2-true o-bubble-3 window o-capture-1 i-2-true", "1"],
    ),
    (
        "event handler properties",
        r#"<div id=o><p id=i>x</p></div><script>
        const o = document.getElementById("o"), i = document.getElementById("i"), log = [];
        i.onping = e => log.push("i-prop-" + e.eventPhase);
        i.addEventListener("ping", () => log.push("i-listener"));
        o.onping = e => log.push("o-prop-" + e.eventPhase);
        o.addEventListener("ping", () => log.push("o-capture"), true);
        i.dispatchEvent(new Event("ping", { bubbles: true }));
        o.onping = null;
        i.dispatchEvent(new Event("ping", { bubbles: true }));
        console.log(log.join(" "));
        i.oncancel = () => false;
        console.log(i.dispatchEvent(new Event("cancel", { cancelable: true })));
        window.onload = () => console.log("window.onload");
        </script>"#,
        &["o-capture i-listener i-prop-2 o-prop-3 o-capture i-listener i-prop-2", "false", "window.onload"],
    ),
    (
        "timers, microtasks and load events",
        r#"<script>
        const log = [];
        setTimeout(() => log.push("t20"), 20);
        setTimeout(() => log.push("t10"), 10);
        const iv = setInterval(() => { log.push("iv"); if (log.filter(x => x == "iv").length == 3) clearInterval(iv); }, 7);
        Promise.resolve().then(() => log.push("micro"));
        document.addEventListener("DOMContentLoaded", () => log.push("dcl"));
        window.addEventListener("load", () => log.push("load"));
        setTimeout(() => console.log(log.join(" ")), 100);
        </script>"#,
        &["micro dcl load iv t10 iv t20 iv"],
    ),
    (
        "element interfaces",
        // each tag's interface as Gecko's tag list gives it
        r#"<script>
        const proto = t => Object.getPrototypeOf(document.createElement(t));
        console.log(proto("div") === HTMLDivElement.prototype, proto("h3") === HTMLHeadingElement.prototype, proto("td") === HTMLTableCellElement.prototype);
        console.log(Object.getPrototypeOf(HTMLVideoElement.prototype) === HTMLMediaElement.prototype, Object.getPrototypeOf(HTMLDivElement.prototype) === HTMLElement.prototype);
        console.log(proto("section") === HTMLElement.prototype, proto("x-y") === HTMLElement.prototype, proto("blink") === HTMLUnknownElement.prototype);
        console.log(document.body instanceof HTMLBodyElement, document.body instanceof HTMLDivElement);
        try { new HTMLDivElement(); } catch (e) { console.log(e instanceof DOMException || e instanceof TypeError ? e.name : "plain " + e); }
        </script>"#,
        &["true true true", "true true", "true true true", "true false", "TypeError"],
    ),
    (
        "a second document and template contents",
        // release Firefox 157's lines (bench/firefox_case.py; until session 42 the first line said
        // the other document's node was not connected)
        r#"<script>
        const d = document.implementation.createHTMLDocument("inert");
        const p = d.createElement("p"); d.body.appendChild(p);
        console.log(d.nodeType, d.title === undefined ? d.head.firstChild.textContent : d.title, d.body.parentNode === d.documentElement, p.ownerDocument === d, p.isConnected);
        console.log(document.body !== d.body, document.implementation.createHTMLDocument().head.childNodes.length);
        const t = document.createElement("template");
        t.content.appendChild(document.createElement("b"));
        const c = t.cloneNode(true);
        console.log(t.childNodes.length, t.content.childNodes.length, c.content.firstChild.tagName, c.content !== t.content);
        </script>"#,
        &["9 inert true true true", "true 0", "0 1 B true"],
    ),
    (
        "custom elements",
        // Gecko's order: an upgrade runs the constructor, then the attributeChangedCallback and
        // connectedCallback it enqueued; createElement and `new` construct at once; a clone is upgraded
        r#"<x-a id=a title=t1></x-a><script>
        const log = [];
        class XA extends HTMLElement {
          static get observedAttributes() { return ["title"]; }
          constructor() { super(); log.push("ctor-" + this.isConnected + "-" + (this instanceof XA)); this.field = 1; }
          connectedCallback() { log.push("conn-" + this.id); }
          disconnectedCallback() { log.push("disc-" + this.id); }
          attributeChangedCallback(n, o, v) { log.push("attr-" + n + "-" + o + "-" + v); }
        }
        const a = document.getElementById("a");
        console.log(a instanceof XA, document.querySelectorAll("x-a:not(:defined)").length, document.querySelectorAll("body:defined").length);
        customElements.define("x-a", XA);
        console.log(log.splice(0).join(" "));
        console.log(a instanceof XA, a.field, document.querySelectorAll("x-a:not(:defined)").length, customElements.get("x-a") === XA, customElements.getName(XA));
        a.setAttribute("title", "t2"); a.setAttribute("lang", "x"); a.removeAttribute("title");
        console.log(log.splice(0).join(" "));
        const b = document.createElement("x-a"); b.id = "b";
        document.body.appendChild(b); b.remove();
        const c = new XA(), d = a.cloneNode();
        console.log(log.splice(0).join(" "), d instanceof XA, d.field, c.parentNode);
        customElements.whenDefined("x-b").then(k => console.log("defined", k === XB));
        class XB extends HTMLElement {}
        const errs = [];
        for (const f of [() => customElements.define("nodash", XB), () => customElements.define("x-a", XB), () => customElements.define("x-c", XA), () => new HTMLElement(), () => new XB()]) {
          try { f(); errs.push("none"); } catch (e) { errs.push(e instanceof DOMException || e instanceof TypeError ? e.name : "plain " + e); }
        }
        console.log(errs.join(" "));
        customElements.define("x-b", XB);
        </script>"#,
        &[
            "false 1 1",
            "ctor-true-true attr-title-null-t1 conn-a",
            "true 1 0 true x-a",
            "attr-title-t1-t2 attr-title-t2-null",
            "ctor-false-true conn-b disc-b ctor-false-true ctor-false-true true 1 null",
            "SyntaxError NotSupportedError NotSupportedError TypeError TypeError",
            "defined true",
        ],
    ),
    (
        "shadow DOM",
        // declarative and attached shadow roots, named slots, the composed event path with
        // retargeting and closed trees, slotchange, custom elements in a shadow tree; the lines are
        // release Firefox 157's for the same page (bench/firefox_case.py)
        r#"<div id=h><template shadowrootmode=open shadowrootclonable><slot name=a></slot><slot id=d><i>fallback</i></slot><p id=in>x</p></template><span slot=a>A</span>t</div>
<div id=c><template shadowrootmode=closed><b>c</b></template></div>
<p id=p><template shadowrootmode=bogus><b>t</b></template></p>
<script>
const h = document.getElementById("h"), c = document.getElementById("c"), r = h.shadowRoot;
const inP = r.getElementById("in");
console.log(r instanceof ShadowRoot, r instanceof DocumentFragment, r.mode, r.host === h, r.nodeType, r.nodeName, c.shadowRoot, h.children.length, r.childNodes.length, r.clonable, r.serializable, r.delegatesFocus, r.slotAssignment);
console.log(document.getElementById("in"), inP.textContent, r.querySelectorAll("slot").length, inP.getRootNode() === r, inP.getRootNode({composed: true}) === document, inP.isConnected, r.parentNode, inP.parentNode === r, inP.parentElement, document.getElementById("p").firstElementChild.tagName);
const span = h.firstElementChild, d = r.getElementById("d");
console.log(span.assignedSlot === r.querySelector("slot[name=a]"), h.lastChild.assignedSlot === d, d.assignedNodes().length, d.assignedNodes().map(n => n.nodeName).join(), r.querySelector("slot").assignedElements().length, document.createElement("slot").assignedNodes({flatten: true}).length);
const errName = e => (e instanceof DOMException || e instanceof TypeError ? e.name : "plain " + e);
const errs = [];
for (const f of [() => c.attachShadow({mode: "open"}), () => document.createElement("a").attachShadow({mode: "open"}), () => document.createElement("div").attachShadow({}), () => document.createElement("div").attachShadow({mode: "x"}), () => r.cloneNode()]) {
  try { f(); errs.push("none"); } catch (e) { errs.push(errName(e)); }
}
console.log(errs.join(" "));
const copy = h.cloneNode(false);
console.log(copy.shadowRoot && copy.shadowRoot.childNodes.length, copy.childNodes.length, c.cloneNode(true).shadowRoot);

// events across the boundary
const host2 = document.createElement("div");
document.body.appendChild(host2);
const sr = host2.attachShadow({mode: "open"});
const inner = document.createElement("div"), slot = document.createElement("slot");
inner.appendChild(slot);
sr.appendChild(inner);
slot.addEventListener("slotchange", e => console.log("slotchange", e.target === slot, e.composed, slot.assignedNodes().length));
const light = document.createElement("i");
host2.appendChild(light);
host2.appendChild(document.createElement("b"));
const names = new Map([[document, "doc"], [host2, "host"], [sr, "sr"], [inner, "inner"], [slot, "slot"], [light, "light"], [null, "null"]]);
const log = [];
for (const t of [document, host2, sr, inner, slot, light]) t.addEventListener("x", e => log.push(names.get(t) + ":" + names.get(e.target)));
inner.dispatchEvent(new Event("x", {bubbles: true}));
log.push("|");
inner.dispatchEvent(new Event("x", {bubbles: true, composed: true}));
log.push("|");
light.dispatchEvent(new Event("x", {bubbles: true}));
console.log(log.join(" "));
const ev = new Event("x", {bubbles: true, composed: true});
inner.dispatchEvent(ev);
const ev2 = new Event("x", {bubbles: true});
inner.dispatchEvent(ev2);
console.log(names.get(ev.target), names.get(ev2.target), ev.composedPath().length);
const paths = [];
inner.addEventListener("y", e => paths.push(e.composedPath().map(n => names.get(n) || n.nodeName || "window").join(",")));
host2.addEventListener("y", e => paths.push(e.composedPath().map(n => names.get(n) || n.nodeName || "window").join(",")));
inner.dispatchEvent(new Event("y", {bubbles: true, composed: true}));
console.log(paths.join(" / "));

// a closed tree is hidden from outside
const host3 = document.createElement("span");
document.body.appendChild(host3);
const closed = host3.attachShadow({mode: "closed"});
const deep = document.createElement("u");
closed.appendChild(deep);
const seen = [];
host3.addEventListener("z", e => seen.push(e.composedPath().length + " " + (e.target === host3)));
deep.addEventListener("z", e => seen.push(e.composedPath().length + " " + (e.target === deep)));
deep.dispatchEvent(new Event("z", {bubbles: true, composed: true}));
console.log(seen.join(" / "), host3.shadowRoot, closed.host === host3);

// custom elements inside a shadow tree
class XS extends HTMLElement { connectedCallback() { console.log("connected", this.getRootNode() === sr); } }
customElements.define("x-s", XS);
sr.appendChild(document.createElement("x-s"));
// taking over a declarative root empties it
console.log(h.attachShadow({mode: "open"}) === r, r.childNodes.length, span.assignedSlot, span.hasAttributes(), document.createElement("i").hasAttributes());
</script>"#,
        &[
            "true true open true 11 #document-fragment null 1 3 true false false named",
            "null x 2 true true true null true null TEMPLATE",
            "true true 1 #text 1 0",
            "NotSupportedError NotSupportedError TypeError TypeError NotSupportedError",
            "3 0 null",
            "inner:inner sr:inner | inner:inner sr:inner host:host doc:host | light:light slot:light inner:light sr:light host:light doc:light",
            "host null 0",
            "inner,sr,host,BODY,HTML,doc,window / inner,sr,host,BODY,HTML,doc,window",
            "7 true / 5 true null true",
            "connected true",
            "true 0 null true false",
            "slotchange true false 2",
        ],
    ),
    (
        "manual slot assignment",
        // task d5d70 (B25): slot.assign() order and moves, nodes outside the host, argument types,
        // a slot taken out and put back, layout without the fallback, the slots signalled (tree
        // order, none for the same list), a renamed slot; the lines are Firefox 160's for the same
        // page (bench/firefox_case.py)
        r#"<div id=h><b id=c1>1</b><i id=c2>2</i>t</div><div id=g><span slot=a>A</span></div><p id=out>o</p>
<script>
const h = document.getElementById("h"), c1 = document.getElementById("c1"), c2 = document.getElementById("c2"), t = h.lastChild, out = document.getElementById("out");
const r = h.attachShadow({mode: "open", slotAssignment: "manual"});
const [s1, s2, s3] = ["s1", "s2", "s3"].map(id => { const s = document.createElement("slot"); s.setAttribute("id", id); return s; });
s1.appendChild(document.createElement("u")).textContent = "fallback";
r.appendChild(s1); r.appendChild(document.createElement("div")).appendChild(s2); r.appendChild(s3);
const ids = list => list.map(n => n.id || n.nodeName).join(",") || "-";
const log = [];
for (const s of [s1, s2, s3]) s.addEventListener("slotchange", () => log.push(s.id));
const before = h.offsetHeight;
console.log(r.slotAssignment, c1.assignedSlot, ids(s1.assignedNodes()), ids(s1.assignedNodes({flatten: true})));
s1.assign(t, c2, c1, c2);
console.log(ids(s1.assignedNodes()), c1.assignedSlot === s1, ids(s1.assignedElements()), log.length);
s2.assign(c2, out);
console.log(ids(s1.assignedNodes()), ids(s2.assignedNodes()), out.assignedSlot);
h.appendChild(out);
console.log(ids(s2.assignedNodes()), out.assignedSlot === s2);
s3.assign(c1, c2);
const errs = [];
for (const v of [document.createComment("x"), document.createDocumentFragment(), {nodeType: 1}, [c1], null]) {
  try { s1.assign(v); errs.push("none"); } catch (e) { errs.push(e.name); }
}
console.log(errs.join(" "), ids(s1.assignedNodes()));
r.removeChild(s1);
console.log(c1.assignedSlot === s3, t.assignedSlot, ids(s1.assignedNodes()));
r.insertBefore(s1, r.firstChild);
console.log(t.assignedSlot === s1, ids(s1.assignedNodes()));
s1.assign();
console.log(t.assignedSlot, h.offsetHeight === before);
Promise.resolve().then(() => {
  console.log("signals", log.join(","));
  log.length = 0;
  s3.assign(c2, c1);
  s3.assign(c2, c1, c2);
  s3.setAttribute("name", "z");
  const g = document.getElementById("g"), gr = g.attachShadow({mode: "open"});
  const ga = gr.appendChild(document.createElement("slot"));
  ga.setAttribute("name", "a");
  ga.addEventListener("slotchange", () => log.push("ga"));
  setTimeout(() => {
    log.length = 0;
    ga.setAttribute("name", "a");
    s2.setAttribute("name", "q");
    Promise.resolve().then(() => console.log("renames", log.join(",")));
  }, 0);
  Promise.resolve().then(() => console.log("reassign", log.join(",")));
});
</script>"#,
        &[
            "manual null - U",
            "#text,c2,c1 true c2,c1 0",
            "#text,c1 c2 null",
            "c2,out true",
            "TypeError TypeError TypeError TypeError TypeError #text",
            "true null -",
            "true #text",
            "null false",
            "signals s1,s2,s3",
            "reassign s3,ga",
            "renames s2",
        ],
    ),
    (
        "shadow roots: cloning, composedPath, declarative opt-in",
        // task 32e85 (DOM/Web IDL stage 8): a shadow root cannot be cloned or imported; composedPath()
        // and the retargeted target keep the path as it was built when a listener moves the target out
        // of its closed tree; document.write keeps its document's "allow declarative shadow roots"
        // (false for createHTMLDocument and DOMParser documents, copied by cloneNode). The lines
        // are Firefox 160's for the same page (bench/firefox_case.py). (The parser's check of a custom
        // element's disabledFeatures needs the page parsed at its scripts' pace, which this harness
        // does not do: WPT shadow-dom/declarative/declarative-with-disabled-shadow.html covers it.)
        r#"<div id=pe><template shadowrootmode=closed><i></i></template></div>
<div id=t1><div id=host></div></div>
<script>
console.log(document.getElementById("pe").firstElementChild);
const host = document.getElementById("host");
const r = host.attachShadow({mode: "closed"});
const errs = [];
for (const f of [() => r.cloneNode(), () => r.cloneNode(true), () => document.importNode(r), () => document.implementation.createHTMLDocument("").importNode(r, true)]) {
  try { f(); errs.push("none"); } catch (e) { errs.push(e.name); }
}
console.log(errs.join(" "));
const name = n => n.id || n.nodeName || (n === window ? "window" : "?");
const inner = r.appendChild(document.createElement("div")); inner.id = "inner";
const target = inner.appendChild(document.createElement("p")); target.id = "tg";
const seen = [];
inner.addEventListener("x", e => seen.push("inner:" + e.composedPath().map(name).join(",")));
host.addEventListener("x", e => {
  const before = e.composedPath().map(name).join(",");
  host.parentNode.appendChild(target);
  const after = e.composedPath().map(name).join(",");
  seen.push("host:" + before, before === after, name(e.target));
});
document.getElementById("t1").addEventListener("x", e => seen.push("t1:" + name(e.target) + ":" + e.composedPath().length));
target.dispatchEvent(new Event("x", {bubbles: true, composed: true}));
console.log(seen.join(" "));
const fresh = document.implementation.createHTMLDocument("");
fresh.write("<div id=w><template shadowrootmode=open>x</template></div>");
fresh.close();
const clone = document.cloneNode(false);
clone.write("<div id=w><template shadowrootmode=open>x</template></div>");
clone.close();
const parsed = new DOMParser().parseFromString("<p>", "text/html").cloneNode(true);
parsed.write("<div id=w><template shadowrootmode=open>x</template></div>");
parsed.close();
console.log(!!fresh.getElementById("w").shadowRoot, !!clone.getElementById("w").shadowRoot, !!parsed.getElementById("w").shadowRoot);
</script>"#,
        &[
            "null",
            "NotSupportedError NotSupportedError NotSupportedError NotSupportedError",
            "inner:tg,inner,#document-fragment,host,t1,BODY,HTML,#document,window host:host,t1,BODY,HTML,#document,window true host t1:host:6",
            "false true false",
        ],
    ),
    (
        "module scripts",
        // static imports (one module evaluated once per URL), a JSON module, a namespace, module
        // scope and strictness, import.meta, top-level await, deferred order after the classic
        // scripts, dynamic import() and its failures (bare specifier, syntax error, MIME type, a
        // fetch that fails, a failing import below), from a classic script too, and module script
        // elements inserted by script; the lines are release Firefox 157's (bench/firefox_case.py),
        // plus the console errors Firefox reports for each module fetch that fails
        // (ScriptLoader::ReportErrorToConsole), which firefox_case.py does not capture
        r#"<script>console.log("classic 1");</script>
<script type="module">
import { a, f } from "data:text/javascript,export const a = 1; export function f() { return 'f' + a; } window.count = (window.count || 0) + 1;";
import { a as a2 } from "data:text/javascript,export const a = 1; export function f() { return 'f' + a; } window.count = (window.count || 0) + 1;";
import json from "data:application/json,{\"k\":[1,2]}" with { type: "json" };
import * as ns from "data:text/javascript,export default 7; export const z = 2;";
var mv = 1;
console.log("module 1", a, f(), a2, window.count, json.k.length, ns.default, ns.z, Object.prototype.toString.call(ns), typeof window.mv, this === undefined);
console.log(import.meta.url.startsWith("http://"), import.meta.resolve("./x/../y.js") === import.meta.url.replace(/[^/]*$/, "y.js"), import.meta.resolve("HTTPS://A.test/b/../c.js"), Object.keys(import.meta).join());
await Promise.resolve();
console.log("after await");
</script>
<script type="module">
console.log("module 2", document.currentScript == null);
const fails = [];
const t = p => p.then(m => "ok " + m.default, e => e.name + ": " + e.message.replace(/http:\/\/[^ ]*/, "URL"));
Promise.all([
  t(import("bare")),
  t(import("data:text/javascript,export let = ;")),
  t(import("data:text/plain,export default 1")),
  t(import("./missing-module.js")),
  t(import("data:text/javascript,export default 'dyn'")),
  t(import("data:text/javascript,import 'nope'; export default 1")),
]).then(r => console.log(r.join(" | ")));
</script>
<script>console.log("classic 2", typeof mv);
import("data:text/javascript,export default 'from classic'").then(m => console.log(m.default));
const s = document.createElement("script");
s.setAttribute("type", "module");
s.setAttribute("src", "data:text/javascript,console.log('inserted module')");
s.onload = () => console.log("inserted load");
document.body.appendChild(s);
const s2 = document.createElement("script");
s2.setAttribute("type", "module");
s2.setAttribute("src", "./missing-module2.js");
s2.onerror = () => console.log("inserted error");
document.body.appendChild(s2);
</script>"#,
        &[
            "classic 1",
            "classic 2 undefined",
            "module 1 1 f1 1 1 2 7 2 [object Module] undefined true",
            "true true https://a.test/c.js url,resolve",
            "after await",
            "module 2 true",
            "from classic",
            "inserted module",
            "inserted load",
            "Loading failed for the module with source \u{201c}http://localhost/missing-module2.js\u{201d}.",
            "inserted error",
            "Loading failed for the module with source \u{201c}data:text/plain,export default 1\u{201d}.",
            "Loading failed for the module with source \u{201c}http://localhost/missing-module.js\u{201d}.",
            "TypeError: The specifier \u{201c}bare\u{201d} was a bare specifier, but was not remapped to anything. Relative module specifiers must start with \u{201c}./\u{201d}, \u{201c}../\u{201d} or \u{201c}/\u{201d}. | SyntaxError: missing variable name, got '=' | TypeError: error loading dynamically imported module: data:text/plain,export default 1 | TypeError: error loading dynamically imported module: URL | ok dyn | TypeError: The specifier \u{201c}nope\u{201d} was a bare specifier, but was not remapped to anything. Relative module specifiers must start with \u{201c}./\u{201d}, \u{201c}../\u{201d} or \u{201c}/\u{201d}.",
        ],
    ),
    (
        "DOMParser and Element.animate",
        // DOMParser: a whole document, scripts not run, <noscript> as elements, no declarative
        // shadow roots; Element.animate: the timing on the virtual clock (no effect is applied),
        // the finished promise before the finish and cancel events; release Firefox 157's lines
        r#"<div id=t></div>
<script>
const doc = new DOMParser().parseFromString("<!doctype html><title>x</title><p id=a>one<script>window.ran = 1<\/script><noscript><b>n</b></noscript><div><template shadowrootmode=open><i>s</i></template></div>", "text/html");
console.log(doc instanceof Document, doc === document, doc.doctype && doc.doctype.name, doc.documentElement.tagName, doc.body.childElementCount, doc.getElementById("a").textContent, typeof window.ran, doc.querySelector("noscript").firstChild.nodeType, doc.querySelector("div").shadowRoot, doc.querySelector("template") !== null, doc.body.firstChild.isConnected);
const moved = document.importNode(doc.getElementById("a"), true);
document.getElementById("t").appendChild(moved);
console.log(document.getElementById("a") === moved, moved.ownerDocument === document);
try { new DOMParser().parseFromString("x", "text/plain"); } catch (e) { console.log(e.name); }

const el = document.getElementById("t");
const a = el.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 100, delay: 20 });
console.log(a instanceof Animation, a.playState, a.currentTime, a.effect.getComputedTiming().endTime, el.getAnimations().length, document.getAnimations().length);
a.onfinish = e => console.log("finish", a.playState, a.currentTime, el.getAnimations().length);
a.finished.then(x => console.log("finished", x === a));
const b = el.animate({ opacity: [0, 1] }, 1000);
b.finished.catch(e => console.log("b rejected", e.name));
b.addEventListener("cancel", () => console.log("cancel", b.playState, b.currentTime));
setTimeout(() => b.cancel(), 50);
const c = el.animate([], { duration: Infinity });
console.log(c.effect.getComputedTiming().endTime, c.playState);
c.pause();
console.log(c.playState, c.currentTime);
</script>"#,
        &[
            "true false html HTML 2 onewindow.ran = 1n undefined 1 null true true",
            "true true",
            "TypeError",
            "true running 0 120 1 1",
            "Infinity running",
            "paused 0",
            "b rejected AbortError",
            "cancel idle null",
            "finished true",
            "finish finished 120 1",
        ],
    ),
    (
        "Element.animate with the page's Animation replaced",
        // animate builds the runtime's own KeyframeEffect and Animation, not whatever the page put in
        // the globals (YouTube's web-animations polyfill, task c5403); release Firefox 157's lines
        r#"<div id=t></div>
<script>
const el = document.getElementById("t");
const NativeAnimation = Animation, NativeEffect = KeyframeEffect;
window.Animation = function () { throw new Error("page Animation"); };
window.KeyframeEffect = function () { throw new Error("page KeyframeEffect"); };
const a = el.animate([{ opacity: 0 }, { opacity: 1 }], 100);
console.log(a instanceof NativeAnimation, a.effect instanceof NativeEffect, a.playState, el.getAnimations().length);
</script>"#,
        &["true true running 1"],
    ),
    (
        "TextEncoder's encode and encodeInto",
        // the engine's conversion (task 08cc7): each length of UTF-8, lone surrogates as U+FFFD, a rope, and
        // encodeInto stopping before a character that does not fit; the encodeInto lines are those of
        // web-platform-tests' encodeInto.any.js
        r#"<script>
        const e = new TextEncoder(), cc = String.fromCharCode;
        const show = s => console.log(e.encode(s).join());
        show("aZ"); show(cc(0x7f, 0x80, 0xe9, 0x7ff)); show(cc(0x800, 0xffff)); show(cc(0xd834, 0xdf06)); show(cc(0xd834) + "A" + cc(0xdf06, 0xd834));
        console.log(e.encode().length, e.encode("").length, e.encode(null).join(), e.encode(cc(0xe9).repeat(70000) + "x").length, e.encode("ab".repeat(9) + cc(0x20ac)).length);
        for (const [s, n] of [["Hi", 0], ["A", 10], [cc(0xd834, 0xdf06), 4], [cc(0xd834, 0xdf06) + "A", 3], [cc(0xd834) + "A" + cc(0xdf06) + "A" + cc(0xa5) + "Hi", 10], ["A" + cc(0xdf06), 4], [cc(0xa5, 0xa5), 3]]) {
          const all = new Uint8Array(n + 4).fill(1), r = e.encodeInto(s, all.subarray(2, 2 + n));
          console.log(JSON.stringify(r), all.join());
        }
        for (const f of [() => e.encode(Symbol()), () => e.encodeInto(Symbol(), new Uint8Array(1)), () => e.encodeInto("", new Int8Array(1))]) try { f(); } catch (x) { console.log(x.name); }
        </script>"#,
        &[
            "97,90",
            "127,194,128,195,169,223,191",
            "224,160,128,239,191,191",
            "240,157,140,134",
            "239,191,189,65,239,191,189,239,191,189",
            "0 0 110,117,108,108 140001 21",
            r#"{"read":0,"written":0} 1,1,1,1"#,
            r#"{"read":1,"written":1} 1,1,65,1,1,1,1,1,1,1,1,1,1,1"#,
            r#"{"read":2,"written":4} 1,1,240,157,140,134,1,1"#,
            r#"{"read":0,"written":0} 1,1,1,1,1,1,1"#,
            r#"{"read":5,"written":10} 1,1,239,191,189,65,239,191,189,65,194,165,1,1"#,
            r#"{"read":2,"written":4} 1,1,65,239,191,189,1,1"#,
            r#"{"read":1,"written":2} 1,1,194,165,1,1,1"#,
            "TypeError",
            "TypeError",
            "TypeError",
        ],
    ),
    (
        "TextDecoder's decode",
        // encoding_rs's conversion (task d9e32): one-byte and two-byte texts, U+FFFD for each malformed part,
        // a BOM, fatal, a stream cut inside a character, shared bytes refused; Firefox's results
        r#"<script>
        const show = s => [...s].map(c => c.codePointAt(0).toString(16)).join(" ");
        const run = (options, ...calls) => { const d = new TextDecoder("utf-8", options); console.log(calls.map(([bytes, stream]) => { try { return show(d.decode(Uint8Array.from(bytes), { stream })); } catch (e) { return e.name; } }).join("|")); };
        run({}, [[0x61, 0xc3, 0xbf]], [[0xe2, 0x82, 0xac]], [[0xf0, 0x9f, 0x98, 0x80, 0x62]], [[]]);
        run({}, [[0xc0, 0x80]], [[0xe2, 0x82]], [[0xed, 0xa0, 0x80]], [[0xf0, 0x9f, 0x98, 0x61]]);
        run({}, [[0xef, 0xbb], true], [[0xbf, 0x61], true], [[0xef, 0xbb, 0xbf]], [[0xef, 0xbb, 0xbf, 0x62]]);
        run({ ignoreBOM: true }, [[0xef, 0xbb, 0xbf, 0x61]]);
        run({}, [[0x61, 0xf0, 0x9f], true], [[0x98], true], [[0x80, 0xc3], true], [[]], [[0x61]]);
        run({ fatal: true }, [[0x61, 0xe2], true], [[0x82, 0xac], true], [[0xff, 0xe2], true], [[0x62]], [[0xc3]]);
        const shared = new Uint8Array(new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true }).buffer, 0, 3);
        shared.set([0x61, 0xc3, 0xa9]);
        run({ fatal: true }, [[0xff]], [[0xef, 0xbb, 0xbf, 0x61]]);
        try { new TextDecoder().decode(shared); } catch (e) { console.log(e.name); }
        console.log(new TextDecoder().decode(new Uint8Array(1 << 20).fill(97)).length);
        </script>"#,
        &[
            "61 ff|20ac|1f600 62|",
            "fffd fffd|fffd|fffd fffd fffd|fffd 61",
            "|61|feff|62",
            "feff 61",
            "61||1f600|fffd|61",
            "61|20ac|TypeError|62|TypeError",
            "TypeError|61",
            "TypeError",
            "1048576",
        ],
    ),
    (
        "streams and text decoding",
        // the Streams standard (ReadableStream, its reader, pulls, WritableStream, TransformStream,
        // pipes, tee, async iteration, errors, cancel), streaming UTF-8 decoding and TextDecoderStream;
        // release Firefox 157's lines. The asynchronous results are printed in a fixed order by a later
        // task: the microtask steps of each operation are not Gecko's (GAPS B27). ASCII only, as
        // firefox_case.py's page has no charset
        r#"<script>
const log = [];
const out = {};
const put = (k, ...v) => { out[k] = v.join(" "); };
const cps = s => [...s].map(c => (c.codePointAt(0) > 126 ? "U+" + c.codePointAt(0).toString(16) : c)).join("");
const text = "h" + String.fromCodePoint(0xe9) + "llo " + String.fromCodePoint(0x1f600) + "!";
const bytes = new TextEncoder().encode(text);
const d = new TextDecoder();
const parts = [d.decode(bytes.subarray(0, 2), { stream: true }), d.decode(bytes.subarray(2, 9), { stream: true }), d.decode(bytes.subarray(9))];
console.log(bytes.length, parts.map(cps).join("|"), cps(new TextDecoder().decode(new Uint8Array([0xef, 0xbb, 0xbf, 0x41, 0xff, 0xe2, 0x82, 0x42]))));
try { new TextDecoder("utf-8", { fatal: true }).decode(new Uint8Array([0xc3])); } catch (e) { console.log("fatal", e.name); }

const rs = new ReadableStream({
  start(c) { log.push("start " + c.desiredSize); c.enqueue("a"); log.push("after a " + c.desiredSize); },
  pull(c) { log.push("pull"); if (log.filter(x => x === "pull").length === 2) { c.enqueue("b"); c.close(); } },
});
log.push("locked " + rs.locked);
const reader = rs.getReader();
(async () => {
  const r1 = await reader.read();
  const r2 = await reader.read();
  const r3 = await reader.read();
  log.push(JSON.stringify([r1, r2, r3]));
  put("1 reads", log.join(", "));
})();

// split bytes through TextDecoderStream, then a transform and a writable sink
const src = new ReadableStream({ start(c) { c.enqueue(bytes.subarray(0, 2)); c.enqueue(bytes.subarray(2, 8)); c.enqueue(bytes.subarray(8)); c.close(); } });
const upper = new TransformStream({ transform(chunk, c) { c.enqueue(chunk.toUpperCase()); }, flush(c) { c.enqueue("<end>"); } });
const got = [];
src.pipeThrough(new TextDecoderStream()).pipeThrough(upper).pipeTo(new WritableStream({ write(ch) { got.push(cps(ch)); }, close() { got.push("closed"); } }))
  .then(() => put("2 piped", got.join("|"), src.locked));

// tee and async iteration
const [t1, t2] = new ReadableStream({ start(c) { c.enqueue(1); c.enqueue(2); c.close(); } }).tee();
(async () => {
  const a = [], b = [];
  for await (const x of t1) a.push(x);
  for await (const x of t2) b.push(x);
  put("3 tee", a.join(), b.join());
})();

// errors and cancel
const er = new ReadableStream({ start(c) { c.error(new Error("boom")); } });
er.getReader().read().catch(e => put("4 errored", e.message));
let cancelled;
const cr = new ReadableStream({ cancel(r) { cancelled = r; } });
cr.cancel("why").then(() => put("5 cancel", cancelled, cr.locked));
try { const l = new ReadableStream(); l.getReader(); l.getReader(); } catch (e) { console.log("second reader", e.name); }
const w = new WritableStream({ write() { throw new Error("nope"); } });
const wr = w.getWriter();
wr.write("x").catch(e => put("6 write failed", e.message));
wr.closed.catch(e => put("7 writer closed rejected", e.message));
console.log(typeof ReadableStream.from);
setTimeout(() => { for (const k of Object.keys(out).sort()) console.log(k, out[k]); }, 0);
</script>"#,
        &[
            "12 h|U+e9llo |U+1f600! AU+fffdU+fffdB",
            "fatal TypeError",
            "second reader TypeError",
            "function",
            "1 reads start 1, after a 0, locked false, pull, pull, [{\"done\":false,\"value\":\"a\"},{\"done\":false,\"value\":\"b\"},{\"done\":true}]",
            "2 piped H|U+c9LLO |U+1f600!|<end>|closed false",
            "3 tee 1,2 1,2",
            "4 errored boom",
            "5 cancel why false",
            "6 write failed nope",
            "7 writer closed rejected nope",
        ],
    ),
    (
        "class strings of the window, documents and nodes (GAPS B141)",
        // every interface prototype has its @@toStringTag; an HTML document is an HTMLDocument, as in
        // Firefox; the window's chain ends at its own Object.prototype (release Firefox 160's lines; no
        // WindowProperties object here, which bridge.js adds)
        r#"<script>
        const t = o => Object.prototype.toString.call(o);
        console.log(t(window), t(Window.prototype), t(document), t(document.body), t(document.createTextNode("")), t(document.doctype));
        console.log(t(document.implementation.createHTMLDocument("")), t(document.implementation.createDocument(null, "x")), t(new Document()), t(customElements), t(document.createElement("x-y")));
        console.log(Object.getPrototypeOf(EventTarget.prototype) === Object.prototype, Object.getPrototypeOf(HTMLDocument.prototype) === Document.prototype, document.constructor === HTMLDocument);
        const d = Object.getOwnPropertyDescriptor(Node.prototype, Symbol.toStringTag);
        console.log(d.value, d.writable, d.enumerable, d.configurable);
        </script>"#,
        &[
            "[object Window] [object Window] [object HTMLDocument] [object HTMLBodyElement] [object Text] [object DocumentType]",
            "[object HTMLDocument] [object XMLDocument] [object Document] [object CustomElementRegistry] [object HTMLElement]",
            "true true true",
            "Node false false true",
        ],
    ),
    (
        "functions the runtime writes in JS stringify as native (B148)",
        r#"<script>
        const t = Function.prototype.toString, d = (o, k) => Object.getOwnPropertyDescriptor(o, k);
        console.log(JSON.stringify([t.call(Document.prototype.createElement), t.call(d(Node.prototype, "textContent").get), t.call(d(Element.prototype, "id").set), t.call(Event), t.call(Event.prototype.preventDefault)]));
        function page(a) { return a; }
        console.log(JSON.stringify([t.call(page), t.call(eval("(x => x)")), t.call(page.bind(null)), String(t), t.name, t.length]));
        </script>"#,
        &[
            r#"["function createElement() {\n    [native code]\n}","function textContent() {\n    [native code]\n}","function id() {\n    [native code]\n}","function Event() {\n    [native code]\n}","function preventDefault() {\n    [native code]\n}"]"#,
            r#"["function page(a) { return a; }","x => x","function() {\n    [native code]\n}","function toString() {\n    [native code]\n}","toString",0]"#,
        ],
    ),
    (
        "passive listeners with touch events",
        // GAPS B145: without the bridge the runtime has touch events (as Fenix): touchstart and
        // touchmove listeners are passive by default on the window, the document, the
        // root element and the body (Gecko's MaybeMarkPassive), not on another element; the first
        // preventDefault() ignored warns once (Document::WarnOnceAbout)
        r#"<script>
        const r = [];
        for (const [name, t] of [["window", window], ["document", document], ["html", document.documentElement], ["body", document.body], ["div", document.createElement("div")]]) {
          for (const type of ["touchstart", "touchmove", "touchend"]) {
            t.addEventListener(type, e => e.preventDefault());
            const e = new Event(type, { cancelable: true });
            t.dispatchEvent(e);
            r.push(`${name} ${type} ${e.defaultPrevented}`);
          }
        }
        console.log(r.join(", "));
        </script>"#,
        &[
            "Ignoring \u{2018}preventDefault()\u{2019} call on event of type \u{2018}touchstart\u{2019} from a listener registered as \u{2018}passive\u{2019}.",
            "window touchstart false, window touchmove false, window touchend true, document touchstart false, document touchmove false, document touchend true, html touchstart false, html touchmove false, html touchend true, body touchstart false, body touchmove false, body touchend true, div touchstart true, div touchmove true, div touchend true",
        ],
    ),
    (
        "two scripts in order",
        r#"<script>var shared = 1; document.body.appendChild(document.createElement("i"));</script>
        <script>console.log(shared + 1, document.querySelectorAll("i").length);</script>"#,
        &["2 1"],
    ),
];

/// Load a page with `body` and return its console lines and its count of errors. Does what
/// `Page::finish_loading` does, but on a clock the test sets (`stop_clock`), so that timers a few ms
/// apart keep their order on a busy machine; `real_clock_checks` runs `finish_loading` itself.
fn run_case(body: &str) -> (Vec<String>, usize) {
    let html = format!("<!doctype html><html><head><title>t</title></head><body>{body}</body></html>");
    let mut page = Page::new(Dom::parse(&html));
    stop_clock(&mut page);
    page.run_scripts("case");
    page.eval("__mrt.fireLoadEvents()", "driver");
    run_timers_on_set_clock(&mut page, 10_000);
    page.trim();
    (page.console().to_vec(), page.errors())
}

/// The global options and Gecko's zone and compartment rule for frames (SelectZone), checked
/// directly; returns the failures.
fn global_checks() -> usize {
    let mut failures = 0;
    let mut check = |name: &str, ok: bool, detail: String| {
        println!("{} {name}", if ok { "ok  " } else { "FAIL" });
        if !ok {
            failures += 1;
            println!("  {detail}");
        }
    };
    let html = "<!doctype html><html><body></body></html>";
    let opts = |origin: &str, secure: bool| GlobalOptions { origin: origin.into(), secure_context: secure, cross_origin_isolated: false };

    // a cross-origin isolated page gets the SharedArrayBuffer constructor; a plain http one is not
    // a secure context
    let mut page = Page::with_global(Dom::parse(html), &GlobalOptions { origin: "https://a.test".into(), secure_context: true, cross_origin_isolated: true });
    page.eval("console.log(isSecureContext, crossOriginIsolated, typeof SharedArrayBuffer)", "check");
    check("global: cross-origin isolated", page.console() == ["true true function"], format!("{:?}", page.console()));
    drop(page);
    let mut page = Page::with_global(Dom::parse(html), &opts("http://a.test", false));
    page.eval("console.log(isSecureContext)", "check");
    check("global: not a secure context", page.console() == ["false"], format!("{:?}", page.console()));
    drop(page);

    // frames of https://a.test: all in the page's zone; the page's compartment for the same origin;
    // one compartment for each other origin, shared by its frames; an opaque origin shares nothing
    let mut page = Page::with_global(Dom::parse(html), &opts("https://a.test", true));
    let rel = |same_zone, same_page, secure, same_earlier| FrameGlobalRelation {
        same_zone_as_page: same_zone,
        same_compartment_as_page: same_page,
        secure_context: secure,
        same_compartment_as_earlier_frame: same_earlier,
    };
    let frames = [
        ("same origin", opts("https://a.test", true), rel(true, true, true, false)),
        ("cross origin", opts("https://b.test", true), rel(true, false, true, false)),
        ("cross origin again", opts("https://b.test", true), rel(true, false, true, true)),
        ("opaque origin", opts("null", true), rel(true, false, true, false)),
        ("opaque origin again", opts("null", true), rel(true, false, true, false)),
        ("insecure frame", opts("http://c.test", false), rel(true, false, false, false)),
    ];
    for (name, o, want) in frames {
        let got = page.new_frame_global(&o).map(|i| page.frame_global_relation(i));
        check(&format!("frame global: {name}"), got == Some(want), format!("want {want:?}, got {got:?}"));
    }
    failures
}

/// `Page::finish_loading` on the real clock: `Page::run_timers_stepwise` sleeps until each timer is
/// due, runs them in the order of their times, and leaves the one past the limit. A busy machine only
/// makes timers late, so no timer may be early, but any may be late. Returns the failures.
fn real_clock_checks() -> usize {
    let html = r#"<!doctype html><html><body><script>
    var log = [], early = [];
    const at = ms => { const from = performance.now(); setTimeout(() => { log.push(ms); if (performance.now() - from < ms - 1) early.push(ms); }, ms); };
    at(60000);
    at(300);
    at(100);
    window.addEventListener("load", () => log.push("load"));
    </script></body></html>"#;
    let started = std::time::Instant::now();
    let mut page = Page::new(Dom::parse(html));
    page.run_scripts("real clock");
    page.finish_loading(30_000);
    let took = started.elapsed().as_millis();
    page.eval("console.log(log.join(' '), '; early:', early.join(' '))", "check");
    let want = "load 100 300 ; early: ";
    // (at least 300 ms, less the clock's rounding; the upper limit shows only that nothing waited for
    // the timer at 60 s)
    let ok = page.errors() == 0 && page.console() == [want] && (290..50_000).contains(&took);
    println!("{} timers on the real clock", if ok { "ok  " } else { "FAIL" });
    if !ok {
        println!("  want: {want:?} after 300 ms or more\n  got:  {:?} after {took} ms (errors: {})", page.console(), page.errors());
    }
    usize::from(!ok)
}

/// A page hibernated at 100 ms is a background tab (SPEC decision 22, GAPS B79): its document gets
/// `visibilitychange` in a task and is hidden, its animation frames wait, and its timeouts run in
/// batches 1 s apart, each batch running every timeout due by then (Gecko's TimeoutManager with
/// dom.min_background_timeout_value). Returns the failures.
fn hibernation_checks() -> usize {
    let html = r#"<!doctype html><html><body><script>
    var log = [];
    const at = name => () => log.push(name + " @" + performance.now());
    document.addEventListener("visibilitychange", e => {
      log.push(`vis ${document.visibilityState} ${document.hidden} ${e.bubbles} ${e.cancelable} @${performance.now()}`);
      setTimeout(at("t0"), 0);
      requestAnimationFrame(at("raf after"));
    });
    window.addEventListener("visibilitychange", () => log.push("vis at window"));
    setInterval(at("iv"), 300);
    setTimeout(() => { at("B")(); setTimeout(at("C"), 0); }, 1150);
    setTimeout(at("A"), 50);
    setTimeout(() => requestAnimationFrame(at("raf before")), 90);
    setTimeout(() => log.push(`${document.visibilityState} ${document.hidden} @${performance.now()}`), 100);
    </script></body></html>"#;
    let mut page = Page::new(Dom::parse(html));
    stop_clock(&mut page);
    page.run_scripts("hibernation");
    // (the timeout at 100 ms runs, and the animation frame asked for at 90 ms, at 106, does not)
    run_timers_on_set_clock(&mut page, 100);
    page.hibernate();
    run_timers_on_set_clock(&mut page, 5_000);
    page.eval("console.log(log.join(' ; '))", "check");
    let want = "A @50 ; visible false @100 ; vis hidden true true false @100 ; vis at window ; iv @1100 ; t0 @1100 ; \
                iv @2100 ; B @2100 ; iv @3100 ; C @3100 ; iv @4100";
    let ok = page.errors() == 0 && page.console() == [want];
    println!("{} hibernation: a background tab", if ok { "ok  " } else { "FAIL" });
    if !ok {
        println!("  want: {want:?}\n  got:  {:?} (errors: {})", page.console(), page.errors());
    }
    usize::from(!ok)
}

/// The style data dropped (Page::drop_kept_style) with the DOM unchanged: the boxes of the last flush
/// still answer layout reads, also of elements not read before it, without another flush (task 9caa0).
/// Returns the failures.
fn kept_boxes_checks() -> usize {
    let html = r#"<!doctype html><html><body><div id=a style="width:100px;height:40px">x</div>
    <div id=b style="width:70px;height:20px">y</div><p id=n style="display:none">z</p></body></html>"#;
    let mut page = Page::new(Dom::parse(html));
    page.run_scripts("kept boxes");
    page.eval("console.log(document.getElementById('a').getBoundingClientRect().width)", "check");
    let flushes = page.flushes();
    page.drop_kept_style();
    page.eval("const r = id => document.getElementById(id).getBoundingClientRect(); console.log(r('a').width, r('b').width, r('b').top, r('n').width)", "check");
    let want = ["100", "100 70 48 0"];
    let ok = page.errors() == 0 && page.console() == want && page.flushes() == flushes;
    println!("{} layout reads after the style data is dropped", if ok { "ok  " } else { "FAIL" });
    if !ok {
        println!("  want: {want:?}, {flushes} flushes\n  got:  {:?}, {} flushes (errors: {})", page.console(), page.flushes(), page.errors());
    }
    usize::from(!ok)
}

/// A hibernated page woken at 2,000 ms (Page::wake) is a visible tab again: its
/// document gets `visibilitychange` in a task and is visible, what waited runs at once (the timeouts
/// the 1 s gate held, the animation frame callbacks at the first tick), and timeouts run at their own
/// times after that. Returns the failures.
fn wake_checks() -> usize {
    let html = r#"<!doctype html><html><body><script>
    var log = [];
    const at = name => () => log.push(name + " @" + performance.now());
    document.addEventListener("visibilitychange", e => {
      log.push(`vis ${document.visibilityState} ${document.hidden} @${performance.now()}`);
      if (document.hidden) requestAnimationFrame(at("raf"));
    });
    setInterval(at("iv"), 700);
    setTimeout(at("late"), 2300);
    </script></body></html>"#;
    let mut page = Page::new(Dom::parse(html));
    stop_clock(&mut page);
    page.run_scripts("wake");
    run_timers_on_set_clock(&mut page, 100);
    page.hibernate();
    run_timers_on_set_clock(&mut page, 2_500);
    page.eval("console.log('woken @' + performance.now())", "check");
    page.wake();
    run_timers_on_set_clock(&mut page, 3_600);
    page.eval("console.log(log.join(' ; '))", "check");
    // (the page has no timer before 100 ms, so its clock is at 0 when it hibernates: batches at 1,000
    // and 2,000; the timeout due at 2,300 waits for the gate at 3,000 and runs at its own time once woken)
    let want = ["woken @2000", "vis hidden true @0 ; iv @1000 ; iv @2000 ; vis visible false @2000 ; raf @2016 ; late @2300 ; iv @2700 ; iv @3400"];
    let ok = page.errors() == 0 && page.console() == want;
    println!("{} hibernation: woken", if ok { "ok  " } else { "FAIL" });
    if !ok {
        println!("  want: {want:?}\n  got:  {:?} (errors: {})", page.console(), page.errors());
    }
    usize::from(!ok)
}

/// The owner's input (prelude queueInputTask, task 0f15b) runs ahead of the tasks queued before it
/// came, here two timeouts already overdue; the other tasks keep their order, so the 0 ms timeouts
/// queued since run after those two, and after the input's second task. Returns the failures.
fn input_order_checks() -> usize {
    let html = r#"<!doctype html><html><body><script>
    var log = [];
    setTimeout(() => log.push("A"), 10);
    setTimeout(() => log.push("B"), 20);
    </script></body></html>"#;
    let mut page = Page::new(Dom::parse(html));
    page.run_scripts("input order");
    page.eval(
        "__mrt.setClock(100);
        const ahead = __mrt.taskOrder();
        __mrt.queueInputTask(() => {
          log.push('input 1');
          setTimeout(() => log.push('t0'), 0);
          __mrt.queueInputTask(() => log.push('input 2'), ahead);
        }, ahead);
        setTimeout(() => log.push('after'), 0);",
        "check",
    );
    page.run_timers_stepwise(1_000, 50_000);
    page.eval("console.log(log.join(' ; '))", "check");
    let want = "input 1 ; input 2 ; A ; B ; after ; t0";
    let ok = page.errors() == 0 && page.console() == [want];
    println!("{} input ahead of the tasks queued before it", if ok { "ok  " } else { "FAIL" });
    if !ok {
        println!("  want: {want:?}\n  got:  {:?} (errors: {})", page.console(), page.errors());
    }
    usize::from(!ok)
}

/// A CSS completion event must unblock a view independently of a rendering browser.
fn transition_completion_checks() -> usize {
    let html = r#"<!doctype html><style>
    .box { opacity: 0; transition: opacity 50ms 20ms; }
    #zero { transition-duration: 0s; transition-delay: 0s; }
    </style><div id=parent><div id=done class=box></div><div id=replace class=box></div>
    <div id=removed class=box></div><div id=zero class=box></div><div id=same class=box></div></div>
    <script>
    var events = [], early = false;
    const container = document.getElementById('parent');
    container.addEventListener('transitionend', e => events.push([e.target.id,e.propertyName,Math.round(e.elapsedTime*1000),e.bubbles,e.isTrusted]));
    var boxes = ['done','replace','removed','zero','same'].map(id=>document.getElementById(id));
    boxes[0].getBoundingClientRect();
    for (const e of boxes.slice(0,4)) e.style.opacity = '1';
    setTimeout(()=>{ early = events.length === 0; boxes[2].remove(); }, 10);
    setTimeout(()=>{ boxes[1].style.opacity = '.5';  }, 30);
    </script>"#;
    let mut page = Page::new(Dom::parse(html));
    stop_clock(&mut page);
    page.run_scripts("transitions");
    run_timers_on_set_clock(&mut page, 200);
    page.eval("console.log(early, JSON.stringify(events))", "check");
    let want = "true [[\"done\",\"opacity\",50,true,true],[\"replace\",\"opacity\",50,true,true]]";
    let ok = page.errors() == 0 && page.console() == [want];
    println!("{} CSS transition completion timing", if ok { "ok  " } else { "FAIL" });
    if !ok { println!("  want: {want:?}\n  got: {:?} errors {}", page.console(), page.errors()); }
    usize::from(!ok)
}

/// Stop the page's clock: from now on only `run_timers_on_set_clock` moves it, so a busy machine
/// neither delays a refresh tick nor drops one (task 0076f).
///
/// The page's time leaves out the time spent waiting for the bridge, and never goes back. A wait
/// longer than any test therefore holds it where it is, and `__mrt.setClock` still moves it on.
fn stop_clock(page: &mut Page) {
    page.eval("__mrt.bridgeTime(1e12)", "driver");
}

/// `Page::run_timers_stepwise` for a page whose clock is stopped: instead of sleeping until a timer
/// is due, set the clock to its time. Ends with the clock at the last timer run.
fn run_timers_on_set_clock(page: &mut Page, limit_ms: u32) {
    for _ in 0..50_000 {
        let next = page.eval_number("__mrt.nextTimerTime()", "driver");
        if next < 0.0 || next > limit_ms as f64 {
            return;
        }
        page.eval(&format!("__mrt.setClock({next})"), "driver");
        if page.eval_number(&format!("__mrt.runNextTimer({limit_ms})"), "driver") != 1.0 {
            return;
        }
    }
}

/// CSS transitions and animations on the refresh ticks' timeline (B81, ca52c): a box read in the
/// middle of a transition has its value then, an animation that fills forwards keeps its last
/// keyframe, the events fire with their elapsed times, getAnimations() lists CSSTransition and
/// CSSAnimation objects, and an animation goes on through a hibernation (its time keeps running,
/// no tick while hidden), as Gecko's document timeline does.
fn css_animation_checks() -> usize {
    let html = r#"<!doctype html><style>
    div { height: 10px; }
    #t { width: 10px; transition: width 1s linear; }
    @keyframes grow { from { width: 10px } to { width: 50px } }
    #a { width: 30px; animation: grow 200ms linear forwards; }
    #h { width: 10px; transition: width 2s linear; }
    </style><div id=t></div><div id=a></div><div id=h></div>
    <script>
    var log = [];
    const el = id => document.getElementById(id), w = id => Math.round(el(id).getBoundingClientRect().width);
    for (const type of ['transitionrun', 'transitionstart', 'transitionend', 'animationstart', 'animationend'])
      document.addEventListener(type, e => log.push(`${type} ${e.target.id} ${Math.round(e.elapsedTime * 1000)}`));
    w('t');
    el('t').style.width = '110px';
    el('h').style.width = '210px';
    setTimeout(() => log.push(`anims ${document.getAnimations().map(x => x.constructor.name + ':' + (x.animationName || x.transitionProperty)).join(',')}`), 100);
    setTimeout(() => log.push(`mid ${w('t')} ${w('a')}`), 500);
    setTimeout(() => log.push(`after ${w('t')} ${w('a')} ${document.getAnimations().length}`), 1500);
    </script>"#;
    let mut page = Page::new(Dom::parse(html));
    stop_clock(&mut page);
    page.run_scripts("css animations");
    run_timers_on_set_clock(&mut page, 1_000);
    page.hibernate();
    run_timers_on_set_clock(&mut page, 1_400);
    page.wake();
    run_timers_on_set_clock(&mut page, 3_000);
    page.eval("log.push(`woken ${w('h')}`); console.log(log.join(' ; '))", "check");
    // (the transitions start at the first tick's flush, at 16 ms; the hibernated page's timeline
    // stands at its last tick, 992 ms, until the wake's first tick)
    let want = "animationstart a 0 ; transitionrun t 0 ; transitionrun h 0 ; transitionstart t 0 ; transitionstart h 0 ; \
                anims CSSTransition:width,CSSTransition:width,CSSAnimation:grow ; animationend a 200 ; mid 58 50 ; \
                after 108 50 3 ; transitionend t 1000 ; transitionend h 2000 ; woken 210";
    let ok = page.errors() == 0 && page.console() == [want];
    println!("{} CSS transitions and animations on the timeline", if ok { "ok  " } else { "FAIL" });
    if !ok { println!("  want: {want:?}\n  got: {:?} errors {}", page.console(), page.errors()); }
    usize::from(!ok)
}

/// getKeyframes() of a CSS animation (B612, 676e794f): what the style sheet says now, with the element's
/// own values where the rule has no first or last keyframe; the last ones once the rule is gone; and
/// those that the page sets.
fn css_keyframe_checks() -> usize {
    let html = r#"<!doctype html><style id=s>
    @keyframes k { 50% { left: var(--l); animation-timing-function: linear } to { left: 5px } }
    #k { --l: 2px; left: 1px; animation: k 1s -500ms paused }
    </style><div id=k></div>
    <script>
    const k = document.getElementById("k"), a = k.getAnimations()[0], frames = () => a.effect.getKeyframes().map(f => [f.offset, f.easing, f.composite, f.left].join(" ")).join(", ");
    console.log(frames());
    document.getElementById("s").textContent = ' #k { animation: k 1s paused }';
    console.log(frames());
    a.effect.setKeyframes([{ left: "7px" }]);
    console.log(a.effect.getKeyframes().map(f => f.left).join());
    </script>"#;
    let mut page = Page::new(Dom::parse(html));
    page.run_scripts("css keyframes");
    let rows = "0 ease replace 1px, 0.5 linear auto 2px, 1 ease auto 5px";
    let want = [rows, rows, "7px"];
    let ok = page.errors() == 0 && page.console() == want;
    println!("{} the keyframes of a CSS animation", if ok { "ok  " } else { "FAIL" });
    if !ok { println!("  want: {want:?}\n  got: {:?} errors {}", page.console(), page.errors()); }
    usize::from(!ok)
}

/// An element's CSS animations when its animation-name changes (B622, 81920e92): their order, and with it
/// which one wins; one added after a running one starts; a finished one does not start again, and one that
/// goes away then reports no cancel event and leaves no value. And the keyframes of a transition.
fn css_animation_order_checks() -> usize {
    let html = r#"<!doctype html><style>
    div { position: relative; left: 1px }
    @keyframes a { from, to { left: 10px } }
    @keyframes b { from, to { left: 20px } }
    </style><div id=d></div><div id=e></div>
    <script>
    var log = [];
    const d = document.getElementById("d"), e = document.getElementById("e"), names = e => e.getAnimations().map(x => x.animationName).join("") || "-";
    for (const type of ["animationstart", "animationend", "animationcancel"]) e.addEventListener(type, x => log.push(type.slice(9) + " " + x.animationName));
    const set = (value, on = e) => { on.style.animation = value; log.push(names(on) + " " + getComputedStyle(on).left); };
    set("a 10s", d); set("b 10s, a 10s", d); set("a 10s, b 10s", d); set("a 100ms");
    setTimeout(() => { set("a 100ms, b 100ms forwards"); }, 300);
    setTimeout(() => { set("a 100ms, b 100ms forwards paused"); set(""); }, 600);
    setTimeout(() => {
      e.style.transition = "left 100ms"; e.getAnimations(); e.style.left = "5px";
      const t = e.getAnimations()[0], frames = () => t.effect.getKeyframes().map(f => `${f.offset} ${f.easing} ${f.composite} ${f.left}`).join(", ");
      log.push(frames());
      setTimeout(() => { e.style.left = "9px"; log.push(e.getAnimations()[0] !== t, frames()); console.log(log.join(" ; ")); }, 300);
    }, 900);
    </script>"#;
    let mut page = Page::new(Dom::parse(html));
    stop_clock(&mut page);
    page.run_scripts("css animation order");
    run_timers_on_set_clock(&mut page, 2_000);
    let frames = "0 linear auto 1px, 1 linear auto 5px";
    let want = format!("a 10px ; ba 10px ; ab 20px ; a 10px ; start a ; end a ; b 20px ; start b ; end b ; b 20px ; - 1px ; {frames} ; true ; {frames}");
    let ok = page.errors() == 0 && page.console() == [want.as_str()];
    println!("{} the order of an element's CSS animations", if ok { "ok  " } else { "FAIL" });
    if !ok { println!("  want: {want:?}\n  got: {:?} errors {}", page.console(), page.errors()); }
    usize::from(!ok)
}

/// A CSS animation that a script canceled (B668, d8d0fe9e) stays canceled, with one cancel event, when all
/// style data is dropped (a new sheet in a shadow tree, a hibernation) and when its timing changes; it starts
/// again once the style has not named it for a while. So does one that had finished when it was canceled
/// (B672, 04ad5fb0), without a cancel event. The object of the canceled one stays idle beside the new one, and
/// so does that of a removed one (B675, 9eb63e25), whose cancel() leaves the new one running.
fn css_canceled_animation_checks() -> usize {
    let html = r#"<!doctype html><style>
    div { position: relative; left: 1px }
    @keyframes a { from, to { left: 10px } }
    #e { animation: a 10s }
    #f { animation: a 50ms }
    #g { animation: a 10s }
    </style><div id=e></div><div id=f></div><div id=g></div><div id=h></div>
    <script>
    var log = [], ended = [];
    const f = document.getElementById("f"), finished = f.getAnimations()[0];
    for (const type of ["animationstart", "animationend", "animationcancel"]) f.addEventListener(type, x => ended.push(type.slice(9)));
    setTimeout(() => { finished.cancel(); f.style.animationDuration = "20s"; ended.push(f.getAnimations().length + " " + getComputedStyle(f).left); }, 200);
    setTimeout(() => ended.push(finished.playState + " " + f.getAnimations().length + " " + getComputedStyle(f).left), 1000);
    const e = document.getElementById("e"), now = () => log.push(e.getAnimations().length + " " + getComputedStyle(e).left);
    for (const type of ["animationstart", "animationcancel"]) e.addEventListener(type, x => log.push(type.slice(9)));
    setTimeout(() => { now(); e.getAnimations()[0].cancel(); document.getElementById("h").attachShadow({ mode: "open" }).innerHTML = "<style>p { color: red }</style>"; now(); }, 100);
    setTimeout(() => { e.style.animationDuration = "20s"; now(); }, 300);
    setTimeout(now, 700);
    setTimeout(() => { e.style.animationName = "none"; now(); e.style.animationName = "a"; now(); }, 900);
    const g = document.getElementById("g"), removed = g.getAnimations()[0], replaced = [];
    const compare = () => { const a = g.getAnimations()[0]; replaced.push(removed.playState + " " + (a === removed) + " " + a.playState); };
    setTimeout(compare, 700);
    setTimeout(() => { g.style.animationName = "none"; getComputedStyle(g).left; g.style.animationName = "a"; compare(); removed.cancel(); compare(); }, 900);
    </script>"#;
    let mut page = Page::new(Dom::parse(html));
    stop_clock(&mut page);
    page.run_scripts("css canceled animation");
    run_timers_on_set_clock(&mut page, 500);
    page.hibernate();
    page.wake();
    run_timers_on_set_clock(&mut page, 1_500);
    page.eval("console.log(log.join(' ; ')); console.log(ended.join(' ; ')); console.log(replaced.join(' ; '))", "check");
    let want = "start ; 1 10px ; 0 1px ; cancel ; 0 1px ; 0 1px ; 0 1px ; 1 10px ; start";
    let want = [want, "start ; end ; 0 1px ; idle 0 1px", "running true running ; idle false running ; idle false running"];
    let ok = page.errors() == 0 && page.console() == want;
    println!("{} a CSS animation that a script canceled", if ok { "ok  " } else { "FAIL" });
    if !ok { println!("  want: {want:?}\n  got: {:?} errors {}", page.console(), page.errors()); }
    usize::from(!ok)
}

/// Refresh ticks leave animations of compositor-animatable properties unstyled (task 10302,
/// Gecko's throttled animations): over 800 ms of ticks such a page is flushed only at its events'
/// ticks and its own reads, not at each of the 50 ticks, while its reads and events still see the
/// timeline's time; an animation of `width` is still restyled and laid out at every tick.
fn throttled_animation_checks() -> usize {
    let page_with = |css: &str, script: &str| {
        let html = format!(r#"<!doctype html><style>div {{ width: 10px; height: 10px; }} {css}</style>
        <div id=c></div><div id=p></div><script>var log = []; const el = id => document.getElementById(id);
        el('c').getBoundingClientRect(); {script}</script>"#);
        let mut page = Page::new(Dom::parse(&html));
        stop_clock(&mut page);
        page.run_scripts("throttled animations");
        run_timers_on_set_clock(&mut page, 200);
        let before = page.flushes();
        run_timers_on_set_clock(&mut page, 1_000);
        let flushes = page.flushes() - before;
        page.eval("console.log(log.join(' ; '))", "check");
        (page, flushes)
    };
    let (page, compositor) = page_with(
        "@keyframes fade { from { opacity: 0 } to { opacity: 1 } } @keyframes pulse { from { transform: scale(0) } to { transform: scale(1) } }
         #c { animation: fade 1000ms linear; } #p { animation: pulse 300ms linear infinite; }",
        "el('p').addEventListener('animationiteration', e => log.push(`iteration ${Math.round(e.elapsedTime * 1000)}`));
         setTimeout(() => log.push(`opacity ${Math.round(getComputedStyle(el('c')).opacity * 10)}`), 500);",
    );
    let want = "iteration 300 ; opacity 5 ; iteration 600 ; iteration 900";
    let mut failures = 0;
    let ok = page.errors() == 0 && page.console() == [want] && compositor <= 6;
    println!("{} compositor-only animations are throttled at the refresh ticks", if ok { "ok  " } else { "FAIL" });
    if !ok { println!("  want: {want:?} with at most 6 flushes\n  got: {:?} with {compositor} flushes, errors {}", page.console(), page.errors()); failures += 1; }
    drop(page); // (one page at a time on this thread)
    let (page, layout) = page_with("@keyframes grow { from { width: 10px } to { width: 50px } } #c { animation: grow 2000ms linear; }", "");
    let ok = page.errors() == 0 && layout == 50;
    println!("{} a width animation is laid out at every refresh tick", if ok { "ok  " } else { "FAIL" });
    if !ok { println!("  want: 50 flushes, one for each tick\n  got: {layout} flushes, errors {}", page.errors()); failures += 1; }
    failures
}

fn main() {
    let failures = std::thread::Builder::new()
        .stack_size(2 << 30)
        .spawn(|| {
            let mut failures = global_checks() + real_clock_checks() + hibernation_checks() + wake_checks() + input_order_checks() + kept_boxes_checks() + transition_completion_checks() + css_animation_checks() + css_keyframe_checks() + css_animation_order_checks() + css_canceled_animation_checks() + throttled_animation_checks();
            for (name, body, want) in CASES {
                let (got, errors) = run_case(body);
                let ok = errors == 0 && got.iter().map(String::as_str).eq(want.iter().copied());
                println!("{} {name}", if ok { "ok  " } else { "FAIL" });
                if !ok {
                    failures += 1;
                    println!("  want: {want:?}\n  got:  {got:?} (errors: {errors})");
                }
            }
            failures
        })
        .unwrap()
        .join()
        .unwrap();
    mrt_js::shutdown();
    println!("{} cases, {failures} failed", CASES.len());
    if failures > 0 {
        std::process::exit(1);
    }
}
