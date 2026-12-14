// The streams fixture's check (task 3ccb9), on the source page and on each restored one, before the
// page's tasks run: each stream keeps its class, lock, queue size (desiredSize) and the page's
// objects it holds; the pending read has not settled; the writes done are the sink's. The checks do
// not read or write a stream, so every check sees the same.
{
  const fx = streamsFixture;
  const fail = what => { throw Error("streams fixture: " + what); };
  if (!(fx.idle instanceof ReadableStream) || fx.idle.locked || fx.idle.note !== "idle expando") fail("idle");
  if (!(fx.idleController instanceof ReadableStreamDefaultController) || fx.idleController.desiredSize !== 1) fail("idle queue " + fx.idleController.desiredSize);
  if (fx.sourceCalls.join() !== "pull" || fx.source.note !== "page source") fail("idle source " + fx.sourceCalls.join());
  if (!(fx.reader instanceof ReadableStreamDefaultReader) || !fx.lockedStream.locked || fx.lockedController.desiredSize !== 1) fail("locked");
  if (!(fx.writable instanceof WritableStream) || !fx.writable.locked || !(fx.writer instanceof WritableStreamDefaultWriter)) fail("writable");
  if (fx.writer.desiredSize !== 3 || fx.written.join() !== "w1,w2") fail("writable queue " + fx.writer.desiredSize + " " + fx.written.join());
  if (fx.bytesController.desiredSize !== 11 || fx.bytesStrategy.highWaterMark !== 16 || fx.bytesStrategy.size(new Uint8Array(3)) !== 3) fail("bytes");
  if (new CountQueuingStrategy({ highWaterMark: 1 }).size !== new CountQueuingStrategy({ highWaterMark: 2 }).size) fail("count size function");
  if (!(fx.transform instanceof TransformStream) || !fx.transform.readable.locked || !fx.transform.writable.locked) fail("transform");
  if (!(fx.transform.readable instanceof ReadableStream) || !(fx.transform.writable instanceof WritableStream)) fail("transform sides");
  if (fx.tWriter.desiredSize !== 1) fail("transform writer " + fx.tWriter.desiredSize);
  if (!(fx.decoder instanceof TextDecoderStream) || fx.decoder.encoding !== "utf-8" || !(fx.encoder instanceof TextEncoderStream)) fail("text streams");
  if (!(fx.response.body instanceof ReadableStream) || !fx.response.body.locked || fx.response.bodyUsed) fail("response body");
  if (fx.response2.body.locked || !(fx.blobStream instanceof ReadableStream)) fail("response2 body");
  if (fx.errored.locked || !(fx.errored instanceof ReadableStream)) fail("errored");
  if (fx.log.join() !== "w2 done" || fx.out.length || fx.done) fail("log " + fx.log.join() + " " + fx.out.join());
  // (task 11b1a) in flight: each waits where it waited on the source
  if (fx.flog.join() !== "it:1,through:H1,tee1:x,from:f1,tee1:y") fail("flight log " + fx.flog.join());
  for (const name of ["pullDone", "startDone", "writeDone", "transformDone", "fromNext", "pipeWriteDone"]) {
    if (typeof fx[name] !== "function") fail("pending " + name);
  }
  if (fx.pullCount !== 1 || fx.pulling.locked || fx.slowWritten.join() !== "s1" || fx.slowWriter.desiredSize !== -1) {
    fail("in flight " + fx.pullCount + " " + fx.slowWritten.join() + " " + fx.slowWriter.desiredSize);
  }
  if (fx.piped.join() !== "q1" || !fx.pipeSource.locked || !fx.tee1.locked || fx.tee2.locked || !fx.teeSource.locked) fail("pipes");
  if (!(fx.gzip instanceof CompressionStream) || !(fx.inflate instanceof DecompressionStream) || !fx.gzip.readable.locked || !fx.inflate.writable.locked) {
    fail("compression");
  }
  if (typeof fx.iterator.next !== "function" || fx.iterator[Symbol.asyncIterator]() !== fx.iterator) fail("iterator");
}
