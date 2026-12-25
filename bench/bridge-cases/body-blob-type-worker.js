// body-blob-type.html's cases, in the page and in a worker: run(log, base) with base ws_echo.py's /h.
self.bodyBlobTypeCases = async (log, base) => {
  const show = s => String(JSON.stringify(s)).replace(/[^ -~]/g, c => "\\u" + c.charCodeAt(0).toString(16).padStart(4, "0"));
  const error = e => "rejects " + (e && e.name) + ": " + (e && e.message);
  const typed = b => `${show(b.type)} ${b.constructor.name} ${b.size}`;
  const read = async (title, make) => {
    let r;
    try { r = await make().blob().then(typed, error); } catch (e) { r = "throws " + e; }
    log.push(title + ": " + r);
  };
  const headers = type => (type === undefined ? {} : { headers: { "content-type": type } });
  const TYPES = [undefined, "", " ", "x", "/", "a/", "/b", "a/b", "A/B", " a/b ", "a /b", "a/ b", "a/b c", "a/b/c", "a/b;", "a/b ;", "a/b;;", "a/b; ;c=d", "a@b/c", "a/b,", ",a/b", "*/*", "*/*;a=b",
    // parameters
    'A/B; X=Y; z="q"', "a/b;c", "a/b;c=", "a/b;c= ", 'a/b;c=""', 'a/b;c="";d=e', "a/b; c = d", "a/b;c= d", "a/b;c=d ", "a/b;c=d e", 'a/b;c="d e"', 'a/b;c="d;e"', 'a/b;c="d,e"', 'a/b;c="D\\"E"', 'a/b;c="\\d"', 'a/b;c="d\\\\e"',
    'a/b;c="d', 'a/b;c="d\\', 'a/b;c="', 'a/b;c="d"x;e=f', 'a/b;c=d"e', "a/b;c=d;c=e", "a/b;C=d;c=e", "a/b;c d=e", "a/b;c@=d;e=f", "a/b;=d;e=f", "a/b;c=d=e", "a/b;c=d/e", "a/b;c='d'", "a/b;c=\td", 'a/b;c="\td"', "a/b\t;\tc=d",
    "a/b;c=\u00e9", 'a/b;c="\u00c9"', "a/b;c=\u00c3\u00a9", "a/b;\u00e9=c", "a/\u00e9", "a/b;base64", "a/b;1=2;0=1",
    // lists
    "text/html, a/b;c=D", "a/b, x", "x, a/b", "a/b, */*", "a/b;c=d, */*;e=f", "a/b;c=d, a/b", "a/b, c/d, e/f", 'a/b;c="d, e/f', 'a/b;c="d\\", e/f"', 'a/b;c="d", e/f',
    // the charset of a list's types
    "text/html;charset=UTF-8", "text/html;charset=gbk, text/html", "text/html;charset=gbk, text/html;x=y", "text/html;x=y;charset=gbk, text/html;z=w", "text/html;charset=gbk, text/plain", "text/html;charset=gbk, text/plain, text/html",
    "text/html;charset=gbk, text/html;charset=utf-8, text/html", "text/html;charset=gbk, x, text/html", "text/html;charset=gbk, */*, text/html", 'text/html;charset="a b", text/html', 'text/html;charset="", text/html', 'text/html;charset=gbk, text/html;charset=""',
    'text/html;charset=gbk, text/html;charset="", text/html', "TEXT/HTML;charset=GBK, text/html", "text/html, text/html;charset=gbk", "text/html;charset=gbk, text/html, text/html;x=y"];
  for (const type of TYPES) await read("Response " + show(type), () => new Response("abc", headers(type)));
  for (const type of [undefined, "", "x", 'A/B; X=Y; z="q"', "text/html, a/b;c=D", "text/html;charset=gbk, text/html", 'a/b;c="d e"', "a/b;c=\u00e9"]) {
    const t = show(type), init = headers(type);
    await read("Request " + t, () => new Request("about:blank", { method: "POST", body: "abc", ...init }));
    await read("Request without a body " + t, () => new Request("about:blank", init));
    await read("Response without a body " + t, () => new Response(null, init));
    await read("Response of an empty string " + t, () => new Response("", init));
    await read("Response 204 " + t, () => new Response(null, { status: 204, ...init }));
    await read("Response of a stream " + t, () => new Response(new ReadableStream({ start(c) { c.enqueue(new Uint8Array(4)); c.close(); } }), init));
    await read("Response of a Blob " + t, () => new Response(new Blob(["abcd"], { type: "Q/R; s=T" }), init));
    await read("Response of a File " + t, () => new Response(new File(["abcd"], "f", { type: "Q/R; s=T" }), init));
    await read("clone " + t, () => new Response("abc", init).clone());
  }
  // the bodies' own types
  await read("text", () => new Response("abc"));
  await read("URLSearchParams", () => new Response(new URLSearchParams("a=b")));
  await read("buffer", () => new Response(new Uint8Array(3)));
  for (const type of ["", "x", "a/b; c=D", "\u00e9/b"]) {
    await read("Blob " + show(type), () => new Response(new Blob(["abc"], { type })));
    await read("Request of a Blob " + show(type), () => new Request("about:blank", { method: "POST", body: new Blob(["abc"], { type }) }));
  }
  const form = new FormData();
  form.append("a", "b");
  const multipart = new Response(form), boundary = multipart.headers.get("content-type").split("boundary=")[1];
  const type = (await multipart.blob()).type;
  log.push("FormData: " + show(type.replace(boundary.toLowerCase(), "B")));
  // headers changed after the body was given
  await read("header set", () => { const r = new Response("abc"); r.headers.set("content-type", "A/B; c=d"); return r; });
  await read("header appended", () => { const r = new Response("abc"); r.headers.append("content-type", "a/b;c=d"); return r; });
  await read("header deleted", () => { const r = new Response("abc"); r.headers.delete("content-type"); return r; });
  await read("Request header appended", () => { const r = new Request("about:blank", { method: "POST", body: "abc" }); r.headers.append("content-type", "text/plain;x=y"); return r; });
  {
    const r = new Response("abc", headers("a/b")), p = r.blob();
    r.headers.set("content-type", "c/d");
    log.push("header set after blob(): " + await p.then(typed, error));
    const s = new Response(new ReadableStream({ async pull(c) { await 0; c.enqueue(new Uint8Array(4)); c.close(); } }), headers("a/b")), q = s.blob();
    s.headers.set("content-type", "c/d");
    log.push("header set after a stream's blob(): " + await q.then(typed, error));
    const f = new Response("a=1", headers("application/x-www-form-urlencoded")), form = f.formData();
    f.headers.set("content-type", "c/d");
    log.push("header set after formData(): " + await form.then(fd => show([...fd]), error));
  }

  // from the network
  const SENT = ["", "x", "A/B; X=Y; z=\"q\"", "text/html, a/b;c=D", "Text/HTML; charset=GBK", "text/html;charset=gbk, text/html", 'a/b;c="d e"', "*/*"];
  const url = type => base + "?acao=*&body=abc&type=" + encodeURIComponent(type);
  for (const type of SENT) {
    const r = await fetch(url(type));
    log.push(`fetch ${show(type)}: ${await r.clone().blob().then(typed, error)}, again ${await r.blob().then(typed, error)}`);
  }
  for (const u of ["data:,abc", "data:x,abc", "data:x;charset=gbk,abc", "data:A/B; c=D,abc", 'data:a/b;c="d e",abc', "data:text/html;charset=GBK;base64,YWJj", "data:;charset=utf-8,abc"]) {
    log.push(`fetch ${u}: ${await fetch(u).then(r => r.blob()).then(typed, error)}`);
  }
  // a blob: URL gives its Blob's own type. (Not here: a File, which Firefox gives back as a File, and the
  // Response's header and clone(), which have a parsed type)
  const blobs = { Blob: type => new Blob(["abc"], { type }), slice: type => new Blob(["xabcx"]).slice(1, 4, type) };
  for (const type of ["", "x", 'A/B; X=Y; z="q"', "text/html, a/b;c=D", "text/html;charset=gbk, text/html"]) {
    for (const [kind, make] of Object.entries(blobs)) {
      const u = URL.createObjectURL(make(type));
      log.push(`fetch blob: ${kind} ${show(type)}: ${await fetch(u).then(r => r.blob()).then(typed, error)}`);
    }
  }

  // XMLHttpRequest
  const xhr = (u, override, responseType = "blob") => new Promise((resolve, reject) => {
    const x = new XMLHttpRequest();
    x.open("GET", u);
    x.responseType = responseType;
    if (override !== undefined) x.overrideMimeType(override);
    x.onload = () => resolve(x);
    x.onerror = () => reject(new Error("XMLHttpRequest failed"));
    x.send();
  });
  const sent = async (title, u, override) => log.push(`${title}: ${await xhr(u, override).then(x => typed(x.response), error)}`);
  for (const type of [...SENT, "text/html;charset=gbk, x", "a/b;c=d;charset=utf-8", "A/B, c/D"]) await sent("XHR " + show(type), url(type));
  for (const override of ["", "x", "A/B; X=Y; z=\"q\"", "a/b", "a/b;c=\"d e\"", "Text/HTML; charset=GBK", "text/html, a/b;c=D", " a/b ", "*/*", "a/b;c=\u00e9", "a/b;c=\u3042"]) {
    await sent("XHR override " + show(override), url("text/plain;charset=utf-8"), override);
  }
  for (const u of ["data:,abc", "data:x,abc", "data:x;charset=gbk,abc", "data:A/B; c=D,abc", 'data:a/b;c="d e",abc', "data:text/html;charset=GBK;base64,YWJj"]) await sent("XHR " + u, u);
  for (const type of ["", "x", 'A/B; X=Y; z="q"', "text/html;charset=gbk"]) {
    for (const [kind, make] of Object.entries(blobs)) {
      const u = URL.createObjectURL(make(type));
      await sent(`XHR blob: ${kind} ${show(type)}`, u);
      await sent(`XHR blob: ${kind} ${show(type)} override`, u, "C/D; e=F");
    }
  }
  // the overriding type is parsed when it is given: text and documents follow it too (a worker has no
  // responseXML: undefined)
  for (const override of ["", "x", "text/plain;charset", "TEXT/XML; charset=windows-1252", "text/xml;charset=\"windows-1252\"", "text/plain, text/xml;charset=windows-1252", "x;charset=windows-1252"]) {
    const x = await xhr(base + "?acao=*&type=text/xml&body64=" + encodeURIComponent(btoa("<a>\u00c3\u00a9</a>")), override, "").catch(error);
    log.push(`XHR text, override ${show(override)}: ${typeof x === "string" ? x : show(x.responseText) + " " + (x.responseXML && x.responseXML.documentElement.localName)}`);
  }
  // an XML answer's text and events (GAPS B515): in a worker no document is made, and responseType
  // "document" is ignored
  const xml = (type, body) => url(type).replace("body=abc", "body=" + encodeURIComponent(body));
  for (const [type, body] of [["text/xml", "<a>b</a>"], ["application/xml", "<a>b</a>"], ["image/svg+xml", "<a>b</a>"], ["", "<a>b</a>"], ["text/xml", "<a>"], ["text/html", "<p>b"]]) {
    for (const responseType of ["", "text", "document"]) {
      for (const async of [true, false]) {
        // (a window's synchronous request may have no responseType, and setting one throws)
        if (!async && responseType !== "" && typeof document !== "undefined") continue;
        const x = new XMLHttpRequest(), events = [];
        // (the events at the end only: those of the earlier states are another matter)
        for (const name of ["readystatechange", "load", "error", "loadend"]) x.addEventListener(name, () => { if (x.readyState === 4) events.push(name); });
        const end = new Promise(resolve => x.addEventListener("loadend", resolve));
        let r;
        try {
          x.open("GET", xml(type, body), async);
          if (responseType !== "") x.responseType = responseType;
          x.send();
          await end;
          const root = d => d && d.documentElement ? "document " + d.documentElement.localName : show(d);
          r = `${show(x.responseType)} ${x.status} ${root(x.response)} ${x.responseType === "document" ? "" : show(x.responseText)} ${"responseXML" in x} ${x.responseType === "text" ? "" : root(x.responseXML)} ${events}`;
        } catch (e) { r = error(e); }
        log.push(`XHR ${async ? "async" : "sync"} ${show(type)} ${show(body)} as ${show(responseType)}: ${r}`);
      }
    }
  }
  {
    const x = new XMLHttpRequest();
    x.responseType = "json";
    x.responseType = "document";
    log.push("responseType document after json: " + x.responseType);
  }
};
if (typeof document === "undefined") onmessage = async e => {
  const log = [];
  try { await self.bodyBlobTypeCases(log, e.data); } catch (e) { log.push("failed: " + e); }
  postMessage(log);
};
