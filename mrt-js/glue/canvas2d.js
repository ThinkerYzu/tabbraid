  // ---- 2d canvas, drawn by the HTTP viewer (B242, task 99413) ----
  //
  // The runtime has no pixels (SPEC decision 11). Gecko's CanvasRenderingContext2D draws into its
  // own target; here a context records what the page asks of it as commands, and the HTTP viewer
  // runs them on a real 2d context of its copy's <canvas> (bench/http-viewer/canvas2d.js), as the
  // viewer's WebGL runs the page's WebGL batches. The commands go with the mirror's updates
  // (mirrorFlush, op "c2d"); an image a command draws is defined once per viewer (op "c2di"): its
  // URL, which the viewer loads itself, or the bytes of a runtime blob: URL.
  //
  // A new viewer (a snapshot) gets each canvas rebuilt from its journal: the commands since its
  // last reset point, which are a size set (HTMLCanvasElement's width or height: the bitmap and the
  // context's state are reset) and a clearRect that covers the whole canvas with no clip, where the
  // journal starts again from the context's state (its attributes, transform, line dash and saved
  // states). A journal past its budget is dropped: a new viewer shows that canvas blank until its
  // next reset point. Canvases are rebuilt in the order of their last reset point, so a canvas
  // another one copies from is rebuilt first; the copy gets the source's latest picture, not the
  // one it had then.
  //
  // Not built (GAPS B15's canvas part): the pixels are not read back (getImageData, toDataURL and
  // isPointInPath answer as before: transparent, "data:,", false), measureText's metrics are the
  // stub's guess, and a pattern's setTransform is ignored. Without an HTTP viewer nothing is
  // recorded.
  const C2D_JOURNAL_ONE = 8 * 1024 * 1024, C2D_JOURNAL_ALL = 32 * 1024 * 1024;
  const c2d = share("canvas2d", () => ({
    ctxs: new Map(),      // id -> WeakRef(context state)
    images: new Map(),    // image key -> its definition for the viewer
    sentImages: new Set(),// keys the current viewer has
    imageKeys: new WeakMap(), // an <img> or blob URL -> key
    nextImage: 1, seq: 0, bytes: 0, drops: [],
    stats: { contexts: 0, commands: 0, resets: 0, overflows: 0, flushed: 0, replayed: 0, methods: {} },
  }));
  const C2D_DEFAULTS = {
    globalAlpha: 1, globalCompositeOperation: "source-over", strokeStyle: "#000000", fillStyle: "#000000",
    shadowOffsetX: 0, shadowOffsetY: 0, shadowBlur: 0, shadowColor: "rgba(0, 0, 0, 0)", filter: "none",
    imageSmoothingEnabled: true, lineWidth: 1, lineCap: "butt", lineJoin: "miter",
    miterLimit: 10, lineDashOffset: 0, font: "10px sans-serif", textAlign: "start", textBaseline: "alphabetic",
    direction: "inherit", letterSpacing: "0px", fontKerning: "auto", fontStretch: "normal", fontVariantCaps: "normal",
    textRendering: "auto", wordSpacing: "0px",
  };
  // the attributes' enumerations (CanvasRenderingContext2D.webidl): another value is ignored
  const C2D_ENUMS = {
    lineCap: ["butt", "round", "square"], lineJoin: ["round", "bevel", "miter"],
    textAlign: ["start", "end", "left", "right", "center"], textBaseline: ["top", "hanging", "middle", "alphabetic", "ideographic", "bottom"],
    direction: ["ltr", "rtl", "inherit"], fontKerning: ["auto", "normal", "none"],
    fontStretch: ["ultra-condensed", "extra-condensed", "condensed", "semi-condensed", "normal", "semi-expanded", "expanded", "extra-expanded", "ultra-expanded"],
    fontVariantCaps: ["normal", "small-caps", "all-small-caps", "petite-caps", "all-petite-caps", "unicase", "titling-caps"],
    textRendering: ["auto", "optimizeSpeed", "optimizeLegibility", "geometricPrecision"],
  };
  const C2D_NUMBERS = new Set(["globalAlpha", "shadowOffsetX", "shadowOffsetY", "shadowBlur", "lineWidth", "miterLimit", "lineDashOffset"]);
  const C2D_COMPOSITE = new Set(["source-over", "source-in", "source-out", "source-atop", "destination-over", "destination-in",
    "destination-out", "destination-atop", "lighter", "copy", "xor", "multiply", "screen", "overlay", "darken", "lighten",
    "color-dodge", "color-burn", "hard-light", "soft-light", "difference", "exclusion", "hue", "saturation", "color", "luminosity"]);
  const c2dState = share("c2dState", () => new WeakMap());   // a context -> its state (all windows: a frame's members accept the page's contexts)
  const c2dOn = () => !isWorker && !!env.httpViewer;
  const c2dFinalizer = typeof FinalizationRegistry === "undefined" ? null : new FinalizationRegistry(id => {
    const ref = c2d.ctxs.get(id);
    if (ref && !ref.deref()) {
      c2d.ctxs.delete(id);
      c2d.drops.push(id);
    }
  });
  const illegal2d = name => ({ [name]: function () { throw new TypeError("Illegal constructor."); } })[name];
  const brand2d = (iface, member) => new TypeError(`'${member}' called on an object that does not implement interface ${iface}.`);
  const num2d = v => (numberIsFinite(v) && !objectIs(v, -0) ? v : { $n: objectIs(v, -0) ? "-0" : String(v) });
  const canvasDim = (canvas, name) => {
    const m = /^[\t\n\f\r ]*\+?(\d+)/.exec(readAttribute(canvas, name) || "");
    const v = m ? Number(m[1]) : NaN;
    return numberIsFinite(v) && v <= 0x7fffffff ? v : (name === "width" ? 300 : 150);
  };

  // Gecko's NS_ERROR_DOM_INDEX_SIZE_ERR message
  const INDEX_SIZE = "Index or size is negative or greater than the allowed amount";
  // A color as the 2d context keeps it (CanvasRenderingContext2D::ParseColor), or null when CSS does
  // not parse it, which leaves the attribute as it was: Servo's parser through CSS.supports' native,
  // cached. Serialized as Gecko's (#rrggbb when opaque, else rgba(r, g, b, a)) for #hex, rgb() and
  // rgba() with numbers; any other color (a name, hsl(), ...) keeps its text (GAPS B242's limits).
  // the alpha as nsStyleUtil::ColorComponentToFloat gives it: the 8-bit value with two decimals when
  // they give it back, else three
  const alphaText = a => {
    const a8 = mathRound(a * 255), two = mathRound(a8 / 255 * 100) / 100;
    return String(mathRound(two * 255) === a8 ? two : mathRound(a8 / 255 * 1000) / 1000);
  };
  const colorCache = new Map();
  function canvasColor(v) {
    v = String(v);
    let out = colorCache.get(v);
    if (out !== undefined) return out;
    out = null;
    if (__mrtStyle(8, "", "color", v, false) === "1") {
      const t = v.trim().toLowerCase();
      let rgba = null, m = /^#([0-9a-f]{3,8})$/.exec(t);
      if (m && [3, 4, 6, 8].includes(m[1].length)) {
        const h = m[1].length < 5 ? m[1].replace(/./g, c => c + c) : m[1];
        rgba = [0, 2, 4].map(i => parseInt(h.slice(i, i + 2), 16)).concat(h.length === 8 ? parseInt(h.slice(6), 16) / 255 : 1);
      } else if ((m = /^rgba?\(\s*([\d.]+)\s*,?\s*([\d.]+)\s*,?\s*([\d.]+)\s*(?:[,/]\s*([\d.]+%?)\s*)?\)$/.exec(t))) {
        rgba = [1, 2, 3].map(i => mathMax(0, mathMin(255, mathRound(Number(m[i])))));
        rgba.push(m[4] === undefined ? 1 : mathMax(0, mathMin(1, m[4].endsWith("%") ? parseFloat(m[4]) / 100 : Number(m[4]))));
      }
      if (rgba && rgba.every(numberIsFinite)) {
        const [r, g, b, a] = rgba;
        out = a === 1 ? "#" + [r, g, b].map(c => c.toString(16).padStart(2, "0")).join("")
          : `rgba(${r}, ${g}, ${b}, ${alphaText(a)})`;
      } else out = v.trim();
    }
    if (colorCache.size >= 4096) colorCache.clear();
    colorCache.set(v, out);
    return out;
  }

  // ImageData (ImageData.webidl): width, height and its pixels
  const imageDatas = new WeakMap();
  const ImageData = function ImageData(a, b, c) {
    if (!new.target) throw new TypeError("ImageData constructor: 'new' is required");
    let data, w, h;
    if (a instanceof Uint8ClampedArray) {
      if (arguments.length < 2) throw new TypeError("ImageData constructor: At least 2 arguments required, but only 1 passed");
      data = a; w = Number(b) >>> 0;
      if (data.length === 0 || data.length % 4 !== 0) throw new DOMException("An attempt was made to use an object that is not, or is no longer, usable", "InvalidStateError");
      if (w === 0 || (data.length / 4) % w !== 0) throw new DOMException(INDEX_SIZE, "IndexSizeError");
      h = c === undefined ? data.length / 4 / w : Number(c) >>> 0;
      if (h * w * 4 !== data.length) throw new DOMException(INDEX_SIZE, "IndexSizeError");
    } else {
      if (arguments.length < 2) throw new TypeError(`ImageData constructor: At least 2 arguments required, but only ${arguments.length} passed`);
      w = Number(a) >>> 0; h = Number(b) >>> 0;
      if (w === 0 || h === 0) throw new DOMException(INDEX_SIZE, "IndexSizeError");
      data = new Uint8ClampedArray(w * h * 4);
    }
    imageDatas.set(this, { width: w, height: h, data });
  };
  for (const m of ["width", "height", "data"]) {
    getter(ImageData.prototype, m, function () {
      const d = imageDatas.get(this);
      if (!d) throw brand2d("ImageData", `get ${m}`);
      return d[m];
    });
  }
  defineOwn(ImageData.prototype, Symbol.toStringTag, { value: "ImageData", configurable: true });
  define(global, "ImageData", ImageData);
  const makeImageData = (w, h) => new ImageData(mathMax(1, mathAbs(w | 0)), mathMax(1, mathAbs(h | 0)));

  // CanvasGradient and CanvasPattern: sent by value, the gradient's stops as they are when it is used
  const CanvasGradient = illegal2d("CanvasGradient"), CanvasPattern = illegal2d("CanvasPattern");
  const gradients = new WeakMap(), patterns = new WeakMap();
  define(CanvasGradient.prototype, "addColorStop", function (offset, color) {
    const g = gradients.get(this);
    if (!g) throw brand2d("CanvasGradient", "addColorStop");
    if (arguments.length < 2) throw new TypeError(`CanvasGradient.addColorStop: At least 2 arguments required, but only ${arguments.length} passed`);
    offset = Number(offset);
    if (!numberIsFinite(offset)) throw new TypeError("CanvasGradient.addColorStop: Argument 1 is not a finite floating-point value.");
    if (offset < 0 || offset > 1) throw new DOMException("CanvasGradient.addColorStop: Offset out of 0-1.0 range", "IndexSizeError");
    const c = canvasColor(color);
    if (c === null) throw new DOMException("CanvasGradient.addColorStop: Invalid color", "SyntaxError");
    g.stops.push([offset, c]);
    g.v++;
  });
  define(CanvasPattern.prototype, "setTransform", function () { if (!patterns.get(this)) throw brand2d("CanvasPattern", "setTransform"); stub("CanvasPattern.setTransform"); });
  for (const [C, name] of [[CanvasGradient, "CanvasGradient"], [CanvasPattern, "CanvasPattern"]]) {
    defineOwn(C.prototype, Symbol.toStringTag, { value: name, configurable: true });
    define(global, name, C);
  }

  // Path2D: its segments, sent by value with the call that uses it
  const paths = new WeakMap();
  const PATH_OPS = { closePath: 0, moveTo: 2, lineTo: 2, quadraticCurveTo: 4, bezierCurveTo: 6, arcTo: 5, rect: 4, roundRect: 4, arc: 5, ellipse: 7 };
  const Path2D = function Path2D(init) {
    if (!new.target) throw new TypeError("Path2D constructor: 'new' is required");
    const ops = [];
    if (init !== undefined) {
      const other = paths.get(init);
      if (other) ops.push(...other.ops);
      else ops.push(["$svg", String(init)]);
    }
    paths.set(this, { ops });
  };
  for (const [m, min] of objectEntries(PATH_OPS)) {
    define(Path2D.prototype, m, function (...args) {
      const p = paths.get(this);
      if (!p) throw brand2d("Path2D", m);
      if (args.length < min) throw new TypeError(`Path2D.${m}: At least ${min} arguments required, but only ${args.length} passed`);
      p.ops.push([m, ...args.map(pathArg)]);
    });
  }
  define(Path2D.prototype, "addPath", function (path, transform) {
    const p = paths.get(this), other = paths.get(path);
    if (!p) throw brand2d("Path2D", "addPath");
    if (!other) throw new TypeError("Path2D.addPath: Argument 1 does not implement interface Path2D.");
    const t = transform && typeof transform === "object"
      ? [transform.a ?? transform.m11 ?? 1, transform.b ?? transform.m12 ?? 0, transform.c ?? transform.m21 ?? 0,
         transform.d ?? transform.m22 ?? 1, transform.e ?? transform.m41 ?? 0, transform.f ?? transform.m42 ?? 0].map(Number)
      : null;
    p.ops.push(["$add", other.ops.slice(), t]);
  });
  defineOwn(Path2D.prototype, Symbol.toStringTag, { value: "Path2D", configurable: true });
  define(global, "Path2D", Path2D);
  // a path argument: numbers, roundRect's radii (a number, a DOMPointInit or a list of them), booleans
  function pathArg(v) {
    if (typeof v === "number") return num2d(v);
    if (typeof v === "boolean" || typeof v === "string") return v;
    if (arrayIsArray(v)) return v.map(pathArg);
    if (v && typeof v === "object") return { x: num2d(Number(v.x || 0)), y: num2d(Number(v.y || 0)) };
    return num2d(Number(v));
  }

  // An image for the viewer: its key, defined once ("c2di") for the viewer. An <img>'s URL, or for
  // a blob: URL its bytes (the viewer cannot read the runtime's blobs); null when there is nothing
  // to draw (not loaded, or broken), as Gecko draws nothing then
  function imageKey(img) {
    const url = img.currentSrc || "";
    if (!url || !img.complete || !img.naturalWidth) return null;
    let key = c2d.imageKeys.get(img);
    if (key && c2d.images.get(key)?.url === url) return key;
    let def;
    if (isBlobURL(url)) {
      const entry = __mrtBlobURL(2, url, global.origin, true, clockNow());
      if (!entry) return null;
      def = { url, b64: entry[0].toBase64(), type: entry[1] };
    } else {
      def = { url, cors: readAttribute(img, "crossorigin") };
      // (task 6ba8a) with the proxy-resources option, the viewer loads it from its service
      const via = viewerImageVia(url, img);
      if (via !== undefined) def.via = via;
      else {
        // (without it, only if the viewer cannot load the image itself, B692)
        const service = viewerImageService(url, img);
        if (service !== undefined) def.service = service;
      }
    }
    key = "i" + c2d.nextImage++;
    c2d.images.set(key, def);
    c2d.imageKeys.set(img, key);
    return key;
  }
  // A drawImage or createPattern source: an image by key, another canvas by its id; null when it
  // draws nothing
  function sourceArg(v, member) {
    if (typeof HTMLImageElement === "function" && v instanceof HTMLImageElement) {
      const key = imageKey(v);
      return key ? { $i: key } : null;
    }
    if (typeof HTMLCanvasElement === "function" && v instanceof HTMLCanvasElement) {
      // (Gecko's messages: drawImage's, and createPattern's naming the side)
      const w0 = canvasDim(v, "width") === 0, h0 = canvasDim(v, "height") === 0;
      if ((w0 || h0) && /drawImage/.test(member)) throw new DOMException(`${member}: Passed-in canvas is empty`, "InvalidStateError");
      if (w0) throw new DOMException(`${member}: Passed-in canvas has width 0`, "InvalidStateError");
      if (h0) throw new DOMException(`${member}: Passed-in canvas has height 0`, "InvalidStateError");
      const other = contexts.get(v), st = other && c2dState.get(other);
      if (st) return { $c: st.id };
      if (other) stub("2d drawImage of a WebGL canvas");
      return null;
    }
    if (typeof HTMLVideoElement === "function" && v instanceof HTMLVideoElement) { stub("2d drawImage of a video"); return null; }
    throw new TypeError(`${member}: Argument 1 could not be converted to any of: HTMLImageElement, SVGImageElement, HTMLCanvasElement, HTMLVideoElement, OffscreenCanvas, ImageBitmap, VideoFrame.`);
  }
  // a fillStyle or strokeStyle as the viewer rebuilds it
  function styleArg(v) {
    if (typeof v === "string") return v;
    const g = gradients.get(v);
    if (g) return { $g: g.kind, a: g.args.map(num2d), s: g.stops.slice() };
    const p = patterns.get(v);
    if (p) return { $pt: p.src, r: p.rep };
    return null;
  }

  // ---- the context's state and its journal ----

  const freshState = () => objectAssign({ m: [1, 0, 0, 1, 0, 0], dash: [], clip: false }, C2D_DEFAULTS);
  const copyState = s => objectAssign({}, s, { m: s.m.slice(), dash: s.dash.slice() });
  // the state as the viewer sets it again at a reset point: attributes that are not the default
  function stateRecord(s) {
    const attrs = [];
    for (const k of objectKeys(C2D_DEFAULTS)) {
      if (s[k] === C2D_DEFAULTS[k]) continue;
      attrs.push([k, k === "fillStyle" || k === "strokeStyle" ? styleArg(s[k]) : s[k]]);
    }
    return [attrs, s.m.map(num2d), s.dash.slice()];
  }
  const cmdSize = cmd => {
    let n = 16;
    for (const a of cmd) n += typeof a === "string" ? a.length + 4 : typeof a === "object" && a !== null ? jsonStringify(a).length : 10;
    return n;
  };
  function record(st, cmd) {
    c2d.stats.commands++;
    const m = cmd[0] === "=" ? "=" + cmd[1] : cmd[0];
    c2d.stats.methods[m] = (c2d.stats.methods[m] || 0) + 1;
    const size = cmdSize(cmd);
    if (mirror.on) { st.pending.push(cmd); st.pendingBytes += size; }
    if (st.dropped) return;
    if (st.bytes + size > C2D_JOURNAL_ONE || c2d.bytes + size > C2D_JOURNAL_ALL) {
      c2d.stats.overflows++;
      c2d.bytes -= st.bytes;
      st.journal = []; st.bytes = 0; st.dropped = true;
      return;
    }
    st.journal.push(cmd); st.bytes += size; c2d.bytes += size;
  }
  // A reset point: the journal starts again with the bitmap cleared and the state given (`keep`:
  // the context's state; else the default one, a size set)
  function resetPoint(st, keep) {
    c2d.stats.resets++;
    c2d.bytes -= st.bytes;
    if (!keep) { st.s = freshState(); st.stack = []; }
    const w = canvasDim(st.canvas, "width"), h = canvasDim(st.canvas, "height");
    st.w = w; st.h = h;
    const cmd = ["$r", w, h, keep ? [st.stack.map(stateRecord), stateRecord(st.s)] : null];
    const size = cmdSize(cmd);
    st.journal = [cmd]; st.bytes = size; c2d.bytes += size; st.dropped = false;
    st.since = ++c2d.seq;
    if (mirror.on) { st.pending = [cmd]; st.pendingBytes = size; st.reset = true; }
  }
  // the canvas's size changed by its attribute: a reset point before the next command
  function checkSize(st) {
    if (canvasDim(st.canvas, "width") !== st.w || canvasDim(st.canvas, "height") !== st.h) resetPoint(st, false);
  }
  if (!isWorker) global.__mrt.canvas2dResized = canvas => {
    const ctx = contexts.get(canvas), st = ctx && c2dState.get(ctx);
    if (!st) return;
    if (c2dOn()) resetPoint(st, false);
    else { st.s = freshState(); st.stack = []; }
  };
  // whether a clearRect covers the whole bitmap: no clip in this state or a saved one, and a
  // transform that only scales and moves
  function coversCanvas(st, x, y, w, h) {
    if (st.s.clip || st.stack.some(s => s.clip)) return false;
    const [a, b, c, d, e, f] = st.s.m;
    if (b !== 0 || c !== 0) return false;
    const x0 = a * x + e, x1 = a * (x + w) + e, y0 = d * y + f, y1 = d * (y + h) + f;
    return mathMin(x0, x1) <= 0 && mathMin(y0, y1) <= 0 && mathMax(x0, x1) >= st.w && mathMax(y0, y1) >= st.h;
  }
  const mul = (m, [a, b, c, d, e, f]) => [m[0] * a + m[2] * b, m[1] * a + m[3] * b, m[0] * c + m[2] * d, m[1] * c + m[3] * d,
    m[0] * e + m[2] * f + m[4], m[1] * e + m[3] * f + m[5]];
  const finite = (...v) => v.every(numberIsFinite);

  // The canvas's commands for the viewer, at a mirror flush: every journal for a new viewer (in the
  // order of their last reset point), else what came since the last flush
  const canvas2dLink = {
    flush(ops) {
      if (!c2dOn()) return;
      if (mirror.snapshot) c2d.sentImages.clear();
      const live = [];
      for (const [id, ref] of c2d.ctxs) {
        const st = ref.deref();
        if (!st) { c2d.ctxs.delete(id); c2d.drops.push(id); continue; }
        live.push(st);
      }
      const batches = [];
      if (mirror.snapshot) {
        c2d.drops.length = 0;
        live.sort((a, b) => a.since - b.since);
        for (const st of live) {
          st.pending = []; st.pendingBytes = 0; st.reset = false;
          const cmds = st.dropped ? [["$r", st.w, st.h, [st.stack.map(stateRecord), stateRecord(st.s)]]] : st.journal;
          batches.push([st.id, cmds]);
          c2d.stats.replayed += cmds.length;
        }
      } else {
        if (c2d.drops.length) batches.push([0, c2d.drops.splice(0).map(id => ["$drop", id])]);
        for (const st of live) {
          if (!st.pending.length) continue;
          batches.push([st.id, st.pending]);
          c2d.stats.flushed += st.pending.length;
          st.pending = []; st.pendingBytes = 0; st.reset = false;
        }
      }
      for (const st of live) st.checked = false;
      if (!batches.length) return;
      // the images these commands draw, defined before them
      const want = new Set();
      const scan = v => {
        if (arrayIsArray(v)) { for (const x of v) scan(x); return; }
        if (v && typeof v === "object") {
          if (v.$i) want.add(v.$i);
          if (v.$pt) scan(v.$pt);
          if (v.s) scan(v.s);
          for (const k of ["a", "c"]) if (arrayIsArray(v[k])) scan(v[k]);
        }
      };
      for (const [, cmds] of batches) scan(cmds);
      for (const key of want) {
        if (c2d.sentImages.has(key) || !c2d.images.has(key)) continue;
        c2d.sentImages.add(key);
        ops.push(["c2di", key, c2d.images.get(key)]);
      }
      ops.push(["c2d", batches]);
    },
    stats: () => objectAssign({ live: c2d.ctxs.size, journalBytes: c2d.bytes }, c2d.stats),
  };

  // ---- the context (CanvasRenderingContext2D.webidl) ----

  const CanvasRenderingContext2D = illegal2d("CanvasRenderingContext2D");
  const st2d = (self, member) => {
    const st = c2dState.get(self);
    if (!st) throw brand2d("CanvasRenderingContext2D", member);
    return st;
  };
  function makeContext2D(canvas) {
    const ctx = objectCreate(CanvasRenderingContext2D.prototype);
    // (the canvas's mirror node id only for an HTTP viewer, whose copy the commands name it in: task
    // cdad1, a checkpoint saves a page without one, whose mirror state is untouched)
    const st = { id: c2dOn() ? global.__mrt.mirrorNodeId(canvas) : 0, canvas, s: freshState(), stack: [], journal: [], bytes: 0,
                 pending: [], pendingBytes: 0, reset: false, dropped: false, since: 0, w: 0, h: 0, checked: false };
    c2dState.set(ctx, st);
    if (c2dOn()) {
      c2d.stats.contexts++;
      c2d.ctxs.set(st.id, new WeakRef(st));
      if (c2dFinalizer) c2dFinalizer.register(ctx, st.id);
      resetPoint(st, false);
      st.pending = mirror.on ? st.journal.slice() : [];
    }
    return ctx;
  }
  // A drawing command: recorded for the viewer, after a size change made since the last flush
  function draw(st, cmd) {
    if (!c2dOn()) return;
    if (!st.checked) { st.checked = true; checkSize(st); }
    // a gradient's stops added after it was set: set again, as it is now
    for (let i = 0; i < 2; i++) {
      const k = i === 0 ? "fillStyle" : "strokeStyle";
      const g = gradients.get(st.s[k]);
      if (g && st.s[k + "V"] !== g.v) { st.s[k + "V"] = g.v; record(st, ["=", k, styleArg(st.s[k])]); }
    }
    record(st, cmd);
  }
  define(global, "CanvasRenderingContext2D", CanvasRenderingContext2D);
  defineOwn(CanvasRenderingContext2D.prototype, Symbol.toStringTag, { value: "CanvasRenderingContext2D", configurable: true });
  getter(CanvasRenderingContext2D.prototype, "canvas", function () { return st2d(this, "get canvas").canvas; });
  for (const name of objectKeys(C2D_DEFAULTS)) {
    getter(CanvasRenderingContext2D.prototype, name, function () { return st2d(this, `get ${name}`).s[name]; }, function (v) {
      const st = st2d(this, `set ${name}`);
      if (C2D_NUMBERS.has(name)) {
        v = Number(v);
        if (!numberIsFinite(v)) return;
        if ((name === "lineWidth" || name === "miterLimit") && v <= 0) return;
        if (name === "shadowBlur" && v < 0) return;
        if (name === "globalAlpha" && (v < 0 || v > 1)) return;
      } else if (name === "imageSmoothingEnabled") v = !!v;
      else if (name === "fillStyle" || name === "strokeStyle" || name === "shadowColor") {
        if (name === "shadowColor" || (!gradients.has(v) && !patterns.has(v))) {
          v = canvasColor(v);
          if (v === null) return;
        }
      } else {
        v = String(v);
        if (C2D_ENUMS[name] && !C2D_ENUMS[name].includes(v)) return;
        if (name === "globalCompositeOperation" && !C2D_COMPOSITE.has(v)) return;
      }
      st.s[name] = v;
      if (name === "fillStyle" || name === "strokeStyle") st.s[name + "V"] = gradients.get(v)?.v;
      draw(st, ["=", name, name === "fillStyle" || name === "strokeStyle" ? styleArg(v) : typeof v === "number" ? num2d(v) : v]);
    });
  }
  const P = CanvasRenderingContext2D.prototype;
  const need = (args, n, member) => {
    if (args.length < n) throw new TypeError(`CanvasRenderingContext2D.${member}: At least ${n} argument${n > 1 ? "s" : ""} required, but only ${args.length} passed`);
  };
  // path building and drawing with numbers only
  for (const [m, n] of objectEntries(objectAssign({}, PATH_OPS, { fillRect: 4, strokeRect: 4, beginPath: 0 }))) {
    define(P, m, function (...args) {
      const st = st2d(this, m);
      need(args, n, m);
      draw(st, [m, ...args.map(pathArg)]);
    });
  }
  define(P, "clearRect", function (...args) {
    const st = st2d(this, "clearRect");
    need(args, 4, "clearRect");
    const [x, y, w, h] = args.map(Number);
    if (c2dOn() && finite(x, y, w, h)) {
      if (!st.checked) { st.checked = true; checkSize(st); }
      if (coversCanvas(st, x, y, w, h)) resetPoint(st, true);
    }
    draw(st, ["clearRect", ...args.map(pathArg)]);
  });
  // fill, stroke, clip: (path?, fillRule?)
  for (const m of ["fill", "stroke", "clip"]) {
    define(P, m, function (...args) {
      const st = st2d(this, m);
      if (m === "clip") st.s.clip = true;
      const enc = args.map(a => {
        const p = paths.get(a);
        if (p) return { $p: p.ops.slice() };
        if (a === undefined) return { $u: 1 };
        return String(a);
      });
      draw(st, [m, ...enc]);
    });
  }
  for (const m of ["fillText", "strokeText"]) {
    define(P, m, function (...args) {
      const st = st2d(this, m);
      need(args, 3, m);
      draw(st, [m, String(args[0]), ...args.slice(1).map(a => num2d(Number(a)))]);
    });
  }
  define(P, "save", function () {
    const st = st2d(this, "save");
    st.stack.push(copyState(st.s));
    draw(st, ["save"]);
  });
  define(P, "restore", function () {
    const st = st2d(this, "restore");
    if (!st.stack.length) return;
    st.s = st.stack.pop();
    draw(st, ["restore"]);
  });
  define(P, "reset", function () {
    const st = st2d(this, "reset");
    if (c2dOn()) resetPoint(st, false);
    else { st.s = freshState(); st.stack = []; }
  });
  define(P, "isContextLost", function () { st2d(this, "isContextLost"); return false; });
  define(P, "getContextAttributes", function () {
    st2d(this, "getContextAttributes");
    return { alpha: true, colorSpace: "srgb", desynchronized: false, willReadFrequently: false };
  });
  // the transform, kept here too (getTransform, and whether a clearRect covers the canvas)
  const transforms = {
    scale: (m, [x, y]) => mul(m, [x, 0, 0, y, 0, 0]),
    rotate: (m, [r]) => mul(m, [mathCos(r), mathSin(r), -mathSin(r), mathCos(r), 0, 0]),
    translate: (m, [x, y]) => mul(m, [1, 0, 0, 1, x, y]),
    transform: (m, t) => mul(m, t),
    setTransform: (m, t) => t.slice(),
  };
  for (const [name, n] of [["scale", 2], ["rotate", 1], ["translate", 2], ["transform", 6], ["setTransform", 0]]) {
    define(P, name, function (...args) {
      const st = st2d(this, name);
      need(args, n, name);
      let v;
      if (name === "setTransform" && args.length < 6) {
        const t = args[0] || {};
        v = [t.a ?? t.m11 ?? 1, t.b ?? t.m12 ?? 0, t.c ?? t.m21 ?? 0, t.d ?? t.m22 ?? 1, t.e ?? t.m41 ?? 0, t.f ?? t.m42 ?? 0].map(Number);
      } else v = args.slice(0, name === "setTransform" ? 6 : n).map(Number);
      // a non-finite argument changes nothing (the spec's "if any of the arguments are infinite or NaN, return")
      if (!finite(...v)) return;
      st.s.m = transforms[name](st.s.m, v);
      draw(st, ["setTransform", ...st.s.m.map(num2d)]);
    });
  }
  define(P, "resetTransform", function () {
    const st = st2d(this, "resetTransform");
    st.s.m = [1, 0, 0, 1, 0, 0];
    draw(st, ["setTransform", 1, 0, 0, 1, 0, 0]);
  });
  define(P, "getTransform", function () {
    const [a, b, c, d, e, f] = st2d(this, "getTransform").s.m;
    return { a, b, c, d, e, f, m11: a, m12: b, m21: c, m22: d, m41: e, m42: f, is2D: true,
             isIdentity: a === 1 && b === 0 && c === 0 && d === 1 && e === 0 && f === 0 };
  });
  define(P, "setLineDash", function (segments) {
    const st = st2d(this, "setLineDash");
    need(arguments, 1, "setLineDash");
    // sequence<unrestricted double> (Web IDL's conversion, which runs the page's iterator)
    const list = webidlSequence(segments, Number, () => new TypeError("CanvasRenderingContext2D.setLineDash: Argument 1 can't be converted to a sequence."));
    for (let i = 0; i < list.length; i++) if (!numberIsFinite(list[i]) || list[i] < 0) return;
    if (list.length % 2) { const n = list.length; for (let i = 0; i < n; i++) appendOwn(list, list[i]); }
    st.s.dash = list;
    draw(st, ["setLineDash", st.s.dash.map(num2d)]);
  });
  define(P, "getLineDash", function () { return st2d(this, "getLineDash").s.dash.slice(); });
  define(P, "drawImage", function (...args) {
    const st = st2d(this, "drawImage");
    if (args.length !== 3 && args.length !== 5 && args.length !== 9) {
      throw new TypeError(`CanvasRenderingContext2D.drawImage: ${args.length} is not a valid argument count for any overload.`);
    }
    const src = sourceArg(args[0], "CanvasRenderingContext2D.drawImage");
    if (!src) return;
    draw(st, ["drawImage", src, ...args.slice(1).map(a => num2d(Number(a)))]);
  });
  define(P, "createLinearGradient", function (...args) {
    st2d(this, "createLinearGradient");
    need(args, 4, "createLinearGradient");
    const g = objectCreate(CanvasGradient.prototype);
    gradients.set(g, { kind: "linear", args: args.slice(0, 4).map(Number), stops: [], v: 0 });
    return g;
  });
  define(P, "createRadialGradient", function (...args) {
    st2d(this, "createRadialGradient");
    need(args, 6, "createRadialGradient");
    if (Number(args[2]) < 0 || Number(args[5]) < 0) throw new DOMException("CanvasRenderingContext2D.createRadialGradient: Negative radius", "IndexSizeError");
    const g = objectCreate(CanvasGradient.prototype);
    gradients.set(g, { kind: "radial", args: args.slice(0, 6).map(Number), stops: [], v: 0 });
    return g;
  });
  define(P, "createConicGradient", function (...args) {
    st2d(this, "createConicGradient");
    need(args, 3, "createConicGradient");
    const g = objectCreate(CanvasGradient.prototype);
    gradients.set(g, { kind: "conic", args: args.slice(0, 3).map(Number), stops: [], v: 0 });
    return g;
  });
  define(P, "createPattern", function (image, repetition) {
    st2d(this, "createPattern");
    need(arguments, 2, "createPattern");
    const rep = repetition === null || repetition === "" ? "repeat" : String(repetition);
    if (!["repeat", "repeat-x", "repeat-y", "no-repeat"].includes(rep)) throw new DOMException("CanvasRenderingContext2D.createPattern: Invalid pattern keyword", "SyntaxError");
    const src = sourceArg(image, "CanvasRenderingContext2D.createPattern");
    if (!src) return null;
    const p = objectCreate(CanvasPattern.prototype);
    patterns.set(p, { src, rep });
    return p;
  });
  define(P, "createImageData", function (a, b) {
    st2d(this, "createImageData");
    const d = imageDatas.get(a);
    if (d) return makeImageData(d.width, d.height);
    need(arguments, 2, "createImageData");
    if (!Number(a) || !Number(b)) throw new DOMException("CanvasRenderingContext2D.createImageData: Invalid width or height", "IndexSizeError");
    return makeImageData(Number(a), Number(b));
  });
  // no pixels here: transparent black, as before
  define(P, "getImageData", function (x, y, w, h) {
    st2d(this, "getImageData");
    need(arguments, 4, "getImageData");
    if (!Number(w) || !Number(h)) throw new DOMException(INDEX_SIZE, "IndexSizeError");
    stub("CanvasRenderingContext2D.getImageData");
    return makeImageData(Number(w), Number(h));
  });
  define(P, "putImageData", function (data, ...rest) {
    const st = st2d(this, "putImageData");
    const d = imageDatas.get(data);
    if (!d) throw new TypeError("CanvasRenderingContext2D.putImageData: Argument 1 does not implement interface ImageData.");
    if (rest.length !== 2 && rest.length !== 6) throw new TypeError(`CanvasRenderingContext2D.putImageData: ${rest.length + 1} is not a valid argument count for any overload.`);
    if (!c2dOn()) return;
    const bytes = new Uint8Array(d.data.buffer, d.data.byteOffset, d.data.byteLength);
    draw(st, ["putImageData", { $d: [d.width, d.height, bytes.toBase64()] }, ...rest.map(a => num2d(Number(a)))]);
  });
  define(P, "measureText", function (t) {
    st2d(this, "measureText");
    need(arguments, 1, "measureText");
    return makeTextMetrics({ width: String(t).length * 6, actualBoundingBoxAscent: 8, actualBoundingBoxDescent: 2 });
  });
  define(P, "isPointInPath", function () { st2d(this, "isPointInPath"); stub("CanvasRenderingContext2D.isPointInPath"); return false; });
  define(P, "isPointInStroke", function () { st2d(this, "isPointInStroke"); stub("CanvasRenderingContext2D.isPointInStroke"); return false; });
  define(P, "drawFocusIfNeeded", function () { st2d(this, "drawFocusIfNeeded"); });
