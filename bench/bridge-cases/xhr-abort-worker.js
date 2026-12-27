// The cases of xhr-abort.html, which runs them in the page and, as this worker, in a worker: the events of
// XMLHttpRequest.abort() and what it leaves of the request. `log` gets one line per case.
self.xhrAbortCases = async (log, server) => {
  const inPage = typeof document !== "undefined";
  const sync = f => { try { return f(); } catch (e) { return "throws " + e.name; } };
  const show = v => (typeof v === "string" ? JSON.stringify(v && "set") : v === null ? "null" : typeof v === "object" ? Object.prototype.toString.call(v) : String(v));
  const URL_ = `${server}/h?acao=*&aceh=*`, SLOW = URL_ + "&delay=300";
  const XML = `${server}/h?acao=*&aceh=*&type=text/xml&body=<a/>`;
  const TYPES = ["readystatechange", "loadstart", "progress", "abort", "error", "timeout", "load", "loadend"];
  // no loadstart or progress: the runtime does not fire them yet (B435), nor open()'s readystatechange (B285)
  const COMPARED = TYPES.filter(type => type !== "loadstart" && type !== "progress");
  const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
  // every wait has a limit, so that one request without events does not stop the case
  const until = (x, type) => new Promise(resolve => {
    x.addEventListener(type, () => resolve(type), { once: true });
    setTimeout(resolve, 1000, "no " + type);
  });
  const ended = async x => { const type = await until(x, "loadend"); await wait(0); return type; };
  // what a page can read of the response; responseText and responseXML only where the responseType allows them
  const held = x => [`state ${x.readyState}`, `status ${x.status} ${show(x.statusText)}`, `URL ${show(x.responseURL)}`,
    ...(["", "text"].includes(x.responseType) ? [`text ${show(x.responseText)}`] : []), `response ${sync(() => show(x.response))}`,
    ...(inPage && ["", "document"].includes(x.responseType) ? [`XML ${sync(() => show(x.responseXML))}`] : []),
    `headers ${sync(() => show(x.getAllResponseHeaders()))}`, `type ${sync(() => show(x.getResponseHeader("content-type")))}`].join(", ");
  // the events of a request, each with the state at that time; open()'s are left out
  const record = x => {
    const events = [];
    for (const type of COMPARED) x.addEventListener(type, () => { if (type !== "readystatechange" || x.readyState !== 1) events.push(`${type} ${x.readyState}`); });
    return events;
  };
  const list = events => `[${events.splice(0).join(", ")}]`;

  // with no request under way
  {
    const x = new XMLHttpRequest(), events = record(x);
    // (a worker's new request throws for its headers: B651)
    log.push(`new: returns ${show(x.abort())}, ${list(events)}, ${inPage ? held(x) : `state ${x.readyState}`}`);
    x.open("GET", URL_); x.abort();
    log.push(`opened: ${list(events)}, ${held(x)}`);
    // In a worker, Firefox drops the events of a request that is opened while it is open (see xhr-reopen-worker.js).
    if (inPage) {
      x.open("GET", URL_); x.send();
      log.push(`opened again and sent: ${await ended(x)}, ${list(events)}, ${held(x)}`);
      x.abort();
      log.push(`done: ${list(events)}, state ${x.readyState}`);
      x.abort();
      log.push(`twice: ${list(events)}, state ${x.readyState}`);
    }
  }
  // a good request, then an open() that fails
  {
    const x = new XMLHttpRequest(), events = record(x);
    x.open("GET", URL_); const end = ended(x); x.send(); await end; list(events);
    sync(() => x.open("CONNECT", URL_)); x.abort();
    log.push(`after an open that fails: ${list(events)}, state ${x.readyState}, status ${x.status}`);
  }

  // under way, for each responseType: the events come before abort() returns, and none comes later
  for (const type of ["", "text", "json", "arraybuffer", "blob", ...(inPage ? ["document"] : [])]) {
    const x = new XMLHttpRequest(), seen = [];
    x.responseType = type;
    x.open("GET", SLOW); x.send();
    for (const name of COMPARED) x.addEventListener(name, () => seen.push(`${name}: ${held(x)}`));
    x.abort();
    log.push(`"${type}" under way: ${seen.length} events`, ...seen.splice(0).map(line => `"${type}" ${line}`), `"${type}" after abort: ${held(x)}`);
    await wait(type === "" ? 500 : 0);
    log.push(`"${type}" later: ${seen.length} events, state ${x.readyState}`);
  }

  // the events themselves
  {
    const x = new XMLHttpRequest();
    x.open("GET", SLOW); x.send();
    for (const name of COMPARED) {
      x.addEventListener(name, e => log.push(`event ${e.type}: trusted ${e.isTrusted}, bubbles ${e.bubbles}, cancelable ${e.cancelable}, target ${e.target === x}, ${e.constructor.name} ${e.lengthComputable} ${e.loaded} ${e.total}`));
      x["on" + name] = e => log.push(`handler on${e.type}`);
    }
    x.abort();
  }

  // done, for each responseType
  for (const type of ["", "text", "json", "arraybuffer", "blob", ...(inPage ? ["document"] : [])]) {
    const x = new XMLHttpRequest(), events = record(x);
    x.responseType = type;
    x.open("GET", type === "document" ? XML : URL_);
    const end = ended(x); x.send(); await end;
    events.length = 0;
    x.abort();
    log.push(`"${type}" done: ${list(events)}, ${held(x)}`);
  }

  // failed, and sync
  {
    const x = new XMLHttpRequest(), events = record(x);
    x.open("GET", `${server}/h?none=1`); const end = ended(x); x.send(); await end;
    log.push(`failed: ${list(events)}, state ${x.readyState}`);
    x.abort();
    log.push(`failed, aborted: ${list(events)}, ${held(x)}`);
    x.open("GET", URL_, false); sync(() => x.send());
    // (Firefox's worker fires readystatechange for the states 2 and 3 too, the runtime does not)
    log.push(`sync: ${inPage ? list(events) : ""} state ${x.readyState}`);
    list(events); x.abort();
    log.push(`sync, aborted: ${list(events)}, ${held(x)}`);
  }

  // in a handler of the request's own events
  for (const [at, state] of [["readystatechange", 2], ["readystatechange", 3], ["readystatechange", 4], ["load", 4], ["loadend", 4]]) {
    const x = new XMLHttpRequest(), events = record(x);
    let line = "never there", done = false;
    x.addEventListener(at, () => {
      if (x.readyState !== state || done) return;
      done = true;
      events.push("(abort");
      x.abort();
      events.push("returns)");
      line = held(x);
      // (at LOADING a worker of Firefox keeps the text so far, which the runtime does not have yet: B435)
      if (!inPage && state === 3) line = line.replace(/text "[^,]*, response "[^,]*/, "text and response left out");
    });
    x.open("GET", URL_); x.send();
    await until(x, "loadend"); await wait(50);
    log.push(`in ${at} ${state}: ${list(events)}`, `in ${at} ${state}: ${line}`);
  }

  // open() there, and abort() in one of a sync request
  for (const [at, state] of [["readystatechange", 4], ["load", 4]]) {
    for (const async of [true, false]) {
      // (a worker of Firefox would not send it later, and its sync events differ)
      if (!async && !inPage) continue;
      const x = new XMLHttpRequest(), events = record(x);
      x["on" + at] = () => {
        if (x.readyState !== state) return;
        x["on" + at] = null;
        events.push("(call");
        if (async) x.open("GET", URL_); else x.abort();
        events.push("returns)");
      };
      x.open("GET", URL_, async); x.send();
      await wait(200);
      log.push(`${async ? "open" : "sync, abort"} in ${at}: ${list(events)}, ${held(x)}`);
    }
  }

  // in a handler of abort()'s events: abort() again, open(), open() and send()
  for (const at of ["readystatechange", "abort", "loadend"]) {
    // In a worker, Firefox gives a request that is sent there the events of the abort() too, a second time.
    for (const what of ["abort", "open", ...(inPage ? ["open and send"] : [])]) {
      const x = new XMLHttpRequest(), events = record(x);
      let done = false;
      x.open("GET", SLOW); x.send();
      x.addEventListener(at, () => {
        if (done) return;
        done = true;
        events.push(`(${what}`);
        const failed = sync(() => { if (what === "abort") x.abort(); else { x.open("GET", URL_); if (what !== "open") x.send(); } });
        events.push(failed ? `${failed})` : "returns)");
      });
      x.abort();
      log.push(`${what} in ${at}: ${list(events)}, state ${x.readyState}`);
      if (what === "open and send") log.push(`${what} in ${at}, later: ${await ended(x)}, ${list(events)}, status ${x.status}`);
    }
  }

  // a handler that throws does not stop the events after it (its error is not reported to the page)
  {
    const x = new XMLHttpRequest(), events = record(x);
    self.addEventListener("error", e => e.preventDefault(), { once: true });
    x.open("GET", SLOW); x.send();
    x.onreadystatechange = () => { throw new Error("from the handler"); };
    x.abort();
    log.push(`a handler that throws: ${list(events)}, state ${x.readyState}`);
  }

  // Left out: abort() between open() and send(). Firefox then ends the sent request with abort()'s events when its
  // answer comes; the runtime sends it as if abort() had not been called, as the XHR Standard says.

  // stop() ends it as abort() does, in a task
  if (inPage) {
    const x = new XMLHttpRequest(), events = record(x);
    x.responseType = "arraybuffer";
    x.open("GET", SLOW); x.send();
    let line;
    x.addEventListener("abort", () => { line = held(x); });
    const end = ended(x);
    window.stop();
    log.push(`stop(): ${list(events)}, state ${x.readyState}`);
    log.push(`stop(), later: ${await end}, ${list(events)}, ${line}`, `stop(), after: ${held(x)}`);
  }

  // used again after abort()
  {
    const x = new XMLHttpRequest(), events = record(x);
    x.open("GET", SLOW); x.send(); x.abort(); list(events);
    x.open("GET", URL_); x.send();
    log.push(`used again: ${await ended(x)}, ${list(events)}, status ${x.status}`);
  }
};
if (typeof document === "undefined") self.onmessage = async e => {
  const log = { push: (...lines) => { for (const line of lines) postMessage(line); } };
  try { await xhrAbortCases(log, e.data); } catch (err) { log.push("failed: " + err); }
  postMessage(null);
};
