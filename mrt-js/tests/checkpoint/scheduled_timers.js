// After the last check of the scheduled fixture ran the page's timers: they ran once each, in their
// order on the clock, and the cleared one did not.
{
  const s = scheduled;
  const ran = s.log.slice(s.timersFrom).join(",");
  if (ran !== "frame:number,interval,interval,t2:a,t2b,timeout:TimeoutError,string,t1") {
    throw Error("scheduled fixture: timers ran " + ran);
  }
}
