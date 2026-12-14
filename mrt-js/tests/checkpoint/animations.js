// The animations fixture's page script (task 7858b): ordinary page code on a bridge page with
// Element.animate() and Web Animations objects, saved with their state and the tasks the runtime
// keeps for them:
// - idle: an Animation over a KeyframeEffect (fill both, an expando on each), never played; the effect
//   is also reached from the page on its own
// - running: #b's opacity 0 -> 1 over 10 s (fill forwards), with an onfinish handler and a reaction to
//   its finished promise; its finish task is due at the save
// - paused: #c's color, paused and moved to 500 ms of 2000; a listener for finish it never gets
// - finished: #d's opacity, finish()ed (fill forwards): its finished promise resolved, its finish
//   event's task queued at the save
// - cancelled: #e's, cancel()ed: its first finished promise rejected (the page caught it), a new one
//   pending (the page holds it), its cancel event's task queued at the save
// - dropped: #a's transform over 4 s, which only the runtime holds (in effect, found by
//   document.getAnimations())
document.body.insertAdjacentHTML("beforeend", "<div id=a></div><div id=b></div><div id=c></div><div id=d></div><div id=e></div>");
var animationsFixture = (() => {
  const log = [];
  const fx = { log };
  const el = id => document.getElementById(id);
  // (a cancelled animation's finished promise is marked handled when it is rejected: no event)
  addEventListener("unhandledrejection", e => log.push("unhandledrejection"));
  fx.effect = new KeyframeEffect(el("a"), [{ opacity: 0 }, { opacity: 1 }], { duration: 1000, fill: "both", easing: "ease-in" });
  fx.effect.note = "effect expando";
  fx.idle = new Animation(fx.effect);
  fx.idle.id = "idle";
  fx.idle.note = "idle expando";

  fx.running = el("b").animate([{ opacity: 0 }, { opacity: 1 }], { duration: 10000, fill: "forwards", id: "running" });
  fx.running.onfinish = e => log.push("running:onfinish:" + e.currentTime);
  // (one reaction's promise kept, and since task 602f2 a `then` whose result the script drops, for
  // which the engine makes no promise on a bridge page)
  fx.runningThen = fx.running.finished.then(a => log.push("running:finished:" + (a === fx.running)));
  fx.running.finished.then(a => log.push("running:dropped:" + (a === fx.running)));
  fx.runningFinished = fx.running.finished;
  fx.runningStart = fx.running.startTime;

  fx.paused = el("c").animate({ color: ["rgb(0, 0, 0)", "rgb(200, 100, 0)"] }, { duration: 2000, id: "paused" });
  fx.paused.pause();
  fx.paused.currentTime = 500;
  fx.paused.addEventListener("finish", () => log.push("paused:finish"));

  fx.finished = el("d").animate([{ opacity: 1 }, { opacity: 0.5 }], { duration: 100, fill: "forwards", id: "finished" });
  fx.finished.addEventListener("finish", e => log.push("finished:finish:" + e.currentTime + ":" + (e.timelineTime !== null)));
  fx.finishedThen = fx.finished.finished.then(() => log.push("finished:finished"));
  fx.finished.finish();

  fx.cancelled = el("e").animate([{ opacity: 0 }, { opacity: 1 }], { duration: 1000, id: "cancelled" });
  fx.cancelled.oncancel = e => log.push("cancelled:oncancel:" + e.type);
  // (since task 602f2 the rejected promise is kept: a settled promise holding a native object, its
  // DOMException, made after the native objects)
  fx.cancelledCatch = fx.cancelled.finished.catch(e => log.push("cancelled:rejected:" + e.name));
  fx.firstFinished = fx.cancelled.finished;
  fx.cancelled.cancel();
  fx.secondFinished = fx.cancelled.finished;

  el("a").animate([{ transform: "translateX(0px)" }, { transform: "translateX(100px)" }], { duration: 4000, id: "dropped" });
  fx.start = performance.now();
  return fx;
})();
