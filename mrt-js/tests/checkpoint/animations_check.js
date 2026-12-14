// The animations fixture's check (task 7858b), on the source page and on each restored one, before the
// page's tasks run: each animation keeps its play state, its timing on the page's clock (the running
// one its start time, so it plays on from the saved time), its effect, finished promise, handlers and
// expandos; the animations in effect keep their order, the dropped one among them; the paused one
// still gives its color. The queued finish and cancel events have not fired. The checks do not
// change the animations, so every check sees the same.
{
  const fx = animationsFixture;
  const fail = what => { throw Error("animations fixture: " + what); };
  const el = id => document.getElementById(id);
  if (!(fx.idle instanceof Animation) || !(fx.effect instanceof KeyframeEffect) || !(fx.idle instanceof EventTarget)) fail("classes");
  if (fx.idle.playState !== "idle" || fx.idle.currentTime !== null || fx.idle.startTime !== null || fx.idle.id !== "idle") fail("idle state");
  if (fx.idle.effect !== fx.effect || fx.effect.target !== el("a") || fx.idle.note !== "idle expando" || fx.effect.note !== "effect expando") fail("idle effect");
  const timing = fx.effect.getTiming();
  if (timing.duration !== 1000 || timing.fill !== "both" || timing.easing !== "ease-in" || fx.effect.getComputedTiming().endTime !== 1000) fail("effect timing");
  if (fx.effect.getKeyframes().map(k => k.opacity).join() !== "0,1") fail("effect keyframes");
  if (fx.running.playState !== "running" || fx.running.startTime !== fx.runningStart || fx.running.finished !== fx.runningFinished) fail("running state");
  const at = fx.running.currentTime;
  if (!(at >= 0 && at < 10000) || typeof fx.running.onfinish !== "function" || fx.running.effect.target !== el("b")) fail("running " + at);
  if (fx.paused.playState !== "paused" || fx.paused.currentTime !== 500 || fx.paused.startTime !== null) fail("paused state");
  if (getComputedStyle(el("c")).color !== "rgb(50, 25, 0)") fail("paused color " + getComputedStyle(el("c")).color);
  if (fx.finished.playState !== "finished" || fx.finished.currentTime !== 100) fail("finished state");
  if (fx.cancelled.playState !== "idle" || fx.cancelled.currentTime !== null || fx.cancelled.finished !== fx.secondFinished) fail("cancelled state");
  if (typeof fx.cancelled.oncancel !== "function") fail("cancelled handler");
  const ids = document.getAnimations().map(a => a.id).join();
  if (ids !== "running,paused,finished,dropped") fail("in effect " + ids);
  const dropped = document.getAnimations()[3];
  if (dropped.playState !== "running" || dropped.effect.target !== el("a") || el("a").getAnimations()[0] !== dropped) fail("dropped");
  if (fx.log.join() !== "finished:finished,cancelled:rejected:AbortError") fail("log " + fx.log.join());
}
