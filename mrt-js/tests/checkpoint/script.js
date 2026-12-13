// The script fixture's page script (task ed86e): ordinary page code the realm walk saves. Closures
// share mutable bindings in a strict function scope and in the global lexical scope; objects are
// reached by several names; weak and strong collections hold them; built-ins are referenced.
let total = 0;
var registry = new WeakMap();
function makeCounter(step) {
  "use strict";
  let count = 0;
  const shared = { hits: 0 };
  const inc = () => { count += step; shared.hits++; total++; return count; };
  return { inc, get: function () { return count; }, shared };
}
var counters = { a: makeCounter(2), b: makeCounter(5) };
counters.alias = counters.a;
counters.list = [counters.a.inc, counters.b.inc, 3, "x", null, undefined, -0, NaN];
counters.list[12] = "sparse";
registry.set(counters.a, { label: "a", buffer: new ArrayBuffer(16) });
registry.set(counters.b.shared, "b-shared");
{
  // Only the WeakMap holds this key: the entry goes with the first GC and is not saved.
  const temporary = {};
  registry.set(temporary, "garbage");
}
var lookup = new Map([[counters.a, "first"], ["key", counters.b]]);
var seen = new WeakSet([counters.b]);
var tags = new Set([counters.a.inc, 7]);
var push = Array.prototype.push;
// An interface and a standard class the page made after its baseline.
var Button = HTMLButtonElement;
var Format = Intl.NumberFormat;
var frozen = Object.freeze({ inner: { deep: [1, 2] } });
Object.defineProperty(counters, "hidden", { value: "not enumerable", enumerable: false });
Object.defineProperty(counters, "doubled", { get: function () { return counters.a.get() * 2; }, configurable: true });
// An expando on a node reflector: a root the C++ wrapper cache holds.
document.body.counters = counters;
counters.a.inc();
counters.a.inc();
counters.b.inc();
counters.expected = counters.a.get();
// The root the address hook reads: a closure and a buffer.
checkpointRoot = { update: counters.a.inc, buffer: registry.get(counters.a).buffer };
