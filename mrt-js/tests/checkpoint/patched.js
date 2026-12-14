// The changed built-ins fixture (task 15e1b): a page that adds to, replaces, deletes and freezes
// built-ins, as polyfills, wrappers and ad scripts do. patched_check.js checks them on the restored
// page. The wrapper of Function.prototype.toString holds the original, which the restore must find
// at its old place on the fresh page.
{
  const originalToString = Function.prototype.toString;
  let calls = 0;
  Function.prototype.toString = function toString() {
    calls++;
    return originalToString.call(this);
  };
  Math.clamp2 = function clamp2(x, lo, hi) { return Math.min(Math.max(x, lo), hi); };
  // an alias with the same name and kind as the property it replaces: changed by identity only
  Math.maxAlias = Math.max;
  Array.prototype.toString = Object.prototype.toString;
  Object.defineProperty(Array.prototype, "last", { get() { return this[this.length - 1]; }, configurable: true });
  Array.prototype.held = 1;
  const mine = Symbol("mine");
  Array.prototype[mine] = 7;
  Array.prototype[Symbol.for("tag")] = "registered";
  delete String.prototype.trimLeft;
  Object.freeze(Reflect);
  // the window's own seed properties: one replaced by a wrapper of the original, one deleted
  const originalParseFloat = parseFloat;
  globalThis.parseFloat = function parseFloat(text) { return originalParseFloat(text) * 2; };
  delete globalThis.escape;
  // expandos on the window's Location and History (task 0f663 refused them)
  location.expando = { n: 1 };
  history.expando = 2;
  // an expando on a built-in the page keeps after taking it off its place
  originalToString.mark = "original";
  // (task d1db6) changes to built-ins made after the baseline before they were named: a traversal
  // interface made through a TreeWalker (its group named later), CSSStyleProperties through an
  // element's style (named below), and an expando on scheduler, an object the window makes once
  Object.getPrototypeOf(document.createTreeWalker(document)).late4 = 4;
  Object.getPrototypeOf(document.createElement("p").style).late5 = function late5() { return 5; };
  scheduler.late6 = 6;
  // (task b9d00) changes to interfaces made after the baseline: a lazy name, an HTML element
  // interface first named, a lazy group's member
  CSSStyleProperties.prototype.late1 = function late1() { return 1; };
  HTMLDialogElement.prototype.late2 = function late2() { return 2; };
  Range.prototype.late3 = 3;
  globalThis.patched = { originalToString, originalParseFloat, mine, count: () => calls, seen: 0 };
}
