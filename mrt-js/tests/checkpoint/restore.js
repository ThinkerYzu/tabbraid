((image, makeClosure) => {
  const { root, records, listener } = image;
  if (!Array.isArray(records) || records.length === 0 || records.length > 64) {
    throw new Error("invalid checkpoint record count");
  }
  function record(id, kind) {
    if (!Number.isInteger(id) || id < 0 || id >= records.length ||
        !records[id] || (kind && records[id].kind !== kind)) {
      throw new Error("invalid checkpoint reference");
    }
    return records[id];
  }
  const rootRecord = record(root, "object");
  if (listener !== null) {
    const target = record(listener.target, "node");
    record(listener.callback, "closure");
    if (listener.incumbent !== "page-window" || listener.type !== "click" ||
        target.node !== listener.node) {
      throw new Error("invalid checkpoint listener");
    }
  }
  for (const [id, entry] of records.entries()) {
    if (!entry) throw new Error("invalid checkpoint record");
    switch (entry.kind) {
    case "node":
      if (!listener || listener.target !== id) throw new Error("invalid checkpoint node");
      // The node has ordinary JS expando edges in addition to its native node ID.
    case "object": {
      if (!Array.isArray(entry.edges) || entry.edges.length > 64) {
        throw new Error("invalid checkpoint edges");
      }
      const names = new Set();
      for (const edge of entry.edges) {
        if (!Array.isArray(edge) || edge.length !== 2 ||
            typeof edge[0] !== "string" || names.has(edge[0])) {
          throw new Error("invalid checkpoint property");
        }
        names.add(edge[0]);
        record(edge[1]);
      }
      break;
    }
    case "buffer":
      if (!Array.isArray(entry.bytes) || entry.bytes.length !== 4096 ||
          !entry.bytes.every(byte => Number.isInteger(byte) && byte >= 0 && byte <= 255)) {
        throw new Error("invalid checkpoint buffer");
      }
      break;
    case "closure":
      if (entry.code !== "increment-v1" || !Number.isSafeInteger(entry.count)) {
        throw new Error("invalid checkpoint closure");
      }
      record(entry.payload, "buffer");
      break;
    default:
      throw new Error("invalid checkpoint record kind");
    }
  }
  if (listener && (!rootRecord.edges.some(([name, id]) => name === "node" && id === listener.target) ||
                   !rootRecord.edges.some(([name, id]) => name === "update" && id === listener.callback))) {
    throw new Error("listener references differ from fixture roots");
  }

  const binders = [];
  const cells = records.map((entry, id) => {
    if (entry.kind === "object") return {};
    if (entry.kind === "node") {
      // The arena has already been restored. Normal DOM lookup uses its existing wrapper cache.
      const node = document.getElementById("checkpoint-target");
      if (!node) throw new Error("checkpoint node is absent");
      return node;
    }
    if (entry.kind === "buffer") return Uint8Array.from(entry.bytes).buffer;
    const closure = makeClosure();
    binders[id] = closure.bind;
    return closure.update;
  });
  records.forEach((entry, id) => {
    if (entry.kind === "closure") {
      binders[id](entry.count, cells[entry.payload]);
    } else if (entry.edges) {
      for (const [name, reference] of entry.edges) {
        Object.defineProperty(cells[id], name, {
          value: cells[reference], writable: true, enumerable: true, configurable: true,
        });
      }
    }
  });
  globalThis.checkpointStaging = cells[root];
})
