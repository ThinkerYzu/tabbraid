// After the last check of the scheduled fixture: its mutations were delivered once each, in the
// order the observers were made; and the page's timers ran once each, in their order on the clock,
// and the cleared one did not.
{
  const s = scheduled;
  const observed = s.log.slice(s.mutationsFrom).filter(entry => /^[AB]:/.test(entry)).join(",");
  if (observed !== "A:attributes:title:t1,B:childList:0:null,B:characterData:0:box text,B:childList:1:null") {
    throw Error("scheduled fixture: mutations delivered " + observed);
  }
  const ran = s.log.slice(s.timersFrom).filter(entry => !/^([AB]|changed|connected):/.test(entry)).join(",");
  if (ran !== "frame:number,interval,interval,t2:a,t2b,timeout:TimeoutError,string,t1") {
    throw Error("scheduled fixture: timers ran " + ran);
  }
}
