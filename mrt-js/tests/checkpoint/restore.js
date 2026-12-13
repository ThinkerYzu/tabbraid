((image, makeClosure) => {
  const { root, records } = image;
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
  record(root, "object");
  for (const entry of records) {
    if (!entry) throw new Error("invalid checkpoint record");
    switch (entry.kind) {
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

  const binders = [];
  const cells = records.map((entry, id) => {
    if (entry.kind === "object") return {};
    if (entry.kind === "buffer") return Uint8Array.from(entry.bytes).buffer;
    const closure = makeClosure();
    binders[id] = closure.bind;
    return closure.update;
  });
  records.forEach((entry, id) => {
    if (entry.kind === "closure") {
      binders[id](entry.count, cells[entry.payload]);
    } else if (entry.kind === "object") {
      for (const [name, reference] of entry.edges) {
        Object.defineProperty(cells[id], name, {
          value: cells[reference], writable: true, enumerable: true, configurable: true,
        });
      }
    }
  });
  globalThis.checkpointRoot = cells[root];
})
