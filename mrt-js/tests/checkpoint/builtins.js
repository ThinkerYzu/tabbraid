// The built-ins fixture's page script (task a6bb2): JS built-ins and function forms the realm walk
// saves since a6bb2. Views share one buffer; symbols are values, keys and a weak key; promises are
// settled, one rejection handled and one not; bound functions and proxies take page objects; const
// bindings stay const, in a function scope and in the global lexical scope. (task 10e9a) This
// comment's « é » makes the whole file non-ASCII text, whose source offsets are UTF-8 bytes.
const limit = 3;
let note = "lexical";
var builtins = {};
const bytes = new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]);
builtins.bytes = bytes;
builtins.halves = new Uint16Array(bytes.buffer, 2, 2);
builtins.view = new DataView(bytes.buffer, 4, 4);
builtins.bytes.label = "expando on a view";
builtins.wide = new BigInt64Array(2);
builtins.wide[1] = -5n;
builtins.gone = new ArrayBuffer(8);
builtins.goneView = new Uint8Array(builtins.gone);
builtins.moved = builtins.gone.transfer();
builtins.when = new Date(Date.UTC(2026, 11, 13, 1, 2, 3, 4));
builtins.never = new Date(NaN);
builtins.pattern = /a(b+)/gi;
builtins.pattern.lastIndex = 3;
builtins.sticky = new RegExp("x\\/y[\\d]", "yu");
builtins.failure = new TypeError("bad input", { cause: bytes });
builtins.failure.code = 7;
builtins.plain = new Error("plain");
delete builtins.plain.fileName;
builtins.boxes = [new Number(-0), new String("hey"), new Boolean(false), Object(Symbol.iterator), Object(12n)];
builtins.boxes[1].extra = "on a String";
const unique = Symbol("unique");
builtins.unique = unique;
builtins.anonymous = Symbol();
builtins.registered = Symbol.for("app.key");
builtins.keyed = { [unique]: "by unique", [Symbol.toStringTag]: "Keyed", [Symbol.for("app.key")]: 2, plain: unique };
Object.defineProperty(builtins.keyed, builtins.anonymous, { value: "hidden", enumerable: false });
builtins.huge = 123456789012345678901234567890n;
builtins.negative = -42n;
builtins.weakSymbols = new WeakMap([[unique, "weak by symbol"]]);
builtins.fulfilled = Promise.resolve({ ok: 1 });
builtins.handled = Promise.reject(builtins.failure);
builtins.handled.catch(() => {});
builtins.open = Promise.reject("not handled");
builtins.fulfilled.note = "expando on a promise";
builtins.rejections = [];
addEventListener("unhandledrejection", event => builtins.rejections.push(event.reason));
addEventListener("rejectionhandled", event => builtins.rejections.push("handled: " + event.reason));
builtins.bound = function (a, b) { return [this, a, b]; }.bind(builtins.keyed, 1);
builtins.boundTwice = builtins.bound.bind(null, 2);
builtins.trapped = new Proxy({ real: 1 }, { get(target, key) { return key === "magic" ? 42 : target[key]; } });
builtins.callable = new Proxy(function () { return "called"; }, {});
builtins.revoked = (() => {
  const revocable = Proxy.revocable({}, {});
  revocable.revoke();
  return revocable.proxy;
})();
builtins.boundProxy = builtins.callable.bind(null);
function makeConst() {
  const fixed = { n: 1 };
  let free = 0;
  return { fixed: () => fixed, bump: () => ++free, assign: () => { fixed = 2; } };
}
builtins.holder = makeConst();
builtins.holder.bump();
// Classes (task a6bb2, stage 2): a base and a derived class with super calls, static members, an
// accessor pair, a field, a static block, computed and symbol keys; a method held apart from its
// class; object-literal methods using super; a computed key in an object literal; a custom element.
class Base {
  constructor(n) { this.n = n; }
  describe() { return "base " + this.n; }
  static make(n) { return new this(n); }
  get double() { return this.n * 2; }
  set double(v) { this.n = v / 2; }
}
const tag = Symbol("tag");
class Derived extends Base {
  static count = 0;
  extra = "field";
  static { Derived.count = 10; }
  constructor(n) { super(n); Derived.count++; }
  describe() { return "derived/" + super.describe(); }
  [tag]() { return "tagged"; }
  [Symbol.iterator]() { return [this.n][Symbol.iterator](); }
  static create(n) { return super.make(n); }
}
builtins.instance = new Derived(4);
builtins.loneMethod = Derived.prototype.describe;
builtins.unnamedClass = class { hello() { return "anonymous"; } };
builtins.parent = { greet() { return "parent"; } };
builtins.child = { __proto__: builtins.parent, greet() { return "child+" + super.greet(); }, get loud() { return super.greet().toUpperCase(); } };
builtins.literalComputed = { ["comp" + "uted"]() { return 1; } };
customElements.define("x-builtin", class extends HTMLElement { constructor() { super(); this.made = true; } });
// Closures made by calls of methods, accessors, constructors, field initializers and static blocks,
// arrow functions using their call's `this`, members of classes the page no longer holds, two
// classes made from one text, and a binding not initialized yet (task ad7a0).
class Counter {
  step = 1;
  bump = () => (this.count += this.step);
  static made = 0;
  static { let base = 100; Counter.fromBase = () => base + Counter.made; }
  constructor(start) {
    const first = start;
    this.count = start;
    this.reset = () => { this.count = first; return this; };
    Counter.made++;
  }
  watch(label) { let calls = 0; return () => label + ":" + (++calls) + ":" + this.count; }
  get adder() { const self = this; return function (n) { return [self.count + n, this]; }; }
  static maker() { return () => new this(5); }
}
builtins.counter = new Counter(2);
builtins.watcher = builtins.counter.watch("w");
builtins.watcher();
builtins.adder = builtins.counter.adder;
builtins.maker = Counter.maker();
builtins.literalClosure = { base: 10, make(n) { let total = n; return () => (total += this.base); } }.make(1);
builtins.sloppyInLiteral = { m() { return function () { return this; }; } }.m();
builtins.orphans = (() => {
  const C = class { twice(n) { return n * 2 + this.k; } get one() { return 1; } };
  return [C.prototype.twice, Object.getOwnPropertyDescriptor(C.prototype, "one").get];
})();
builtins.twins = [0, 1].map(() => class { who() { return "twin"; } });
builtins.twinMethod = [0, 1].map(() => class { which() { return "second"; } })[1].prototype.which;
builtins.early = (() => { const read = () => late; return read; let late = 1; })();
// Weak references, a resizable buffer and its views, revoke functions, and array and string
// iterators part way (task ad7a0).
builtins.weakTarget = { held: "weakly" };
builtins.weak = new WeakRef(builtins.weakTarget);
builtins.weakSymbol = new WeakRef(unique);
builtins.growable = new ArrayBuffer(8, { maxByteLength: 8 });
new Uint8Array(builtins.growable).set([7, 9, 11, 13]);
builtins.tracking = new Uint8Array(builtins.growable, 1);
builtins.fixedPart = new Uint16Array(builtins.growable, 2, 1);
builtins.beyond = new DataView(builtins.growable, 4, 2);
builtins.growable.resize(3);
builtins.revocable = Proxy.revocable({ inside: 1 }, {});
builtins.spent = Proxy.revocable({}, {}).revoke;
builtins.spent();
builtins.entries = Array.from({ length: 64 }, (_, i) => i).entries();
builtins.entries.next();
builtins.finished = [1].values();
builtins.finished.next();
builtins.finished.next();
builtins.letters = "x\u{1F600}abcdefghijklmnopqrstuvwxyz"[Symbol.iterator]();
builtins.letters.next();
builtins.letters.next();
builtins.overTyped = new Uint8Array(64).keys();
builtins.overTyped.next();
// Private elements (task ad7a0, stage 3): fields, an accessor, methods and static fields of a base
// and a derived class, a static field initialized with an object, and a class with only a private
// method, whose instances carry only its brand.
class Account {
  #balance = 0;
  #log = [];
  static #count = 0;
  static #registry = new Map([["ready", true]]);
  constructor(owner) { this.owner = owner; Account.#count++; }
  get #summary() { return this.owner + ":" + this.#balance; }
  #record(n) { this.#log.push(n); }
  deposit(n) { this.#balance += n; this.#record(n); return this.#summary; }
  history() { return this.#log.slice(); }
  static count() { return Account.#count; }
  static registry() { return Account.#registry; }
  static has(o) { return #balance in o; }
}
class Savings extends Account {
  #rate;
  label = "savings";
  constructor(owner, rate) { super(owner); this.#rate = rate; }
  interest() { return this.deposit(this.#rate); }
}
builtins.account = new Account("ann");
builtins.account.deposit(5);
builtins.savings = new Savings("bob", 2);
builtins.savings.interest();
builtins.branded = new (class Brand { #secret() { return "branded"; } reveal() { return this.#secret(); } })();
// Class fields with computed keys (task ad7a0): instance fields keyed by a string and a symbol the
// class evaluated once, one with a private class's guard, and a static one.
let keyCalls = 0;
const fieldSymbol = Symbol("field");
class Keyed {
  [(keyCalls++, "dyn" + "amic")] = 1;
  [fieldSymbol] = "by symbol";
  static [(keyCalls++, "stat" + "ic")] = "static value";
  #hidden = 2;
  get hidden() { return this.#hidden; }
}
builtins.keyedInstance = new Keyed();
// A promise fulfilled with an object that became a thenable after (task ad7a0).
builtins.thenTarget = { n: 1 };
builtins.thenable = Promise.resolve(builtins.thenTarget);
builtins.thenTarget.then = function (resolve) { resolve("hijacked"); };
// Pending promises (task 06b7b): one nothing settles; one whose resolve and reject the page holds,
// with a `then` chain and a `catch` it does not hold; one with a rejection handler only its reaction
// holds; one resolved to that one (its spent resolve held); one resolved to a page thenable, whose
// `then` holds the live resolve the engine gave it; and a whenDefined promise with a reaction. The
// restored pages settle them (verify_pending_promises).
const pending = builtins.pending = { log: [] };
pending.forever = new Promise(() => {});
pending.held = new Promise((resolve, reject) => { pending.resolve = resolve; pending.reject = reject; });
pending.chain = pending.held.then(v => { pending.log.push("then " + v); return v * 2; }).then(v => { pending.log.push("then2 " + v); });
pending.caught = pending.held.catch(() => pending.log.push("wrong catch"));
pending.second = new Promise((resolve, reject) => { pending.rejectSecond = reject; });
pending.second.then(() => pending.log.push("wrong then"), e => pending.log.push("rejected " + e));
pending.follower = new Promise(resolve => { pending.spentResolve = resolve; resolve(pending.second); });
pending.thenable = { then(onFulfilled) { pending.adopt = onFulfilled; } };
pending.adopted = new Promise(resolve => resolve(pending.thenable));
pending.defined = customElements.whenDefined("x-later");
pending.defined.then(c => pending.log.push("defined " + c.name));
// (task 0dc13) Every kind of value in a shaped object and in a dense array's elements: the loader
// gives restore.js numbers, strings and booleans bare and the others tagged (slots.rs).
builtins.mixed = { u: undefined, z: null, t: true, f: false, n: 1.5, big: 2 ** 60, neg: -0, nan: NaN, inf: -Infinity,
  s: "\u00e9\u2028\"", empty: "", surrogate: "a\ud800", n12: 12n, sym: Symbol.iterator, reg: Symbol.for("app.key"), fn: Math.max, self: null };
builtins.mixed.self = builtins.mixed;
builtins.mixedList = Object.values(builtins.mixed);
// (task d1db6) A standard class the engine made for itself after the baseline: on a page without the
// bridge no RangeError is made until the engine throws one. Its prototype, changed through the error,
// is saved as a change to a built-in made after the baseline.
try {
  new Array(-1);
} catch (e) {
  builtins.engineError = e;
  Object.getPrototypeOf(e).late = 7;
}
