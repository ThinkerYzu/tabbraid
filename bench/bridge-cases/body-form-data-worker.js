// body-form-data.html's cases, in the page and in a worker: run(log) with the bodies formData() reads.
self.bodyFormDataCases = async log => {
  const show = async fd => {
    if (!(fd instanceof FormData)) return "not a FormData: " + fd;
    const out = [];
    for (const [k, v] of fd) {
      out.push([k, v instanceof File ? { name: v.name, type: v.type, size: v.size, date: v.lastModified, bytes: Array.from(new Uint8Array(await v.arrayBuffer())).slice(0, 40).join(" ") } : v]);
    }
    return JSON.stringify(out).replace(/[^ -~]/g, c => "\\u" + c.charCodeAt(0).toString(16));
  };
  const error = e => "rejects " + (e && e.name) + ": " + (e && e.message);
  // (a Request's bodyUsed is always false in the runtime: another gap, so it is not logged)
  const read = async (title, make) => {
    let r;
    try {
      const o = make();
      r = await o.formData().then(show, error);
      if (o instanceof Response) r += " used " + o.bodyUsed;
    } catch (e) { r = "throws " + e; }
    log.push(title + ": " + r);
  };
  const response = (title, body, type) => read(title, () => new Response(body, type === undefined ? {} : { headers: { "content-type": type } }));
  const B = "multipart/form-data; boundary=b", part = (head, body = "v") => `--b\r\n${head}\r\n\r\n${body}\r\n--b--\r\n`;
  const disposition = rest => part("Content-Disposition: form-data; " + rest);

  // what the page itself sends comes back
  const sent = new FormData();
  sent.append("a", "1"); sent.append("a", "2\n3"); sent.append("n\u00e9\"\n", "\u3042\u{1f600}"); sent.append("empty", "");
  sent.append("file", new File([Uint8Array.from({ length: 300 }, (_, i) => i)], "f\u00e9.bin", { type: "Image/PNG", lastModified: 5 }));
  sent.append("no type", new Blob(["\r\n--x\r\n"])); sent.append("empty file", new File([], "", { type: "text/plain" }));
  await response("FormData", sent);
  await response("empty FormData", new FormData());
  await read("Request FormData", () => new Request("about:blank", { method: "POST", body: sent }));
  await response("URLSearchParams", new URLSearchParams([["a", "1 2"], ["a", "\u00e9&="], ["", "x"]]));
  await read("Request URLSearchParams", () => new Request("about:blank", { method: "POST", body: new URLSearchParams("a=1&b=2") }));
  const text = await new Response(sent).text();
  await response("FormData as a Blob", new Blob([await new Response(sent).arrayBuffer()], { type: new Response(sent).headers.get("content-type") + "x" }));
  log.push("text length differs from 0: " + (text.length > 0));

  // the content type
  const good = disposition('name="k"');
  for (const type of [undefined, "", "text/plain", "multipart/form-data", "multipart/form-data;", "multipart/form-data; boundary", "multipart/form-data; boundary=", 'multipart/form-data; boundary=""',
    "multipart/form-data;boundary=b", 'multipart/form-data; boundary="b"', 'multipart/form-data; boundary="\\b"', 'multipart/form-data; boundary="b" x; y=1', "MULTIPART/Form-Data; BOUNDARY=b",
    "multipart/form-data; boundary=B", " multipart/form-data ; boundary=b ", "multipart/form-data; boundary = b", "multipart/form-data; boundary= b", "multipart/form-data; boundary=x; boundary=b",
    "multipart/form-data; boundary=b; boundary=x", "multipart/form-data; charset=x; boundary=b", "multipart/form-data; ;=;a; boundary=b", "multipart/form-datax; boundary=b", "multipart/form-data x; boundary=b",
    "multipart/mixed; boundary=b", "text/plain, multipart/form-data; boundary=b", "multipart/form-data; boundary=b, text/plain", "multipart/form-data; boundary=b, */*", "multipart/form-data; boundary=b, x",
    'multipart/form-data; x="a,b"; boundary=b', "multipart/form-data; boundary=b, multipart/form-data", "multipart/form-data; boundary=--b", "multipart/form-data; boundary=-b"]) {
    await response("type " + type, new Blob([good]), type);
  }
  const quoted = part('Content-Disposition: form-data; name="k"').replaceAll("--b", "--b c;,\"d");
  await response("quoted boundary", quoted, 'multipart/form-data; boundary="b c;,\\"d"');
  await response("boundary in its quoted form", part('Content-Disposition: form-data; name="k"').replaceAll("--b", '--"b c"'), 'multipart/form-data; boundary="b c"');
  await response("boundary with a colon", part('Content-Disposition: form-data; name="k"').replaceAll("--b", "--b:c"), "multipart/form-data; boundary=b:c");
  await response("long boundary", good.replaceAll("--b", "------WebKitFormBoundaryAbC123"), "multipart/form-data; boundary=----WebKitFormBoundaryAbC123");
  for (const type of ["application/x-www-form-urlencoded", "application/x-www-form-urlencoded; charset=latin1", "Application/X-WWW-Form-Urlencoded", "application/x-www-form-urlencodedx", "text/plain, application/x-www-form-urlencoded"]) {
    await response("type " + type, new Blob(["a=1&b=%E9"]), type);
  }

  // the part's headers
  for (const [title, body] of Object.entries({
    "no quotes": disposition("name=k"), "single quotes": disposition("name='k'"), "empty name": disposition('name=""'), "no name": part("Content-Disposition: form-data"),
    "no form-data": part('Content-Disposition: name="k"'), "form-data last": part('Content-Disposition: name="k"; form-data'), "attachment": part('Content-Disposition: attachment; name="k"'),
    "Form-Data": part('Content-Disposition: Form-Data; name="k"'), "NAME": disposition('NAME="k"'), "no spaces": part('Content-Disposition:form-data;name="k";filename="f"'), "name = k": disposition('name = "k"'),
    "two names": disposition('name="k"; name="l"'), "spaces": disposition('name="  a   b  "'), "semicolon": disposition('name="a;b"; filename="c;d"'), "escapes": disposition('name="a%22%0D%0A"; filename="%22\\"x"'),
    "utf-8": disposition('name="\u00e9\u3042"; filename="\u{1f600}"'), "filename*": disposition("name=\"k\"; filename*=UTF-8''x"), "empty filename": disposition('name="k"; filename=""'), "filename first": disposition('filename="f"; name="k"'),
    "path": disposition('name="k"; filename="a/b\\c"'), "lower case": part('content-disposition: form-data; name="k"'), "no disposition": part("Content-Type: text/plain"), "no header": "--b\r\n\r\nv\r\n--b--",
    "type": part('Content-Disposition: form-data; name="k"; filename="f"\r\nContent-Type: Text/HTML;  charset=X'), "type first": part('CONTENT-TYPE: a/b\r\nContent-Disposition: form-data; name="k"; filename="f"'),
    "empty type": part('Content-Disposition: form-data; name="k"; filename="f"\r\nContent-Type:'), "type not ASCII": part('Content-Disposition: form-data; name="k"; filename="f"\r\nContent-Type: a/\u00e9'),
    "type of text": part('Content-Disposition: form-data; name="k"\r\nContent-Type: text/plain; charset=latin1', "\u00e9"), "transfer encoding": part('Content-Disposition: form-data; name="k"\r\nContent-Transfer-Encoding: base64', "YQ=="),
    "two dispositions": part('Content-Disposition: form-data; name="k"; filename="f"\r\nContent-Disposition: form-data; name="l"'), "no colon": part('Content-Disposition: form-data; name="k"\r\nabc'),
    "bad header name": part('a b: c\r\nContent-Disposition: form-data; name="k"'), "space before colon": part('Content-Disposition : form-data; name="k"'), "folded": part('Content-Disposition: form-data;\r\n name="k"'),
    "LF in header": part('Content-Disposition: form-data; name="k"\nx: y'), "NUL in header": part('Content-Disposition: form-data; name="k\0"'), "tab": part('Content-Disposition:\tform-data;\tname="k\tl"'),
    // boundaries and line breaks
    "empty": "", "white space": " \r\n", "only the end": "--b--", "one dash": "--b-", "no end": '--b\r\nContent-Disposition: form-data; name="k"\r\n\r\nv\r\n', "no end dashes": '--b\r\nContent-Disposition: form-data; name="k"\r\n\r\nv\r\n--b',
    "end line only": '--b\r\nContent-Disposition: form-data; name="k"\r\n\r\nv\r\n--b\r\n', "epilogue": good + "more", "preamble": "x\r\n" + good, "spaces before": "\r\n \t" + good, "no dashes": good.replaceAll("--b", "b"), "three dashes": "-" + good,
    "padding": good.replace("--b\r\n", "--b \t\r\n"), "LF": good.replaceAll("\r\n", "\n"), "CR": good.replaceAll("\r\n", "\r"), "empty body": part('Content-Disposition: form-data; name="k"', ""),
    "no blank line": '--b\r\nContent-Disposition: form-data; name="k"\r\n--b--', "body without its line": '--b\r\nContent-Disposition: form-data; name="k"\r\n\r\n--b--', "line breaks": part('Content-Disposition: form-data; name="k"', "\r\na\nb\r\r\n"),
    "boundary in body": part('Content-Disposition: form-data; name="k"', "a--bc"), "boundary letter in body": part('Content-Disposition: form-data; name="k"', "abc"), "boundary line in body": part('Content-Disposition: form-data; name="k"', "a\r\n--bx"),
    "BOM": part('Content-Disposition: form-data; name="k"', "\ufeffx"), "two parts": good.replace("--b--\r\n", "") + disposition('name="l"; filename="f"'), "blank lines between": good.replace("--b--\r\n", "\r\n\r\n") + good,
    "second part bad": good.replace("--b--\r\n", "") + disposition("nom=l"), "nothing after a part": good.replace("--b--\r\n", "--b\r\n--b--"),
  })) await response("part " + title, new Blob([body]), B);
  await response("bytes not UTF-8", new Blob([part('Content-Disposition: form-data; name="').slice(0, -14), new Uint8Array([0xe9, 0xe3, 0x81]), '"\r\n\r\n', new Uint8Array([0xff, 0x41, 0xf0, 0x9f]), "\r\n--b--"]), B);

  // URL-encoded bodies
  for (const body of ["", "a", "a=", "=a", "=", "&&a=1&", "a=1=2", "?a=1", "a+b=c+d", "a=%2B%20", "a=%", "a=%4", "a=%zz%41", "a=%E3%81%82", "a=%E9%zz", "a=%FF%41", "a=\u00e9\u{1f600}", "a=%EF%BB%BFx", "a=1;b=2", "a=1\r\nb=2", "a=%00", "%61=%62"]) {
    await response("urlencoded " + JSON.stringify(body), new Blob([body]), "application/x-www-form-urlencoded");
  }

  // the body's state, and streams
  await response("no body", undefined, "application/x-www-form-urlencoded");
  await response("null body, multipart", null, B);
  await read("Request without a body", () => new Request("about:blank"));
  const stream = chunks => new ReadableStream({ start(c) { for (const x of chunks) c.enqueue(x); c.close(); } });
  const bytes = new TextEncoder().encode(good);
  await response("stream", stream([bytes.slice(0, 7), bytes.slice(7)]), B);
  await response("stream without a type", stream([bytes]));
  await response("stream of text", stream([good]), B);
  await read("header set later", () => { const r = new Response(new Blob([good])); r.headers.set("content-type", B); return r; });
  await read("header changed", () => { const r = new Response(sent); r.headers.set("content-type", "text/plain"); return r; });
  const c1 = new Response(good, { headers: { "content-type": B } }), c2 = c1.clone();
  log.push("clone: " + await c1.formData().then(show, error) + " " + await c2.formData().then(show, error));

  // the methods
  for (const C of [Response, Request]) {
    const d = Object.getOwnPropertyDescriptor(C.prototype, "formData");
    log.push(`${C.name}.formData: ${d && [typeof d.value, d.value.name, d.value.length, d.enumerable, d.writable, d.configurable]}`);
    let r;
    try { r = C.prototype.formData.call({}); r = "returns " + (r instanceof Promise) + ", " + await r.then(show, error); } catch (e) { r = "throws " + e.name; }
    log.push(`${C.name}.formData on another object: ${r}`);
  }
  const fd = await new Response("a=1", { headers: { "content-type": "application/x-www-form-urlencoded" } }).formData();
  fd.append("b", "2"); fd.set("a", "3");
  log.push("changed: " + await show(fd) + "; sent again: " + await new Response(fd).formData().then(show, error));
};
if (typeof document === "undefined") onmessage = async () => {
  const log = [];
  try { await self.bodyFormDataCases(log); } catch (e) { log.push("failed: " + e); }
  postMessage(log);
};
