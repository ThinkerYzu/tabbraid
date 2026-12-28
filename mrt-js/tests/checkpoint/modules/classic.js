// The modules fixture's classic script (task 5d91cf8c), with crossorigin=use-credentials: functions of it at
// different places of the program a restore makes them in, whose import() calls resolve against its URL.
const Importer = class { load() { return import("./d.js"); } };
globalThis.classicImports = [
  () => import("./d.js"),
  (() => { let calls = 0; return function nested() { calls++; return (() => import("./d.js"))(); }; })(),
  () => eval("import('./d.js')"),
  () => new Function("return eval('import(\"./d.js\")')")(),
  () => new Importer().load(),
];
// (its text is that of the inline script's function: each must keep the URL of its own script)
globalThis.classicTwin = () => import("./modules/b.js");
