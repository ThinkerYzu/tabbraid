// The interfaces fixture's page script (task b7da4): ordinary page code on a bridge page that uses
// the runtime's interfaces written in JS. It names groups prelude.js and bridge.js make on first use
// (the streams and encoders, animations, IndexedDB, SubtleCrypto, the scheduler) and holds one of
// their classes, makes a Blob from a string (which the encoder group serves), and sets a cookie (the
// document's first cookie call numbers it in the driver's bridge tab).
var interfacesFixture = (() => {
  const streams = ReadableStream;
  const blob = new Blob(["héllo"], { type: "text/plain" });
  document.cookie = "fixture=1";
  void indexedDB;
  void crypto.subtle;
  void TaskController;
  void Animation;
  return { streams, blob };
})();
