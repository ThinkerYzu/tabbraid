((makeClosure, nativeListener) => {
  const debuggerInstance = new Debugger();
  const global = debuggerInstance.addDebuggee(target);
  const root = global.getOwnPropertyDescriptor("checkpointRoot").value;
  const code = Function.prototype.toString.call(makeClosure().update);
  const ids = new Map();
  const records = [];
  const objectProto = global.getOwnPropertyDescriptor("Object").value
    .getOwnPropertyDescriptor("prototype").value;
  const node = nativeListener ? root.getOwnPropertyDescriptor("node").value : null;

  function properties(value) {
    return value.getOwnPropertyNames().map(name => {
      const desc = value.getOwnPropertyDescriptor(name);
      if (!desc.writable || !desc.enumerable || !desc.configurable) {
        throw new Error("unsupported property descriptor");
      }
      return [name, reference(desc.value)];
    });
  }

  function reference(value) {
    if (!(value instanceof Debugger.Object)) throw new Error("expected object reference");
    if (ids.has(value)) return ids.get(value);
    if (records.length >= 64) throw new Error("too many records");
    const id = records.length;
    ids.set(value, id);
    records.push(null);

    switch (value.class) {
    case "Object":
      if (value.proto !== objectProto || value.getOwnPropertySymbols().length || !value.isExtensible()) {
        throw new Error("unsupported object");
      }
      records[id] = { kind: "object", edges: properties(value) };
      break;
    case "Node":
      // The native capture checked the real listener holder. Its symbol is the sole own symbol.
      if (value !== node || !value.isExtensible() || value.getOwnPropertySymbols().length !== 1) {
        throw new Error("unsupported node reflector");
      }
      records[id] = { kind: "node", node: nativeListener.node, edges: properties(value) };
      break;
    case "ArrayBuffer": {
      if (value.getOwnPropertyNames().length || value.getOwnPropertySymbols().length) {
        throw new Error("unsupported buffer properties");
      }
      const view = new Uint8Array(value.unsafeDereference());
      if (view.byteLength !== 4096) throw new Error("unsupported buffer size");
      records[id] = { kind: "buffer", bytes: Array.from(view) };
      break;
    }
    case "Function": {
      if (Function.prototype.toString.call(value.unsafeDereference()) !== code) {
        throw new Error("unsupported function code");
      }
      const env = value.environment;
      if (env.names().sort().join(",") !== "count,payload") throw new Error("unsupported closure environment");
      const count = env.getVariable("count");
      if (!Number.isSafeInteger(count)) throw new Error("unsupported count");
      records[id] = {
        kind: "closure", code: "increment-v1", count, payload: reference(env.getVariable("payload")),
      };
      break;
    }
    default:
      throw new Error("unsupported object class: " + value.class);
    }
    return id;
  }

  const rootId = reference(root);
  const listener = nativeListener ? {
    ...nativeListener,
    target: reference(node),
    callback: reference(root.getOwnPropertyDescriptor("update").value),
    incumbent: "page-window",
    type: "click",
  } : null;
  debuggerInstance.removeAllDebuggees();
  return JSON.stringify({ root: rootId, records, listener });
})
