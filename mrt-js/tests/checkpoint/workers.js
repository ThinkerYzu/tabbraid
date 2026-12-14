// The workers fixture (task 355af): a bridge page with a dedicated worker whose script keeps state
// (a counter over a `let`, a closure, a listener, an object on its global), a Worker the page holds
// with an expando and an onmessage handler, a worker that ended by close(), and a Worker the page
// terminated. The page talks with its worker before the save; after each restore the same exchange
// shows the worker's state went on (workers_check.js).
var workersFixture = (() => {
  const src = `
    let count = 0;
    const seen = [];
    const bump = n => (count += n);
    self.state = { label: "kept", list: [1, 2] };
    addEventListener("message", e => {
      seen.push(e.data.op);
      if (e.data.op === "bump") postMessage({ count: bump(e.data.n), seen: seen.filter(op => op === "bump").join(), label: self.state.label, name: self.name });
      // a port the page sent: kept; what comes on it is echoed back with the worker's count
      if (e.data.op === "port") {
        self.port = e.ports[0];
        port.onmessage = m => port.postMessage({ echo: m.data, count });
      }
    });
    postMessage({ ready: true });
  `;
  const url = text => "data:text/javascript," + encodeURIComponent(text);
  const fx = { log: [], expected: 0 };
  fx.worker = new Worker(url(src), { name: "fixture" });
  fx.worker.expando = { kept: true };
  fx.worker.onmessage = e => fx.log.push(JSON.stringify(e.data));
  // (ends itself: its id stays taken)
  fx.closed = new Worker(url("close();"));
  fx.terminated = new Worker(url("postMessage('never');"));
  fx.terminated.terminate();
  fx.bump = n => fx.worker.postMessage({ op: "bump", n });
  // (task 355af) a channel whose second port is the worker's: what the page posts on the first comes back
  fx.portLog = [];
  fx.channel = new MessageChannel();
  fx.channel.port1.onmessage = e => fx.portLog.push(JSON.stringify(e.data));
  fx.worker.postMessage({ op: "port" }, [fx.channel.port2]);
  // (task 355af) a shared worker with two SharedWorker clients, which counts its connections
  fx.sharedURL = url("let connections = 0; onconnect = e => { const p = e.ports[0]; connections++;" +
    " p.onmessage = m => p.postMessage({ echo: m.data, connections }); };");
  fx.sharedLog = [];
  fx.connect = name => {
    const s = new SharedWorker(fx.sharedURL, "fixture-shared");
    s.port.onmessage = e => fx.sharedLog.push(name + ":" + JSON.stringify(e.data));
    return s;
  };
  fx.sharedA = fx.connect("a");
  fx.sharedB = fx.connect("b");
  // (task 355af) a worker that starts a nested worker and passes messages to it and its answers back:
  // the child counts what it got, the parent what came back
  const child = "let n = 0; onmessage = e => postMessage(e.data + ':' + (++n));";
  fx.nestedLog = [];
  fx.parent = new Worker(url("const child = new Worker('data:text/javascript,' + encodeURIComponent(" + JSON.stringify(child) + "));" +
    " let got = 0; child.onmessage = e => postMessage({ fromChild: e.data, got: ++got }); onmessage = e => child.postMessage(e.data);"));
  fx.parent.onmessage = e => fx.nestedLog.push(JSON.stringify(e.data));
  fx.nestedRounds = 0;
  return fx;
})();
