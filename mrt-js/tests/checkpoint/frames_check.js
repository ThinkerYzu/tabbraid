// The frames fixture's checks (task 5da5c), on the source before its save and on each restored page:
// frame topology and WindowProxy identity, the frames' documents and URLs, origin, window names,
// objects and functions of each frame's realm, the frames' own scripts' state, and listeners of both
// realms. Each check advances the frame's counter once.
{
  const fx = framesFixture;
  const assert = (condition, what) => { if (!condition) throw new Error("frames check: " + what); };
  const inner = document.getElementById("inner"), blank = document.getElementById("blank");
  assert(frames.length === 2 && window.length === 2, "frames.length");
  assert(frames[0] === inner.contentWindow && window[0] === frames[0] && frames[1] === blank.contentWindow && fx.held === frames[1],
    "WindowProxy identity");
  assert(frames[0].frameElement === inner && frames[1].frameElement === blank && frames[0].parent === window && frames[0].top === window,
    "frame element, parent, top");
  assert(frames[0].document.URL === "about:srcdoc" && frames[1].document.URL === "about:blank", "document URLs");
  // (task d85058a3) the srcdoc frame's base URL is the page's; the blank frame lost it with its <base>
  assert(frames[0].document.baseURI === document.baseURI && fx.blankBases.join() === "about:blank,about:blank" &&
    frames[1].document.baseURI === "about:blank", "base URLs: " + frames[0].document.baseURI + ", " + frames[1].document.baseURI);
  assert(inner.contentDocument === frames[0].document && frames[0].document.getElementById("p").textContent === "in frame",
    "frame document");
  // (task 65c24) each frame's load state: the srcdoc frame's document has loaded, the blank frame has
  // had no document but its first, which is complete from the start
  assert(frames[0].document.readyState === "complete" && frames[1].document.readyState === "complete",
    "readyState: " + frames[0].document.readyState + ", " + frames[1].document.readyState);
  assert(frames[0].__mrt.holdsDocument() && !frames[1].__mrt.holdsDocument(), "which frame loaded a document");
  assert(frames[0].__mrt.blockOnload("check").name === "unblockNothing", "the srcdoc frame's load event has fired");
  assert(frames[0].origin === window.origin && frames[1].origin === window.origin, "origin");
  assert(frames[0].name === "renamed" && frames.renamed === frames[0] && frames[1].name === "", "window names");
  // the counter closes over the frame's var; the frame's global let
  assert(fx.next === frames[0].next && fx.next() === fx.expected++, "frame function state");
  assert(frames[0].eval("typeof state === 'object' && Array.isArray(state.seen)"), "frame global let");
  assert(Object.getPrototypeOf(fx.next) === frames[0].Function.prototype && fx.next instanceof frames[0].Function &&
    !(fx.next instanceof Function), "function realm");
  assert(fx.made(4) === 8 && fx.made instanceof frames[1].Function && !(fx.made instanceof Function), "blank frame function");
  assert(Array.isArray(fx.frameArray) && fx.frameArray instanceof frames[1].Array && !(fx.frameArray instanceof Array) &&
    fx.frameArray.join() === "1,2,3", "array realm");
  // (task 15e1b) the frame's changed built-in, in its realm only
  assert(fx.frameArray.frameLast() === 3 && typeof frames[1].Array.prototype.frameLast === "function" &&
    !("frameLast" in Array.prototype) && fx.frameArray.frameLast instanceof frames[1].Function, "frame's changed built-in");
  assert(frames[1].data === fx.data && fx.data.fromTop === 1 && fx.data instanceof Object, "page object on a frame window");
  // (task b66ab270) the controls' values and selection, read by both windows' members
  for (const box of fx.controls) for (const win of [window, frames[0]]) {
    const [input, area, output, range] = box.children;
    const get = (el, name, key) => Object.getOwnPropertyDescriptor(win[name].prototype, key).get.call(el);
    const got = [get(input, "HTMLInputElement", "value"), get(input, "HTMLInputElement", "selectionStart"), get(input, "HTMLInputElement", "selectionEnd"),
      get(area, "HTMLTextAreaElement", "value"), get(output, "HTMLOutputElement", "value"), get(output, "HTMLOutputElement", "defaultValue"),
      get(range, "HTMLInputElement", "value")].join();
    assert(got === "typed,1,3,typed,typed,x,40", "control values: " + got);
  }
  // ports (task 5da5c): each of its window's realm; the channels keep them; nothing delivered yet
  assert(fx.channel.port1 instanceof MessagePort && frames[0].port instanceof frames[0].MessagePort &&
    !(frames[0].port instanceof MessagePort) && fx.waiting.port1 instanceof MessagePort, "port realms");
  assert(fx.channel.port1 === fx.channel.port1 && fx.waiting.port2 === fx.waiting.port2 && typeof fx.channel.port1.onmessage === "function",
    "channel ports");
  assert(!fx.log.includes("p1:hello"), "port message delivered early");
  // the port shipped to the frame is dead here: a message on it goes nowhere, start() does nothing
  fx.channel.port2.postMessage("lost");
  fx.channel.port2.start();
  // the frame's listener and the page's, in order
  fx.log.length = 0;
  frames[0].eval("state.seen.length = 0");
  frames[0].document.getElementById("p").click();
  assert(frames[0].eval("state.seen.join()") === "frame:click" && fx.log.join() === "top listener", "listeners: " + fx.log.join());
  fx.log.length = 0;
}
