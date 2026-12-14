// The streams fixture's page script (task 3ccb9): ordinary page code on a bridge page holding WHATWG
// streams between reads, saved as their objects' own properties:
// - idle: a ReadableStream over a page source (start, pull, cancel; an expando) with a page size
//   function, two chunks queued, pulled once
// - locked: a ReadableStream locked by a reader with a read pending (a page reaction on it) and its
//   closed promise awaited
// - writable: a WritableStream over a page sink with a CountQueuingStrategy, locked by a writer, two
//   writes done
// - bytes: a ReadableStream with a ByteLengthQueuingStrategy the page holds, one chunk queued
// - transform: a TransformStream over a page transformer (transform, flush), one chunk written and
//   its output queued, both sides locked
// - a TextDecoderStream holding the first two bytes of a three-byte character, and a
//   TextEncoderStream holding a high surrogate, each with its output side locked
// - a Response whose body was read as a stream (a reader on it), one whose body was only made, and
//   a Blob's stream()
// - errored: a ReadableStream its start errored
// finish() reads every stream on after the last restore; fx.out gets what it read.
var streamsFixture = (() => {
  const log = [];
  const fx = { log, out: [], done: false, sourceCalls: [], written: [] };
  fx.source = {
    note: "page source",
    start(c) { fx.idleController = c; c.enqueue("a"); c.enqueue("bb"); },
    pull() { fx.sourceCalls.push("pull"); },
    cancel(reason) { fx.sourceCalls.push("cancel:" + reason); },
  };
  fx.idle = new ReadableStream(fx.source, { highWaterMark: 4, size: chunk => chunk.length });
  fx.idle.note = "idle expando";

  fx.lockedStream = new ReadableStream({ start(c) { fx.lockedController = c; } });
  fx.reader = fx.lockedStream.getReader();
  fx.pendingRead = fx.reader.read().then(r => log.push("read:" + r.value + ":" + r.done));
  fx.closedThen = fx.reader.closed.then(() => log.push("closed"));

  fx.sink = {
    write(chunk) { fx.written.push(chunk); },
    close() { fx.written.push("<close>"); },
  };
  fx.writable = new WritableStream(fx.sink, new CountQueuingStrategy({ highWaterMark: 3 }));
  fx.writer = fx.writable.getWriter();
  fx.writer.write("w1");
  fx.writeDone = fx.writer.write("w2").then(() => log.push("w2 done"));
  fx.writerClosed = fx.writer.closed.then(() => log.push("writer closed"));

  fx.bytesStrategy = new ByteLengthQueuingStrategy({ highWaterMark: 16 });
  fx.bytes = new ReadableStream({ start(c) { fx.bytesController = c; c.enqueue(new Uint8Array([1, 2, 3, 4, 5])); } }, fx.bytesStrategy);

  fx.transform = new TransformStream({
    transform(chunk, c) { c.enqueue(chunk.toUpperCase()); },
    flush(c) { c.enqueue("END"); },
  });
  fx.tWriter = fx.transform.writable.getWriter();
  fx.tWriter.write("one");
  fx.tReader = fx.transform.readable.getReader();

  fx.decoder = new TextDecoderStream();
  fx.decWriter = fx.decoder.writable.getWriter();
  fx.decWriter.write(new Uint8Array([0xe2, 0x82]));
  fx.decReader = fx.decoder.readable.getReader();
  fx.encoder = new TextEncoderStream();
  fx.encWriter = fx.encoder.writable.getWriter();
  fx.encWriter.write("a\ud83d");
  fx.encReader = fx.encoder.readable.getReader();

  fx.response = new Response("hello body");
  fx.bodyReader = fx.response.body.getReader();
  fx.response2 = new Response("second");
  void fx.response2.body;
  fx.blobStream = new Blob(["blob"]).stream();

  fx.errored = new ReadableStream({ start(c) { c.error(new TypeError("boom")); } });

  // (run after the last restore: every stream read on, in order)
  fx.finish = () => {
    const out = fx.out;
    const text = v => new TextDecoder().decode(v);
    const idleReader = fx.idle.getReader();
    let p = idleReader.read().then(r => out.push("idle:" + r.value));
    p = p.then(() => idleReader.read()).then(r => out.push("idle:" + r.value + ":" + fx.sourceCalls.join("|")));
    p = p.then(() => idleReader.cancel("bye")).then(() => out.push("idle:" + fx.sourceCalls.join("|")));
    p = p.then(() => { fx.lockedController.enqueue("x"); fx.lockedController.close(); return fx.closedThen; });
    p = p.then(() => { fx.writer.write("w3"); return fx.writer.close(); }).then(() => out.push("written:" + fx.written.join("|")));
    p = p.then(() => fx.tReader.read()).then(r => out.push("t:" + r.value));
    p = p.then(() => { fx.tWriter.write("two"); fx.tWriter.close(); return fx.tReader.read(); }).then(r => out.push("t:" + r.value));
    p = p.then(() => fx.tReader.read()).then(r => out.push("t:" + r.value));
    p = p.then(() => fx.tReader.read()).then(r => out.push("t:done=" + r.done));
    p = p.then(() => { fx.decWriter.write(new Uint8Array([0xac])); return fx.decReader.read(); }).then(r => out.push("dec:" + r.value));
    p = p.then(() => fx.encReader.read()).then(r => out.push("enc:" + Array.from(r.value).join(".")));
    p = p.then(() => { fx.encWriter.write("\ude00"); return fx.encReader.read(); }).then(r => out.push("enc:" + Array.from(r.value).join(".")));
    p = p.then(() => fx.bodyReader.read()).then(r => out.push("body:" + text(r.value)));
    p = p.then(() => fx.bodyReader.read()).then(r => out.push("body:done=" + r.done));
    p = p.then(() => fx.response2.text()).then(t => out.push("response2:" + t));
    p = p.then(() => fx.blobStream.getReader().read()).then(r => out.push("blob:" + text(r.value)));
    p = p.then(() => fx.bytes.getReader().read()).then(r => out.push("bytes:" + r.value.join(".") + ":" + fx.bytesController.desiredSize));
    p = p.then(() => fx.errored.getReader().read()).catch(e => out.push("errored:" + e.message));
    return p.then(() => { fx.done = true; }, e => { out.push("failed:" + e); fx.done = true; });
  };
  return fx;
})();
