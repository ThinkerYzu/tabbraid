// The modules fixture (task 1db3e): imports from a.js, which imports this one (a cycle).
import { hits, hit } from "./a.js";
export let counter = 0;
export function bump() { counter++; return counter + hits; }
export class Shape { constructor(n) { this.n = n; } area() { return this.n * 2; } }
export const callA = () => hit();
