// Check the changed built-ins fixture (patched.js) on a page: the source or a restored one. Throws on
// the first difference. Each check reads Function.prototype.toString through the wrapper, whose count
// goes on from the last check's.
{
  const p = patched;
  const fail = what => { throw new Error("patched: " + what); };
  if (Function.prototype.toString === p.originalToString || Function.prototype.toString.name !== "toString") fail("wrapper");
  if (p.originalToString.mark !== "original") fail("original's expando");
  if (!p.originalToString.call(Math.max).includes("[native code]")) fail("original toString");
  const before = p.count();
  if (before < p.seen) fail("count went back");
  // (String() reaches the wrapper too, through the function's toString)
  if (!String(function f() {}).includes("function f")) fail("String(fn)");
  (function g() {}).toString();
  if (p.count() !== before + 2) fail("wrapper not called: " + before + " " + p.count());
  p.seen = p.count();
  if (Math.clamp2(5, 0, 3) !== 3 || Math.clamp2(-1, 0, 3) !== 0) fail("clamp2");
  if (Math.maxAlias !== Math.max) fail("maxAlias");
  if ([1, 2].toString() !== "[object Array]") fail("Array toString");
  if ([1, 2, 3].last !== 3 || [].held !== 1) fail("Array.prototype additions");
  if ([][p.mine] !== 7 || [][Symbol.for("tag")] !== "registered") fail("symbol keys");
  if ("trimLeft" in String.prototype || "  x".trimStart() !== "x") fail("trimLeft");
  if (!Object.isFrozen(Reflect) || typeof Reflect.ownKeys !== "function") fail("frozen Reflect");
  if (parseFloat("1.5") !== 3 || p.originalParseFloat("1.5") !== 1.5) fail("parseFloat");
  if ("escape" in globalThis || typeof unescape !== "function") fail("escape");
  if (location.expando.n !== 1 || history.expando !== 2) fail("Location and History expandos");
  // (task b9d00) the interfaces made after the baseline, with their changes
  if (CSSStyleProperties.prototype.late1() !== 1 || document.createElement("dialog").late2() !== 2 ||
      document.createRange().late3 !== 3 || typeof Range.prototype.setStart !== "function") fail("interfaces made after the baseline");
  // (task d1db6) and those changed before they were named
  if (TreeWalker.prototype.late4 !== 4 || document.createTreeWalker(document).late4 !== 4 || document.body.style.late5() !== 5 ||
      CSSStyleProperties.prototype.late5 !== document.body.style.late5 || scheduler.late6 !== 6 ||
      typeof scheduler.postTask !== "function") fail("built-ins changed before they were named");
  // the runtime still works over the changed built-ins
  if (document.createElement("div").tagName !== "DIV" || [3, 1, 2].sort().join() !== "1,2,3") fail("runtime");
}
