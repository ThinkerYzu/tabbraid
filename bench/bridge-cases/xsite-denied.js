// What xsite-denied.html and its frames share: what window `win`, called `who`, denies to this one.
// An error is "mine" if it is of this window's realm.
const denied = f => { try { return "gives " + typeof f(); } catch (e) { return `${e.name} ${e.code} ${e instanceof DOMException ? "mine" : "not mine"}`; } };
function look(lines, who, win) {
  if (denied(() => win.document) === "gives object") { lines.push(who + " is of my origin"); return; }
  const say = (what, f) => lines.push(`${who} ${what}: ${denied(f)}`);
  say("get document", () => win.document);
  say("get foo", () => win.foo);
  say("get past the end", () => win[99]);
  say("set foo", () => { win.foo = 1; });
  say("set length", () => { win.length = 1; });
  say("foo in", () => "foo" in win);
  say("document in", () => "document" in win);
  say("99 in", () => 99 in win);
  // (what every ordinary object inherits)
  for (const name of ["toString", "valueOf", "constructor", "hasOwnProperty", "__proto__"]) {
    say("get " + name, () => win[name]);
    say(name + " in", () => name in win);
  }
  lines.push(`${who} allowed: ${["postMessage", "closed", "location", "then", Symbol.toStringTag].map(name => name in win)}`);
  const where = win.location;
  say("get location.href", () => where.href);
  say("get location.foo", () => where.foo);
  say("set location.foo", () => { where.foo = 1; });
  say("set location.hash", () => { where.hash = "a"; });
  say("foo in location", () => "foo" in where);
  say("hash in location", () => "hash" in where);
  say("get location.toString", () => where.toString);
  say("toString in location", () => "toString" in where);
  lines.push(`${who} location allowed: ${["href", "replace", "then", Symbol.toStringTag].map(name => name in where)}`);
  // (an invalid URL navigates nothing)
  say("set location.href to a bad URL", () => { where.href = "http://a b/"; });
  say("location.replace of a bad URL", () => where.replace("http://a b/"));
  say("set location to a bad URL", () => { win.location = "http://a b/"; });
  // Of the symbols, only three can be read (as undefined) and are there for `in`: @@toStringTag, @@hasInstance and
  // @@isConcatSpreadable.
  for (const [what, object] of [["window", win], ["location", where]]) {
    for (const symbol of [Symbol.toStringTag, Symbol.hasInstance, Symbol.isConcatSpreadable, Symbol.iterator, Symbol.toPrimitive, Symbol.unscopables, Symbol("own")]) {
      say(`${what} get ${String(symbol)}`, () => object[symbol]);
      say(`${what} ${String(symbol)} in`, () => { if (!(symbol in object)) throw new RangeError("absent"); });
    }
    say(`${what} as a string`, () => `${object}`);
    say(`${what} in console.log`, () => { console.log(object); console.log("%s", object); });
    say(`${what} spread`, () => [...object]);
    say(`${what} in concat`, () => [].concat(object));
    say(`${what} tag`, () => { if (Object.prototype.toString.call(object) !== "[object Object]") throw new RangeError("another tag"); });
  }
}
