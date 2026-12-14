// The built-ins fixture's page script (task a6bb2): JS built-ins and function forms the realm walk
// saves since a6bb2. Views share one buffer; symbols are values, keys and a weak key; promises are
// settled, one rejection handled and one not; bound functions and proxies take page objects; const
// bindings stay const, in a function scope and in the global lexical scope.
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
