// The cases of xhr-response-text.html, which runs them in the page and, as this worker, in a worker: what the
// responseText and responseXML of an XMLHttpRequest give or throw for each responseType. `log` gets one line per case.
self.xhrResponseTextCases = async (log, server) => {
  const inPage = typeof document !== "undefined";
  const show = v => (typeof v === "string" ? JSON.stringify(v) : v && v.documentElement ? `a document of <${v.documentElement.localName}>` : String(v));
  const attempt = f => {
    try { return show(f()); }
    catch (e) { return `${e.constructor.name} ${e.name} ${e.code}: ${e.message}`; }
  };
  // responseXML is not in a worker: undefined there
  const both = (what, x) => log.push(`${what}: state ${x.readyState}, responseText ${attempt(() => x.responseText)}`,
    `${what}: responseXML ${attempt(() => x.responseXML)}`);
  const base = `${server}/h?acao=*&aceh=*`, XML = `${base}&type=text/xml&body=<a/>`, SLOW = XML + "&delay=300";
  // every wait has a limit, so that one request without events does not stop the case
  const ended = x => new Promise(resolve => {
    x.addEventListener("loadend", () => setTimeout(resolve, 0, "loadend"), { once: true });
    setTimeout(resolve, 1500, "no loadend");
  });
  const types = ["", "text", "json", "arraybuffer", "blob", "document"];

  for (const type of types) {
    const x = new XMLHttpRequest();
    x.responseType = type;
    both(`"${type}" new`, x);
    x.open("GET", XML);
    both(`"${type}" open`, x);
    // (at LOADING only whether it throws: how much of the text has come differs, GAPS B435)
    const seen = [];
    x.onreadystatechange = () => {
      if (x.readyState === 2) both(`"${type}" headers received`, x);
      if (x.readyState !== 3 || seen.length) return;
      seen.push(3);
      const kind = f => { try { f(); return "returns"; } catch (e) { return e.name; } };
      log.push(`"${type}" loading: responseText ${kind(() => x.responseText)}, responseXML ${kind(() => x.responseXML)}`);
    };
    x.onload = () => both(`"${type}" in load`, x);
    const end = ended(x);
    x.send();
    both(`"${type}" sent`, x);
    log.push(`"${type}" ${await end}`);
    both(`"${type}" done`, x);
    if (inPage && (type === "" || type === "document")) log.push(`"${type}" the same document ${x.responseXML === x.responseXML}, as response ${x.response === x.responseXML}`);
    x.onreadystatechange = x.onload = null;
    x.abort();
    both(`"${type}" done, aborted`, x);
    x.open("GET", SLOW); x.send();
    x.onabort = () => both(`"${type}" in abort`, x);
    x.abort();
    both(`"${type}" aborted`, x);
    const y = new XMLHttpRequest();
    y.responseType = type;
    y.open("GET", `${server}/h?none=1`);
    y.onerror = () => both(`"${type}" in error`, y);
    const failed = ended(y); y.send();
    log.push(`"${type}" failed: ${await failed}`);
    both(`"${type}" failed`, y);
  }

  // other answers: text that is no JSON, no XML, HTML, nothing, and a HEAD request
  for (const [what, method, query] of [["plain text", "GET", "&type=text/plain&body=hello"], ["HTML", "GET", "&type=text/html&body=<p>a"],
    ["XML with an error", "GET", "&type=text/xml&body=<a>"], ["HEAD", "HEAD", "&type=text/xml&body=<a/>"]]) {
    for (const type of types) {
      const x = new XMLHttpRequest();
      x.open(method, base + query); x.responseType = type;
      const end = ended(x); x.send(); await end;
      both(`${what}, "${type}"`, x);
    }
  }

  // the type changed between open() and send(), and a sync request
  {
    const x = new XMLHttpRequest();
    x.open("GET", XML);
    for (const type of ["json", "text", "blob", ""]) { x.responseType = type; both(`changed to "${type}"`, x); }
    const y = new XMLHttpRequest();
    y.open("GET", XML, false); y.send();
    both("sync", y);
  }

  // the text read before the type is changed: Firefox gives it again until the answer changes
  for (const state of [1, 2]) {
    const x = new XMLHttpRequest();
    const read = () => attempt(() => x.responseText);
    const change = () => { const text = read(); x.responseType = "json"; log.push(`read, then "json" at ${state}: ${text}, ${read()}`); };
    let last = 0;
    x.onreadystatechange = () => {
      if (x.readyState === last || x.readyState < 2) return;
      last = x.readyState;
      if (last === state) change();
      log.push(`read, then "json" at ${state}: at ${last} ${read()}`);
    };
    x.open("GET", XML);
    if (state === 1) change();
    const end = ended(x); x.send(); await end;
    log.push(`read, then "json" at ${state}: done ${read()}`);
  }

  // the properties themselves
  for (const name of ["responseText", ...(inPage ? ["responseXML"] : [])]) {
    const x = new XMLHttpRequest(), d = Object.getOwnPropertyDescriptor(XMLHttpRequest.prototype, name);
    log.push(`${name}: own ${Object.hasOwn(x, name)}, in ${name in x}, on the prototype ${d ? `${typeof d.get} ${typeof d.set} ${d.enumerable} ${d.configurable} ${d.get && d.get.name}` : "no"}`,
      `${name}: set, sloppy ${attempt(() => { x[name] = "mine"; return x[name]; })}`,
      `${name}: set, strict ${attempt(() => { "use strict"; x[name] = "mine"; return x[name]; })}`,
      `${name}: of another object ${attempt(() => d.get.call({}))}`,
      `${name}: of the prototype ${attempt(() => XMLHttpRequest.prototype[name])}`);
    // a page's own property, as libraries that wrap a request make
    Object.defineProperty(x, name, { get: () => "wrapped", configurable: true });
    x.open("GET", XML);
    const end = ended(x); x.send(); await end;
    log.push(`${name}: wrapped ${attempt(() => x[name])}, response ${attempt(() => x.response)}`);
    delete x[name];
    log.push(`${name}: unwrapped ${attempt(() => x[name])}`);
  }
  log.push(`responseXML in a request: ${"responseXML" in new XMLHttpRequest()}`);
};
if (typeof document === "undefined") self.onmessage = async e => {
  const log = { push: (...lines) => { for (const line of lines) postMessage(line); } };
  try { await xhrResponseTextCases(log, e.data); } catch (err) { log.push("failed: " + err); }
  postMessage(null);
};
