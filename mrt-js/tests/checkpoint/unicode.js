builtins.late = (() => { let n = 0; const next = () => ++n; const word = "héllo 😀"; return { next, word }; })();
// The built-ins fixture's second script (task 10e9a): closures, classes and methods in a script with
// non-ASCII text — é, ü, 中文 and 😀 (a surrogate pair) — before them and inside them. The first line
// has its closures before any such text in the source. (Non-ASCII binding names are saved since task
// 602f2: forms.js has them.)
const greet = (() => {
  let calls = 0;
  return name => "¡hola, " + name + "! 👋 " + ++calls;
})();
builtins.greet = greet;
function tally(label) {
  let count = 0;
  return function bump() { count += 1; return label + "·" + count; };
}
builtins.tally = tally("ü");
class Cafe {
  #served = 0;
  static menu = "☕ 中文";
  constructor(owner) { this.owner = owner; }
  serve(what = "café") {
    const served = ++this.#served;
    const pour = () => served + " × " + what;
    return pour();
  }
  get served() { return this.#served; }
}
builtins.café = new Cafe("zoë");
builtins.serve = Cafe.prototype.serve;
builtins.cafeClass = Cafe;
builtins.pourer = (() => { const cafe = new Cafe("ann"); return () => cafe.serve("thé"); })();
builtins.literal = { name: "naïve", greet() { const name = this.name; return () => "→ " + name; } }.greet.call({ name: "naïve" });
