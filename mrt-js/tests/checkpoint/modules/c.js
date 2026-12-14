// The modules fixture (task 1db3e): a default export of an expression, an export named by a string.
let count = 5;
export default count * 2;
export function later() { return count; }
export { count as "count alias" };
