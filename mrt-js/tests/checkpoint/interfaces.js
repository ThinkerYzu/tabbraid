// The interfaces fixture's page script (task b7da4): ordinary page code on a bridge page that uses
// the runtime's interfaces written in JS. It names groups prelude.js and bridge.js make on first use
// (the streams and encoders, animations, IndexedDB, SubtleCrypto, the scheduler) and holds one of
// their classes, makes a Blob from a string (which the encoder group serves), and sets a cookie (the
// document's first cookie call numbers it in the driver's bridge tab). It holds objects of the
// interfaces whose state is their own properties (a URL and its searchParams, a URLSearchParams,
// Headers, FormData with a File, the encoders, a decoder part way through a character, the queuing
// strategies) and of those whose state is in the runtime's tables (DOMRect, DOMRectReadOnly,
// DOMPoint, a DOMQuad and its points, a FileReader that read a Blob and one never used). It holds
// the window's Performance (and its now), Navigator, Screen, Crypto and localStorage, a Request,
// one made from it, and a Response; a form whose named getter gave a control that was renamed since
// (the form's past names map).
var interfacesFixture = (() => {
  const streams = ReadableStream;
  const blob = new Blob(["h\u00e9llo"], { type: "text/plain" });
  document.cookie = "fixture=1";
  void indexedDB;
  void crypto.subtle;
  void TaskController;
  void Animation;
  const url = new URL("http://localhost:8000/a/b?x=1&y=2#frag");
  const params = url.searchParams;
  params.append("z", "3");
  const query = new URLSearchParams("p=1&q=two");
  const headers = new Headers({ "Content-Type": "text/plain" });
  headers.append("X-Many", "a");
  headers.append("X-Many", "b");
  const form = new FormData();
  form.append("name", "value");
  form.append("file", new File(["abc"], "a.txt", { type: "text/plain", lastModified: 5 }));
  const encoder = new TextEncoder();
  const decoder = new TextDecoder("utf-8", { fatal: true });
  // (the first byte of a two-byte character, kept for the next streamed call)
  const partial = decoder.decode(new Uint8Array([0x68, 0xc3]), { stream: true });
  const counts = new CountQueuingStrategy({ highWaterMark: 4 });
  const lengths = new ByteLengthQueuingStrategy({ highWaterMark: 16 });
  const rect = new DOMRect(1, 2, 3, 4);
  rect.width = 30;
  const readOnly = DOMRectReadOnly.fromRect({ x: -1, y: -2, width: 5, height: 6 });
  const point = new DOMPoint(1, 2, 3);
  point.w = 2;
  const quad = new DOMQuad(point, { x: 10 }, { x: 10, y: 10 }, { y: 10 });
  // (task cdad1) a video with a text track and a cue, a MediaSource attached through its URL, a
  // TimeRanges; their events run before the save (with the readers')
  const video = document.createElement("video");
  document.body.append(video);
  const trackLog = [];
  video.textTracks.onaddtrack = e => trackLog.push("addtrack " + e.track.label);
  const track = video.addTextTrack("subtitles", "en", "en-US");
  track.mode = "hidden";
  const cue = new VTTCue(1, 2, "hello");
  cue.id = "c1";
  track.addCue(cue);
  const mediaSource = new MediaSource();
  const media = { sourceBuffer: null };
  mediaSource.addEventListener("sourceopen", () => {
    trackLog.push("sourceopen");
    try { media.sourceBuffer = mediaSource.addSourceBuffer('video/mp4; codecs="avc1.42E01E"'); } catch (e) { trackLog.push(e.name); }
  });
  const mediaURL = URL.createObjectURL(mediaSource);
  video.src = mediaURL;
  const buffered = video.buffered;
  // a reader that read a Blob (its load events run before the save), and one never used
  const reader = new FileReader();
  const readerLog = [];
  reader.onload = () => readerLog.push("load " + reader.result);
  reader.addEventListener("loadend", () => readerLog.push("loadend"));
  reader.readAsText(blob);
  const idleReader = new FileReader();
  // a Request (its state a private field) with headers and a body, one made from it, and a Response
  const request = new Request("/api?x=1", { method: "post", headers: { "X-Req": "1" }, body: "payload", mode: "same-origin" });
  // (task d7bae: which takes the first one's body)
  const copy = new Request(request, { cache: "no-store" });
  // (B514) two whose bodies the page changes before the save: each keeps the one it was made with
  const changedBytes = new Uint8Array([49, 50]), changedParams = new URLSearchParams("a=1");
  const bytesRequest = new Request("/api", { method: "POST", body: changedBytes });
  const paramsRequest = new Request("/api", { method: "POST", body: changedParams });
  changedBytes[0] = 57;
  changedParams.append("b", "2");
  const response = new Response("{\"ok\":true}", { status: 201, statusText: "Made", headers: { "Content-Type": "application/json" } });
  // (task d7bae) one that was read, whose body the page has
  const readResponse = new Response("read"), readBody = readResponse.body;
  readResponse.text();
  // (task fddfa) a form-associated custom element with its ElementInternals: a value, a FormData as
  // its state, a validity flag with its message, a state and an ARIA default; the callbacks it had
  const faceForm = document.createElement("form");
  customElements.define("x-face", class extends HTMLElement {
    static formAssociated = true;
    constructor() { super(); this.internals = this.attachInternals(); this.calls = []; }
    formAssociatedCallback(f) { this.calls.push(f ? "form" : "none"); }
    formDisabledCallback(d) { this.calls.push("disabled " + d); }
    formResetCallback() { this.calls.push("reset"); }
  });
  faceForm.innerHTML = "<fieldset disabled><x-face name=face></x-face></fieldset>";
  document.body.append(faceForm);
  const face = faceForm.querySelector("x-face"), faceState = new FormData();
  faceState.append("k", "v");
  face.internals.setFormValue("value", faceState);
  face.internals.setValidity({ badInput: true }, "bad");
  face.internals.states.add("on");
  face.internals.ariaLabel = "label";
  const faceStates = face.internals.states, faceValidity = face.internals.validity;
  // (task 035a0) a form misplaced in a table, which only the parser made its control's and image's owner
  const tableForm = new DOMParser().parseFromString("<table><form><tr><td><input name=cell><img name=pic>", "text/html").querySelector("form");
  document.body.append(tableForm.parentNode);
  // (task 4b303) controls the parser made, whose states a reload gives back
  const keptControl = name => document.getElementById("kept-" + name);
  keptControl("text").value = "typed";
  keptControl("pw").type = "text"; keptControl("pw").value = "secret";
  keptControl("hidden").value = "set";
  keptControl("button").disabled = false;
  keptControl("select").selectedIndex = 1;
  // a form's past names map: the control a name gave, after the control's name changed
  const pastForm = document.createElement("form");
  pastForm.innerHTML = "<input name=pn>";
  document.body.append(pastForm);
  const pastControl = pastForm.pn;
  pastControl.name = "renamed";
  // (task cdad1) a MediaQueryList with a listener and a handler; the document's FontFaceSet and one
  // of its members; the objects the window makes once; performance marks and a measure, made out of
  // start-time order
  const mql = matchMedia("(min-width: 1px)");
  const mqlLog = [];
  mql.addListener(e => mqlLog.push("listener " + e.type));
  mql.onchange = () => mqlLog.push("handler");
  const markA = performance.mark("a", { startTime: 5, detail: { k: [1] } });
  performance.mark("b", { startTime: 2 });
  performance.measure("ab", "b", "a");
  // (the navigation entry, the array it keeps, and its times so far)
  const navigation = performance.getEntriesByType("navigation")[0], serverTiming = navigation.serverTiming, navigationJSON = navigation.toJSON();
  const made = { subtle: crypto.subtle, sched: scheduler, locks: navigator.locks, tt: trustedTypes, perms: navigator.permissions,
    storageManager: navigator.storage, activation: navigator.userActivation, fonts: document.fonts, fontsCheck: document.fonts.check };
  // (task 4881e) faces: one loaded in document.fonts (its `loaded` asked for), one unloaded in the
  // set, one whose descriptor did not parse (its rejection kept, `loaded` never asked for)
  const loadedFace = new FontFace("Kept Face", "url(kept.woff)", { weight: "bold" });
  document.fonts.add(loadedFace);
  loadedFace.load();
  const idleFace = new FontFace("Idle", "local(Idle)");
  document.fonts.add(idleFace);
  const badFace = new FontFace("x", "url(y)", { style: "nope" });
  // (task 49a34) a Highlight of two ranges in CSS.highlights, and a view transition that was skipped
  const highlightRange = document.createRange();
  highlightRange.selectNodeContents(document.body);
  const highlight = new Highlight(highlightRange, new StaticRange({ startContainer: document.body, startOffset: 0, endContainer: document.body, endOffset: 0 }));
  highlight.priority = 3;
  highlight.type = "spelling-error";
  CSS.highlights.set("kept", highlight);
  const highlights = CSS.highlights;
  const transitionLog = [];
  const transition = document.startViewTransition({ update() { transitionLog.push("update"); }, types: ["one", "two"] });
  transition.types.delete("one");
  transition.ready.catch(e => transitionLog.push(e.name));
  transition.finished.then(() => transitionLog.push("finished"));
  transition.skipTransition();
  // (task cdad1) a TaskController whose priority changed (its signal's listener logged it), a
  // TaskSignal.any following its signal, and a delayed postTask task following it too
  const taskLog = [];
  const controller = new TaskController({ priority: "background" });
  controller.signal.addEventListener("prioritychange", e => taskLog.push(e.previousPriority + ">" + controller.signal.priority));
  controller.setPriority("user-blocking");
  const follower = TaskSignal.any([controller.signal], { priority: controller.signal });
  scheduler.postTask(() => taskLog.push("task"), { signal: controller.signal, delay: 1e7 });
  // (task cdad1) a 2d context with changed attributes and a saved state, a gradient as its stroke
  // style, a Path2D and an ImageData
  const canvas = document.createElement("canvas");
  canvas.width = 20;
  document.body.append(canvas);
  const ctx2d = canvas.getContext("2d");
  ctx2d.fillStyle = "#ff0000";
  ctx2d.save();
  ctx2d.translate(3, 4);
  ctx2d.lineWidth = 5;
  ctx2d.setLineDash([2, 1]);
  const gradient = ctx2d.createLinearGradient(0, 0, 10, 0);
  gradient.addColorStop(0, "red");
  ctx2d.strokeStyle = gradient;
  const path = new Path2D("M0 0");
  path.lineTo(1, 2);
  const imageData = new ImageData(new Uint8ClampedArray([1, 2, 3, 4, 5, 6, 7, 8]), 2);
  // (task cdad1) trusted types: a default policy, another one, a TrustedHTML it made, emptyHTML
  const defaultPolicy = trustedTypes.createPolicy("default", { createHTML: s => "<b>" + s + "</b>" });
  const policy = trustedTypes.createPolicy("p", { createScriptURL: s => "/x/" + s });
  const trustedHTML = defaultPolicy.createHTML("hi");
  const emptyHTML = trustedTypes.emptyHTML;
  // (task cdad1) a sheet's rule list, a style rule, a media rule and its own list and child rule
  const styleEl = document.createElement("style");
  styleEl.textContent = "p { color: red } @media (min-width: 1px) { a { color: blue } }";
  document.head.append(styleEl);
  const sheet = styleEl.sheet;
  const cssRules = sheet.cssRules;
  const styleRule = cssRules[0], mediaRule = cssRules[1];
  const mediaRules = mediaRule.cssRules, innerRule = mediaRules[0];
  // (task 74779114) an @keyframes rule, which is a proxy, one of its keyframes and that one's declaration
  const keyframesEl = document.createElement("style");
  keyframesEl.textContent = "@keyframes held { from { left: 1px } to { left: 2px } }";
  document.head.append(keyframesEl);
  const keyframesRule = keyframesEl.sheet.cssRules[0];
  keyframesRule.appendRule("50% { left: 3px }");
  const keyframeRule = keyframesRule[2], keyframeStyle = keyframeRule.style;
  // (a style rule's declaration, with an expando)
  const mediaRuleList = mediaRule.media;
  const ruleStyle = styleRule.style;
  ruleStyle.expando = 1;
  // (task 23270) adopted constructed sheets: the document's list, which the page holds, with one
  // sheet; a shadow root's, which it does not, with that sheet and another; a list only read
  const adoptedSheet = new CSSStyleSheet();
  adoptedSheet.replaceSync("h1 { color: rgb(1, 2, 3) }");
  const shadowSheet = new CSSStyleSheet();
  shadowSheet.replaceSync("p { color: rgb(4, 5, 6) }");
  const adoptedList = document.adoptedStyleSheets;
  adoptedList.push(adoptedSheet);
  const adoptedHost = document.createElement("div");
  document.body.append(adoptedHost);
  const adoptedRoot = adoptedHost.attachShadow({ mode: "open" });
  adoptedRoot.innerHTML = "<p>in shadow</p>";
  adoptedRoot.adoptedStyleSheets = [adoptedSheet, shadowSheet];
  const readRoot = document.createElement("span").attachShadow({ mode: "closed" });
  readRoot.adoptedStyleSheets;
  // (task cdad1) a form's RadioNodeList for a name, one radio button checked
  const radioForm = document.createElement("form");
  radioForm.innerHTML = "<input type=radio name=r value=a><input type=radio name=r value=b checked>";
  document.body.append(radioForm);
  const radios = radioForm.elements.namedItem("r");
  // (and the list a form's named getter gives for two images of a name)
  radioForm.insertAdjacentHTML("beforeend", "<img name=pic><img name=pic>");
  const imageRadios = radioForm.pic;
  // (task cdad1) getAnimations()'s CSSAnimation of a running CSS animation
  document.head.insertAdjacentHTML("beforeend", "<style>@keyframes spin { from { opacity: 0 } to { opacity: 1 } } #spinner { animation: spin 100s }</style>");
  document.body.insertAdjacentHTML("beforeend", "<div id=spinner></div>");
  const cssAnimation = document.getElementById("spinner").getAnimations()[0];
  const perfObserver = new PerformanceObserver(() => {});
  perfObserver.observe({ entryTypes: ["mark"] });
  // (task 750b8) a `then` of a promise nothing holds, and the end of a chain of two such: pending for good
  const orphan = new Promise(() => {}).then(() => "settled");
  const orphanChain = new Promise(() => {}).then().then(() => "settled");
  // (task 750b8) tasks the runtime queues for itself, queued by the driver just before the save
  // (queueRuntimeTasks), so they are pending in the image: a dialog's close event, a fullscreen and a
  // pointer lock error, an addtrack event, hashchange, a MediaCapabilities answer, toBlob's callback
  const runtimeLog = [];
  // (task 9f3f1) an image loaded from the network, its size in the runtime's image cache; a frame of
  // the page's origin, which gets the page's storage events
  const cachedImage = new Image();
  cachedImage.src = "http://localhost:8000/pixel.png";
  const storageFrame = document.createElement("iframe");
  document.body.append(storageFrame);
  // (task 30f05) a frame whose document the page opens, writes and closes at the save
  const writtenFrame = document.createElement("iframe");
  document.body.append(writtenFrame);
  // (task 9f3f1) a Web Locks request, granted and released before the save: its client id stays
  navigator.locks.request("fixture", () => "held").then(v => { runtimeLog.lock = v; });
  const queueRuntimeTasks = () => {
    const dialog = document.createElement("dialog");
    document.body.append(dialog);
    dialog.addEventListener("close", e => runtimeLog.push("close " + e.isTrusted + " " + dialog.returnValue));
    dialog.show();
    dialog.close("rv");
    document.addEventListener("fullscreenerror", e => runtimeLog.push("fullscreenerror " + e.bubbles + " " + e.composed));
    document.addEventListener("pointerlockerror", () => runtimeLog.push("pointerlockerror"));
    dialog.requestFullscreen().catch(() => {});
    dialog.requestPointerLock();
    const trackVideo = document.createElement("video");
    trackVideo.textTracks.addEventListener("addtrack", e => runtimeLog.push("addtrack " + (e.track === runtimeTrack) + " " + e.constructor.name));
    const runtimeTrack = trackVideo.addTextTrack("captions", "second");
    addEventListener("hashchange", e => runtimeLog.push("hashchange " + e.constructor.name + " " + e.newURL.endsWith("#runtime")));
    location.hash = "runtime";
    navigator.mediaCapabilities.decodingInfo({ type: "file", audio: { contentType: "audio/ogg; codecs=vorbis" } })
      .then(info => runtimeLog.push("decodingInfo " + typeof info.supported));
    canvas.toBlob(blob => runtimeLog.push("toBlob " + blob));
    // (task 3c5e4) an image's error for its current request; a details toggle whose first task a
    // second click dropped (the old state kept); a text control's select and selectionchange (the
    // value set before queues none: the control has no editor). The image's task is queued last, after a microtask.
    const brokenImage = document.createElement("img");
    document.body.append(brokenImage);
    brokenImage.addEventListener("error", e => runtimeLog.push("image error " + e.isTrusted + " " + brokenImage.complete));
    brokenImage.src = "";
    const details = document.createElement("details");
    details.innerHTML = "<summary>more</summary>";
    document.body.append(details);
    details.addEventListener("toggle", e => runtimeLog.push("toggle " + e.oldState + " " + e.newState + " " + e.constructor.name));
    details.firstChild.click();
    details.firstChild.click();
    // (task 56a13) a popover's, with the element that opened it
    const popover = document.createElement("p");
    popover.popover = "manual";
    document.body.append(popover);
    popover.addEventListener("toggle", e => runtimeLog.push("popover toggle " + e.oldState + " " + e.newState + " " + (e.source === details)));
    popover.showPopover({ source: details });
    const field = document.createElement("input");
    document.body.append(field);
    field.value = "abc";
    field.addEventListener("select", e => runtimeLog.push("select " + e.bubbles));
    field.addEventListener("selectionchange", () => runtimeLog.push("selectionchange " + field.selectionStart + field.selectionEnd));
    field.setSelectionRange(0, 2);
    // (task 9f3f1) a storage event queued at the frame's window; a javascript: URL's navigation, its
    // script run by the navigation's task; the focus moved to the text control
    storageFrame.contentWindow.addEventListener("storage", e => runtimeLog.push("storage " + e.key + " " + e.oldValue + " " + e.newValue + " " +
      e.url.startsWith("http") + " " + (e.storageArea === storageFrame.contentWindow.localStorage)));
    localStorage.setItem("runtime", "1");
    location.href = "javascript:void interfacesFixture.runtimeLog.push('javascript')";
    // (task 0ae2a) a clicked link's, which starts in a task of its own and queues its script then
    Object.assign(document.createElement("a"), { href: "javascript:void interfacesFixture.runtimeLog.push('javascript link')" }).click();
    field.focus();
    runtimeLog.focused = field;
    // (task 9f3f1) an inserted module script, run in a task; a frame's srcdoc document, loaded in a
    // task, then its load event at the frame element
    const moduleScript = document.createElement("script");
    moduleScript.type = "module";
    moduleScript.textContent = "interfacesFixture.runtimeLog.push('module ' + (document.currentScript === null))";
    document.body.append(moduleScript);
    const srcdocFrame = document.createElement("iframe");
    srcdocFrame.addEventListener("load", () => runtimeLog.push("frame load " + srcdocFrame.contentDocument.body.textContent));
    srcdocFrame.srcdoc = "<p>srcdoc</p>";
    document.body.append(srcdocFrame);
    // (task 9f3f1) a SourceBuffer's append, ended by a task of its own
    const sourceBuffer = media.sourceBuffer;
    for (const type of ["updatestart", "update", "updateend"]) {
      sourceBuffer.addEventListener(type, () => {
        if (type === "updateend") runtimeLog.appending = false;
        runtimeLog.push("sourcebuffer " + type + " " + sourceBuffer.updating);
      });
    }
    sourceBuffer.appendBuffer(new Uint8Array([0]));
    runtimeLog.appending = true;
    // (task 3c5e4) a FileReader's read, its steps to come; one aborted, whose steps do nothing; a
    // Blob's text(), its two hops to come
    const runtimeReader = new FileReader();
    for (const type of ["loadstart", "progress", "load", "loadend"]) {
      runtimeReader.addEventListener(type, e => runtimeLog.push("reader " + type + " " + e.loaded + "/" + e.total +
        (type === "loadend" ? " " + runtimeReader.result + " " + runtimeReader.readyState : "")));
    }
    runtimeReader.readAsText(new Blob(["h\u00e9llo"]));
    const abortedReader = new FileReader();
    abortedReader.readAsText(new Blob(["x"]));
    abortedReader.abort();
    abortedReader.addEventListener("loadstart", () => runtimeLog.push("aborted reader loadstart"));
    new Blob(["abc"]).text().then(text => runtimeLog.push("blob text " + text));
    // (task 30f05) a Web Locks query and indexedDB.databases(), their answers on their way
    navigator.locks.query().then(s => runtimeLog.push("locks query " + s.held.length + " " + s.pending.length));
    indexedDB.databases().then(list => runtimeLog.push("databases " + list.map(d => d.name + "@" + d.version)));
    // (task 30f05) a frame's document opened, written and closed: its load events in a task
    const writtenDoc = writtenFrame.contentDocument;
    writtenDoc.open();
    writtenDoc.write("<p>written</p>");
    writtenDoc.close();
    writtenFrame.addEventListener("load", () => runtimeLog.push("written load " + writtenFrame.contentDocument.body.textContent + " " +
      writtenFrame.contentDocument.readyState));
    // (task 30f05) permission and geolocation answers on their way: a permissions query, the storage
    // estimate and persist(), Notification.requestPermission with a callback, a position for
    // getCurrentPosition and for a watch, and a watch cleared before its answer (which does nothing)
    navigator.permissions.query({ name: "geolocation" })
      .then(s => runtimeLog.push("permission " + s.name + " " + s.state + " " + (s instanceof PermissionStatus)));
    navigator.storage.estimate().then(e => runtimeLog.push("estimate " + e.quota + " " + e.usage));
    navigator.storage.persist().then(v => runtimeLog.push("persist " + v));
    Notification.requestPermission(p => runtimeLog.push("notification callback " + p)).then(p => runtimeLog.push("notification " + p));
    navigator.geolocation.getCurrentPosition(p => runtimeLog.push("position " + p.coords.latitude + " " + p.timestamp + " " +
      (p instanceof GeolocationPosition)));
    navigator.geolocation.watchPosition(p => runtimeLog.push("watch " + p.coords.longitude));
    navigator.geolocation.clearWatch(navigator.geolocation.watchPosition(() => runtimeLog.push("cleared watch")));
    return runtimeLog.length === 0;
  };
  return { navigation, serverTiming, navigationJSON, highlightRange, highlight, highlights, transition, transitionLog, readResponse, readBody, bytesRequest, paramsRequest, adoptedSheet, shadowSheet, adoptedList, adoptedHost, adoptedRoot, readRoot, runtimeLog, queueRuntimeTasks, cachedImage, storageFrame, orphan, orphanChain, cssAnimation, radioForm, radios, imageRadios, mediaRuleList, ruleStyle, keyframesEl, keyframesRule, keyframeRule, keyframeStyle, styleEl, sheet, cssRules, styleRule, mediaRule, mediaRules, innerRule, defaultPolicy, policy, trustedHTML, emptyHTML, media, video, trackLog, track, cue, mediaSource, mediaURL, buffered, canvas, ctx2d, gradient, path, imageData, perfObserver, controller, follower, taskLog, mql, mqlLog, markA, made, loadedFace, idleFace, badFace, pastForm, pastControl, faceForm, face, faceStates, faceValidity, tableForm, request, copy, response, streams, blob, reader, readerLog, idleReader, perf: performance, now: performance.now, nav: navigator, screen, crypto,
    storage: localStorage, url, params, query, headers, form, encoder, decoder, partial, counts, lengths, rect, readOnly, point, quad,
    quadPoint: quad.p2 };
})();
