// The HTTP viewer's 2d canvases (B242, task 99413): runs the runtime's recorded 2d commands
// (mrt-js/glue/canvas2d.js) on real 2d contexts of canvases this executor keeps, one per runtime
// canvas, by its mirror node id. Batches run in order; a batch first waits for the images it draws
// (defined by "c2di" ops: a URL this browser loads, or a runtime blob's bytes).
//
// Where the copy's sandbox lets it run script (WebKit: viewer.js allowListeners), its <canvas> elements
// are shown as canvases, so the picture is drawn on the copy's own <canvas> (`paints`), once per
// animation frame.
//
// Elsewhere the copy is a sandboxed frame with scripting disabled, where a <canvas> renders its fallback
// content, never a bitmap (HTML's "being rendered" rule; Gecko builds no canvas frame then). So the
// copy's <canvas> shows this executor's canvas as a -moz-element() background (Gecko paints a
// canvas's bitmap there without a frame), registered with the copy's mozSetImageElement, and a rule
// of zero specificity stands in for the replaced element's sizing: inline-block, the width of its
// width attribute and the aspect ratio of both, which any author rule overrides (show). Its fallback
// content is skipped with content-visibility, which hides text too, and keeps it from changing the
// element's height and baseline. The rules of a canvas in a shadow tree are in that tree's own sheet
// (place); its -moz-element() is looked up in the document all the same (Gecko's FindTreeToWatch).
// Gecko invalidates a canvas only through its own frame (HTMLCanvasElement::InvalidateCanvasContent),
// so a -moz-element() of it is not repainted when it is drawn: each canvas drawn since the last
// animation frame is registered again (repaint), which makes its references paint it anew.
//
// Only Gecko has -moz-element(). In another browser with scripting disabled (Chromium) the same rule
// shows a picture made of the canvas with toBlob, as a blob: background (picture). A canvas that drew
// another origin's image gives no picture, so every image is asked for with CORS there (defineImage).
//
// An image that this browser cannot load from its site, for want of CORS or because of its
// Cross-Origin-Resource-Policy, comes from the viewer's service, which loads it as the page does.
//
// A command: ["=", attribute, value], ["$r", width, height, state or null] (a reset point: the bitmap
// cleared and the context's state reset, then the state given set again: saved states, then the
// current one, each [attributes, transform, line dash]), ["$drop", id], or [method, ...arguments].
// Arguments: {$n} a number JSON cannot hold, {$u} undefined, {$p: segments} a Path2D, {$i: key} an
// image, {$c: id} another canvas, {$g, a, s} a gradient, {$pt, r} a pattern, {$d: [w, h, base64]}
// ImageData. A command that throws is counted and skipped, as the page's call did not throw.
//
// W: the copy's window. nodeOf(id): the copy's node of a mirror node id. paints: the copy shows its
// <canvas> elements as canvases.
globalThis.createMrtCanvas2D = function(W, nodeOf, paints) {
const pictures = !paints && typeof W.document.mozSetImageElement !== "function";
const S = {canvases: new Map(), images: new Map(), queue: Promise.resolve(), disposed: false, sheets: new Map(),
           shown: new Map(), dirty: new Set(), frame: 0,   // shown: by id, {rule, root, doc} (place), and {style, url, busy, again} (picture)
           stats: {batches: 0, commands: 0, throws: 0, images: 0, serviceImages: 0, imageErrors: 0, pictures: 0, pictureErrors: 0}};

function canvasFor(id, make) {
  let c = S.canvases.get(id);
  if (!c && make) { c = W.document.createElement("canvas"); S.canvases.set(id, c); }
  return c;
}
function defineImage(key, def) {
  if (S.images.has(key)) return;
  const entry = {img: null, ok: false};
  // (def.via: the service's URL for it with the proxy-resources option, task 6ba8a; def.service:
  // the same without the option, for an image that does not load from its own URL)
  const load = url => new Promise(resolve => {
    const img = new W.Image();
    entry.img = img;
    if (def.cors !== null && def.cors !== undefined) img.setAttribute("crossorigin", def.cors);
    else if (pictures) img.setAttribute("crossorigin", "anonymous");
    let settled = false;
    const done = ok => {
      if (settled) return;
      settled = true; resolve(ok);
    };
    img.addEventListener("load", () => done(true), {once: true});
    img.addEventListener("error", () => done(false), {once: true});
    img.src = url;
    W.setTimeout(() => done(img.complete && img.naturalWidth > 0), 10000);
  });
  entry.ready = (async () => {
    let ok = await load(def.b64 !== undefined ? "data:" + (def.type || "").replace(/[,;].*/, "") + ";base64," + def.b64 : def.via || def.url);
    if (!ok && def.service && !S.disposed) { S.stats.serviceImages++; ok = await load(def.service); }
    entry.ok = ok; S.stats.images++; if (!ok) S.stats.imageErrors++;
  })();
  S.images.set(key, entry);
}
const num = v => (v && typeof v === "object" && "$n" in v ? Number(v.$n) : v);

function pathOf(segments) {
  const p = new W.Path2D();
  for (const [m, ...args] of segments) {
    if (m === "$svg") { p.addPath(new W.Path2D(args[0])); continue; }
    if (m === "$add") {
      const t = args[1];
      p.addPath(pathOf(args[0]), t ? new W.DOMMatrix(t) : undefined);
      continue;
    }
    p[m](...args.map(arg));
  }
  return p;
}
function source(v) {
  if (v.$i) { const e = S.images.get(v.$i); return e && e.ok ? e.img : null; }
  if (v.$c !== undefined) return canvasFor(v.$c, false) || null;
  return null;
}
function style(ctx, v) {
  if (typeof v === "string" || v === null) return v;
  if (v.$g) {
    const a = v.a.map(num);
    const g = v.$g === "linear" ? ctx.createLinearGradient(...a) : v.$g === "radial" ? ctx.createRadialGradient(...a) : ctx.createConicGradient(...a);
    for (const [o, c] of v.s) { try { g.addColorStop(o, c); } catch (e) {} }
    return g;
  }
  if (v.$pt) { const s = source(v.$pt); return s ? ctx.createPattern(s, v.r) : null; }
  return null;
}
function arg(v) {
  if (v === null || typeof v !== "object") return v;
  if (Array.isArray(v)) return v.map(arg);
  if ("$n" in v) return Number(v.$n);
  if ("$u" in v) return undefined;
  if (v.$p) return pathOf(v.$p);
  if (v.$d) {
    const [w, h, b64] = v.$d, bin = W.atob(b64), bytes = new W.Uint8ClampedArray(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    return new W.ImageData(bytes, w, h);
  }
  if ("x" in v && "y" in v) return {x: num(v.x), y: num(v.y)};
  return v;
}
function setState(ctx, [attrs, m, dash]) {
  for (const [k, v] of attrs) ctx[k] = k === "fillStyle" || k === "strokeStyle" ? style(ctx, v) : v;
  ctx.setTransform(...m.map(num));
  ctx.setLineDash(dash);
}
function reset(canvas, ctx, w, h, state) {
  // (a mirrored canvas's size is its attribute, which the mirror sets; setting it again clears it)
  if (canvas.width !== w) canvas.width = w;
  if (canvas.height !== h) canvas.height = h;
  ctx.reset();
  if (!state) return;
  for (const saved of state[0]) { setState(ctx, saved); ctx.save(); }
  setState(ctx, state[1]);
}
// Draw a canvas's picture on the copy's own <canvas>, which has none after its width or height is set
function paint(id, canvas) {
  const node = nodeOf(id);
  if (!canvas?.width || !canvas.height || node?.localName !== "canvas" || !node.width || !node.height) return;
  const ctx = node.getContext("2d");
  if (!ctx) return;
  ctx.clearRect(0, 0, node.width, node.height);
  // (scaled if the two sizes differ, while a batch with the new size waits for its images)
  ctx.drawImage(canvas, 0, 0, node.width, node.height);
}
// Show what a canvas holds now as the background of the copy's <canvas>
//
// A canvas has one picture in the making at a time. One drawn meanwhile gets another afterwards, so an
// animation shows as many pictures as the browser can make, and its last one always. The new picture is
// decoded before it replaces the old one, or the canvas would be blank until it is.
async function picture(id) {
  const shown = S.shown.get(id), canvas = S.canvases.get(id);
  if (!shown || !canvas) return;
  if (shown.busy) { shown.again = true; return; }
  shown.busy = true; shown.again = false;
  let url = null;
  try {
    // (null for a canvas without a width or height)
    const blob = await new Promise(resolve => canvas.toBlob(resolve));
    if (blob) {
      url = URL.createObjectURL(blob);
      const img = new (shown.doc?.defaultView || W).Image();
      img.src = url;
      await img.decode();
    }
    S.stats.pictures++;
  } catch (e) {
    S.stats.pictureErrors++;
    if (url) URL.revokeObjectURL(url);
    url = shown.url;
  }
  shown.busy = false;
  if (S.disposed || S.shown.get(id) !== shown) { if (url && url !== shown.url) URL.revokeObjectURL(url); return; }
  const old = shown.url;
  shown.url = url;
  setPicture(shown);
  if (old && old !== url) URL.revokeObjectURL(old);
  if (shown.again) changed(id);
}
function setPicture(shown) {
  shown.style?.setProperty("background-image", shown.url ? `url("${shown.url}")` : "none", "important");
}
function changed(id) {
  S.dirty.add(id);
  if (!S.frame) S.frame = requestAnimationFrame(repaint);
}
// The shown canvases drawn since the last animation frame, painted or registered again (see the top)
function repaint() {
  S.frame = 0;
  if (S.disposed) return;
  for (const id of S.dirty) {
    const canvas = S.canvases.get(id);
    if (paints) { paint(id, canvas); continue; }
    if (pictures) { picture(id); continue; }
    const doc = S.shown.get(id)?.doc;
    if (!doc?.defaultView || !doc.mozSetImageElement) continue;
    doc.mozSetImageElement("mrt-c2d-" + id, null);
    doc.mozSetImageElement("mrt-c2d-" + id, canvas);
  }
  S.dirty.clear();
}
// Take a canvas's rule out of the tree it was in
function unplace(id, shown) {
  const state = S.sheets.get(shown.root);
  if (state?.rules.delete(id)) state.changed = true;
  if (shown.doc?.defaultView) shown.doc.mozSetImageElement?.("mrt-c2d-" + id, null);
  shown.root = shown.doc = shown.style = null;
}
// Put the rule of every shown canvas into the document or shadow root that the canvas is in now.
//
// The mirror builds a node before it is in a tree, builds a frame's document before its frame has
// one, and moves nodes, so this runs once the nodes are where they belong. A sheet works only in the
// document it was made in, and a shadow root loses its sheets when it moves to another document, or
// when the page's own are set (adopted.js).
function place() {
  if (paints) return;
  for (const [id, shown] of S.shown) {
    const node = nodeOf(id), root = node?.getRootNode(), doc = root?.nodeType === 9 ? root : root?.nodeType === 11 && root.host ? root.ownerDocument : null;
    if (!doc?.defaultView) continue;
    if (shown.root !== root || shown.doc !== doc) {
      unplace(id, shown);
      shown.root = root; shown.doc = doc;
      doc.mozSetImageElement?.("mrt-c2d-" + id, canvasFor(id, true));
      // (one drawn before the page put it in a tree)
      if (pictures && !shown.url && S.canvases.has(id)) changed(id);
    }
    if (node.getAttribute("data-mrt-c2d") !== String(id)) node.setAttribute("data-mrt-c2d", String(id));
    let state = S.sheets.get(root);
    if (state?.doc !== doc) S.sheets.set(root, state = {sheet: new doc.defaultView.CSSStyleSheet(), doc, rules: new Map(), changed: true});
    if (state.rules.get(id) !== shown.rule) { state.rules.set(id, shown.rule); state.changed = true; }
  }
  for (const [root, state] of S.sheets) {
    if (!state.rules.size) { unadopt(root, state); S.sheets.delete(root); continue; }
    if (!state.doc.defaultView) continue;
    if (state.changed) {
      state.sheet.replaceSync(":where(canvas[data-mrt-c2d]) > * { display: none !important; }\n" + Array.from(state.rules.values()).join("\n"));
      state.changed = false;
      if (pictures) {
        // (the first rule is the fallback content's; then each canvas has two, the second for its picture)
        let at = 2;
        for (const canvas of state.rules.keys()) {
          const shown = S.shown.get(canvas);
          shown.style = state.sheet.cssRules[at].style;
          setPicture(shown);
          at += 2;
        }
      }
    }
    if (!Array.from(root.adoptedStyleSheets).includes(state.sheet)) {
      // (a root that moved to another document with no shown canvas left in it)
      try { root.adoptedStyleSheets = [...root.adoptedStyleSheets, state.sheet]; } catch (e) { S.sheets.delete(root); }
    }
  }
}
function unadopt(root, state) {
  try { root.adoptedStyleSheets = Array.from(root.adoptedStyleSheets).filter(x => x !== state.sheet); } catch (e) {}
}
function run(id, cmds) {
  if (id === 0) {
    for (const [, drop] of cmds) {
      S.canvases.delete(drop);
      const shown = S.shown.get(drop);
      // (one that is still in the copy keeps its size and its last picture)
      if (shown && !nodeOf(drop)?.isConnected) {
        unplace(drop, shown); S.shown.delete(drop);
        if (shown.url) URL.revokeObjectURL(shown.url);
      }
    }
    return;
  }
  // (a canvas another one draws from is not shown itself; its copy into the shown one marks that)
  if (paints || S.shown.has(id)) changed(id);
  const canvas = canvasFor(id, true), ctx = canvas.getContext("2d");
  if (!ctx) return;
  for (const cmd of cmds) {
    S.stats.commands++;
    try {
      const [m, ...args] = cmd;
      if (m === "=") ctx[args[0]] = args[0] === "fillStyle" || args[0] === "strokeStyle" ? style(ctx, args[1]) : num(args[1]);
      else if (m === "$r") reset(canvas, ctx, args[0], args[1], args[2]);
      else if (m === "drawImage") {
        const s = source(args[0]);
        if (s && s.width !== 0 && s.height !== 0) ctx.drawImage(s, ...args.slice(1).map(arg));
      } else ctx[m](...args.map(arg));
    } catch (e) { S.stats.throws++; }
  }
}
const imagesOf = (v, out) => {
  if (Array.isArray(v)) { for (const x of v) imagesOf(x, out); return out; }
  if (v && typeof v === "object") {
    if (v.$i) out.add(v.$i);
    if (v.$pt) imagesOf(v.$pt, out);
  }
  return out;
};

return {
  canvases: S.canvases,
  stats: S.stats,
  // The copy's <canvas> of runtime canvas `id` shows its picture (see the top), from the next place()
  // on. Called when the mirror builds the element and when its attributes change.
  show(id, node) {
    if (paints) { changed(id); return; }
    const dim = (attr, fallback) => {
      const m = /^[\t\n\f\r ]*\+?(\d+)/.exec(node.getAttribute(attr) || "");
      return m && Number(m[1]) <= 0x7fffffff ? Number(m[1]) : fallback;
    };
    const w = dim("width", 300), h = dim("height", 150), sel = `canvas[data-mrt-c2d="${id}"]`;
    const rule = `:where(${sel}) { display: inline-block; width: ${w}px; aspect-ratio: ${w} / ${Math.max(h, 0)}; }` +
      `${sel} { content-visibility: hidden !important;` + (pictures ? "" : ` background-image: -moz-element(#mrt-c2d-${id}) !important;`) +
      ` background-size: 100% 100% !important;` +
      ` background-repeat: no-repeat !important; background-origin: content-box !important; background-clip: content-box !important; }`;
    const shown = S.shown.get(id);
    if (shown) shown.rule = rule; else S.shown.set(id, {rule, root: null, doc: null, style: null, url: null, busy: false, again: false});
  },
  place,
  image: defineImage,
  // one "c2d" op: [[id, commands], ...], run after the batches before it and the images they draw
  apply(batches) {
    S.stats.batches++;
    const keys = imagesOf(batches.map(b => b[1]), new Set());
    const waits = [];
    // (`ok`, not the image's `complete`, which WebKit can set before the load event that sets `ok`)
    for (const key of keys) { const e = S.images.get(key); if (e && !e.ok) waits.push(e.ready); }
    const go = () => { if (!S.disposed) for (const [id, cmds] of batches) run(id, cmds); };
    if (!waits.length) S.queue = S.queue.then(go);
    else S.queue = S.queue.then(() => Promise.all(waits)).then(go);
    S.queue = S.queue.catch(() => {});
  },
  idle: () => S.queue,
  dispose() {
    S.disposed = true;
    for (const shown of S.shown.values()) if (shown.url) URL.revokeObjectURL(shown.url);
    S.canvases.clear(); S.images.clear(); S.shown.clear(); S.dirty.clear();
    if (S.frame) cancelAnimationFrame(S.frame);
    for (const [root, state] of S.sheets) unadopt(root, state);
    S.sheets.clear();
  },
};
};
