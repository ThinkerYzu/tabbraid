// The modules fixture (task 1db3e), on a bridge page whose driver serves modules/: module scripts
// inserted as elements, an external one (a.js and its graph, with credentials) and an inline one importing b.js.
// Then two classic scripts whose functions import(), an external one with credentials and an inline one.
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
  const twin = document.createElement("script");
  twin.textContent = "globalThis.inlineTwin = () => import(\"./modules/b.js\");";
  document.head.append(twin);
  const classic = document.createElement("script");
  classic.src = "modules/classic.js";
  classic.crossOrigin = "use-credentials";
  document.head.append(classic);
})();
