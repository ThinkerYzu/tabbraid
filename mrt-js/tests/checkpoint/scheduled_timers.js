// After the last check of the scheduled fixture: its mutations were delivered once each, in the
// order the observers were made; and the page's timers ran once each, in their order on the clock,
// and the cleared one did not.
{
  const s = scheduled;
  const observed = s.log.slice(s.mutationsFrom).filter(entry => /^[AB]:/.test(entry)).join(",");
  if (observed !== "A:attributes:title:t1,B:childList:0:null,B:characterData:0:box text,B:childList:1:null") {
    throw Error("scheduled fixture: mutations delivered " + observed);
  }
  if (s.bridged) {
    if (s.texts.join("|") !== "hello blob|hello blob!|blob|") throw Error("scheduled fixture: blob bytes " + s.texts.join("|"));
    const loads = s.loads.join("|");
    if (loads !== "200:text/plain:hello blob!|200:text/x-only:only in the table|0:null:|0:null:") {
      throw Error("scheduled fixture: blob URL loads " + loads);
    }
    const files = s.files.join("|");
    if (files !== "File:a.txt:1234567:text/plain:11|Blob:undefined:undefined:text/x-only:17") throw Error("scheduled fixture: blob URL files " + files);
  }
  // (task 30f05) the module script inserted at the save ran once, after the restore
  const modules = s.log.filter(entry => /^module:/.test(entry)).join(",");
  if (modules !== "module:ran") throw Error("scheduled fixture: module script runs " + modules);
  const ran = s.log.slice(s.timersFrom).filter(entry => !/^([AB]|changed|connected|module):/.test(entry)).join(",");
  if (ran !== "frame:number,interval,interval,t2:a,t2b,timeout:TimeoutError,string,t1") {
    throw Error("scheduled fixture: timers ran " + ran);
  }
}
