# Source layout

The repository contains several Rust crates and a Python driver, rather than one Cargo workspace. The browser-facing adapter is JavaScript served by that driver. Paths below are relative to the repository root.

## Runtime crates

| Path | Responsibility | Useful entry points |
|---|---|---|
| `mrt-dom/` | Arena DOM and parser callbacks. Nodes are stored in flat arrays and referenced by ids. | `src/`, `build.rs`, `domcount` binary. |
| `mrt-style/` | Stylo traits over DOM nodes, stylesheet parsing, style computation and Firefox user-agent styles. | `src/`, `assets/firefox-ua/`, `vendor-ua.sh`, `stylecount` binary. |
| `mrt-layout/` | Frame tree, geometry, layout and display-list data translated from Firefox. | `src/layout/`, `src/driver.rs`, `layoutcount` and `layoutprof` binaries. |
| `mrt-text/` | Font selection and text shaping, including vendored HarfBuzz. | `src/gfx/thebes/`, `shim/`, `vendor/harfbuzz/`. |
| `mrt-js/` | SpiderMonkey embedding, DOM bindings, script loading, events, timers and runtime mirroring. | `src/bin/realsite.rs`, `src/host.rs`, `glue/`. |
| `mrt-js/pieces/` | `bridge.js` and `prelude.js` with their parts in place, and the build step that finds the parameters of their pieces. | `build.rs`, `scope.cpp`, `src/glue.rs`. |
| `mrt-api/` | Native network, storage, crypto, recorded environment, permissions, image and graphics services. | `src/main.rs`, `fetch.rs`, `fetch_jobs.rs`, `idb*.rs`, `webgl.rs`. |

`mrt-js/glue/mrt_js.cpp` and its header form the C++ boundary to SpiderMonkey; `glue/Makefile` compiles the C++ of `glue/`. `glue/xpath/` is Firefox's XPath and XSLT engines (`dom/xslt`), vendored with a small shim of the XPCOM types they use; see its [provenance](../mrt-js/glue/xpath/PROVENANCE.md). `prelude.js` supplies JavaScript-side interfaces and event machinery. `bridge.js` builds snapshots and updates, dispatches input, and transports calls through the driver. JavaScript DOM reflectors keep node ids; their wrapper cache is weak unless script attaches state that requires retention.

Read the [layout translation conventions](../mrt-layout/CONVENTIONS.md) before editing translated layout code. `mrt-layout/GECKO_REV` records its source revision; `tools/gecko-drift.py` identifies translated functions whose Firefox source changed. [Stylo's local changes](../vendor/stylo/README-mrt.md) explain the vendored style engine adjustments.

## Driver and viewer

| Path | Responsibility |
|---|---|
| `bench/mini_realsites.py` | Top-level driver: document loading, process/API routing, default or comparison environments, navigation and reports. |
| `bench/http_viewer.py` | Viewer sessions, snapshot/update queues, input and lifecycle transport; the routes, access policy, `/media` streams and WebSocket calls shared by both frontends, and the standard-library frontend. |
| `bench/viewer_asgi.py` | The ASGI frontend (optional packages): the same routes, plus a host for `/mcp`. |
| `bench/runtime_control.py`, `bench/runtime_control.js` | Runtime control: the runtime slot, identities, ordered operations, deadlines and outcomes; the helper injected into each runtime document for evaluation and basic actions. |
| `bench/mcp_service.py` | The MCP endpoint: tool schemas and results over runtime control, access checks, logging. |
| `bench/http-viewer/index.html` | Viewer toolbar and sandbox frame. |
| `bench/http-viewer/viewer.js` | DOM/CSS mirroring, editable input, readiness, reconnect, navigation controls and browser backend coordination. |
| `bench/http-viewer/media.js` | Browser media elements, MediaSource commands and replay. |
| `bench/http-viewer/webgl.js` | Viewer-side graphics command replay. |

The viewer runs inside an ordinary browser. The Python process is the service; `realsite` is the page execution process; `mrt-api` implements supported external services. See [architecture](architecture.md) for the data flow and ownership of state.

## Tests and tools

| Path | Responsibility |
|---|---|
| `tools/run_tests.py` | Runs the Python tests in parallel, then the timing checks a few at a time, then the failed tests alone. |
| `bench/recorded_tests.py`, `bench/test_recorded_tests.py` | Recorded-data opt-in policy and synthetic policy regressions. |
| `bench/test_http_viewer.py` | Protocol/runtime tests and optional real-browser viewer tests, on either frontend. |
| `bench/test_runtime_control.py`, `bench/test_mcp_service.py` | Runtime control, and the MCP endpoint with the SDK's clients. |
| `bench/test_no_firefox.py` | Standalone checks with no display, Marionette or browser fallback. |
| `bench/http-viewer/*.html` | Local demo and browser regression pages. |
| `bench/bridge-cases/` | API behavior fixtures compared with Firefox by `bench/compare_bridge.py`. |
| `mrt-js/tests/bindings.rs` | JavaScript binding cases in one process with explicit engine shutdown. |
| `bench/test_api_*.py` | Focused API-process integration checks. |
| `pages/` | Static snapshots and synthetic pages for memory/layout comparisons. |
| `bench/firefox_*.py`, `bench/compare_*.py` | Firefox reference runs and comparison tools. |
| `parser/vendor/`, `parser/shim/` | Firefox's HTML tokenizer/tree builder and its standalone C++ adapter. |
| `docs/` | Source-local build, operation, design, testing and measurement guides. |

Selected `bench/` source scripts and synthetic fixtures are published; generated captures, recordings and profiles are excluded. The user-facing viewer launcher is `tools/view.py`; `tools/test_view.py` checks native profile persistence, isolation, locking and termination. It wraps the driver while keeping generated state outside the repository. The default source/bootstrap command is `tools/build.py`; `tools/engine/source.json` pins Mozilla source and the cache-local build helper, and `tools/engine/test_build.py` checks source lifecycle behavior. The default Git-ignored `firefox-source/` at repository root is a checkout or symlink, fetched when absent. Engine objects/tools live in the separate cache. The optional engine SDK is managed under `tools/sdk/`.

Generated runtime output is kept under each crate's `target/`; parser objects go under Cargo build output directories. Optional environment recordings go under `bench/realsites-env/`. The driver writes captured documents, request logs and API logs below `bench/<MINI_DIR>/`, and reports to `bench/<MINI_OUT>`. Generated state is not the source of a test fixture.

## Common changes

- For toolbar or rendering behavior, begin in `viewer.js` and the corresponding browser fixture/test.
- For snapshot ordering or session replacement, begin in `http_viewer.py` and the protocol tests.
- For DOM interfaces and input dispatch, inspect `prelude.js`, `bridge.js`, `mrt_js.cpp` and `src/host.rs` together.
- For navigation across documents, inspect the driver and runtime history code; changing only the toolbar cannot implement document loading.
- For native API behavior, change the service under `mrt-api/src/` and compare a focused fixture with Firefox.

[Testing](testing.md) describes the commands for each level. [Measurement tools](measurements.md) cover parser maintenance, snapshots and memory experiments.
