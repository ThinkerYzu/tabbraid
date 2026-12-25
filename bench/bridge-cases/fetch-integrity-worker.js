// The cases of fetch-integrity.html, which runs them in the page and, as this worker, in a worker. `log` gets one line
// per case: the response's type, status and body length, or the error.
self.fetchIntegrityCases = async (log, [other, own]) => {
  const encode = text => new TextEncoder().encode(text);
  const base64 = bytes => btoa(String.fromCharCode(...new Uint8Array(bytes)));
  const hash = async (n, data) => base64(await crypto.subtle.digest(`SHA-${n}`, typeof data === "string" ? encode(data) : data));
  const sri = async (n, data) => `sha${n}-${await hash(n, data)}`;
  const urlSafe = s => s.replace(/\+/g, "-").replace(/\//g, "_");
  const run = async (name, url, integrity, init = {}) => {
    let line;
    try {
      const r = await fetch(url, { ...init, integrity });
      line = `${r.type} ${r.status} ${r.redirected} ${(await r.arrayBuffer()).byteLength}`;
    } catch (e) { line = `rejects ${e.name}`; }
    log.push(`${name}: ${line}`);
  };
  const h = (query, server = other) => `${server}/h?${new URLSearchParams({ acao: "*", type: "text/plain", ...query })}`;

  // which metadata counts. TEXT's hashes hold a "+" and a "/", so that base64url differs.
  let TEXT;
  for (let i = 0; ; i++) { TEXT = `text ${i}`; if (/\+.*\/|\/.*\+/.test(await hash(256, TEXT))) break; }
  const url = h({ body: TEXT });
  const good = {}, bad = {};
  for (const n of [256, 384, 512]) { good[n] = await sri(n, TEXT); bad[n] = await sri(n, "another"); }
  const b64 = good[256].slice(7), bare = b64.replace(/=+$/, "");
  const last = bare.slice(0, -1) + String.fromCharCode(bare.charCodeAt(bare.length - 1) + 1);
  const lists = {
    "empty": "", "a space": " ", "whitespace": "\t\n\f\r ", "256": good[256], "384": good[384], "512": good[512],
    "bad 256": bad[256], "bad 384": bad[384], "bad 512": bad[512],
    "bad 256, 256": `${bad[256]} ${good[256]}`, "256, bad 256": `${good[256]} ${bad[256]}`,
    "bad 256, 384": `${bad[256]} ${good[384]}`, "384, bad 256": `${good[384]} ${bad[256]}`,
    "256, bad 384": `${good[256]} ${bad[384]}`, "bad 512, 384, 256": `${bad[512]} ${good[384]} ${good[256]}`,
    "bad 512, 256, 512": `${bad[512]} ${good[256]} ${good[512]}`,
    "between tabs and newlines": `\t${bad[256]}\n\r${good[256]}\r\n`, "after a form feed": `${bad[256]} \f${good[256]}`, "after a no-break space": `\u00a0${bad[256]}`, "after a vertical tab": `\v${bad[256]}`,
    "a lone surrogate": "\ud800", "a lone surrogate, bad 256": `\ud800 ${bad[256]}`,
    "a comma between": `${bad[256]},${good[256]}`,
    "no padding": `sha256-${bare}`, "one = more": `${good[256]}=`, "two = more": `${good[256]}==`, "= inside": `sha256-${b64.slice(0, 8)}=${b64.slice(8)}`,
    "base64url": urlSafe(good[256]), "base64url, no padding": urlSafe(`sha256-${bare}`), "base64 and base64url mixed": good[256].replace("+", "-"),
    "other unused bits": `sha256-${last}=`,
    "options": `${good[256]}?foo=bar`, "empty options": `${good[256]}?`, "bad with options": `${bad[256]}?foo`, "two ?": `${bad[256]}?a?b`, "only options": "sha256-?foo", "options before the hyphen": `sha256?a-${b64}`,
    "no digest": "sha256-", "no hyphen": "sha256", "no hyphen, bad 256": `sha256 ${bad[256]}`, "a hyphen": "-", "no algorithm": `-${b64}`,
    "only =": "sha256-==", "a bad character": `sha256-${b64.slice(0, 9)}!${b64.slice(10)}`, "a character outside ASCII": `sha256-é${b64.slice(1)}`, "a NUL": `sha256-\0${b64.slice(1)}`,
    "too short": "sha256-AAAA", "too long": `sha256-${await hash(384, TEXT)}`, "one character": "sha256-A", "one character, 256": `sha256-A ${good[256]}`,
    "SHA256": `SHA256-${await hash(256, "another")}`, "Sha256": `Sha256-${await hash(256, "another")}`, "sha-256": `sha-256-${await hash(256, "another")}`,
    "sha1": `sha1-${await hash(1, "another")}`, "md5": "md5-AAAA", "sha224": "sha224-AAAA", "sha1, bad 256": `sha1-AAAA ${bad[256]}`, "bad 256, sha999": `${bad[256]} sha999-AAAA`,
    "sha512 with no digest, bad 256": `sha512- ${bad[256]}`, "sha512 with a bad character, 256": `sha512-!! ${good[256]}`, "sha512 too short, 256": `sha512-AAAA ${good[256]}`,
    "ed25519": "ed25519-JrQLj5P/89iXES9+vFgrIy29clF9CC/oPPsw3c5D0bs=",
    "255 bad, 256": `${(bad[256] + " ").repeat(255)}${good[256]}`, "256 bad, 256": `${(bad[256] + " ").repeat(256)}${good[256]}`,
  };
  for (const [name, integrity] of Object.entries(lists)) await run(name, url, integrity);
  for (const v of [null, undefined, 0, {}]) await run(`${v} (${typeof v})`, url, v);

  // a given Request's integrity, and init's instead of it
  const given = integrity => new Request(url, { integrity });
  const plain = async (name, input, init) => { try { log.push(`${name}: ${(await fetch(input, init)).status}`); } catch (e) { log.push(`${name}: rejects ${e.name}`); } };
  await plain("a Request", given(good[256]));
  await plain("a bad Request", given(bad[256]));
  await plain("a bad Request cloned", given(bad[256]).clone());
  await plain("a bad Request with a mode", given(bad[256]), { mode: "cors" });
  await plain("a bad Request, init's empty", given(bad[256]), { integrity: "" });
  await plain("a bad Request, init's good", given(bad[256]), { integrity: good[256] });
  await plain("a good Request, init's bad", given(good[256]), { integrity: bad[256] });

  // the responses: `body` is what is hashed
  const both = async (name, url, body, init) => {
    await run(name, url, await sri(256, body), init);
    await run(`${name}, bad`, url, bad[256], init);
    await run(`${name}, unknown`, url, "sha1-AAAA", init);
  };
  const file = await (await fetch(`${own}/fetch-integrity-worker.js`)).text();
  await both("same origin", `${own}/fetch-integrity-worker.js`, file);
  await both("same origin, no-cors", `${own}/fetch-integrity-worker.js`, file, { mode: "no-cors" });
  await both("same origin, same-origin", `${own}/fetch-integrity-worker.js`, file, { mode: "same-origin" });
  await both("no-cors", url, TEXT, { mode: "no-cors" });
  await run("no-cors, empty", url, "", { mode: "no-cors" });
  await run("no-cors, a space", url, " ", { mode: "no-cors" });
  await both("no CORS header", h({ acao: "", body: TEXT }), TEXT);
  await both("404", h({ status: 404, body: TEXT }), TEXT);
  await both("500", h({ status: 500, body: TEXT }), TEXT);
  await both("404 of the own server", `${own}/none`, await (await fetch(`${own}/none`)).text());
  await both("204", h({ status: 204, body: "" }), "");
  await both("an empty body", h({ body: "" }), "");
  await both("HEAD", url, "", { method: "HEAD" });
  await run("HEAD, the GET's", url, good[256], { method: "HEAD" });
  await both("POST", url, TEXT, { method: "POST", body: "a" });
  await both("keepalive", url, TEXT, { keepalive: true });
  await both("gzip", h({ body: TEXT, enc: "gzip" }), TEXT);
  await both("deflate", h({ body: TEXT, enc: "deflate" }), TEXT);
  await both("a charset", h({ body: "é", type: "text/plain;charset=iso-8859-1" }), "é");
  await both("a binary type", h({ body: TEXT, type: "image/png" }), TEXT);
  await both("a BOM", h({ body: "\ufeffa" }), "\ufeffa");
  await both("large", h({ body: "0123456789".repeat(3000) }), "0123456789".repeat(3000));
  await both("no-store", url, TEXT, { cache: "no-store" });

  // redirects: a followed one is checked at its end, a manual one by the redirect's own body
  const redirect = query => h({ status: 302, loc: url, body: "moved", ...query });
  await both("redirect", redirect(), TEXT);
  await run("redirect, its own body", redirect(), await sri(256, "moved"));
  await both("redirect, no-cors", redirect(), TEXT, { mode: "no-cors" });
  await both("redirect error", redirect(), TEXT, { redirect: "error" });
  await both("redirect manual", redirect(), "moved", { redirect: "manual" });
  await run("redirect manual, the target's", redirect(), good[256], { redirect: "manual" });
  await run("redirect manual, empty", redirect(), "", { redirect: "manual" });
  await both("redirect manual without a body", redirect({ body: "" }), "", { redirect: "manual" });

  // data: and blob: URLs
  for (const mode of ["cors", "no-cors", "same-origin"]) {
    await both(`data:, ${mode}`, "data:text/plain,abc", "abc", { mode });
    await both(`blob:, ${mode}`, URL.createObjectURL(new Blob(["abc"], { type: "text/plain" })), "abc", { mode });
  }
  await both("data: in base64", "data:application/octet-stream;base64,AP+A", new Uint8Array([0, 255, 128]));
  await both("an empty data:", "data:,", "");
  await both("an empty blob:", URL.createObjectURL(new Blob([])), "");
  await both("a binary blob:", URL.createObjectURL(new Blob([new Uint8Array([0, 255, 128])])), new Uint8Array([0, 255, 128]));
  await both("a File", URL.createObjectURL(new File(["abc"], "a.txt")), "abc");
  { const u = URL.createObjectURL(new Blob(["abc"])); URL.revokeObjectURL(u); await both("a revoked blob:", u, "abc"); }
  { const u = URL.createObjectURL(new Blob(["abc"])); await both("POST of a blob:", u, "abc", { method: "POST" }); }
  { const u = URL.createObjectURL(new Blob(["abc"], { type: "text/x" })); const r = await fetch(u, { integrity: await sri(384, "abc") }); const b = await r.blob(); log.push(`blob: ${r.url === u} ${b.type} ${await b.text()}`); }
};
if (typeof document === "undefined") onmessage = async event => {
  const log = [];
  try { await self.fetchIntegrityCases(log, event.data); } catch (e) { log.push("failed: " + e); }
  postMessage(log);
};
