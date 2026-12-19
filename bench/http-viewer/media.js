// Shared browser media executor: native decoding, MSE and playback events.
globalThis.createMrtMedia = function(W, getNodes, getIds, emit, bounded = false, onHold = () => {}) {
let active = true;
// The bytes and ops queued here, the live page's apart from a new viewer's replay of retained
// sources (bounded separately): counted together, a replay of preloaded sources refused the live
// appends of the source the page plays, which then never got a frame (B220, task f378d)
const pending = {live: {bytes: 0, ops: 0}, replay: {bytes: 0, ops: 0}};
const pendingOf = op => pending[op.replay ? "replay" : "live"];
const unsendBytes = op => { pendingOf(op).bytes -= op._transportBytes || 0; op._transportBytes = 0; };
const unqueue = op => { unsendBytes(op); pendingOf(op).ops--; };
const queue = {push: m => { if (active) emit(m); }};
const elements = new Map(), restored = new Set(), roots = new Set(), urls = new Set();
// The runtime's media elements out of its document (bridge.js mediaLink `twins`, task 4fee0): each
// plays in a detached element of the copy's document, so its play() meets this document's autoplay
// policy and user activation as the copy's do. d -> element, element -> d; `gone`: the runtime's
// element was collected, so the twin goes once it stops playing. At most MAX_TWINS at once.
const twins = new Map(), twinIds = new WeakMap(), gone = new WeakSet(), MAX_TWINS = 64;
const TWIN_ATTRS = new Set(["src", "crossorigin", "preload", "loop", "muted", "playsinline", "type", "media"]);
// a twin's (or its <source>'s) attributes as the runtime sent them, of those that bear on loading
const twinAttrs = (node, list) => {
  const want = new Map(list.filter(([name, value]) => TWIN_ATTRS.has(name) &&
    !(name === "src" && /^\s*(blob|javascript|vbscript):/i.test(value))));
  for (const name of node.getAttributeNames()) if (!want.has(name)) node.removeAttribute(name);
  for (const [name, value] of want) if (node.getAttribute(name) !== value) node.setAttribute(name, value);
};
const dropTwin = d => {
  const el = twins.get(d);
  if (!el) return;
  twins.delete(d); twinIds.delete(el);
  el.pause(); el.removeAttribute("src"); el.replaceChildren(); el.load();
};
const num = v => (typeof v === "number" && !Number.isFinite(v) ? String(v) : v);
const dec = v => (typeof v === "string" ? Number(v) : v);
const ranges = r => { const out = []; for (let i = 0; i < r.length; i++) out.push([num(r.start(i)), num(r.end(i))]); return out; };
const lastSeq = new WeakMap();
// The elements this viewer muted to keep them playing (task 3a93c), each with the page's own muted
// value: a new viewer's document has no user activation, so Firefox refuses an audible play(), the
// runtime's resume or the page's own (`playHeld`), while muted playback is allowed. The page still sees its own value, and the
// volumechange events of these mutes (`quiet`, a count per element) are not sent. The first user
// gesture in the viewer gives each its value back (unmuting earlier would make Firefox pause it).
const held = new Map(), quiet = new WeakMap();
const setQuietly = (el, muted) => { if (el.muted !== muted) { quiet.set(el, (quiet.get(el) || 0) + 1); el.muted = muted; } };
const hold = el => { held.set(el, el.muted); setQuietly(el, true); onHold(held.size); };
const unhold = el => { if (held.has(el)) { setQuietly(el, held.get(el)); held.delete(el); onHold(held.size); } };
// A play() of an audible element refused for want of user activation: play it muted under the hold,
// settled as the muted play() is (the first refusal stands if that one is refused too). Only in a
// viewer that took over a page (`reattached`: a replayed source or a restore came with `takeover`,
// task 035f5): with no earlier viewer the page's own audible autoplay is refused, as Firefox refuses
// it, even for sources and plays the page made before this first viewer attached (task 1335f).
let reattached = false;
const playHeld = (el, refusal) => {
  if (!active || refusal.name !== "NotAllowedError" || !reattached || el.muted || held.has(el)) return Promise.reject(refusal);
  hold(el);
  return el.play().catch(() => { unhold(el); throw refusal; });
};
// the page's volume, rates and muted value; a held element stays muted, keeping the page's value for
// the gesture (the page's play() can be held before the resume of its source comes, task 035f5)
const setSound = (el, op) => {
  for (const name of ["volume", "playbackRate", "defaultPlaybackRate"]) el[name] = op[name];
  if (held.has(el)) held.set(el, !!op.muted); else el.muted = op.muted;
};
const restoreSound = () => {
  if (!held.size || W.navigator.userActivation?.hasBeenActive === false) return;
  for (const [el, muted] of held) setQuietly(el, muted);
  held.clear(); onHold(0);
};
const GESTURES = ["pointerdown", "mousedown", "keydown", "touchend", "click"];
const state = el => ({ readyState: el.readyState, networkState: el.networkState, currentTime: num(el.currentTime), duration: num(el.duration),
  paused: el.paused, ended: el.ended, seeking: el.seeking, volume: el.volume, muted: held.has(el) ? held.get(el) : el.muted, playbackRate: el.playbackRate,
  defaultPlaybackRate: el.defaultPlaybackRate, buffered: ranges(el.buffered), seekable: ranges(el.seekable), played: ranges(el.played),
  videoWidth: el.videoWidth || 0, videoHeight: el.videoHeight || 0, error: el.error ? [el.error.code, el.error.message] : null });
const TYPES = ["loadstart", "progress", "suspend", "abort", "error", "emptied", "stalled", "loadedmetadata", "loadeddata", "canplay",
  "canplaythrough", "playing", "waiting", "seeking", "seeked", "ended", "durationchange", "timeupdate", "play", "pause", "ratechange",
  "resize", "volumechange"];
// (an event is taken once: it reaches the window's listener, and the element's own when it has one)
const taken = new WeakSet();
const listener = e => {
  const el = e.target;
  if (!active || !e.isTrusted || !el || el.nodeType !== 1 || (el.localName !== "video" && el.localName !== "audio") || taken.has(e)) return;
  taken.add(e);
  if (e.type === "volumechange" && quiet.get(el)) { quiet.set(el, quiet.get(el) - 1); return; }
  if ([...sources.values()].some(rec => rec.el === el && rec.replaying)) return;
  if (twinIds.has(el)) {
    const d = twinIds.get(el);
    queue.push({ type: "media", k: "el", d, ev: e.type, s: state(el), seq: lastSeq.get(el) || 0 });
    if (gone.has(el) && (el.paused || el.ended || el.error)) dropTwin(d);
    return;
  }
  const ids = getIds();
  if (!ids || !ids.has(el)) return;
  queue.push({ type: "media", k: "el", el: ids.get(el), ev: e.type, s: state(el), seq: lastSeq.get(el) || 0 });
};
// at the window, and at each open shadow root of the copy (media events do not leave a shadow tree)
const watchRoot = root => { roots.add(root); for (const t of TYPES) root.addEventListener(t, listener, true); };
// and at each element given a source: one out of the document (the page removed it) still tells the
// runtime that Firefox paused it
const watched = new WeakSet();
const watchElement = el => { if (!watched.has(el)) { watched.add(el); watchRoot(el); } };
watchRoot(W);
for (const t of GESTURES) W.addEventListener(t, restoreSound, true);
for (const node of getNodes().values()) if (node.nodeType === 11) watchRoot(node);
const sources = new Map();
const ownURL = new WeakMap();
// the bytes as the page's own Uint8Array, decoded in its realm (a fetch of a data: URL would be
// refused by a page's CSP, as X's connect-src refuses it)
const bytesOf = b64 => {
  const U8 = (W.wrappedJSObject || W).Uint8Array;
  if (U8.fromBase64) return Promise.resolve(U8.fromBase64(b64));
  const bin = W.atob(b64), bytes = new U8(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  return Promise.resolve(bytes);
};
const report = (rec, op, error) => {
  unsendBytes(op);
  const sb = rec.sbs.get(op.sb);
  let buffered = [];
  try { buffered = sb ? ranges(sb.buffered) : []; } catch (e) {}
  if (error && rec.replaying) { lose(rec, error); return; }
  // (a piece of a larger append says which: the runtime's append ends with the last, mediaLink.flush)
  queue.push(Object.assign({ type: "media", k: "sb", sb: op.sb, n: op.n, buffered, dur: num(rec.ms.duration), error: error || null },
    op.more === undefined ? {} : { part: op.part, more: op.more }));
};
const fail = (rec, op, e) => { rec.busy = false; rec.current = null; report(rec, op, e.name + ": " + e.message); };
function release(rec) {
  rec.lost = true; W.clearTimeout(rec.timer);
  for (const op of rec.queue) unqueue(op);
  if (rec.current) unsendBytes(rec.current);
  rec.queue = []; rec.current = null; sources.delete(rec.id);
  const url = rec.el && ownURL.get(rec.el);
  if (url) { W.URL.revokeObjectURL(url); urls.delete(url); ownURL.delete(rec.el); }
}
function lose(rec, message) {
  if (rec.lost || !active) return;
  rec.lost = true; rec.replaying = false;
  W.clearTimeout(rec.timer);
  for (const op of rec.queue) unqueue(op);
  rec.queue = [];
  if (rec.current) unsendBytes(rec.current);
  rec.current = null; rec.busy = false;
  queue.push({type:"media", k:"loss", ms:rec.id, message});
}
// Ops that leave a busy SourceBuffer alone: they run while another buffer's append or remove is
// in flight, as the page issued them. TikTok adds its video SourceBuffer during the audio one's
// first append; held back until that append ended, Firefox had decided the metadata on the audio
// buffer alone and the video buffer never became a track (task 3caa0).
const BESIDE = new Set(["addsb", "rmsb", "sbset", "changetype"]);
const runsBeside = (rec, op) => !!rec.current && BESIDE.has(op.o) && op.sb !== rec.current.sb;
function pump(rec) {
  while (active && !rec.lost && rec.open && rec.queue.length && (!rec.busy || runsBeside(rec, rec.queue[0]))) {
    const op = rec.queue.shift(); pendingOf(op).ops--;
    try { step(rec, op); } catch (e) {
      if (rec.replaying) lose(rec, e.name + ": " + e.message);
      else if (op.o === "append" || op.o === "remove") fail(rec, op, e);
    }
  }
}
function step(rec, op) {
  const sb = rec.sbs.get(op.sb);
  switch (op.o) {
    case "resume": {
      const el = rec.el;
      rec.busy = true;
      const finish = () => {
        if (!active || rec.lost) return;
        try {
          setSound(el, op);
          if (op.currentTime > 0) el.currentTime = op.currentTime;
          rec.replaying = false; rec.busy = false; W.clearTimeout(rec.timer);
          queue.push({type:"media", k:"el", el:op.el, ev:"timeupdate", s:state(el), seq:op.seq, resumed:true});
          const paused = () => { if (active) queue.push({type:"media", k:"el", el:op.el, ev:"pause", s:state(el), seq:op.seq, resumed:true}); };
          // refused for want of user activation: play muted (see `held`), not paused
          if (!op.paused) el.play().catch(e => playHeld(el, e)).catch(paused);
          pump(rec);
        } catch (e) { lose(rec, e.name + ": " + e.message); }
      };
      if (el.readyState >= 1 || !rec.sbs.size) finish();
      else el.addEventListener("loadedmetadata", finish, {once:true});
      return;
    }
    case "addsb": {
      const b = rec.ms.addSourceBuffer(op.type);
      rec.sbs.set(op.sb, b);
      b.addEventListener("error", () => { if (rec.current && rec.current.sb === op.sb) rec.current.error = "error"; });
      b.addEventListener("updateend", () => {
        const cur = rec.current;
        if (!cur || cur.sb !== op.sb) return;
        rec.current = null;
        rec.busy = false;
        report(rec, cur, cur.error);
        pump(rec);
      });
      return;
    }
    case "rmsb": if (sb) { rec.ms.removeSourceBuffer(sb); rec.sbs.delete(op.sb); } return;
    case "sbset":
      if (!["mode", "timestampOffset", "appendWindowStart", "appendWindowEnd"].includes(op.name)) throw new TypeError("Unknown SourceBuffer attribute");
      if (sb) sb[op.name] = op.name === "mode" ? op.value : dec(op.value); return;
    case "changetype": if (sb) sb.changeType(op.type); return;
    case "abort": if (sb && rec.ms.readyState === "open") sb.abort(); return;
    case "duration": rec.ms.duration = dec(op.value); return;
    case "eos": if (op.error) rec.ms.endOfStream(op.error); else rec.ms.endOfStream(); return;
    case "append":
      rec.busy = true;
      rec.current = op;
      bytesOf(op.b64).then(buf => { if (rec.current === op) sb.appendBuffer(buf); })
        .catch(e => { if (rec.current === op) { fail(rec, op, e); pump(rec); } });
      return;
    case "remove":
      rec.busy = true;
      rec.current = op;
      sb.remove(dec(op.start), dec(op.end));
      return;
  }
}
const apply = op => {
  if (!active) return;
  const el = (op.d !== undefined ? twins.get(op.d) : getNodes().get(op.el)) || null;
  if (el) lastSeq.set(el, op.seq);
  switch (op.o) {
    case "twin": {
      let twin = el;
      if (!twin) {
        if (twins.size >= MAX_TWINS) return;
        twin = W.document.createElement(op.kind === "audio" ? "audio" : "video");
        twins.set(op.d, twin); twinIds.set(twin, op.d); watchElement(twin);
        lastSeq.set(twin, op.seq);
        // (the element's sound as the page left it: no volumechange for the twin's own start)
        setQuietly(twin, !!op.muted);
        if (twin.volume !== op.volume) { quiet.set(twin, (quiet.get(twin) || 0) + 1); twin.volume = op.volume; }
        twin.defaultPlaybackRate = op.defaultPlaybackRate; twin.playbackRate = op.playbackRate;
        if (op.currentTime > 0) {
          const seek = () => { if (active && twinIds.has(twin)) try { twin.currentTime = op.currentTime; } catch (_) {} };
          twin.addEventListener("loadedmetadata", seek, {once: true});
        }
      }
      // (<source> children first: a src set then, with none, would select nothing)
      const list = op.sources || [];
      if (twin.children.length !== list.length) twin.replaceChildren(...list.map(() => W.document.createElement("source")));
      list.forEach((a, i) => twinAttrs(twin.children[i], a));
      twinAttrs(twin, op.attrs || []);
      return;
    }
    case "untwin":
      if (!el) return;
      if (op.gone && !el.paused && !el.ended && !el.error) { gone.add(el); return; }
      dropTwin(op.d);
      return;
    case "restore": {
      if (!el || restored.has(op.el)) return;
      restored.add(op.el); watchElement(el); if (op.takeover) reattached = true;
      setSound(el, op);
      el.pause();
      const seek = () => { if (active && op.currentTime > 0) try { el.currentTime = op.currentTime; } catch (_) {} };
      if (el.readyState >= 1) seek(); else el.addEventListener("loadedmetadata", seek, {once: true});
      return;
    }
    case "attach": {
      for (const rec of sources.values()) if (rec.el === el) release(rec);
      const ms = new W.MediaSource();
      const rec = { id:op.ms, ms, el, open: false, queue: [], busy: false, current: null, sbs: new Map(), replaying:!!op.replay };
      if (op.replay && op.takeover) reattached = true;
      if (rec.replaying) rec.timer = W.setTimeout(() => lose(rec, "Media reconstruction timed out"), 10000);
      sources.set(op.ms, rec);
      ms.addEventListener("sourceopen", () => {
        if (!active || rec.lost) return;
        rec.open = true;
        queue.push({ type: "media", k: "ms", ms: op.ms, ev: "sourceopen" });
        pump(rec);
      });
      if (el) { watchElement(el); const url = W.URL.createObjectURL(ms); urls.add(url); ownURL.set(el, url); el.src = url; }
      return;
    }
    case "detach": {
      const rec = sources.get(op.ms);
      // Remove the owned URL only if the page has not already changed it.
      if (el && el.getAttribute("src") === ownURL.get(el)) { el.removeAttribute("src"); el.load(); }
      if (rec) release(rec);
      return;
    }
    case "play":
      if (!el) { queue.push({type:"media", k:"play", p:op.p, ok:false, name:"AbortError", message:"Media element unavailable"}); return; }
      if (el) watchElement(el);
      // the page's muted value first (its set op may not have come yet, task 1335f), then the page's
      // own play(), held muted if a new viewer refuses it (Instagram's reel when the page is visible again)
      if (el && typeof op.muted === "boolean" && !held.has(el)) setQuietly(el, op.muted);
      // (a twin's answer is the browser's own: Dailymotion's probe tries an audible play() first)
      if (el) el.play().catch(e => (twinIds.has(el) ? Promise.reject(e) : playHeld(el, e))).then(() => queue.push({ type: "media", k: "play", p: op.p, ok: true }),
                             e => queue.push({ type: "media", k: "play", p: op.p, ok: false, name: e.name, message: e.message }));
      return;
    case "pause": if (el) el.pause(); return;
    case "load": {
      // (the page's load() detached its source: `detach` names it, its owned URL goes first)
      const rec = op.detach ? sources.get(op.detach) : null;
      if (op.detach && el && el.getAttribute("src") === ownURL.get(el)) el.removeAttribute("src");
      if (rec) release(rec);
      if (el) el.load();
      return;
    }
    case "set":
      if (!["currentTime", "volume", "muted", "playbackRate", "defaultPlaybackRate"].includes(op.name)) throw new TypeError("Unknown media attribute");
      // a held element stays muted until the gesture; the page gets the volumechange Firefox would fire
      if (el && op.name === "muted" && held.has(el)) {
        if (held.get(el) === !!op.value) return;
        held.set(el, !!op.value);
        const ids = getIds();
        if (ids && ids.has(el)) queue.push({ type: "media", k: "el", el: ids.get(el), ev: "volumechange", s: state(el), seq: op.seq });
        return;
      }
      if (el) el[op.name] = op.name === "muted" ? op.value : dec(op.value); return;
    case "abort": {
      const rec = sources.get(op.ms);
      if (!rec) return;
      if (op.replay) { rec.queue.push(op); pendingOf(op).ops++; pump(rec); return; }
      rec.queue = rec.queue.filter(o => {
        if (o.sb !== op.sb || (o.o !== "append" && o.o !== "remove")) return true;
        unqueue(o); return false;
      });
      if (rec.current && rec.current.sb === op.sb) { unsendBytes(rec.current); rec.current = null; rec.busy = false; }
      const sb = rec.sbs.get(op.sb);
      try { if (sb && rec.ms.readyState === "open") sb.abort(); } catch (e) {}
      pump(rec);
      return;
    }
  }
  const rec = sources.get(op.ms);
  if (!rec || rec.lost) {
    if (op.o === "append" || op.o === "remove") queue.push({type:"media", k:"sb", sb:op.sb, n:op.n, part:op.part, more:op.more, buffered:[], error:"InvalidStateError: MediaSource unavailable"});
    return;
  }
  const bytes = op.b64 ? op.b64.length * 3 / 4 : 0;
  const count = pendingOf(op);
  if (bounded && (bytes > 4 * 1024 * 1024 ||
      count.bytes + bytes > (op.replay ? 16 : 8) * 1024 * 1024 || count.ops >= (op.replay ? 10000 : 1024))) {
    if (rec.replaying) lose(rec, "QuotaExceededError: media replay queue full");
    else if (op.o === "append" || op.o === "remove") report(rec, op, "QuotaExceededError: media transport queue full");
    return;
  }
  op._transportBytes = bytes; count.bytes += bytes; count.ops++;
  rec.queue.push(op);
  pump(rec);
};

return {
  elements, watchRoot,
  track(id, el) { elements.set(id, el); watchElement(el); },
  capabilities(type) { return [!!W.MediaSource?.isTypeSupported(type), W.document.createElement("video").canPlayType(type)]; },
  apply(op) {
    try { apply(op); }
    catch (e) {
      if (op.o === "play") queue.push({type:"media", k:"play", p:op.p, ok:false, name:e.name, message:e.message});
      else if (op.o === "append" || op.o === "remove") queue.push({type:"media", k:"sb", sb:op.sb, n:op.n, part:op.part, more:op.more, buffered:[], error:e.name+": "+e.message});
    }
  },
  dispose() {
    active = false;
    for (const root of roots) for (const t of TYPES) root.removeEventListener(t, listener, true);
    for (const t of GESTURES) W.removeEventListener(t, restoreSound, true);
    held.clear();
    for (const d of [...twins.keys()]) dropTwin(d);
    for (const el of elements.values()) { el.pause(); if (ownURL.has(el)) { el.removeAttribute("src"); el.load(); } }
    for (const rec of sources.values()) { W.clearTimeout(rec.timer); rec.queue = []; rec.current = null; }
    for (const url of urls) W.URL.revokeObjectURL(url);
    for (const count of Object.values(pending)) count.bytes = count.ops = 0;
    sources.clear(); elements.clear(); roots.clear(); urls.clear();
  }
};
};
