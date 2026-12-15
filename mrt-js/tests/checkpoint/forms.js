// The built-ins fixture's third script (task 602f2): the JS forms the realm walk saves since 602f2.
// Strings with a lone surrogate; bindings with non-ASCII names, in a function scope and in the
// global lexical scope; array buffers with an expando, another prototype and no extensibility; a
// `then` whose result the script drops; a proxy, a bound function and settled promises over native
// objects, and a pending promise whose reaction is that bound function; Intl and Temporal objects;
// classes with private elements whose constructors have defaults and patterns. (A global `let` left
// in its dead zone is made by a script that throws first, which the test runs after this one.)
// Arguments objects that closures hold (task 3180d).
var forms = { log: [], effects: 0 };
forms.lone = "chunk\ud83d";
forms.loneMap = new Map([["k", "\udc00tail"]]);
forms.cafe = (() => { let café = 0; return () => ++café; })();
let naïve = 0;
forms.bumpNaive = () => ++naïve;
forms.buffer = new ArrayBuffer(4);
new Uint8Array(forms.buffer)[0] = 9;
forms.buffer.tag = "expando";
forms.bufferProto = { kind: "custom" };
forms.protoBuffer = Object.setPrototypeOf(new ArrayBuffer(2), forms.bufferProto);
forms.sealedBuffer = Object.preventExtensions(new ArrayBuffer(3));
forms.dropped = new Promise(resolve => { forms.resolveDropped = resolve; });
forms.dropped.then(v => { forms.log.push("dropped " + v); });
forms.event = new Event("x");
forms.eventProxy = new Proxy(forms.event, {});
forms.boundToEvent = function (v) { return this.type + v; }.bind(forms.event);
forms.fulfilledNative = Promise.resolve(forms.event);
forms.rejectedNative = Promise.reject(new DOMException("gone", "AbortError"));
forms.rejectedNative.catch(() => {});
forms.waiting = new Promise(resolve => { forms.resolveWaiting = resolve; });
forms.waitingThen = forms.waiting.then(forms.boundToEvent);
forms.number = new Intl.NumberFormat("de-DE", { style: "currency", currency: "EUR" });
forms.number.label = "expando";
forms.numberText = forms.number.format(1234.5);
forms.date = new Intl.DateTimeFormat("en-US", { dateStyle: "medium", timeStyle: "short", timeZone: "UTC" });
forms.dateText = forms.date.format(0);
forms.plural = new Intl.PluralRules("en", { type: "ordinal" });
forms.collator = new Intl.Collator("en", { sensitivity: "base" });
forms.locale = new Intl.Locale("ja-Jpan-JP", { calendar: "japanese", hourCycle: "h23" });
forms.localeText = forms.locale.toString();
forms.segmenter = new Intl.Segmenter("en", { granularity: "word" });
if (typeof Temporal === "object") {
  forms.instant = Temporal.Instant.from("2026-12-14T10:00:00.123456789Z");
  forms.zoned = Temporal.ZonedDateTime.from("2026-03-08T01:30[America/Los_Angeles]");
  forms.duration = Temporal.Duration.from({ days: 1, hours: 2, milliseconds: 5 });
  forms.monthDay = Temporal.PlainMonthDay.from("--12-25");
  forms.temporalText = [forms.instant, forms.zoned, forms.duration, forms.monthDay].map(t => t.toString()).join();
}
forms.sideEffect = () => ++forms.effects;
class Options {
  #opts;
  constructor({ size = forms.sideEffect(), tags: [first] = [], "quoted key": quoted = 0 } = {}, label = forms.sideEffect(),
    ...[extra = forms.sideEffect()]) {
    this.#opts = { size, first, quoted, label, extra };
  }
  get opts() { return this.#opts; }
}
class Sub extends Options {
  #more;
  constructor(more = forms.sideEffect()) {
    super({ size: 1 }, "sub", "x");
    this.#more = more;
  }
  get more() { return this.#more; }
}
forms.options = new Options({ size: 2, tags: ["t"], "quoted key": 4 }, "L", "E");
forms.sub = new Sub(5);
forms.effectsAtSave = forms.effects;
// (task 3180d) arguments objects a closure holds after their call: a sloppy function's without
// parameters (mapped) with an expando, a strict one's (unmapped), a debounce wrapper's that a
// queued closure applies, and a call whose own `arguments` binding no closure names (a mapped
// object of a function with parameters, left out of the saved scope)
forms.sloppyArgs = (function () { var args = arguments; args.extra = "x"; return function () { return args; }; })(1, "two", { three: 3 });
forms.strictArgs = (function (a) { "use strict"; const args = arguments; return () => args; })("p", "q");
forms.debounce = (function (fn) {
  var pending = null;
  return function () { var context = this, args = arguments; pending = function () { return fn.apply(context, args); }; return pending; };
})(function (a, b) { return this.base + a + b; });
forms.debounced = forms.debounce.call({ base: 10 }, 2, 3);
forms.namesArguments = (function (p) { if (arguments.length !== 1) throw Error("setup"); return function () { return p; }; })("kept");
// (task 3180d) a sloppy scope's binding named with a word reserved only in strict code, and one
// with an underscore after its first character
forms.sloppyName = (function () { var interface = 0, snake_case = 1; return function () { snake_case++; return ++interface; }; })();
// (task 935e0) bindings no closure reads, in a scope a closure holds after its frame ended: the
// engine keeps them in the frame, not in the scope's object (saved as optimized out); in a function
// body, and in a global-level block with a class
forms.unaliased = (function () { let held = 0; let lost = { n: 1 }; lost.n++; const gone = lost.n; return () => held += gone - 1; })();
{ let blockHeld = 0; class BlockLost {} forms.blockClosure = () => ++blockHeld; forms.BlockLost = BlockLost; }
// (task 935e0) a closure in a scope the Debugger made up for a frame (optimizedOut): that of an
// async function suspended for good, whose bindings no closure reads
(async counter => { let p = new Promise(() => {}); forms.inSuspended = () => ++counter.n; await p; })({ n: 0 });
