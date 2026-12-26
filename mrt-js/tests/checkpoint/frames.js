// The frames fixture (task 5da5c): a bridge page with two same-origin frames, made by script once the
// page's document loaded. `framesFixture.arm()` runs once the srcdoc frame's document has loaded.
//
// - #inner: a srcdoc frame whose script makes a counter function, a global let, a listener on its
//   paragraph and a long timeout, and renames its window (10 minutes, which the test moves the clock
//   to: a machine too slow for a short one would find it overdue at a restore, task 4d7ea)
// - #blank: an about:blank frame the page holds by its WindowProxy, with a function and an array made
//   in its realm and an object of the page's put on its window, and a method added to its
//   Array.prototype (task 15e1b)
// The page adds a listener to the frame's paragraph from its own realm, and sends the frame a port of a
// MessageChannel (`post()` then queues messages on it and on another channel's port not started).
globalThis.framesFixture = (() => {
  const log = [];
  const inner = document.createElement("iframe");
  inner.id = "inner";
  inner.srcdoc = "<p id=p>in frame</p><script>var count = 1; function next() { return count++; }" +
    " let state = { seen: [] };" +
    " document.getElementById('p').addEventListener('click', e => state.seen.push('frame:' + e.type));" +
    " const set = [parent.performance.now()]; setTimeout(() => parent.framesFixture.log.push('frame timer'), 600000);" +
    " set.push(parent.performance.now()); parent.framesFixture.timerSet = set; window.name = 'renamed';" +
    " addEventListener('message', e => { if (e.ports.length) { window.port = e.ports[0];" +
    " port.onmessage = m => state.seen.push('port:' + m.data); } else state.seen.push('msg:' + JSON.stringify(e.data) + ':' +" +
    " (e.source === parent) + ':' + (e.origin === parent.origin)); });<\/script>";
  document.body.append(inner);
  const blank = document.createElement("iframe");
  blank.id = "blank";
  document.body.append(blank);
  const fixture = { log, held: blank.contentWindow, expected: 1, data: { fromTop: 1 } };
  fixture.arm = () => {
    const win = inner.contentWindow;
    fixture.next = win.next;
    fixture.made = blank.contentWindow.eval("(function made(n) { return n * 2; })");
    fixture.frameArray = blank.contentWindow.eval("[1, 2, 3]");
    // (task 15e1b) a built-in of the blank frame's realm changed by a function of that realm
    blank.contentWindow.eval("Array.prototype.frameLast = function frameLast() { return this[this.length - 1]; }");
    blank.contentWindow.data = fixture.data;
    // (task d85058a3) a <base> that came and went, which leaves the document without the page's base URL
    const base = blank.contentDocument.head.appendChild(blank.contentDocument.createElement("base"));
    base.href = "/gone/";
    fixture.blankBases = [blank.contentDocument.baseURI];
    base.remove();
    fixture.blankBases.push(blank.contentDocument.baseURI);
    win.document.getElementById("p").addEventListener("click", () => log.push("top listener"));
    // a channel whose second port goes to the frame (a window message, delivered by the next task),
    // and one whose first port is not started, so its messages wait
    fixture.channel = new MessageChannel();
    fixture.channel.port1.onmessage = e => log.push("p1:" + e.data);
    win.postMessage("take", "*", [fixture.channel.port2]);
    fixture.waiting = new MessageChannel();
    // (task 355af) a frame removed: its window, closed, which the page still holds, with a function of
    // its realm
    const gone = document.createElement("iframe");
    document.body.append(gone);
    fixture.gone = gone.contentWindow;
    fixture.goneFn = gone.contentWindow.eval("(function seven() { return 7; })");
    gone.remove();
    // (task b66ab270) controls of the page and of the frame, each changed by the other window's members
    fixture.controls = [[window, win], [win, window]].map(([home, away]) => {
      const box = home.document.body.appendChild(home.document.createElement("form"));
      box.innerHTML = "<input value=x><textarea>x</textarea><output>x</output><input type=range value=30>";
      const [input, area, output, range] = box.children;
      const set = (el, name, value) => Object.getOwnPropertyDescriptor(away[name].prototype, "value").set.call(el, value);
      set(input, "HTMLInputElement", "typed");
      set(area, "HTMLTextAreaElement", "typed");
      set(output, "HTMLOutputElement", "typed");
      range.min = "40";
      range.min = "0";
      away.HTMLInputElement.prototype.setSelectionRange.call(input, 1, 3);
      return box;
    });
    // window messages (task 355af): the page's to itself, the frame's to the page
    addEventListener("message", e => {
      if (typeof e.data === "string" && e.data.startsWith("win")) log.push(e.data + ":" + (e.source === (e.data === "win-up" ? win : window)));
    });
  };
  // (once the frame has its port) a message to the started port, whose delivery task is queued at the
  // save, and two to the port not started
  // (task 355af) first, window messages not delivered at the save: the page's to the frame and to
  // itself, the frame's to the page; each delivered once after a restore, in order, before the port's
  fixture.post = () => {
    inner.contentWindow.postMessage({ greet: "top", list: [1, "two"] }, "*");
    postMessage("win-self", "/");
    inner.contentWindow.eval("parent.postMessage('win-up', '*')");
    inner.contentWindow.port.postMessage("hello");
    fixture.waiting.port2.postMessage("w1");
    fixture.waiting.port2.postMessage({ n: 2 });
    // (task 1f649) a FileList in a waiting message
    const transfer = new DataTransfer();
    transfer.items.add(new File(["one"], "one.txt", { type: "text/plain", lastModified: 5 }));
    fixture.waiting.port2.postMessage(transfer.files);
    // (task e991ef19) messages to two started ports, the second port's first, then a timer that is
    // due before the save (frames_fixture moves the clock): the messages were posted before it was due
    fixture.order = [];
    fixture.ordered = ["a", "b"].map(name => {
      const channel = new MessageChannel();
      channel.port1.onmessage = e => fixture.order.push(name + ":" + e.data);
      return channel;
    });
    setTimeout(() => fixture.order.push("timer"), 200);
    fixture.ordered[1].port2.postMessage("first");
    fixture.ordered[0].port2.postMessage("second");
  };
  return fixture;
})();
