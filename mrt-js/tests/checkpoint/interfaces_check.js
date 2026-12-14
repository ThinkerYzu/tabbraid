// The interfaces fixture's check (task b7da4), on the source page and on each restored one: the
// groups made on first use are there and work, the held class is the window's, the Blob kept its
// bytes, and the window's objects made on first use are made again.
{
  const fx = interfacesFixture;
  const fail = what => { throw Error("interfaces fixture: " + what); };
  if (fx.streams !== ReadableStream || typeof ReadableStreamDefaultReader !== "function") fail("held stream class");
  const reader = new fx.streams({ start(c) { c.enqueue(1); c.close(); } }).getReader();
  if (!(reader instanceof ReadableStreamDefaultReader)) fail("stream reader");
  const bytes = new TextEncoder().encode("é");
  if (bytes.length !== 2 || bytes[0] !== 0xc3 || new TextDecoder().decode(bytes) !== "é") fail("encoders");
  if (!(fx.blob instanceof Blob) || fx.blob.size !== 6 || fx.blob.type !== "text/plain") fail("blob " + fx.blob.size);
  if (!(crypto.subtle instanceof SubtleCrypto) || crypto.subtle !== crypto.subtle) fail("crypto.subtle");
  if (!(indexedDB instanceof IDBFactory) || indexedDB !== indexedDB) fail("indexedDB");
  if (!(new TaskController().signal instanceof TaskSignal)) fail("scheduler");
  if (typeof Animation !== "function" || typeof KeyframeEffect !== "function") fail("animations");
}
