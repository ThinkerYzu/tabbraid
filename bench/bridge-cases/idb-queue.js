// Transactions that wait for each other on one store (B552): all finish, in order, and a waiting
// one's results come after the complete event of the one it waited for.
window.__log = [];
const L = (...a) => __log.push(a.map(x => JSON.stringify(x)).join(" "));
const P = r => new Promise((resolve, reject) => { r.onsuccess = () => resolve(r.result); r.onerror = () => reject(r.error); });
const end = tx => new Promise(r => { tx.oncomplete = () => r("complete"); tx.onabort = () => r("abort"); });
(async () => {
  const name = "mrt-queue-test";
  await P(indexedDB.deleteDatabase(name));
  const o = indexedDB.open(name, 1);
  o.onupgradeneeded = () => { o.result.createObjectStore("s"); o.result.createObjectStore("t"); };
  const db = await P(o);
  {
    const order = [], ends = [];
    for (let i = 0; i < 4; i++) {
      const tx = db.transaction("s", "readwrite"), s = tx.objectStore("s");
      s.put(i, "k").onsuccess = () => {
        order.push("put" + i);
        s.get("k").onsuccess = e => order.push("nested" + e.target.result);
      };
      s.get("k").onsuccess = e => order.push("get" + e.target.result);
      ends.push(new Promise(r => { tx.oncomplete = () => { order.push("complete" + i); r(); }; }));
    }
    await Promise.all(ends);
    L("order", order.join(" "));
  }
  {
    // a waiting transaction with no request, and a reader behind it
    const order = [], first = db.transaction("s", "readwrite");
    first.objectStore("s").put("last", "k");
    const empty = db.transaction("s", "readwrite"), reader = db.transaction("s");
    reader.objectStore("s").get("k").onsuccess = e => order.push("read " + e.target.result);
    const done = [first, empty, reader].map((tx, i) => new Promise(r => { tx.oncomplete = () => { order.push("complete" + i); r(); }; }));
    await Promise.all(done);
    L("empty", order.join(" "));
  }
  {
    // the one ahead aborts
    const first = db.transaction("s", "readwrite"), d1 = end(first);
    first.objectStore("s").put("aborted", "k").onsuccess = () => first.abort();
    const second = db.transaction("s", "readwrite"), d2 = end(second);
    const read = P(second.objectStore("s").get("k"));
    L("after abort", await d1, await read, await d2);
  }
  {
    // the next transaction's answers are large, which takes the runtime some milliseconds: the
    // complete event is still first (task 70958050)
    const order = [], writer = db.transaction("s", "readwrite"), reader = db.transaction("s"), done = end(reader);
    writer.objectStore("s").put(Array.from({ length: 20000 }, (_, i) => [i]), "k");
    writer.oncomplete = () => order.push("complete");
    for (let i = 0; i < 5; i++) reader.objectStore("s").get("k").onsuccess = e => order.push("read" + e.target.result.length);
    await done;
    L("large answers", order.join(" "));
  }
  {
    // the same for an abort event, which waits for the error events of the requests not delivered
    const order = [], first = db.transaction("s", "readwrite"), s = first.objectStore("s");
    s.put("x", "k").onsuccess = () => {
      for (let i = 0; i < 3; i++) s.get("k").onerror = e => { e.preventDefault(); order.push("error" + i); };
      first.abort();
    };
    const aborted = new Promise(r => { first.onabort = () => { order.push("abort"); r(); }; });
    const second = db.transaction("s", "readwrite"), done = end(second);
    second.objectStore("s").get("k").onsuccess = () => order.push("get");
    await aborted; await done;
    L("abort order", order.join(" "));
  }
  {
    // abort() on a transaction that still waits: the one ahead completes, then the requests fail,
    // then abort, then the results of the transaction behind it (B559)
    const order = [], first = db.transaction("s", "readwrite");
    first.objectStore("s").put("ahead", "k").onsuccess = () => order.push("put");
    const d1 = end(first).then(x => order.push(x + 1));
    const second = db.transaction("s", "readwrite"), s = second.objectStore("s");
    for (let i = 0; i < 3; i++) s.get("k").onerror = e => { e.preventDefault(); order.push(e.target.error.name + i); };
    const d2 = end(second).then(x => order.push(x + 2));
    const third = db.transaction("s", "readwrite"), d3 = end(third).then(x => order.push(x + 3));
    third.objectStore("s").get("k").onsuccess = e => order.push("get " + e.target.result);
    second.abort();
    await Promise.all([d1, d2, d3]);
    L("abort waiting", order.join(" "));
  }
  {
    // abort() from the first result of a transaction that waited, its other requests not delivered
    const order = [], first = db.transaction("s", "readwrite");
    first.objectStore("s").put("ahead", "k");
    const d1 = end(first).then(x => order.push(x + 1));
    const second = db.transaction("s", "readwrite"), s = second.objectStore("s");
    s.put("undone", "k").onsuccess = () => { order.push("put"); second.abort(); };
    for (let i = 0; i < 3; i++) s.get("k").onerror = e => { e.preventDefault(); order.push("error" + i); };
    const d2 = end(second).then(x => order.push(x + 2));
    const third = db.transaction("s", "readwrite"), d3 = end(third).then(x => order.push(x + 3));
    third.objectStore("s").get("k").onsuccess = e => order.push("get " + e.target.result);
    await Promise.all([d1, d2, d3]);
    L("abort at first result", order.join(" "));
  }
  {
    // abort() on a waiting transaction with no request
    const order = [], first = db.transaction("s", "readwrite");
    first.objectStore("s").put("ahead", "k").onsuccess = () => order.push("put");
    const d1 = end(first).then(x => order.push(x + 1));
    const second = db.transaction("s", "readwrite"), d2 = end(second).then(x => order.push(x + 2));
    second.abort();
    await Promise.all([d1, d2]);
    L("abort waiting, no request", order.join(" "));
  }
  {
    // many, and the database closed while they wait
    const ends = [];
    for (let i = 0; i < 60; i++) {
      const tx = db.transaction("t", "readwrite");
      tx.objectStore("t").put(i, i);
      ends.push(end(tx));
    }
    db.close();
    const all = await Promise.all(ends);
    L("many", all.length, all.every(x => x === "complete"));
    const again = await P(indexedDB.open(name));
    L("count", await P(again.transaction("t").objectStore("t").count()));
    again.close();
  }
  await P(indexedDB.deleteDatabase(name));
  L("done");
})().catch(e => L("uncaught", e.name, e.message));
