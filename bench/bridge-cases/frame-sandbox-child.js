// What a document in a frame may do, told to the parent: each line is "<what> <result or the exception's name>".
const BASE = document.currentScript.src;
(async () => {
  const lines = [], tag = window.name;
  const L = (what, value) => lines.push(`${what} ${value}`);
  const T = (what, fn) => { try { L(what, fn()); } catch (e) { L(what, "throws " + e.name); } };
  // (a result that never comes is a line too)
  const A = async (what, fn) => {
    try { L(what, await Promise.race([fn(), new Promise(r => setTimeout(r, 5000, "nothing"))])); } catch (e) { L(what, "rejects " + e.name); }
  };
  // a port changes with each run
  const plain = s => String(s).replace(/:\d{4,5}\b/, ":PORT");
  T("origin", () => plain(self.origin));
  T("location.origin", () => plain(location.origin));
  T("location.protocol", () => location.protocol);
  T("URL", () => plain(document.URL).replace(/^data:.*/s, "data:"));
  T("baseURI", () => plain(document.baseURI).replace(/^data:.*/s, "data:"));
  T("referrer", () => plain(document.referrer));
  T("domain", () => JSON.stringify(document.domain));
  T("isSecureContext", () => isSecureContext);
  T("parent.document", () => typeof parent.document);
  T("parent.origin", () => plain(parent.origin));
  T("parent.length", () => typeof parent.length);
  T("frameElement", () => String(window.frameElement));
  T("cookie", () => JSON.stringify(document.cookie));
  T("set cookie", () => { document.cookie = "child=1"; return /child=1/.test(document.cookie); });
  T("sessionStorage", () => { sessionStorage.setItem("k", "1"); return sessionStorage.getItem("k"); });
  T("localStorage", () => { localStorage.setItem("k", "1"); return localStorage.getItem("k"); });
  T("caches", () => typeof caches);
  await A("indexedDB", () => new Promise((resolve, reject) => {
    const r = indexedDB.open("frame-sandbox");
    r.onsuccess = () => { r.result.close(); resolve("opens"); };
    r.onerror = () => reject(r.error);
  }));
  await A("fetch same server", async () => (await fetch(new URL("frame-sandbox-child.js", BASE))).type);
  await A("fetch no-cors", async () => (await fetch(new URL("frame-sandbox-child.js", BASE), { mode: "no-cors" })).type);
  await A("worker", () => new Promise(resolve => {
    const w = new Worker(new URL("frame-sandbox-worker.js", BASE));
    w.onmessage = e => resolve(plain(e.data));
    w.onerror = () => resolve("error");
  }));
  await A("blob worker", () => new Promise(resolve => {
    const w = new Worker(URL.createObjectURL(new Blob(["postMessage(self.origin)"])));
    w.onmessage = e => resolve(plain(e.data));
    w.onerror = () => resolve("error");
  }));
  T("blob URL", () => plain(URL.createObjectURL(new Blob(["x"]))).replace(/[^/]*$/, ""));
  T("history.length", () => typeof history.length);
  T("pushState", () => { history.replaceState(1, ""); return history.state; });
  // frames of this frame
  const nested = async (what, set) => {
    const f = document.createElement("iframe");
    set(f);
    const loaded = new Promise(r => f.addEventListener("load", () => r("load"), { once: true }));
    const said = new Promise(r => addEventListener("message", function on(e) {
      if (e.source !== f.contentWindow) return;
      removeEventListener("message", on);
      r(`${e.data} from ${plain(e.origin)}`);
    }));
    document.body.appendChild(f);
    T(what + " contentDocument", () => (f.contentDocument ? "a document" : "null"));
    await A(what + " load", () => loaded);
    await A(what + " says", () => said);
    T(what + " contentDocument after", () => (f.contentDocument ? "a document" : "null"));
    f.remove();
  };
  const own = "<script>parent.postMessage(self.origin.replace(/:\\d+$/, ':PORT'), '*')<\/script>";
  await nested("nested srcdoc", f => { f.srcdoc = own; });
  await nested("nested src", f => { f.src = new URL("frame-sandbox-nested-child.html", BASE); });
  await nested("nested allow-same-origin", f => { f.setAttribute("sandbox", "allow-scripts allow-same-origin"); f.srcdoc = own; });
  parent.postMessage({ tag, lines }, "*");
})();
