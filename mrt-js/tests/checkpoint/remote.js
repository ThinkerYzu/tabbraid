// The remote frames fixture (task 64af4): a bridge page at http://localhost:8000 with a frame of
// another site, whose document runs in another runtime. The test's driver answers its frameOpen with
// id 7; the test hands the frame's load and its messages over as the driver does (__mrt.takeStep).
//
// The page holds the frame's WindowProxy (contentWindow, and by name), and logs each message with
// whether its source is that WindowProxy. `remote.ask(n)` posts n to the frame.
globalThis.remote = (() => {
  const log = [];
  const frame = document.createElement("iframe");
  frame.id = "far";
  frame.name = "far";
  frame.src = "http://other.test/far.html";
  frame.addEventListener("load", () => log.push("load"));
  document.body.append(frame);
  addEventListener("message", e => log.push("from far " + JSON.stringify(e.data) + " " + e.origin + " " + (e.source === fixture.held)));
  const fixture = { log };
  fixture.arm = () => {
    fixture.held = frame.contentWindow;
    fixture.byName = window.far;
    fixture.location = fixture.held.location;
    // a channel whose second port goes to the frame: its messages come back over the first
    fixture.channel = new MessageChannel();
    fixture.channel.port1.onmessage = e => log.push("port " + JSON.stringify(e.data));
    fixture.held.postMessage("take", "http://other.test", [fixture.channel.port2]);
  };
  // (the id of the port kept here, which the frame's messages over the channel name)
  fixture.portId = () => __mrt.portState(fixture.channel.port1)[0];
  fixture.ask = n => fixture.held.postMessage({ n }, "http://other.test");
  // what a check expects of the frame's WindowProxy: identity, origin checks, named access
  fixture.check = () => {
    const fail = what => { throw new Error("remote: " + what); };
    if (frame.contentWindow !== fixture.held || window.far !== fixture.held || fixture.byName !== fixture.held || frames[0] !== fixture.held) fail("identity");
    if (fixture.held.closed || fixture.held.window !== fixture.held || fixture.held.parent !== window) fail("WindowProxy members");
    if (fixture.held.location !== fixture.location || !("replace" in fixture.location)) fail("location");
    let threw = null;
    try { fixture.held.document; } catch (e) { threw = e.name; }
    if (threw !== "SecurityError") fail("document: " + threw);
    if (frame.contentDocument !== null) fail("contentDocument");
  };
  return fixture;
})();
