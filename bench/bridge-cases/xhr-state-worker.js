// The cases of xhr-state.html, which runs them in the page and, as this worker, in a worker: what send() and
// setRequestHeader() of an XMLHttpRequest throw in each of its states. `log` gets one line per case.
self.xhrStateCases = async (log, server) => {
  const inPage = typeof document !== "undefined";
  const attempt = f => {
    try { return `returns ${f()}`; }
    catch (e) { return `${e.constructor.name} ${e.name} ${e.code}: ${e.message}`; }
  };
  const URL_ = `${server}/h?acao=*&aceh=*&acam=*&acah=x-custom`, SLOW = URL_ + "&delay=300";
  const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
  // every wait has a limit, so that one request without events does not stop the case
  const ended = x => new Promise(resolve => {
    x.addEventListener("loadend", () => setTimeout(resolve, 0, "loadend"), { once: true });
    setTimeout(resolve, 1500, "no loadend");
  });
  const setHeader = (x, name = "x-custom", value = "late") => attempt(() => x.setRequestHeader(name, value));
  const send = (x, ...body) => attempt(() => x.send(...body));
  // both calls, on a request that is to refuse them
  const both = (what, x) => log.push(`${what}: state ${x.readyState}, setRequestHeader ${setHeader(x)}`,
    `${what}: send ${send(x)}, state ${x.readyState}`);
  // the header that the server got
  const got = x => { try { return JSON.parse(x.responseText)["x-custom"] ?? "none"; } catch (e) { return e.name; } };

  // new, then open and under way
  {
    const x = new XMLHttpRequest();
    log.push(`new: getResponseHeader ${attempt(() => x.getResponseHeader("content-type"))}`,
      `new: getAllResponseHeaders ${attempt(() => JSON.stringify(x.getAllResponseHeaders()))}`);
    both("new", x);
    x.open("GET", SLOW);
    log.push(`open: setRequestHeader ${setHeader(x, "x-custom", "a")}, again ${setHeader(x, "x-custom", "b")}`);
    const end = ended(x);
    log.push(`open: send ${send(x)}, state ${x.readyState}`);
    both("under way", x);
    log.push(`under way, later: ${await end}, state ${x.readyState}, status ${x.status}, server got "${got(x)}"`);
    both("done", x);
    log.push(`done, after them: status ${x.status}, server got "${got(x)}"`);
    x.abort();
    both("done, aborted", x);
  }

  // the arguments are converted first; the header's name and value are checked last
  for (const state of ["new", "under way"]) {
    const x = new XMLHttpRequest(), order = [];
    if (state !== "new") { x.open("GET", SLOW); x.send(); }
    const text = (name, value) => ({ toString() { order.push(name); return value; } });
    log.push(`${state}, arguments: none ${attempt(() => x.setRequestHeader())}`,
      `${state}, arguments: not a byte string ${setHeader(x, "\u0100")}`,
      `${state}, arguments: bad name ${setHeader(x, "a b")}`,
      `${state}, arguments: bad value ${setHeader(x, "x-a", "a\nb")}`,
      `${state}, arguments: forbidden name ${setHeader(x, "cookie")}`,
      `${state}, arguments: objects ${setHeader(x, text("name", "x-a"), text("value", "b"))}, ${send(x, text("body", "c"))}, converted ${order}`,
      `${state}, arguments: throws ${send(x, { toString() { throw new RangeError("from toString"); } })}`);
    x.abort();
  }

  // a body whose toString() changes the state
  {
    const x = new XMLHttpRequest(), end = ended(x);
    log.push(`open() in toString: ${send(x, { toString() { x.open("POST", URL_); return "a"; } })}, state ${x.readyState}`);
    log.push(`open() in toString, later: ${await end}, status ${x.status}`);
  }

  // aborted under way, and before send()
  {
    const x = new XMLHttpRequest();
    x.open("GET", SLOW); x.send(); x.abort();
    both("aborted", x);
    const y = new XMLHttpRequest();
    y.open("GET", URL_); y.abort();
    log.push(`open, aborted: state ${y.readyState}, setRequestHeader ${setHeader(y)}`);
  }

  // failed
  {
    const x = new XMLHttpRequest();
    x.open("GET", `${server}/h?none=1`); const end = ended(x); x.send(); await end;
    both("failed", x);
  }

  // after an open() that fails: on a new request, an open one, one under way and one that is done
  for (const state of ["new", "open", "under way", "done"]) {
    const x = new XMLHttpRequest();
    if (state !== "new") x.open("GET", state === "under way" ? SLOW : URL_);
    if (state === "under way" || state === "done") { const end = ended(x); x.send(); if (state === "done") await end; }
    attempt(() => x.open("CONNECT", URL_));
    both(`${state}, then an open() that fails`, x);
    x.abort();
  }

  // in the handlers of its own events
  {
    const x = new XMLHttpRequest();
    x.open("GET", URL_);
    for (const type of ["readystatechange", "load", "loadend"]) x.addEventListener(type, () => { if (x.readyState > 1) both(`in ${type} ${x.readyState}`, x); });
    const end = ended(x); x.send();
    log.push(`handlers: ${await end}, status ${x.status}`);
  }
  // in those of abort()'s events
  {
    const x = new XMLHttpRequest();
    x.open("GET", SLOW); x.send();
    for (const type of ["readystatechange", "abort", "loadend"]) x.addEventListener(type, () => both(`in abort()'s ${type}`, x));
    x.abort();
  }

  // sync: afterwards, and in a handler, where a worker's send() is still running
  {
    const x = new XMLHttpRequest();
    x.open("GET", URL_, false);
    log.push(`sync: ${send(x)}, status ${x.status}`);
    both("sync, done", x);
    const y = new XMLHttpRequest();
    let count = 0;
    y.open("GET", URL_, false);
    y.onload = () => {
      if (count++) return;
      both("sync, in load", y);
      y.open("GET", URL_, false);
      log.push(`sync, opened in load: setRequestHeader ${setHeader(y, "x-custom", "second")}`, `sync, opened in load: send ${send(y)}, state ${y.readyState}`);
    };
    const line = send(y);
    log.push(`sync, opened in load, after: ${line}, state ${y.readyState}`);
  }

  // used again: a refused header is not kept
  {
    const x = new XMLHttpRequest();
    setHeader(x, "x-custom", "refused");
    x.open("GET", URL_); setHeader(x, "x-custom", "kept");
    const end = ended(x); x.send(); setHeader(x, "x-custom", "refused");
    log.push(`refused headers: ${await end}, server got "${got(x)}"`);
  }
};
if (typeof document === "undefined") self.onmessage = async e => {
  const log = { push: (...lines) => { for (const line of lines) postMessage(line); } };
  try { await xhrStateCases(log, e.data); } catch (err) { log.push("failed: " + err); }
  postMessage(null);
};
