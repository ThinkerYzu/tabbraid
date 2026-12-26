// The keepalive requests of keepalive-count.html's worker and frames: for a message [url, n, id] it sends `n` at once,
// answers [id, "sent"], then [id, how each ended].
{
  const outcome = p => p.then(r => `${r.status}`, e => `rejects ${e.name}`);
  const reply = typeof document === "undefined" ? postMessage : m => parent.postMessage(m, "*");
  addEventListener("message", async ({ data: [url, n, id] }) => {
    const sent = Array.from({ length: n }, (_, i) => outcome(fetch(`${url}.${i}`, { keepalive: true })));
    reply([id, "sent"]);
    reply([id, (await Promise.all(sent)).join(",")]);
  });
}
