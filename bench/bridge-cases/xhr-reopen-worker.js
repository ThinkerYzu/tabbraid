// The cases of xhr-reopen.html, which runs them in the page and, as this worker, in a worker: what a successful
// XMLHttpRequest.open leaves of the request before it. `log` gets one line per case.
self.xhrReopenCases = async (log, server) => {
  const inPage = typeof document !== "undefined";
  const sync = f => { try { return f(); } catch (e) { return "throws " + e.name; } };
  const show = v => (typeof v === "string" ? JSON.stringify(v.length > 40 ? v.slice(0, 40) + "..." : v) : Object.prototype.toString.call(v));
  const URL_ = `${server}/h?acao=*&acam=*&acah=x-custom,x-http-method-override,content-type&aceh=*`;
  // how a request ends; every wait has a limit, so that one request without events does not stop the case
  const ended = x => new Promise(resolve => {
    x.addEventListener("loadend", () => setTimeout(resolve, 0, "loadend"), { once: true });
    setTimeout(resolve, 1000, "no loadend");
  });
  // the request headers the server got, of those the cases set
  // (in lower case: a worker of Firefox writes the charset of a text body so)
  const got = x => { const o = sync(() => JSON.parse(x.responseText)); return `x-custom=${o["x-custom"]} override=${o["x-http-method-override"]} content-type=${`${o["content-type"]}`.toLowerCase()}`; };
  // everything a page can read of the response; responseText and responseXML only where the responseType allows them
  const held = x => [`state ${x.readyState}`, `status ${x.status} ${show(x.statusText)}`, `URL ${show(x.responseURL && "set")}`,
    ...(["", "text"].includes(x.responseType) ? [`text ${show(x.responseText && "set")}`] : []), `response ${sync(() => show(x.response))}`,
    ...(inPage && ["", "document"].includes(x.responseType) ? [`XML ${sync(() => show(x.responseXML))}`] : []),
    `headers ${sync(() => show(x.getAllResponseHeaders() && "set"))}`, `type ${sync(() => show(x.getResponseHeader("content-type")))}`].join(", ");

  // the request headers. Only the page opens a request that is open already: in a worker, Firefox drops every later event
  // of such a request (XMLHttpRequestWorker::Open counts the open, Proxy::HandleEvent only one that changes the state).
  {
    const x = new XMLHttpRequest();
    const sent = async (what, body) => { const end = ended(x); x.send(body); log.push(`${what}: ${await end}, ${got(x)}`); };
    x.open("GET", URL_); x.setRequestHeader("x-custom", "1");
    await sent("a header");
    x.open("GET", URL_);
    await sent("opened again after it");
    x.open("GET", URL_); x.setRequestHeader("x-custom", "2");
    await sent("the header set again");
    x.open("GET", URL_); x.setRequestHeader("x-http-method-override", "3");
    await sent("another header");
    x.open("POST", URL_); x.setRequestHeader("content-type", "a/b");
    await sent("content-type, with a body", "body");
    x.open("POST", URL_);
    await sent("a body without it", "body");
    if (inPage) {
      x.open("GET", URL_); x.setRequestHeader("x-custom", "4");
      x.open("GET", URL_);
      await sent("a header set before a second open");
      x.open("GET", URL_); x.setRequestHeader("x-custom", "5");
      x.open("GET", URL_); x.setRequestHeader("x-custom", "6");
      await sent("one before and one after it");
      x.open("GET", URL_); x.setRequestHeader("x-custom", "7");
      x.open("GET", URL_, false); sync(() => x.send());
      log.push(`a header set before a sync open: ${got(x)}`);
      x.open("GET", URL_); x.setRequestHeader("x-custom", "8");
      sync(() => x.open("CONNECT", URL_)); x.open("GET", URL_);
      await sent("a refused open and a good one");
    }
  }

  // the response, for each responseType
  for (const type of ["", "text", "json", "arraybuffer", "blob", ...(inPage ? ["document"] : [])]) {
    const x = new XMLHttpRequest();
    x.responseType = type;
    x.open("GET", type === "document" ? `${server}/h?acao=*&aceh=*&type=text/xml&body=<a/>` : URL_);
    let end = ended(x); x.send(); await end;
    log.push(`"${type}" done: state ${x.readyState}, status ${x.status}, response ${show(x.response).slice(0, 12)}`);
    const before = x.response;
    x.open("GET", URL_ + "&status=404");
    log.push(`"${type}" opened again: ${held(x)}`);
    end = ended(x); x.send();
    log.push(`"${type}" sent again: ${held(x)}`);
    await end;
    log.push(`"${type}" done again: status ${x.status}, a new response ${type === "" || type === "text" || x.response !== before}`);
  }

  // a sync request
  {
    const x = new XMLHttpRequest();
    x.open("GET", URL_, false); sync(() => x.send());
    log.push(`sync done: status ${x.status}, text ${x.responseText.length > 0}`);
    x.open("GET", URL_, false);
    log.push(`sync opened again: ${held(x)}`);
  }

  // a request that fails after one that did not
  {
    const x = new XMLHttpRequest();
    x.open("GET", URL_); let end = ended(x); x.send(); await end;
    x.open("GET", `${server}/h?none=1`); end = ended(x); x.send(); await end;
    log.push(`failed after a good one: ${held(x)}`);
    x.open("GET", URL_);
    log.push(`opened after the failed one: ${held(x)}`);
    end = ended(x); x.send();
    log.push(`and sent: ${await end}, status ${x.status}`);
  }

  // opened again while an answer comes: at HEADERS_RECEIVED and at LOADING, and before any answer
  for (const at of [2, 3, 4]) {
    const x = new XMLHttpRequest();
    x.open("GET", URL_); x.setRequestHeader("x-custom", "1");
    const line = await new Promise(resolve => {
      x.onreadystatechange = () => { if (x.readyState !== at) return; x.onreadystatechange = null; x.open("GET", URL_); resolve(held(x)); };
      x.send();
      setTimeout(resolve, 1000, "never there");
    });
    log.push(`opened at state ${at}: ${line}`);
    const end = ended(x); x.send();
    log.push(`and sent: ${await end}, ${got(x)}`);
  }
  if (inPage) {
    const x = new XMLHttpRequest();
    x.open("GET", URL_ + "&delay=300"); x.setRequestHeader("x-custom", "1"); x.send();
    x.open("GET", URL_);
    log.push(`opened under way: ${held(x)}`);
    const end = ended(x); x.send();
    log.push(`and sent: ${await end}, ${got(x)}`);
  }
  // after abort()
  {
    const x = new XMLHttpRequest();
    x.open("GET", URL_ + "&delay=300"); x.setRequestHeader("x-custom", "1"); x.send(); x.abort();
    x.open("GET", URL_);
    log.push(`opened after abort: ${held(x)}`);
    const end = ended(x); x.send();
    log.push(`and sent: ${await end}, ${got(x)}`);
  }

  // what open() keeps: the overriding MIME type, responseType and timeout
  {
    const x = new XMLHttpRequest();
    x.overrideMimeType("a/b;c=d"); x.responseType = "blob"; x.timeout = 5000;
    x.open("GET", URL_); let end = ended(x); x.send(); await end;
    x.open("GET", URL_); end = ended(x); x.send(); await end;
    log.push(`kept: ${x.responseType}, ${x.timeout}, ${x.response && x.response.type}`);
  }
};
if (typeof document === "undefined") self.onmessage = async e => {
  const log = { push: line => postMessage(line) };
  try { await xhrReopenCases(log, e.data); } catch (err) { log.push("failed: " + err); }
  postMessage(null);
};
