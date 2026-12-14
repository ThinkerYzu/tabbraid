// The modules fixture's main module (task 1db3e): a cycle with b.js, a namespace import, a JSON
// module, c.js's default export of an expression and an export named by a string, and a dynamic
// import of d.js; import.meta held and given an expando.
import { counter, bump, Shape } from "./b.js";
import * as b from "./b.js";
import data from "./data.json" with { type: "json" };
import cfg, { later, "count alias" as countAlias } from "./c.js";
export let hits = 0;
export const tag = "A";
const secret = { n: 1 };
let mutable = 10;
export function hit() { hits++; mutable++; return [hits, counter, mutable, secret.n]; }
export default function named() { return "default-a"; }
globalThis.modA = {
  hit, bump, b, data, cfg, Shape, named,
  meta: import.meta,
  metaFn: () => import.meta,
  resolve: specifier => import.meta.resolve(specifier),
  read: () => [counter, hits, mutable, later(), countAlias],
  assignTag: () => { tag = "x"; },
  importAgain: () => Promise.all([import("./d.js"), import("./b.js"), import("./c.js")]),
};
import.meta.expando = 7;
import("./d.js").then(ns => { globalThis.modA.dyn = ns; });
