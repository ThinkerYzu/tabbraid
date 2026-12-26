// What the frame-sandbox cases share: each page sets `window.sandboxCase` to an async function that
// gets these helpers.
(async function () {
  const log = window.__log = [];
  const L = (...a) => log.push(a.join(" "));
  const T = (what, fn) => { try { L(what, fn()); } catch (e) { L(what, "throws " + e.name); } };
  const plain = s => String(s).replace(/:\d{4,5}\b/, ":PORT");
  const within = (p, ms = 20000) => Promise.race([p, new Promise(r => setTimeout(r, ms, null))]);
  document.cookie = "page=1";
  const script = `<script src="${new URL("frame-sandbox-child.js", location.href)}"><\/script>`;
  const other = `http://127.0.0.1:${location.port}/frame-sandbox-child.html`;
  let count = 0;
  const open = (sandbox, set) => {
    const f = document.createElement("iframe");
    f.name = "f" + count++;
    if (sandbox !== null) f.setAttribute("sandbox", sandbox);
    set(f);
    return f;
  };
  const report = f => new Promise(resolve => addEventListener("message", function on(e) {
    if (!e.data || e.data.tag !== f.name) return;
    removeEventListener("message", on);
    resolve({ origin: plain(e.origin), same: e.source === f.contentWindow, lines: e.data.lines });
  }));
  const loadOf = f => new Promise(r => f.addEventListener("load", () => r("load"), { once: true }));
  const seen = (what, f) => {
    T(what + " contentDocument", () => (f.contentDocument ? "a document" : "null"));
    T(what + " contentWindow.document", () => typeof f.contentWindow.document);
  };

  // Opens a frame with `set` for each value of the attribute, and logs what the page and the frame see
  const compare = async (kind, set) => {
    for (const sandbox of [null, "allow-scripts", "allow-scripts allow-same-origin"]) {
      const f = open(sandbox, set), what = `${kind} [${sandbox}]`;
      const said = report(f), loaded = loadOf(f);
      document.body.appendChild(f);
      seen(what + " at insertion", f);
      L(what, await within(loaded));
      seen(what, f);
      const r = await within(said);
      if (!r) { L(what, "says nothing"); continue; }
      L(what, "message from", r.origin, "source", r.same);
      for (const line of r.lines) L(what, line);
      f.remove();
    }
  };
  await window.sandboxCase({ L, T, plain, within, open, loadOf, seen, compare, script, other });
  L("done");
})();
