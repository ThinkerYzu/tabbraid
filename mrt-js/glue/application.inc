R"JS((function(send, settled) {
"use strict";
delete globalThis._emit;
delete globalThis._settled;
const {parse,stringify} = JSON, P = Promise, evaluate = eval;
const {isFinite,isInteger,isSafeInteger} = Number;
const {getPrototypeOf: proto, prototype: plain, getOwnPropertyDescriptor: descriptor} = Object;
const {ownKeys} = Reflect, array = Array.isArray;
const asyncProto = proto(async()=>{});
const callbacks = {__proto__:null};
let entry, limits, count=0, pending=0, closed=false, failure, summary;
// Serialize only data properties. Never invoke a script's toJSON or inherited setters.
function encode(v, depth=0, path={__proto__:null}) {
  if (typeof v === "function" || typeof v === "bigint" || typeof v === "symbol") throw 0;
  if (typeof v === "number" && (!isFinite(v) || (isInteger(v) && !isSafeInteger(v)))) throw 0;
  if (v === null || typeof v !== "object") {
    const s = stringify(v);
    if (s === undefined) throw 0;
    return s;
  }
  for(let i=0;i<depth;i++) if(path[i]===v) throw 0;
  path[depth]=v;
  if (depth >= limits.maxDepth) throw failure="limit_exceeded";
  const list = array(v), keys = ownKeys(v);
  if (!list && proto(v)!==plain && proto(v)!==null) throw 0;
  let s = list ? "[" : "{";
  if (list && keys.length !== v.length+1) throw 0;
  for(let i=0;i<keys.length;i++){
    const k = keys[i];
    if (list && k==="length") continue;
    if(typeof k!=="string" || (list && k!==""+i)) throw 0;
    const d = descriptor(v,k);
    if(!d || !d.enumerable || !descriptor(d,"value")) throw 0;
    s += (i?",":"") + (list?"":stringify(k)+":") + encode(d.value,depth+1,path);
    if(s.length>limits.frameBytes) throw failure="limit_exceeded";
  }
  return s+(list?"]":"}");
}
function call(method,params){
  return new P((resolve,reject)=>{
    const id=++count;
    if(closed || (entry && settled(entry))) throw "denied";
    if(id>limits.maxCalls || pending>=limits.maxPending) throw failure="limit_exceeded";
    if(typeof method!=="string" || !method) throw "denied";
    const payload=encode(params);
    if(pending>=limits.maxPending) throw failure="limit_exceeded";
    callbacks[id]={resolve,reject};
    pending++;
    send('{"id":'+id+',"method":'+stringify(method)+',"params":'+payload+'}');
  });
}
return function(line){
  if(line===undefined){
    if(entry && settled(entry)) closed=true;
    if(closed && !pending) return failure ? '{"failure":'+stringify(failure)+'}' : summary;
    return;
  }
  const msg=parse(line);
  if(!limits){
    limits=msg.limits;
    const factory=evaluate("("+msg.sdk+"\n)");
    const run=evaluate("("+msg.source+"\n)");
    if(typeof factory!=="function" || proto(factory)===asyncProto || typeof run!=="function" || proto(run)!==asyncProto) throw 0;
    try {
      const services=factory({call});
      if (services instanceof P) throw 0;
      entry=run(msg.args,services);
    } catch {
      closed=true;
      failure ||= pending ? "pending_calls" : "script_error";
      return;
    }
    (async()=>{
      try {
        const result=await entry;
        closed=true;
        if(pending) failure="pending_calls";
        summary='{"result":'+encode(result)+'}';
      } catch (e) {
        closed=true;
        failure ||= pending ? "pending_calls" : e==="denied" ? "denied" : "script_error";
      }
    })();
  } else {
    const cb=callbacks[msg.id];
    delete callbacks[msg.id];
    pending--;
    if(descriptor(msg,"error")) cb.reject(msg.error);
    else cb.resolve(msg.result);
  }
};
})(_emit,_settled))JS"
