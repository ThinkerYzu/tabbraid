// Several navigations of one frame, against release Firefox (GAPS B507): the script of the cases
// frame-navigation-order (this origin), frame-navigation-sites (other origins) and
// frame-navigation-kinds (srcdoc, fragments, javascript: URLs and the rest); `data-set` says which.
//
// Each case has a frame, a link and a form that target it, and makes its navigations one after the
// other, in one task unless its title says otherwise. The log says which documents ran, how many load
// events the frame element had and the document left at the end. A document's query names the
// navigation that asked for it and its place in the case. The pages are loaded from ws_echo.py, whose
// /frame answers.
(async function () {
  const log = window.__log = [];
  const site = `http://localhost:${new URLSearchParams(location.search).get("ws2")}`;   // this site, another origin
  const other = `http://127.0.0.1:${location.port}`;                                    // another site
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  const posts = what => `<script>top.postMessage({ request: { method: "${what}", query: "" }, name: window.name }, "*")<` + "/script>";

  // each navigation: `c` the case (el, link, form), `n` its place in it, `to` the destination's origin
  const own = (c, html) => { const d = c.el.contentDocument, e = d.createElement("div"); e.innerHTML = html; return d.body.appendChild(e).firstChild; };
  const link = (c, href) => { c.link.href = href; c.link.click(); };
  const form = (c, action, n) => { c.form.action = action; c.form.elements[0].value = "form" + n; c.form.submit(); };
  const NAV = {
    src: (c, n, to) => { c.el.src = `${to}/frame?src${n}`; },
    location: (c, n, to) => { c.el.contentWindow.location.href = `${to}/frame?location${n}`; },
    link: (c, n, to) => link(c, `${to}/frame?link${n}`),
    form: (c, n, to) => form(c, `${to}/frame`, n),
  };
  const MORE = {
    replace: (c, n) => { c.el.contentWindow.location.replace(`/frame?replace${n}`); },
    reload: c => { c.el.contentWindow.location.reload(); },
    srcdoc: (c, n) => { c.el.srcdoc = posts("srcdoc" + n); },
    "blank src": c => { c.el.src = "about:blank"; },
    "blank link": c => link(c, "about:blank"),
    "blank location": c => { c.el.contentWindow.location.href = "about:blank"; },
    "src removed": c => { c.el.src = ""; c.el.removeAttribute("src"); },
    "bad src": c => { c.el.src = "http://["; },
    "data: src": (c, n) => { c.el.src = "data:text/html," + posts("data" + n); },
    "data: link": (c, n) => link(c, "data:text/html," + posts("data" + n)),
    fragment: c => { c.el.contentWindow.location.hash = "x"; },
    "fragment link": c => link(c, c.el.contentWindow.location.href + "#y"),
    "javascript: src": (c, n) => { c.el.src = `javascript:void top.ran("${c.id}", ${n})`; },
    "javascript: link": (c, n) => link(c, `javascript:void top.ran("${c.id}", ${n})`),
    "javascript: location": (c, n) => { c.el.contentWindow.location.href = `javascript:void top.ran("${c.id}", ${n})`; },
    "javascript: src, a document": (c, n) => { c.el.src = `javascript:top.ran("${c.id}", ${n}), "text"`; },
    "own link": (c, n) => own(c, `<a href="/frame?ownlink${n}">x</a>`).click(),
    "own form": (c, n) => own(c, `<form action="/frame"><input name="n" value="own${n}"></form>`).submit(),
    stop: c => { c.el.contentWindow.stop(); },
  };
  const ALL = { ...NAV, ...MORE }, names = Object.keys(NAV);

  const cases = [], SIZE = 40;   // cases at once
  // `first`: the document the frame has before (none: its initial about:blank); `between`: what is
  // awaited after each navigation but the last
  const add = (title, navs, { first = "", to = "", between = null } = {}) => cases.push({ title, navs, first, to, between, docs: [], loads: 0, notes: [] });
  const pairs = (title, options) => { for (const a of names) for (const b of names) add(`${title}${a}, ${b}`, [a, b], options); };
  const SETS = { __proto__: null };
  SETS.order = () => {
    pairs("", {});
    for (const a of names) for (const b of names) for (const c of names) add(`${a}, ${b}, ${c}`, [a, b, c]);
    pairs("in a document: ", { first: "/frame?first" });
    pairs("a microtask between: ", { between: () => null });
  };
  SETS.sites = () => {
    pairs("in the site's: ", { first: site + "/frame?first" });
    pairs("in another site's: ", { first: other + "/frame?first" });
    pairs("to the site's: ", { to: site });
    pairs("to another site's: ", { to: other });
  };
  SETS.kinds = () => {
    for (const m of Object.keys(MORE)) for (const b of names) {
      const options = { first: "/frame?first" };
      add(`${m}, ${b}`, [m, b], options);
      add(`${b}, ${m}`, [b, m], options);
    }
    const scripts = Object.keys(MORE).filter(m => m.startsWith("javascript:"));
    for (const a of scripts) for (const b of scripts) add(`${a}, ${b}`, [a, b], { first: "/frame?first" });
  };
  const set = document.currentScript.dataset.set;
  SETS[set]();

  let idle = 0, k = 0;
  window.ran = (id, n) => { idle = 0; cases[id.slice(1)].docs.push("ran " + n); };
  addEventListener("message", e => {
    if (!e.data || !e.data.request) return;
    idle = 0;
    const c = cases[e.data.name.slice(1)];
    if (c) c.docs.push(`${e.data.request.method} ${e.data.request.query}`.trim());
  });
  const make = (c, i) => {
    c.id = "c" + i;
    const box = c.box = document.body.appendChild(document.createElement("div"));
    box.innerHTML = `<iframe name="${c.id}"></iframe><a target="${c.id}">x</a><form target="${c.id}"><input name="n"></form>`;
    [c.el, c.link, c.form] = box.children;
    if (c.first) c.el.src = c.first;
  };
  await new Promise(r => (document.readyState === "complete" ? r() : addEventListener("load", r)));
  const settled = async (polls, more = () => false) => { for (idle = 0, k = 0; k < 80 && (idle < polls || more()); idle++, k++) await sleep(100); };
  const ports = s => s.replaceAll(new URL(site).port, "P2").replaceAll(location.port, "P1");
  for (let i = 0; i < cases.length; i += SIZE) {
    const batch = cases.slice(i, i + SIZE);
    batch.forEach((c, j) => make(c, i + j));
    await settled(3, () => batch.some(c => c.first && !c.docs.length));
    await Promise.all(batch.map(async c => {
      c.docs = [];
      c.el.addEventListener("load", () => { c.loads++; idle = 0; });
      for (let n = 0; n < c.navs.length; n++) {
        if (n && c.between) await c.between();
        try { ALL[c.navs[n]](c, n + 1, c.to); } catch (e) { c.notes.push("threw " + e.name); }
      }
    }));
    // (a document of another process can take longer; only there, as the runtime runs a page for 30 s)
    await settled(7, () => set === "sites" && k < 40 && batch.some(c => !c.loads));
    for (const c of batch) {
      let at;
      try { at = c.el.contentWindow.location.href.replace(location.origin, ""); } catch (e) { at = e.name; }
      log.push(ports(`${c.title}: ${c.docs.join(" | ") || "-"}; loads ${c.loads}; at ${at}${c.notes.length ? "; " + c.notes.join(", ") : ""}`));
      c.box.remove();
    }
  }
  log.push("done");
})();
