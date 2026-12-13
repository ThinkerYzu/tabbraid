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
  assert(inner.contentDocument === frames[0].document && frames[0].document.getElementById("p").textContent === "in frame",
    "frame document");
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
  assert(frames[1].data === fx.data && fx.data.fromTop === 1 && fx.data instanceof Object, "page object on a frame window");
  // the frame's listener and the page's, in order
  fx.log.length = 0;
  frames[0].eval("state.seen.length = 0");
  frames[0].document.getElementById("p").click();
  assert(frames[0].eval("state.seen.join()") === "frame:click" && fx.log.join() === "top listener", "listeners: " + fx.log.join());
  fx.log.length = 0;
}
