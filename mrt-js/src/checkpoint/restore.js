// The checkpoint loader's JS graph allocation (src/checkpoint/mod.rs). The Rust loader has already
// validated every record, reference type and code index, and staged the node reflectors in record
// order as `checkpointNodes`. Pass one makes a cell for each record, pass two resolves edges and
// closure bindings. The graph is left in `checkpointStaging`; the loader publishes it as the root
// only after the native records attach. Runs no page code.
//
// graph: {root, records} with resolved code indexes; types: the registry's record type IDs;
// factories: the registered closure factories, indexed by the records' `code`
((graph, types, factories) => {
  const { root, records } = graph;
  const nodes = globalThis.checkpointNodes;
  delete globalThis.checkpointNodes;
  let nextNode = 0;
  const binders = [];
  const cells = records.map((entry, id) => {
    switch (entry.type) {
    case types.object: return {};
    case types.node: return nodes[nextNode++];
    case types.buffer: return Uint8Array.from(entry.bytes).buffer;
    case types.closure: {
      const made = factories[entry.code]();
      binders[id] = made.bind;
      return made.function;
    }
    default: throw new Error("unvalidated record type");
    }
  });
  records.forEach((entry, id) => {
    if (entry.type === types.closure) {
      binders[id](...entry.bindings.map(([kind, value]) => kind === "integer" ? value : cells[value]));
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
