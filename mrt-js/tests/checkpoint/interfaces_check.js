// The interfaces fixture's check (task b7da4), on the source page and on each restored one: the
// groups made on first use are there and work, the held class is the window's, the Blob kept its
// bytes, and the window's objects made on first use are made again. Each held object is still of its
// interface (its members' receiver checks pass) with the state the fixture gave it; the checks do
// not change it, so every check sees the same.
{
  const fx = interfacesFixture;
  const fail = what => { throw Error("interfaces fixture: " + what); };
  if (fx.streams !== ReadableStream || typeof ReadableStreamDefaultReader !== "function") fail("held stream class");
  const reader = new fx.streams({ start(c) { c.enqueue(1); c.close(); } }).getReader();
  if (!(reader instanceof ReadableStreamDefaultReader)) fail("stream reader");
  const bytes = new TextEncoder().encode("\u00e9");
  if (bytes.length !== 2 || bytes[0] !== 0xc3 || new TextDecoder().decode(bytes) !== "\u00e9") fail("encoders");
  if (!(fx.blob instanceof Blob) || fx.blob.size !== 6 || fx.blob.type !== "text/plain") fail("blob " + fx.blob.size);
  if (!(crypto.subtle instanceof SubtleCrypto) || crypto.subtle !== crypto.subtle) fail("crypto.subtle");
  if (!(indexedDB instanceof IDBFactory) || indexedDB !== indexedDB) fail("indexedDB");
  if (!(new TaskController().signal instanceof TaskSignal)) fail("scheduler");
  if (typeof Animation !== "function" || typeof KeyframeEffect !== "function") fail("animations");
  // the URL and its [SameObject] searchParams, which write through to it
  if (!(fx.url instanceof URL) || fx.url.href !== "http://localhost:8000/a/b?x=1&y=2&z=3#frag") fail("URL " + fx.url.href);
  if (fx.url.searchParams !== fx.params || fx.params.get("z") !== "3" || fx.url.origin !== "http://localhost:8000") fail("searchParams");
  if (fx.url.pathname !== "/a/b" || fx.url.hash !== "#frag" || String(fx.url) !== fx.url.href) fail("URL parts");
  if (!(fx.query instanceof URLSearchParams) || fx.query.toString() !== "p=1&q=two" || fx.query.size !== 2) fail("URLSearchParams");
  if (!(fx.headers instanceof Headers) || fx.headers.get("content-type") !== "text/plain" || fx.headers.get("x-many") !== "a, b") fail("Headers");
  if ([...fx.headers.keys()].join() !== "content-type,x-many") fail("Headers order");
  if (!(fx.form instanceof FormData) || fx.form.get("name") !== "value" || [...fx.form.keys()].join() !== "name,file") fail("FormData");
  const file = fx.form.get("file");
  if (!(file instanceof File) || file.name !== "a.txt" || file.size !== 3 || file.lastModified !== 5) fail("FormData file");
  if (!(fx.encoder instanceof TextEncoder) || fx.encoder.encode("h").join() !== "104" || fx.encoder.encoding !== "utf-8") fail("TextEncoder");
  if (!(fx.decoder instanceof TextDecoder) || !fx.decoder.fatal || fx.decoder.ignoreBOM || fx.partial !== "h") fail("TextDecoder");
  if (fx.counts.highWaterMark !== 4 || fx.counts.size() !== 1 || !(fx.counts instanceof CountQueuingStrategy)) fail("CountQueuingStrategy");
  if (fx.lengths.highWaterMark !== 16 || fx.lengths.size(new Uint8Array(7)) !== 7) fail("ByteLengthQueuingStrategy");
  // the rects' and points' state in the runtime's tables
  if (!(fx.rect instanceof DOMRect) || JSON.stringify(fx.rect) !== '{"x":1,"y":2,"width":30,"height":4,"top":2,"right":31,"bottom":6,"left":1}') fail("DOMRect " + JSON.stringify(fx.rect));
  if (fx.readOnly instanceof DOMRect || !(fx.readOnly instanceof DOMRectReadOnly) || fx.readOnly.right !== 4 || fx.readOnly.top !== -2) fail("DOMRectReadOnly");
  try { Object.getOwnPropertyDescriptor(DOMRect.prototype, "x").set.call(fx.readOnly, 1); fail("read-only rect set"); } catch (e) { if (!(e instanceof TypeError)) throw e; }
  if (!(fx.point instanceof DOMPoint) || JSON.stringify(fx.point) !== '{"x":1,"y":2,"z":3,"w":2}') fail("DOMPoint " + JSON.stringify(fx.point));
  if (!(fx.quad instanceof DOMQuad) || fx.quad.p2 !== fx.quadPoint || fx.quad.p2.x !== 10 || fx.quad.p3.y !== 10) fail("DOMQuad");
  if (JSON.stringify(fx.quad.getBounds()) !== '{"x":0,"y":0,"width":10,"height":10,"top":0,"right":10,"bottom":10,"left":0}') fail("DOMQuad bounds " + JSON.stringify(fx.quad.getBounds()));
  // the readers: their state, listeners and handler, and the one never used
  if (!(fx.reader instanceof FileReader) || fx.reader.readyState !== 2 || fx.reader.result !== "h\u00e9llo" || fx.reader.error !== null) fail("FileReader");
  if (fx.readerLog.join() !== "load h\u00e9llo,loadend" || typeof fx.reader.onload !== "function") fail("FileReader events " + fx.readerLog);
  if (fx.idleReader.readyState !== 0 || fx.idleReader.result !== null) fail("idle FileReader");
  // the window's attribute objects, the same objects as the window's
  if (fx.perf !== performance || fx.now !== performance.now || typeof fx.now() !== "number") fail("performance");
  if (fx.nav !== navigator || fx.screen !== screen || fx.crypto !== crypto || fx.storage !== localStorage) fail("window attributes");
  if (fx.crypto.getRandomValues(new Uint8Array(4)).length !== 4) fail("crypto");
  // the past names map: the renamed control by its old name
  if (fx.pastForm.pn !== fx.pastControl || fx.pastForm.renamed !== fx.pastControl || fx.pastControl.name !== "renamed") fail("past names");
  // (task fddfa) the form-associated custom element: its form owner, its internals' state, and the
  // callbacks, called for a change made now and undone
  const fi = fx.face.internals;
  if (!(fi instanceof ElementInternals) || fi.form !== fx.faceForm || fx.faceForm.elements[1] !== fx.face) fail("ElementInternals form");
  if (fi.validationMessage !== "bad" || !fi.validity.badInput || fi.validity !== fx.faceValidity || fi.validity.valid || fi.willValidate) fail("ElementInternals validity");
  // (task 4b303) what a reload would give the parser's controls back
  const kept = __mrt.windowStates().replace(/^.*"controls":/, "");
  if (kept !== '{"=input:>f0>0>kept":{"value":"typed"},"=input:hidden>f0>2>kept":{"value":"set"},"=button>f0>3>kept":{"disabled":false},"=select>d4>":{"indices":[],"values":["2"]}}}') fail("kept states " + kept);
  // (task 74e5d) the arena's copy of the states, and changes of them after the load
  if (!fx.face.matches(":state(on)")) fail(":state()");
  fi.states.add("later");
  if (!fx.face.matches(":state(later)") || !fi.states.delete("later") || fx.face.matches(":state(later)")) fail(":state() after a change");
  if (fi.states !== fx.faceStates || [...fi.states].join() !== "on" || fi.ariaLabel !== "label" || fi.role !== null) fail("ElementInternals states");
  if (!fx.face.matches(":disabled")) fail("x-face disabled");
  try { fx.face.attachInternals(); fail("attachInternals twice"); } catch (e) { if (e.name !== "NotSupportedError") throw e; }
  if (fx.face.calls.join() !== "form,disabled true") fail("x-face callbacks " + fx.face.calls);
  fx.faceForm.firstChild.disabled = false;
  if (!fx.face.matches(":invalid") || !fi.willValidate) fail("x-face invalid");
  fx.faceForm.reset(); fx.faceForm.firstChild.disabled = true; fx.face.setAttribute("form", ""); fx.face.removeAttribute("form");
  if (fx.face.calls.splice(2).join() !== "disabled false,reset,disabled true,none,form") fail("x-face callbacks after");
  // (task 035a0) the misplaced form's control and image
  if (fx.tableForm.firstChild || fx.tableForm.length !== 1 || fx.tableForm.elements[0].form !== fx.tableForm || fx.tableForm.cell !== fx.tableForm.elements[0] || !(fx.tableForm.pic instanceof HTMLImageElement)) fail("form in a table");
  // the requests' internal requests and the response's state (bodies are read in the last check)
  const rq = fx.request, cp = fx.copy, rs = fx.response;
  if (!(rq instanceof Request) || rq.url !== "http://localhost:8000/api?x=1" || rq.method !== "POST" || rq.mode !== "same-origin") fail("Request " + rq.url);
  if (rq.headers.get("x-req") !== "1" || rq.headers !== rq.headers || rq.cache !== "default") fail("Request headers");
  if (!(cp instanceof Request) || cp.url !== rq.url || cp.method !== "POST" || cp.cache !== "no-store" || cp.headers.get("x-req") !== "1") fail("Request copy");
  if (!(rs instanceof Response) || rs.status !== 201 || !rs.ok || rs.statusText !== "Made" || rs.headers.get("content-type") !== "application/json") fail("Response");
  if (rs.bodyUsed || !rq.bodyUsed || cp.bodyUsed) fail("bodies used");
  if (!fx.readResponse.bodyUsed || fx.readResponse.body !== fx.readBody || !fx.readBody.locked) fail("a body that was read");
  try { fx.readResponse.clone(); fail("clone of a body that was read"); } catch (e) { if (!/already been consumed/.test(e.message)) throw e; }
  if (fx.runtimeLog.length) fail("runtime tasks ran before their time: " + fx.runtimeLog);
  if (!(fx.orphan instanceof Promise) || !(fx.orphanChain instanceof Promise) || fx.orphan === fx.orphanChain) fail("pending then results");
  // (task cdad1) the objects the window makes once, the same objects as the window's
  const m = fx.made;
  if (m.subtle !== crypto.subtle || m.sched !== scheduler || m.locks !== navigator.locks || m.tt !== trustedTypes ||
      m.perms !== navigator.permissions || m.storageManager !== navigator.storage || m.activation !== navigator.userActivation) fail("objects made once");
  if (!(m.locks instanceof LockManager) || !(m.tt instanceof TrustedTypePolicyFactory) || !(m.sched instanceof Scheduler) ||
      !(m.perms instanceof Permissions) || !(m.storageManager instanceof StorageManager)) fail("objects made once: interfaces");
  if (m.fonts !== document.fonts) fail("document.fonts identity");
  if (!(m.fonts instanceof FontFaceSet) || m.fonts.status !== "loaded") fail("FontFaceSet");
  if (m.fontsCheck !== document.fonts.check || m.fontsCheck.call(m.fonts, "1em serif") !== true) fail("FontFaceSet check");
  // (task 4881e)
  const faces = [...document.fonts];
  if (faces.length !== 2 || faces[0] !== fx.loadedFace || faces[1] !== fx.idleFace || document.fonts.size !== 2 ||
      !document.fonts.has(fx.idleFace) || document.fonts.has(fx.badFace)) fail("FontFaceSet faces");
  if (!(fx.loadedFace instanceof FontFace) || fx.loadedFace.status !== "loaded" || fx.loadedFace.family !== "Kept Face" ||
      fx.loadedFace.weight !== "bold" || fx.loadedFace.loaded !== fx.loadedFace.load()) fail("FontFace loaded");
  if (fx.idleFace.status !== "unloaded" || fx.idleFace.family !== "Idle" || fx.badFace.status !== "error" ||
      fx.badFace.family !== "" || fx.badFace.style !== "normal") fail("FontFace status");
  // (task 49a34)
  if (CSS.highlights !== fx.highlights || !(fx.highlights instanceof HighlightRegistry) || fx.highlights.size !== 1 ||
      fx.highlights.get("kept") !== fx.highlight) fail("CSS.highlights");
  if (!(fx.highlight instanceof Highlight) || fx.highlight.size !== 2 || [...fx.highlight][0] !== fx.highlightRange ||
      !([...fx.highlight][1] instanceof StaticRange) || fx.highlight.priority !== 3 || fx.highlight.type !== "spelling-error") fail("Highlight");
  if (!(fx.transition instanceof ViewTransition) || fx.transition.types !== fx.transition.types || !(fx.transition.types instanceof ViewTransitionTypeSet) ||
      [...fx.transition.types].join() !== "two" || !(fx.transition.finished instanceof Promise) || document.activeViewTransition !== null ||
      fx.transitionLog.join() !== "AbortError,update,finished") fail("ViewTransition " + fx.transitionLog);
  if (!(fx.mql instanceof MediaQueryList) || fx.mql.media !== "(min-width: 1px)" || fx.mql.matches !== true || matchMedia("print").matches) fail("MediaQueryList");
  if (typeof fx.mql.onchange !== "function" || fx.mqlLog.length) fail("MediaQueryList handler");
  const entries = performance.getEntries().filter(e => e !== fx.navigation).map(e => e.name + ":" + e.entryType + ":" + e.startTime + ":" + e.duration).join();
  if (entries !== "b:mark:2:0,ab:measure:2:3,a:mark:5:0") fail("performance entries " + entries);
  if (performance.getEntriesByName("a")[0] !== fx.markA || !(fx.markA instanceof PerformanceMark) || fx.markA.detail !== fx.markA.detail ||
      fx.markA.detail.k[0] !== 1) fail("performance mark");
  if (performance.getEntriesByType("navigation")[0] !== fx.navigation || !(fx.navigation instanceof PerformanceNavigationTiming) ||
      fx.navigation.serverTiming !== fx.serverTiming) fail("navigation entry");
  // (a time that had not come when the fixture ran may have come since)
  for (const [name, was] of Object.entries(fx.navigationJSON)) {
    if (was && name !== "serverTiming" && fx.navigation[name] !== was) fail(`navigation entry's ${name}: ${fx.navigation[name]}, was ${was}`);
  }
  // (task cdad1) the video's text track and cue, its MediaSource, a TimeRanges
  const v = fx.video, tr = fx.track;
  if (v.textTracks.length !== 1 || v.textTracks[0] !== tr || !(v.textTracks instanceof TextTrackList)) fail("textTracks");
  if (!(tr instanceof TextTrack) || tr.kind !== "subtitles" || tr.label !== "en" || tr.language !== "en-US" || tr.mode !== "hidden") fail("TextTrack");
  if (tr.cues.length !== 1 || tr.cues[0] !== fx.cue || tr.cues.getCueById("c1") !== fx.cue || !(tr.cues instanceof TextTrackCueList)) fail("cues");
  if (!(fx.cue instanceof VTTCue) || fx.cue.track !== tr || fx.cue.text !== "hello" || fx.cue.startTime !== 1 || fx.cue.endTime !== 2) fail("VTTCue");
  if (fx.trackLog.join() !== "addtrack en,sourceopen") fail("media events " + fx.trackLog);
  const ms = fx.mediaSource;
  if (!(ms instanceof MediaSource) || ms.readyState !== "open" || v.src !== fx.mediaURL || ms.sourceBuffers.length !== 1) fail("MediaSource " + ms.readyState);
  const sb = fx.media.sourceBuffer;
  if (!(sb instanceof SourceBuffer) || ms.sourceBuffers[0] !== sb || ms.activeSourceBuffers.length !== 1 ||
      sb.updating !== !!fx.runtimeLog.appending || sb.mode !== "segments") fail("SourceBuffer");
  if (!(fx.buffered instanceof TimeRanges) || fx.buffered.length !== 0) fail("TimeRanges");
  // (task 23270) the adopted lists: the same proxy, an Array, its sheets, and their style applied
  const shadowP = fx.adoptedRoot.querySelector("p");
  if (document.adoptedStyleSheets !== fx.adoptedList || !Array.isArray(fx.adoptedList) || fx.adoptedList[0] !== fx.adoptedSheet ||
      fx.adoptedRoot.adoptedStyleSheets !== fx.adoptedRoot.adoptedStyleSheets || fx.readRoot.adoptedStyleSheets.length !== 0) fail("adoptedStyleSheets");
  if (fx.adoptedList.length !== 1) fail("adopted list length " + fx.adoptedList.length);
  const shadowList = fx.adoptedRoot.adoptedStyleSheets;
  if (shadowList.length !== 2 || shadowList[0] !== fx.adoptedSheet || shadowList[1] !== fx.shadowSheet) fail("shadow root's adopted sheets");
  if (getComputedStyle(document.querySelector("h1")).color !== "rgb(1, 2, 3)" || getComputedStyle(shadowP).color !== "rgb(4, 5, 6)") {
    fail("adopted style " + getComputedStyle(document.querySelector("h1")).color + " " + getComputedStyle(shadowP).color);
  }
  if (!fx.adoptedSheet._constructed || fx.adoptedSheet.cssRules[0].selectorText !== "h1") fail("adopted sheet");
  // (task cdad1) the sheet's rule objects: the same objects as the sheet's, live over its rules
  if (fx.styleEl.sheet !== fx.sheet || fx.sheet.cssRules !== fx.cssRules || !(fx.cssRules instanceof CSSRuleList)) fail("CSSRuleList");
  if (fx.cssRules.length !== 2 || fx.cssRules[0] !== fx.styleRule || fx.cssRules.item(1) !== fx.mediaRule || !(1 in fx.cssRules) || 2 in fx.cssRules) fail("CSSRuleList items");
  if (!(fx.styleRule instanceof CSSStyleRule) || fx.styleRule.selectorText !== "p" || fx.styleRule.parentStyleSheet !== fx.sheet) fail("CSSStyleRule");
  if (!(fx.mediaRule instanceof CSSMediaRule) || fx.mediaRule.cssRules !== fx.mediaRules || fx.mediaRules[0] !== fx.innerRule) fail("CSSMediaRule");
  if (fx.innerRule.parentRule !== fx.mediaRule || fx.innerRule.selectorText !== "a" || fx.mediaRule.conditionText !== "(min-width: 1px)") fail("child rule");
  if (!(fx.mediaRuleList instanceof MediaList) || fx.mediaRuleList.mediaText !== "(min-width: 1px)" || fx.mediaRuleList.length !== 1 ||
      fx.mediaRuleList.item(0) !== "(min-width: 1px)") fail("MediaList");
  if (fx.styleRule.style !== fx.ruleStyle || fx.ruleStyle.color !== "red" || fx.ruleStyle.expando !== 1 || fx.ruleStyle.parentRule !== fx.styleRule) fail("rule style");
  // (task 74779114) the @keyframes rule, with the keyframe that script added
  if (!(fx.keyframesRule instanceof CSSKeyframesRule) || fx.keyframesEl.sheet.cssRules[0] !== fx.keyframesRule || fx.keyframesRule.length !== 3 ||
      fx.keyframesRule[2] !== fx.keyframeRule || fx.keyframesRule.findRule("50%") !== fx.keyframeRule || fx.keyframeRule.parentRule !== fx.keyframesRule ||
      fx.keyframeRule.style !== fx.keyframeStyle || fx.keyframeStyle.left !== "3px") fail("CSSKeyframesRule");
  // (task cdad1) the RadioNodeList: the collection's list for the name, live
  if (!(fx.radios instanceof RadioNodeList) || fx.radioForm.elements.namedItem("r") !== fx.radios || fx.radioForm.elements.r !== fx.radios ||
      fx.radios.length !== 2 || fx.radios.value !== "b") fail("RadioNodeList " + fx.radios.length);
  if (!(fx.imageRadios instanceof RadioNodeList) || fx.imageRadios.length !== 2 || fx.imageRadios[0].localName !== "img") fail("image RadioNodeList");
  // (task cdad1) the CSSAnimation: getAnimations() gives the same object, over the running animation
  const spinner = document.getElementById("spinner");
  if (!(fx.cssAnimation instanceof CSSAnimation) || fx.cssAnimation.animationName !== "spin" || spinner.getAnimations()[0] !== fx.cssAnimation ||
      fx.cssAnimation.effect.target !== spinner || fx.cssAnimation.playState !== "running") fail("CSSAnimation " + (fx.cssAnimation && fx.cssAnimation.playState));
  // (task cdad1) trusted types: the policies, their callbacks, the Trusted objects
  if (trustedTypes.defaultPolicy !== fx.defaultPolicy || !(fx.policy instanceof TrustedTypePolicy) || fx.policy.name !== "p" ||
      fx.defaultPolicy.name !== "default") fail("trusted types policies");
  if (!trustedTypes.isHTML(fx.trustedHTML) || String(fx.trustedHTML) !== "<b>hi</b>" || trustedTypes.emptyHTML !== fx.emptyHTML ||
      String(fx.emptyHTML) !== "" || String(fx.policy.createScriptURL("a")) !== "/x/a") fail("trusted types objects");
  try { trustedTypes.createPolicy("default", {}); fail("second default policy"); } catch (e) { if (!(e instanceof TypeError)) throw e; }
  // (task cdad1) the 2d context's state, the gradient, the path and the image data
  const c2 = fx.ctx2d;
  if (!(c2 instanceof CanvasRenderingContext2D) || fx.canvas.getContext("2d") !== c2 || c2.canvas !== fx.canvas || fx.canvas.width !== 20) fail("2d context");
  if (c2.fillStyle !== "#ff0000" || c2.lineWidth !== 5 || c2.getLineDash().join() !== "2,1" || c2.strokeStyle !== fx.gradient) fail("2d context state " + c2.lineWidth);
  const t = c2.getTransform();
  if (t.e !== 3 || t.f !== 4 || t.a !== 1) fail("2d transform " + JSON.stringify(t));
  if (!(fx.gradient instanceof CanvasGradient) || !(fx.path instanceof Path2D)) fail("gradient, path");
  c2.isPointInPath(fx.path, 0, 0);
  const id = fx.imageData;
  if (!(id instanceof ImageData) || id.width !== 2 || id.height !== 1 || id.data !== id.data || id.data.join() !== "1,2,3,4,5,6,7,8") fail("ImageData");
  if (!(fx.perfObserver instanceof PerformanceObserver) || fx.perfObserver.takeRecords().length !== 0) fail("PerformanceObserver");
  // (task cdad1) the TaskController, its signal's priority, and a signal following it
  const tc = fx.controller;
  if (!(tc instanceof TaskController) || !(tc.signal instanceof TaskSignal) || tc.signal.priority !== "user-blocking" || tc.signal.aborted) fail("TaskController");
  if (!(fx.follower instanceof TaskSignal) || fx.follower.priority !== "user-blocking" || fx.follower.aborted) fail("TaskSignal.any");
  if (fx.taskLog.join() !== "background>user-blocking") fail("TaskSignal events " + fx.taskLog);
  if (typeof checkLast === "boolean" && checkLast) {
    // (a priority change reaches the listener and the signal following it; an abort reaches both)
    tc.setPriority("user-visible");
    if (fx.follower.priority !== "user-visible" || fx.taskLog.join() !== "background>user-blocking,user-blocking>user-visible") fail("setPriority " + fx.taskLog);
    tc.abort();
    // (canceled: idle, and no longer listed)
    fx.cssAnimation.cancel();
    if (fx.cssAnimation.playState !== "idle" || spinner.getAnimations().includes(fx.cssAnimation)) fail("CSSAnimation cancel");
    // (a third radio button joins the live list)
    fx.radioForm.insertAdjacentHTML("beforeend", "<input type=radio name=r value=c>");
    if (fx.radios.length !== 3 || fx.radios[2].value !== "c") fail("RadioNodeList live");
    fx.radios.value = "a";
    if (!fx.radios[0].checked) fail("RadioNodeList value set");
    // (task 23270) the restored lists still reach the style: a sheet pushed on the held list, a
    // sheet taken off the shadow root's by assignment, a sheet set on the list only read
    const later = new CSSStyleSheet();
    later.replaceSync("h1 { color: rgb(7, 8, 9) }");
    fx.adoptedList.push(later);
    fx.adoptedRoot.adoptedStyleSheets = [fx.adoptedSheet];
    if (getComputedStyle(document.querySelector("h1")).color !== "rgb(7, 8, 9)" || getComputedStyle(shadowP).color === "rgb(4, 5, 6)") fail("adopted lists changed");
    try {
      fx.adoptedList.push({});
      fail("adopted list took a non-sheet");
    } catch (e) {
      if (!(e instanceof TypeError)) throw e;
    }
    fx.readRoot.adoptedStyleSheets = [fx.shadowSheet];
    if (fx.readRoot.adoptedStyleSheets[0] !== fx.shadowSheet) fail("read list set");
    // (the rule's declaration writes through to the rule)
    fx.ruleStyle.color = "green";
    if (fx.styleRule.cssText !== "p { color: green; }") fail("rule style set " + fx.styleRule.cssText);
    fx.keyframeStyle.left = "4px";
    fx.keyframesRule.deleteRule("from");
    if (fx.keyframesRule.cssRules.length !== 2 || fx.keyframesRule[1].cssText !== "50% { left: 4px; }") fail("keyframes changed " + fx.keyframesRule.cssText);
    // (a rule inserted before them: the held rules move along)
    fx.sheet.insertRule("div { color: green }", 0);
    if (fx.cssRules.length !== 3 || fx.cssRules[1] !== fx.styleRule || fx.cssRules[2] !== fx.mediaRule) fail("insertRule");
    if (getComputedStyle(document.body).color === "") fail("style after insertRule");
    // (an append completes in a later task: updating until then; task 9f3f1: run by the driver once
    // the restored tasks ended the fixture's own append, pending at the save)
    const checkAppend = () => {
      sb.timestampOffset = 2;
      sb.appendBuffer(new Uint8Array(4));
      if (!sb.updating || sb.timestampOffset !== 2) fail("SourceBuffer append");
      sb.abort();
      // (the MediaSource's duration reaches its element)
      ms.duration = 5;
      if (v.duration !== 5) fail("MediaSource duration " + v.duration);
    };
    if (fx.runtimeLog.appending) fx.checkAppend = checkAppend;
    else checkAppend();
    // (the state saved before the transform comes back)
    c2.restore();
    if (c2.lineWidth !== 1 || c2.fillStyle !== "#ff0000" || c2.getLineDash().length || c2.getTransform().e !== 0) fail("2d restore");
    fx.gradient.addColorStop(1, "blue");
    new Path2D(fx.path).addPath(fx.path);
    if (!tc.signal.aborted || !fx.follower.aborted) fail("TaskController abort");
    // (a change event reaches the listener addListener added, then the handler)
    fx.mql.dispatchEvent(new Event("change"));
    if (fx.mqlLog.join() !== "listener change,handler") fail("MediaQueryList events " + fx.mqlLog);
    performance.mark("c", { startTime: 3 });
    if (performance.getEntriesByType("mark").map(e => e.name).join() !== "b,c,a") fail("a new mark's place");
    // (and the promises nothing settles are still pending)
    Promise.all([rq.text().then(() => "read twice", () => cp.text()), rs.json(), Promise.race([fx.orphan, fx.orphanChain, "pending"]),
      fx.bytesRequest.text(), fx.paramsRequest.text()]).then(([t, j, o, b, p]) => { fx.bodies = [t, j.ok, o, b, p].join(" "); });
  }
}
