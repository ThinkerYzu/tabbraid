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
// In flight at the save (task 11b1a), each waiting on a page promise or a chunk:
// - a pull and a start whose page promises are pending; a sink write pending with another queued; a
//   transform pending
// - a tee whose first branch read two chunks and waits for a third; async iterators, one part way and
//   one with its next() waiting; ReadableStream.from over an array (one chunk read) and over a page
//   async iterator whose next() is pending
// - a pipeTo waiting on its sink's write, a pipeThrough waiting on its source; a Response over a
//   stream being read by text(), and one by formData()
// - a CompressionStream written and closed, its output queued (its codec flushed), and a
//   DecompressionStream whose writable and readable the page took, with nothing written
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

  // ---- in flight at the save (task 11b1a); fx.flog gets what the source page read ----
  const flog = fx.flog = [];
  const enc = s => new TextEncoder().encode(s);
  fx.pullCount = 0;
  fx.pulling = new ReadableStream({
    pull(c) { const n = ++fx.pullCount; return new Promise(r => { fx.pullDone = () => { c.enqueue("p" + n); r(); }; }); },
  });
  fx.starting = new ReadableStream({
    start() { return new Promise(r => { fx.startDone = r; }); },
    pull(c) { c.enqueue("after start"); c.close(); },
  });
  fx.slowWritten = [];
  fx.slowWriter = new WritableStream({
    write(chunk) { fx.slowWritten.push(chunk); return new Promise(r => { fx.writeDone = r; }); },
    close() { fx.slowWritten.push("<close>"); },
  }).getWriter();
  fx.s1 = fx.slowWriter.write("s1").then(() => fx.out.push("s1 done"));
  fx.slowWriter.write("s2");
  fx.slowTransform = new TransformStream({
    transform(chunk, c) { return new Promise(r => { fx.transformDone = () => { c.enqueue(chunk + "!"); r(); }; }); },
  });
  fx.stWriter = fx.slowTransform.writable.getWriter();
  fx.stWriter.write("t1");
  fx.stReader = fx.slowTransform.readable.getReader();

  fx.teeSource = new ReadableStream({ start(c) { fx.teeController = c; c.enqueue("x"); c.enqueue("y"); } });
  [fx.tee1, fx.tee2] = fx.teeSource.tee();
  fx.tee1Reader = fx.tee1.getReader();
  fx.tee1Reader.read().then(r => flog.push("tee1:" + r.value));
  fx.tee1Reader.read().then(r => flog.push("tee1:" + r.value));
  fx.tee1Third = fx.tee1Reader.read().then(r => fx.out.push("tee1:" + r.value));

  fx.iterator = new ReadableStream({ start(c) { c.enqueue(1); c.enqueue(2); c.close(); } }).values();
  fx.iterator.next().then(r => flog.push("it:" + r.value));
  fx.waitIterator = new ReadableStream({ start(c) { fx.waitController = c; } })[Symbol.asyncIterator]();
  fx.waitNext = fx.waitIterator.next().then(r => fx.out.push("wait:" + r.value + ":" + r.done));

  fx.fromReader = ReadableStream.from(["f1", "f2"]).getReader();
  fx.fromReader.read().then(r => flog.push("from:" + r.value));
  fx.fromAsyncReader = ReadableStream.from({ [Symbol.asyncIterator]() { return { next: () => new Promise(r => { fx.fromNext = r; }) }; } }).getReader();
  fx.fromAsyncRead = fx.fromAsyncReader.read().then(r => fx.out.push("fromAsync:" + r.value));

  fx.piped = [];
  fx.pipeSource = new ReadableStream({ start(c) { fx.pipeController = c; c.enqueue("q1"); } });
  fx.pipe = fx.pipeSource.pipeTo(new WritableStream({
    write(chunk) { fx.piped.push(chunk); if (chunk === "q1") return new Promise(r => { fx.pipeWriteDone = r; }); },
    close() { fx.piped.push("<close>"); },
  })).then(() => fx.out.push("piped:" + fx.piped.join("|")));
  fx.throughReader = new ReadableStream({ start(c) { fx.throughController = c; c.enqueue("h1"); } })
    .pipeThrough(new TransformStream({ transform(chunk, c) { c.enqueue(chunk.toUpperCase()); } })).getReader();
  fx.throughReader.read().then(r => flog.push("through:" + r.value));

  fx.bodyText = new Response(new ReadableStream({ start(c) { fx.bodyController = c; c.enqueue(enc("par")); } }))
    .text().then(t => fx.out.push("bodyText:" + t));
  fx.bodyForm = new Response(new ReadableStream({ start(c) { fx.formController = c; c.enqueue(enc("a=1&")); } }),
    { headers: { "content-type": "application/x-www-form-urlencoded" } })
    .formData().then(form => fx.out.push("bodyForm:" + (form instanceof FormData) + ":" + [...form].join("|")));

  // (task 99bc6) a Request over a page's stream being read, and a copy and a clone of another
  fx.requestText = new Request("/api", { method: "POST", duplex: "half", body: new ReadableStream({ start(c) { fx.requestController = c; c.enqueue(enc("par")); } }) })
    .text().then(t => fx.out.push("requestText:" + t));
  fx.requestCopy = new Request(new Request("/api", { method: "POST", duplex: "half", body: new ReadableStream({ start(c) { c.enqueue(enc("x")); c.enqueue(enc("y")); c.close(); } }) }));
  fx.requestClone = fx.requestCopy.clone();

  fx.gzip = new CompressionStream("gzip");
  const gzipWriter = fx.gzip.writable.getWriter();
  gzipWriter.write(enc("hello hello hello"));
  gzipWriter.close();
  fx.gzipReader = fx.gzip.readable.getReader();
  fx.inflate = new DecompressionStream("gzip");
  fx.inflateWriter = fx.inflate.writable.getWriter();
  fx.inflateReader = fx.inflate.readable.getReader();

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
    // (task 11b1a) what was in flight goes on
    const readAll = (reader, chunks) => reader.read().then(r => (r.done ? chunks : (chunks.push(r.value), readAll(reader, chunks))));
    p = p.then(() => { fx.pullDone(); return fx.pulling.getReader(); }).then(reader => {
      return reader.read().then(r => { out.push("pull:" + r.value); const next = reader.read(); fx.pullDone(); return next; });
    }).then(r => out.push("pull:" + r.value));
    p = p.then(() => { const reader = fx.starting.getReader(); fx.startDone(); return readAll(reader, []); }).then(c => out.push("start:" + c.join("|")));
    p = p.then(() => { fx.writeDone(); return fx.s1; }).then(() => { fx.writeDone(); return fx.slowWriter.close(); })
      .then(() => out.push("slow:" + fx.slowWritten.join("|")));
    p = p.then(() => { fx.transformDone(); return fx.stReader.read(); }).then(r => out.push("st:" + r.value));
    p = p.then(() => { fx.teeController.enqueue("z"); fx.teeController.close(); return fx.tee1Third; })
      .then(() => readAll(fx.tee2.getReader(), [])).then(c => out.push("tee2:" + c.join("|")));
    p = p.then(() => fx.iterator.next()).then(r => out.push("it:" + r.value)).then(() => fx.iterator.next()).then(r => out.push("it:done=" + r.done));
    p = p.then(() => { fx.waitController.enqueue("late"); return fx.waitNext; }).then(() => fx.waitIterator.return("stop"))
      .then(r => out.push("wait:" + r.value + ":" + r.done));
    p = p.then(() => readAll(fx.fromReader, [])).then(c => out.push("from:" + c.join("|")));
    p = p.then(() => { fx.fromNext({ value: "async", done: false }); return fx.fromAsyncRead; });
    p = p.then(() => { fx.pipeController.enqueue("q2"); fx.pipeController.close(); fx.pipeWriteDone(); return fx.pipe; });
    p = p.then(() => { fx.throughController.enqueue("h2"); fx.throughController.close(); return readAll(fx.throughReader, []); })
      .then(c => out.push("through:" + c.join("|")));
    p = p.then(() => { fx.bodyController.enqueue(enc("t")); fx.bodyController.close(); return fx.bodyText; });
    p = p.then(() => { fx.requestController.enqueue(enc("t")); fx.requestController.close(); return fx.requestText; });
    p = p.then(() => fx.requestCopy.text()).then(t => fx.out.push("requestCopy:" + t));
    p = p.then(() => fx.requestClone.text()).then(t => fx.out.push("requestClone:" + t + ":" + fx.requestClone.bodyUsed));
    p = p.then(() => { fx.formController.enqueue(enc("b=%C3%A9")); fx.formController.close(); return fx.bodyForm; });
    p = p.then(() => readAll(fx.gzipReader, [])).then(chunks => {
      for (const c of chunks) fx.inflateWriter.write(c);
      fx.inflateWriter.close();
      return readAll(fx.inflateReader, []);
    }).then(chunks => out.push("inflated:" + chunks.map(c => text(c)).join("")));
    return p.then(() => { fx.done = true; }, e => { out.push("failed:" + e); fx.done = true; });
  };
  return fx;
})();
