// The modules fixture (task 1db3e), on a bridge page whose driver serves modules/: module scripts
// inserted as elements, an external one (a.js and its graph, with credentials) and an inline one importing b.js.
(() => {
  const external = document.createElement("script");
  external.type = "module";
  external.src = "modules/a.js";
  external.crossOrigin = "use-credentials";
  document.head.append(external);
  const inline = document.createElement("script");
  inline.type = "module";
  inline.textContent = "import { counter } from './modules/b.js'; let own = 1; globalThis.inlineFn = () => [counter, ++own];";
  document.head.append(inline);
})();
