// Checks of the workers fixture (task 355af) on a page: the Worker objects' identity, interface and
// state the page keeps for them. What the worker answers is checked by the test, after its tasks run.
{
  const fx = workersFixture;
  const fail = what => { throw new Error("workers check: " + what); };
  if (!(fx.worker instanceof Worker) || Object.getPrototypeOf(fx.worker) !== Worker.prototype) fail("Worker interface");
  if (Object.prototype.toString.call(fx.worker) !== "[object Worker]") fail("Worker tag");
  if (!fx.worker.expando || fx.worker.expando.kept !== true) fail("expando");
  if (typeof fx.worker.onmessage !== "function") fail("onmessage");
  if (!(fx.closed instanceof Worker) || !(fx.terminated instanceof Worker)) fail("ended Workers");
  // a terminated Worker's postMessage does nothing; a call on a non-Worker throws
  fx.terminated.postMessage("dropped");
  let threw = false;
  try { Worker.prototype.postMessage.call({}, 1); } catch (e) { threw = e instanceof TypeError; }
  if (!threw) fail("receiver check");
}
