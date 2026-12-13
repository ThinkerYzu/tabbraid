// The checkpoint writer's JS graph capture (src/checkpoint/mod.rs). Runs in the debugger realm
// through __mrtDebuggerEval, after the native admission checks, with the page paused at a task
// boundary. Walks the graph from the page's checkpoint root and returns JSON: the root's record
// index, the typed records and the native listener record, or {error} naming the first state the
// registry cannot save. Never calls page code: properties are read through Debugger descriptors.
//
// spec: {root, types: {object, buffer, closure, node, listener}, limits, codes: [{id, bindings}]}
// nativeListener: the click listener the native hook found on root.node, or null
// factories: the registered closure factories, in the order of spec.codes
((spec, nativeListener, factories) => {
  const debuggerInstance = new Debugger();
  try {
    return JSON.stringify(capture());
  } catch (error) {
    return JSON.stringify({ error: String(error && error.message || error) });
  } finally {
    debuggerInstance.removeAllDebuggees();
  }

  function capture() {
    const global = debuggerInstance.addDebuggee(target);
    const own = (object, name) => {
      const desc = object.getOwnPropertyDescriptor(name);
      return desc ? desc.value : undefined;
    };
    const root = own(global, spec.root);
    if (!(root instanceof Debugger.Object)) throw new Error("no checkpoint root");
    const objectProto = own(own(global, "Object"), "prototype");
    const types = spec.types;
    const limits = spec.limits;

    // Node IDs of the live reflectors, staged by the native writer hook.
    const nodeIds = new Map();
    const pairs = own(global, "checkpointReflectors");
    if (!(pairs instanceof Debugger.Object)) throw new Error("reflectors not staged");
    const pairCount = own(pairs, "length");
    for (let i = 0; i < pairCount; i++) {
      const pair = own(pairs, String(i));
      nodeIds.set(own(pair, "1"), own(pair, "0"));
    }
    // A registered closure is recognized by the exact source of the function its factory makes.
    const codeSources = factories.map(factory => Function.prototype.toString.call(factory().function));

    const ids = new Map();
    const records = [];

    function properties(value) {
      const names = value.getOwnPropertyNames();
      if (names.length > limits.edges) throw new Error("too many properties");
      return names.map(name => {
        if (name.length > limits.name) throw new Error("property name too long");
        const desc = value.getOwnPropertyDescriptor(name);
        if (!("value" in desc) || !desc.writable || !desc.enumerable || !desc.configurable) {
          throw new Error("unsupported property descriptor: " + name);
        }
        return [name, reference(desc.value)];
      });
    }

    function reference(value) {
      if (!(value instanceof Debugger.Object)) throw new Error("unsupported value: " + typeof value);
      if (ids.has(value)) return ids.get(value);
      if (records.length >= limits.records) throw new Error("too many records");
      const id = records.length;
      ids.set(value, id);
      records.push(null);

      switch (value.class) {
      case "Object":
        if (value.isProxy || value.proto !== objectProto || value.getOwnPropertySymbols().length ||
            !value.isExtensible()) {
          throw new Error("unsupported object");
        }
        records[id] = { type: types.object, edges: properties(value) };
        break;
      case "Node": {
        if (value.isProxy) throw new Error("unsupported legacy node reflector");
        const node = nodeIds.get(value);
        if (node === undefined) throw new Error("node reflector without a node ID");
        // The only own symbol a saved node may have is the listener holder the native record owns.
        const listenerTarget = nativeListener && nativeListener.node === node;
        if (!value.isExtensible() || value.getOwnPropertySymbols().length !== (listenerTarget ? 1 : 0)) {
          throw new Error("unsupported node reflector");
        }
        records[id] = { type: types.node, node, edges: properties(value) };
        break;
      }
      case "ArrayBuffer": {
        if (value.getOwnPropertyNames().length || value.getOwnPropertySymbols().length ||
            value.proto !== own(own(global, "ArrayBuffer"), "prototype")) {
          throw new Error("unsupported buffer properties");
        }
        const view = new Uint8Array(value.unsafeDereference());
        if (view.byteLength > limits.buffer) throw new Error("buffer too large");
        records[id] = { type: types.buffer, bytes: Array.from(view) };
        break;
      }
      case "Function": {
        const source = Function.prototype.toString.call(value.unsafeDereference());
        const code = codeSources.indexOf(source);
        if (code < 0) throw new Error("unregistered function code");
        // Expandos on the function would be lost: only its built-in own properties may exist.
        if (value.getOwnPropertySymbols().length ||
            value.getOwnPropertyNames().some(name => !["length", "name", "prototype"].includes(name))) {
          throw new Error("unsupported function properties");
        }
        const env = value.environment;
        const expected = spec.codes[code].bindings;
        if (!env || env.names().sort().join(",") !== expected.map(([name]) => name).sort().join(",")) {
          throw new Error("unsupported closure environment");
        }
        records[id] = { type: types.closure, code: spec.codes[code].id, bindings: null };
        records[id].bindings = expected.map(([name, kind]) => {
          const bound = env.getVariable(name);
          if (kind === "integer") {
            if (!Number.isSafeInteger(bound)) throw new Error("unsupported binding: " + name);
            return ["integer", bound];
          }
          return ["reference", reference(bound)];
        });
        break;
      }
      default:
        throw new Error("unsupported object class: " + value.class);
      }
      return id;
    }

    const rootId = reference(root);
    if (records[rootId].type !== types.object) throw new Error("checkpoint root is not a plain object");
    let listener = null;
    if (nativeListener) {
      listener = {
        type: types.listener,
        ...nativeListener,
        target: reference(own(root, "node")),
        callback: reference(own(root, "update")),
        incumbent: "page-window",
        eventType: "click",
      };
    }
    return { root: rootId, records, listener };
  }
})
