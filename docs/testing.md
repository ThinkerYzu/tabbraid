# Testing

Default Rust tests and the self-contained Python regressions do not require personal benchmark recordings. Checks that consume recorded Firefox measurements or live-site captures are opt-in: set `MRT_RECORDED_TESTS=1` after recording your own inputs. Without that setting, recorded-data comparison scripts print a skip message and exit successfully before reading data or starting binaries. With it set, missing inputs fail with recording instructions. See [recording measurements](measurements.md#record-your-own-inputs).

The Rust image-metadata case that reads binary files from `bench/bridge-cases/` is ignored by default. Generate its synthetic files with `python3 bench/make_images_formats.py` (requires ImageMagick with AVIF support), then run it explicitly:

```sh
(cd mrt-api && cargo test --release image::tests::sizes_from_headers_as_gecko_metadata_decode -- --ignored)
```

The viewer/API integration commands below are explicit fixture-based checks. Keep their checked-in synthetic HTML, JS, action JSON, image and media assets; they use the built-in desktop environment and generate temporary profiles and result files; override tests supply synthetic comparison recordings. Historical benchmark JSON, screenshots and traffic recordings are not inputs to those suites.

Build both release binaries first, then run them from this repository's root, all in parallel or by name:

```sh
python3 tools/run_tests.py
python3 tools/run_tests.py test_view test_http_viewer.Protocol
```

`tools/run_tests.py` gives each test a process and a temporary folder of its own, runs the checks that measure time afterwards, only a few at once and the most sensitive one at a time, and runs each failed test again alone. It reports tests that failed twice, and apart from them tests that failed and then passed (unreliable, not a pass). If `TASKTREE_FAILED` or `TASKTREE_UNRELIABLE` names a file, it writes the names of the one or the other group there, one per line. `--browser` adds the tests that drive Firefox, `--mcp-python` names the Python for the MCP suite, and `--help` explains the rest. A new test that fails when an answer is slow belongs in its `TIMING` list; the comments there say when it also belongs in `WAITING` or `ALONE`.

On Linux, `tools/test_clang.py` checks that Clang accepts `mrt-js/glue/mrt_js.cpp`: the release wheel, macOS and Android are built with Clang, which refuses some code that GCC accepts. It uses `clang++-18`, else `clang++`, or the compiler that `CLANGXX` names, and needs an engine built from source: `MRT_JS_OBJDIR`, from the environment or `.cargo/config.toml`. Without these it is skipped.

Each file also runs by itself:

```sh
python3 tools/test_view.py
python3 bench/test_recorded_tests.py
python3 bench/test_no_firefox.py
python3 bench/test_http_viewer.py
python3 bench/test_slow_script.py
python3 bench/test_runtime_control.py
```

`bench/test_slow_script.py` (Linux) covers [page scripts that never return](viewer.md#page-scripts-that-never-return): the viewer's Stop for an endless loop in a timer, interval, listener, promise, module, parser script, worker, frame of either site and others, that none of 28 other kinds of script runs after it while the page's link still works, the limit with no viewer, and that no process outlives a stopped or killed driver. It takes about a minute. `VIEWER_BROWSER=1 FIREFOX_BIN=...` with the browser Python adds the **Stop script** button itself, and **Reload** after it.

The runtime control suite checks the broker's order, bounds, deduplication, cancellation, deadlines and identities against a viewer channel the test answers, then the real driver on local fixtures: an empty slot, open/close/reopen on one listener, child-frame and navigation identities, control beside an attached renderer's input, an asynchronous operation that waits for a click, a hibernated page woken by a command and a killed runtime; and page diagnostics: the page's and a child frame's console, error and rejection records in time order, failed requests, cursor paging, the page's and the service's bounds, records lost with a replaced document, and the runtime's own reports (observer, custom element, timer, listener and script exceptions) with the page's console silenced, with a same-origin frame's records carrying its URL. `Evaluate.test_form_owner` submits a form through a field's `form` property and reads the posted body; `Evaluate.test_custom_controls_agree` makes random changes around form-associated custom elements and checks that their callbacks, form owners and styles agree.

The MCP suite needs the packages in `tools/requirements-mcp.txt` and runs with that environment's Python ([MCP service](mcp.md#install-and-launch)). It drives `/mcp` with the pinned SDK's own clients over real HTTP, in the 2026-07-28 mode and the 2025-11-25 handshake mode: tool discovery and schemas, open/close/reopen, structured values and errors, deduplication, basic actions, JSON and event-stream answers, refused protocol versions, bearer/Host/Origin/query/size refusals, a dropped request cancelling only its own operation, a reply lost after completion, legacy cancellation, a runaway script, an attached viewer staying attached, page diagnostics in both modes, and `tools/view.py --mcp`'s profile lock and missing-package message. Set `MCP_LEGACY_PYTHON` to a Python with the 1.x SDK (`mcp==1.30.0`) to check that release's client too. `VIEWER_FRONTEND=asgi` runs the viewer suite, its driver runs included, on the ASGI frontend that hosts `/mcp`:

```sh
~/.local/share/mini-runtime/mcp-venv/bin/python bench/test_mcp_service.py
VIEWER_FRONTEND=asgi ~/.local/share/mini-runtime/mcp-venv/bin/python bench/test_http_viewer.py
```

For the browser cases on that frontend, put the environment's site packages on the browser Python's path (same Python version), for example `VIEWER_FRONTEND=asgi PYTHONPATH=~/.local/share/mini-runtime/mcp-venv/lib/python3.14/site-packages VIEWER_BROWSER=1 ...`.

`bench/test_mcp.py` is the combined acceptance suite. It starts the service the way a user does (`tools/view.py --mcp`, in a temporary profile and cache) and uses only what a client or a person at the viewer sees. Without a browser it runs one end-to-end flow: values, `undefined` and errors told apart; a `MutationObserver` wait ended by a click in another call; type, key and scroll; a cross-origin child frame; node references going stale; paged diagnostics; deadline, cancel and a dropped call; lost replies read back by a new client; navigation with stale documents; an endless loop killing only the runtime while HTTP keeps answering; reopening on the same listener. It also checks the access policy and the legacy clients. With `VIEWER_BROWSER=1` a real Firefox tab and MCP edit the same field; the tab is then closed and a new one opened, and the runtime, document and page state stay the same. `MCP_LIVE=1` adds a live Wikipedia search, which is skipped, not failed, when the network or the site refuses. `test_frame_replacement` sets a cross-origin frame's `src`: the old frame's waiting call ends `document_changed`, its ids are gone and its process ended.

```sh
MCP_LEGACY_PYTHON=/path/to/mcp1/python ~/.local/share/mini-runtime/mcp-venv/bin/python bench/test_mcp.py
VIEWER_BROWSER=1 FIREFOX_BIN=/path/to/firefox PYTHONPATH=~/.local/share/mini-runtime/mcp-venv/lib/python3.14/site-packages \
  xvfb-run -a <browser python> bench/test_mcp.py Viewer
```

`bench/test_mcp.py Stdio` runs the stdio cases without a browser. It checks both protocol versions, page control, the loopback viewer, and cleanup on stdin EOF. The two tab subscription tests drive a delayed `window.open()` through the renderer input path, read the ready child's viewer URL over MCP and verify an update when the child closes. `test_lone_surrogates` opens a page whose text, title, console message, script result and thrown error each hold a lone surrogate, and checks that every reply arrives with U+FFFD in its place and the service keeps answering; `Headless` runs it over HTTP in both protocol modes.

Set `MRT_TEST_WHEEL=/absolute/path/to/viewer.whl` when running `bench/test_mcp.py Stdio` to launch the installed command through `uvx` from a temporary directory. `Stdio.test_frame_policy_flags` opens a page with both `--frame-ad-rules` and `--frame-policy-script` enabled, so it also checks that the wheel includes both policy loaders. [Create a wheel](build.md#build-a-viewer-wheel-for-uvx) · [Release test suite](build.md#release-test-suite)

For a focused source check after building both binaries, run the launcher and the scripted-policy viewer cases from the repository root:

```sh
python3 tools/test_view.py
python3 bench/test_http_viewer.py -k test_frame_ad_policy_script
```

```sh
~/.local/share/mini-runtime/mcp-venv/bin/python bench/test_mcp.py Stdio.test_window_subscription Headless.test_window_subscription
```

The launcher suite covers URL validation, launch from another working directory, inherited benchmark-setting isolation, native profile persistence/isolation, profile locking and clean termination. It uses local HTTP and Python `-S` without a browser or recording.

The standalone suite has 21 checks, covering built-in desktop/isolated environments, consistent network identity, strict explicit recording overrides and page-facing bridge cases such as `requestIdleCallback`'s counting-down deadline (`bridge-cases/idle-deadline.html`). The viewer suite has 88 cases: 50 run without a browser and 38 require `VIEWER_BROWSER=1`. Browser cases load the viewer with its default transport (WebSocket, falling back to long polling); `VIEWER_TRANSPORT=poll` or `ws` runs them on one transport only. Run the browser cases on both `poll` and the default. The local fixtures use the built-in environment and their own HTTP servers. To run all viewer cases, use the pinned ordinary-Python virtual environment from [build setup](build.md#recording-the-browser-environment):

```sh
VIEWER_BROWSER=1 FIREFOX_BIN=/path/to/firefox xvfb-run -a .venv/bin/python \
  bench/test_http_viewer.py
```

Append a test name to select a focused case. For the startup-redirect regression, run without a browser:

```sh
python3 bench/test_http_viewer.py Runtime.test_navigation_startup_redirects
```

This local fixture checks redirect ownership independently of Google's traffic verification. It does not establish that live Google search results or its CAPTCHA work.

| Test | Coverage |
|---|---|
| `Runtime.test_browser` | Input, scroll, tab replacement/reconnect, resize, CSSOM and script isolation. `VIEWER_SHOT=FILE` saves a screenshot. |
| `Runtime.test_browser_editable` | Ordered typing, caret/selection replacement, deletion, Unicode and editable reconnect. |
| `Runtime.test_browser_canceled_keys` | Keys the page cancels after the viewer's Firefox did their default: a search textarea's Enter submits without keeping the newline (caret restored, no keypress), a multiline textarea's Enter, a digits-only field typed quickly (`1a2b3` gives `123`), an editing host that sends on Enter (task 464ad). |
| `Runtime.test_browser_svg_search` | Lazy replacement of a search field, SVG namespace detection, typing and value preservation after reconnect. |
| `Runtime.test_browser_document_input` | Controlled textarea input and consecutive submissions. |
| `Runtime.test_browser_slow_fetch` | Slow binary fetch/XHR, responsive input, cookies, errors, abort/reuse and reconnect. |
| `Runtime.test_browser_slow_image` | Images and a beacon loading as live jobs: the inserting task's change reaches the copy and input is taken while the image responses and the beacon are held; `sendBeacon` returns true at once; load events with the size once they arrive. |
| `Runtime.test_browser_detached_image` | An image the page loads outside its document: the viewer's browser requests it before the page inserts it, once, and the inserted copy is complete. |
| `Runtime.test_fragment_scroll` | No browser required: initial fragments, ID/name lookup, encoded/literal targets, repeat clicks, top/empty/missing targets, cancellation, history restoration and manual mode. |
| `Runtime.test_browser_fragment_scroll` | Reference Firefox comparison, actual viewer link clicks, target scrolling and reconnect preservation. |
| `Runtime.test_navigation_startup_redirects` | No browser required: immediate redirect chains, replace history, session storage, referrers, activation headers, failed successors and process cleanup. |
| `Runtime.test_browser_navigation` | Links, forms, cross-origin navigation, refusal/failure and reconnect. |
| `Runtime.test_browser_navigation_controls` | Back/Forward boundaries, branching, same/full-document traversal, Reload, cancellation and readiness. |
| `Runtime.test_browser_images_journey` | A local Google Images-like journey: temporary-document preview CSS, consecutive `CSSStyleRule.style` edits with the preview open, reconnect, a pointer burst over 161 nested boxes that pauses and resumes input, then All, a real navigation that reattaches on its own; accepted input order, process cleanup and the driver report. |
| `Runtime.test_browser_media` | Native media playback and MSE reconstruction on reconnect. |
| `Runtime.test_browser_media_audible_page_play`, `..._later` | The page pauses its audible video when hidden and plays it when visible (Instagram's reel), across a tab replacement with the new tab in front; the page's `play()` comes at once or 3 s later: it resolves, the copy plays muted with the status note, the page sees no volume change, and a click turns the sound back on. |
| `Runtime.test_browser_media_audible_autoplay_refused` | The page plays an audible video before any viewer (YouTube's watch page on load): the first viewer, which took over nothing, refuses it as Firefox does; the page's `play()` rejects with `NotAllowedError`, the page sees it paused with no pause event, the copy is paused and unmuted without the status note, and a click plays it with sound. |
| `Runtime.test_browser_media_muted_autoplay_before_viewer` | The page mutes its video and plays it before any viewer (Instagram's feed video): the muted value comes with the play, so the first viewer plays the copy muted and the page's `play()` resolves. |
| `Runtime.test_browser_media_audible_resume` | An audible MSE video (Opus tone) playing across a viewer reload and a new tab, on Firefox's default autoplay policy: the new viewer plays its copy muted with the status note, the page sees no pause or mute, and a click turns the sound back on. |
| `Runtime.test_browser_webgl` | Shader drawing and replay on reconnect. |
| `WebSocketTransport` | No browser required: handshake token/Origin checks, the same answers and errors as HTTP, one waiting poll per socket, framing and close codes, a reader that stops reading is not buffered for and is closed, and a lost socket keeps the session. |
| `Protocol.test_browser_websocket_loss_and_fallback` | A dropped socket shows the loss and Connect reattaches on a new one; a refused socket falls back to long polling, or fails with `transport=ws`. |

<a id="transport-comparison"></a>

### Transport comparison

`bench/viewer_transport_compare.py` runs the same idle and active workloads on both transports in Firefox, with a stand-in runtime and no site (`TRIAL_S` seconds, `TRIALS` runs each; it prints a table and writes JSON to its argument):

```sh
FIREFOX_BIN=/path/to/firefox xvfb-run -a .venv/bin/python bench/viewer_transport_compare.py /tmp/compare.json
```

Medians of three 20-second runs, Firefox 160 under Xvfb (2026-10-25, after task 61692). Active is a 200-byte DOM change at 20 Hz plus ten keys a second; latency is a keydown's capture to its echo's DOM change in the viewer, 600 samples each.

| Workload, transport | API calls/s | API bytes/s | Service CPU s | Service switches | Firefox CPU s | Firefox switches | Latency median, p95 ms |
|---|---|---|---|---|---|---|---|
| idle, poll | 3.0 | 2,944 | 0.060 | 832 | 0.66 | 11,143 | |
| idle, WebSocket | 3.0 | 559 | 0.038 | 715 | 0.47 | 8,144 | |
| active, poll | 65.9 | 89,079 | 0.742 | 11,122 | 11.9 | 469,703 | 4, 5 |
| active, WebSocket | 70.4 | 38,237 | 0.384 | 8,612 | 8.23 | 338,725 | 2, 3 |

The socket carries the same calls with about a fifth of the bytes when idle and under half when active (no per-call headers), and about half the service CPU. Firefox's CPU varies widely between sessions: the same code measured 4.6 (poll) and 3.4 s (socket) earlier the same day and 12.0 and 8.9 s in a baseline run of the old `viewer.js` just before the table above, so compare transports within one run only. Before task 61692 the latency was decided by when the browser next sent input (the 30 ms timer, or after a poll answer): medians of 6 ms on polling and 15 on the socket in one run, 12 and 16 in another, p95s 29 to 53. Discrete input is now sent as soon as it is captured. Before `TCP_NODELAY` was set on the socket the median was 51 ms: two threads write small answers back to back, and Nagle's algorithm held the second for the browser's delayed ACK.

`bench/viewer_latency_stages.py` runs the active workload with each stage of a keydown's trip stamped (browser capture and send, service receive, runtime take and publish, poll answer, browser delivery, DOM change), and prints per-stage medians and p95s per transport (`TRIALS`, `TRIAL_S`, `TRANSPORTS`; same command form as above). Every stage after the browser's send takes a median of 1.2 ms or less on both transports.

`bench/http_viewer.py` owns transport; `bench/http-viewer/viewer.js` adapts the browser; `mrt-js/glue/bridge.js` and `mrt-js/src/bin/realsite.rs` own runtime mirroring and input. See [viewer operation](viewer.md) for supported behavior and [architecture](architecture.md) for process responsibilities.

## Direct fetch pilot

The standalone viewer and its MCP launch modes route live fetch and image job start, poll and cancel directly to the API process by default. The launcher loads navigation documents, handles other bridge calls and supervises both processes. Set `MRT_DIRECT_FETCH=0` to route those jobs through Python. Headless-only runs opt in with `MRT_DIRECT_FETCH=1`.

Run both paths against the checked-in frame-load fixture after building both release binaries:

```sh
MRT_DIRECT_FETCH=0 MRT_FETCH_BENCHMARK=1 python3 bench/test_http_viewer.py Runtime.test_direct_fetch_frame_load
env -u MRT_DIRECT_FETCH MRT_FETCH_BENCHMARK=1 python3 bench/test_http_viewer.py Runtime.test_direct_fetch_frame_load
(cd mrt-api && cargo test --release fetch_jobs)
```

The fixture checks concurrent fetches from 16 cross-site frame runtimes, cookie isolation, a CORS failure, decoded image sizes, broken and replaced images, both job types’ cancellation, pending work during a navigation, fetch from the replacement document and socket directory cleanup. It reports the top-level document's fetch call p50 and p95, total time blocked on fetch calls, and task count and wall time at or above 30 ms. Compare alternating runs under the same host load. The native job suite checks that closing a direct connection revokes its handles and removes its queued jobs. Already-running transfers retain their existing fetch deadline.

### Direct document.cookie

A window's `document.cookie` uses the direct channel by default. `MRT_DIRECT_COOKIE=0` or `MRT_DIRECT_FETCH=0` selects the Python route. Run all three and compare the printed lines:

```sh
for route in "MRT_DIRECT_COOKIE=1" "MRT_DIRECT_COOKIE=0" "MRT_DIRECT_FETCH=0"; do
  env $route MRT_COOKIE_COMPARE=1 python3 bench/test_http_viewer.py Runtime.test_direct_cookie
  env $route MRT_FETCH_BENCHMARK=1 python3 bench/test_http_viewer.py Runtime.test_direct_fetch_frame_load
done
MRT_DIRECT_COOKIE=0 python3 bench/test_http_viewer.py
(cd mrt-api && cargo test --release direct_fetch)
```

`test_direct_cookie` loads `bench/http-viewer/direct-cookie.html`. It checks reads and writes, a write followed at once by a fetch, a deletion, a response's `Set-Cookie` with an `HttpOnly` cookie hidden, and a WebSocket handshake's `Set-Cookie`. It also checks a same-origin frame in both directions, and that another site's frame has its own jar. Under that frame, a frame of the page's site gets the foreign-ancestor partition on both routes: it sees none of the page's cookies, and the page none of its own. The test then follows a link and restarts the driver on the same store, and checks the cookies after each. With `MRT_FETCH_TRACE=1`, which the test sets, each runtime logs each call with its route and round trip. The test checks that every call took the selected route. The `COOKIE_COMPARE` lines of the routes must have the same `values`, `next` and `restart`. The frame-load fixture reads `document.cookie` eight times and writes it once between its fetch bursts. Its benchmark line adds the cookie calls' p50, p95 and total time. The native test checks that the grant sets the partition and the foreign-ancestor bit (a request's own bit is ignored), the bridge generation, the refusal of a jar copy, and that both routes use one jar.

### Direct Web Crypto

Web Crypto uses the direct channel by default in the viewer. `MRT_DIRECT_CRYPTO=0` or `MRT_DIRECT_FETCH=0` selects the Python route. Run all three and compare the printed lines, then the headless crypto case on both routes:

```sh
for route in "MRT_DIRECT_CRYPTO=1" "MRT_DIRECT_CRYPTO=0" "MRT_DIRECT_FETCH=0"; do
  env $route MRT_CRYPTO_COMPARE=1 python3 bench/test_http_viewer.py Runtime.test_direct_crypto
done
python3 bench/test_no_firefox.py NoFirefox.test_crypto_routes
MRT_DIRECT_CRYPTO=0 python3 bench/test_http_viewer.py
(cd mrt-api && cargo test --release direct_fetch)
```

`test_direct_crypto` loads `bench/http-viewer/direct-crypto.html`. The page, a worker, a same-origin frame and another site's frame each import, generate, use and export keys. This includes non-extractable keys, whose export is refused, and import and usage errors. The page then drops its bridge, which ends the API processes. Each global uses its keys again, which are imported again from the material the runtime kept. Every global must log the same values. With `MRT_FETCH_TRACE=1`, which the test sets, each call is logged with its route. Every call must take the selected route, except one call per runtime after the drop on the direct route: a connection to the ended process fails and that call asks the driver. The `CRYPTO_COMPARE` lines of the routes must have the same `values`. `test_crypto_routes` runs `bridge-cases/crypto.html` (100 lines, keys imported again after the API forgets them) headless through the driver and with `MRT_DIRECT_FETCH=1`, and requires the same lines. The native test checks that the grant sets the partition, that both routes share one key table, that another partition has none of its keys, and the bridge generation and `forget`.

### Direct WebSockets

WebSocket calls use the direct channel by default in the viewer. `MRT_DIRECT_WS=0` or `MRT_DIRECT_FETCH=0` selects the Python route. Run all three and compare the printed lines, then the headless WebSocket case on both routes:

```sh
for route in "MRT_DIRECT_WS=1" "MRT_DIRECT_WS=0" "MRT_DIRECT_FETCH=0"; do
  env $route MRT_WS_COMPARE=1 python3 bench/test_http_viewer.py Runtime.test_direct_ws
done
python3 bench/test_no_firefox.py NoFirefox.test_websocket_routes
MRT_DIRECT_WS=0 python3 bench/test_http_viewer.py
(cd mrt-api && cargo test --release direct_fetch)
```

`test_direct_ws` loads `bench/http-viewer/direct-ws.html` against the test server's `/ws/` endpoints. It checks one connection's events in order, with text and binary messages and the page's close, then a close the server starts, a refused handshake, a close while connecting and the constructor's URL check. It also checks the handshake's `Set-Cookie`, a worker's connection and another site's frame with its own jar. A frame of the page's site under that frame has a runtime of its own on the page's API process. It opens a connection whose handshake the server holds for 1.5 s. Meanwhile the page fetches, writes `document.cookie` and fetches again, and the server times both fetches against the held handshake. They must arrive inside it unless every call goes through the pipe (`MRT_DIRECT_FETCH=0`). The page then removes a same-origin frame with an open connection: on the direct route the server must see a close 1001. The page drops its bridge: an open connection must close 1006 and a new one must open. The `WS_COMPARE` lines of the routes must have the same `values` apart from `childEnd`, the removed frame's close, which only the direct route sends. `test_websocket_routes` runs `bridge-cases/websocket.html` headless through the driver and with `MRT_DIRECT_FETCH=1`, and requires the same lines and every call on the selected route. The native test checks that the grant sets the partition, that another partition cannot reach a connection, the bridge generation, that a held handshake leaves another connection's cookie call and poll free, that the handshake's cookie is in the jar on both routes, and the close 1001 when the channel ends.

### Direct localStorage

A window's localStorage calls use the direct channel by default in the viewer. `MRT_DIRECT_STORAGE=0` or `MRT_DIRECT_FETCH=0` selects the Python route. Run all three and compare the printed lines, then the headless storage cases on both routes:

```sh
for route in "MRT_DIRECT_STORAGE=1" "MRT_DIRECT_STORAGE=0" "MRT_DIRECT_FETCH=0"; do
  env $route MRT_STORAGE_COMPARE=1 python3 bench/test_http_viewer.py Runtime.test_direct_storage
done
python3 bench/test_no_firefox.py NoFirefox.test_storage_routes
MRT_DIRECT_STORAGE=0 python3 bench/test_http_viewer.py
(cd mrt-api && cargo test --release direct_fetch)
```

`test_direct_storage` loads `bench/http-viewer/direct-storage.html`. The page sets, overwrites, removes and clears items, and reads them in the same task and the next, which checks key order and missing items. It stores lone surrogates in a key and a value, and an item over the 5 MB quota, which must throw `QuotaExceededError` and store nothing. A same-origin frame must read the page's write in the same task. It must get the page's storage events in order, with no event for a write that changes nothing, and the page must get the frame's. Another site's frame must see none of the page's items. A frame of the page's site under that frame gets the foreign-ancestor store on every route, apart from the page's. The items must survive a navigation and a new driver on the same store. Every call must take the selected route, frames included. The `STORAGE_COMPARE` lines of the routes must have the same `values`, `next` and `restart`. `test_storage_routes` runs `bridge-cases/storage.html` and `bridge-cases/storage-edges.html` (lone surrogates, the quota, storage events to a same-origin frame and none to another origin's frame) headless through the driver and with `MRT_DIRECT_FETCH=1`. It requires the same lines, every call on the selected route, and no localStorage call on the launcher's pipe on the direct route. `test_direct_fetch_frame_load` also writes and reads localStorage between its fetch bursts and, with `MRT_FETCH_BENCHMARK=1`, prints the calls' round trips. The native test checks that the grant sets the partition, the foreign-ancestor bit (the grant's) and origin (the request's), a lone surrogate kept, the quota, the bridge generation, and that both routes share the store.

### Direct IndexedDB

The IndexedDB calls of a window or worker use the direct channel by default in the viewer. `MRT_DIRECT_IDB=0` or `MRT_DIRECT_FETCH=0` selects the Python route. Run all three and compare the printed lines, then the headless cases on both routes:

```sh
for route in "MRT_DIRECT_IDB=1" "MRT_DIRECT_IDB=0" "MRT_DIRECT_FETCH=0"; do
  env $route MRT_IDB_COMPARE=1 python3 bench/test_http_viewer.py Runtime.test_direct_idb
done
python3 bench/test_no_firefox.py NoFirefox.test_idb_routes NoFirefox.test_idb_released_with_window
MRT_DIRECT_IDB=0 python3 bench/test_http_viewer.py
(cd mrt-api && cargo test --release direct_fetch)
```

`test_direct_idb` loads `bench/http-viewer/direct-idb.html`. The page upgrades a database, creating stores and an index and writing records in the upgrade. It stores and reads back a structured clone: property order, `Date`, `Map`, `Set`, a typed array, nested objects, `RegExp`, a lone surrogate, a `BigInt`, `undefined` and `null`. It then checks:

- transaction order: a reader of the written store starts after the writer completes and sees its write, and a reader of another store does not wait;
- auto-increment keys, an abort (the write is gone), a unique index's `ConstraintError`, and the synchronous errors (`DataError`, `DataCloneError`, `NotFoundError`, `TransactionInactiveError`, `VersionError`, `InvalidStateError`);
- cursors over a store and an index, and a worker reading the page's database;
- an upgrade that waits until a same-origin frame closes its connection;
- an upgrade that does not wait for a removed frame's open connection (the frame's window sends one `release`);
- the same for a removed frame of another site, whose runtime is killed, checked by the site's next frame;
- the same for a terminated worker, required on the direct route only.

Another site's frame sees none of the page's databases. Nor does a frame of the page's site under that frame, which gets the foreign-ancestor partition, on every route. The page's upgrade gets a `blocked` event, as the frame's connection stays open after its `versionchange` event. The next document upgrades the database again, with no blocked event, although the page left its connection open. A new driver on the same store finds the databases. Every call must take the selected route, frames included. The `IDB_COMPARE` lines of the routes must have the same `values`, `next` and `restart`. `test_idb_routes` runs `bridge-cases/idb.html`, `bridge-cases/idb-native.html` (with a worker's connection) and `bridge-cases/idb-queue.html` (transactions that wait for each other, and their event order) headless through the driver and with `MRT_DIRECT_FETCH=1`. It requires the same lines, every call on the selected route, and no IndexedDB call on the launcher's pipe on the direct route. `test_idb_released_with_window` runs `bridge-cases/idb-release.html` on both routes: a removed frame's busy write transaction is aborted and the page's upgrade goes on. The native test checks that the grant sets the partition, origin isolation, the grant's foreign-ancestor bit, the bridge generation, property order and a lone surrogate kept. It also checks that both routes share connections and transactions: an upgrade asked on one route is blocked by a connection on the other, and each client gets its own `versionchange` event.

### Direct permissions

The permissions and `navigator.storage` calls of a window or worker use the direct channel by default in the viewer. `MRT_DIRECT_PERMISSIONS=0` or `MRT_DIRECT_FETCH=0` selects the Python route. Run all three and compare the printed lines, then the headless case on both routes:

```sh
for route in "MRT_DIRECT_PERMISSIONS=1" "MRT_DIRECT_PERMISSIONS=0" "MRT_DIRECT_FETCH=0"; do
  env $route MRT_PERMISSIONS_COMPARE=1 python3 bench/test_http_viewer.py Runtime.test_direct_permissions
done
python3 bench/test_no_firefox.py NoFirefox.test_permissions_routes
python3 bench/test_api_permissions.py
MRT_DIRECT_PERMISSIONS=0 python3 bench/test_http_viewer.py
(cd mrt-api && cargo test --release direct_fetch)
```

`test_direct_permissions` writes a profile `permissions.sqlite` with decisions for the page's origin (granted, denied, Always Ask camera, an expired grant) and for its frames' origins, then loads `bench/http-viewer/direct-permissions.html`. The page queries every permission name, reads `Notification.permission`, `estimate()`, `persisted()` and geolocation's answer, and asks `requestPermission()` and `persist()`. A dedicated worker (`direct-permissions-worker.js`) and a same-origin frame read the same. A frame of another site (`127.0.0.1`) is a third party: it does not get its origin's saved decisions, so its notifications read `prompt` and its `persist()` stays pending. A frame from `0.0.0.0`, which reaches the test server but is not a potentially trustworthy origin, is an insecure context: notifications `denied`, no `navigator.storage`, geolocation code 1. The next document and a new driver on the same store read `persisted()` true. Every call must take the selected route, frames included. After the runs the profile's file must be unchanged, and the store must hold only the page origin's seeded decisions and its one persistent origin. The `PERMISSIONS_COMPARE` lines of the routes must have the same `values`, `next`, `restart` and `saved` (their port aside). `test_permissions_routes` runs `bridge-cases/permissions-storage.html` (with its worker) headless through the driver and with `MRT_DIRECT_FETCH=1`. It requires the same lines, every call on the selected route, and no permissions call on the launcher's pipe on the direct route. The native test checks that the grant sets the partition, that an origin of another site is refused, the insecure context, the bridge generation, a third-party partition without the profile's decisions and with nothing saved for its prompts, and that a `persist()` made on the direct route reads `persisted` on the forwarded one.

## Held documents

By default a viewer runtime takes its document from the API process that fetched it, over its direct channel, instead of reading a file the launcher wrote. This covers the first document, a window's first document and each navigation's document. `MRT_DIRECT_DOCUMENT=0` selects the file route, and every viewer test passes the variable on. Run the document suites on both routes:

```sh
for route in 1 0; do
  MRT_DIRECT_DOCUMENT=$route python3 bench/test_http_viewer.py Runtime.test_navigation Runtime.test_navigation_startup_redirects \
    Runtime.test_navigation_forms Runtime.test_navigation_toolbar_commands Runtime.test_navigation_large_document \
    Runtime.test_first_document_large Runtime.test_first_document_failures Runtime.test_windows
done
python3 bench/test_http_viewer.py Runtime.test_navigation_held_document_refused
(cd mrt-api && cargo test --release direct_fetch)
```

`test_navigation` checks that the first document and every committed document used the selected route, and `test_windows` checks the same for each window's first document. `test_navigation_large_document` loads a 4 MiB document four times and prints the fetch, hand-off and total navigation times. `test_first_document_large` prints the time from the driver's start to a 4 MiB first document shown in an attached viewer. `test_navigation_held_document_refused` makes the new runtime ask for a wrong id: the navigation fails before commit and the old document keeps its runtime and input. `test_first_document_failures` compares an unreachable first document with a first document whose take is refused. Both runs end with the same exit code, no viewer and a `document:` error, and leave no process behind. The native tests check that a held document is taken once, only by its own partition, and not after 30 s. With `VIEWER_BROWSER=1`, also run the `test_browser_navigation*` and `test_browser_windows` cases.

## Ad frame pilot

The opt-in ad frame pilot ([viewer guide](viewer.md#ad-frame-pilot-opt-in)) is checked on `bench/http-viewer/frame-ads.html`, on both document routes and on the driver's environment route:

```sh
for v in MRT_DIRECT_DOCUMENT=1 MRT_DIRECT_DOCUMENT=0 MRT_DIRECT_ENV=0; do
  env $v python3 bench/test_http_viewer.py FrameAdRules Runtime.test_frame_ad_policy \
    Runtime.test_frame_ad_policy_off Runtime.test_frame_ad_policy_legacy_frame \
    Runtime.test_frame_ad_policy_compat Runtime.test_frame_ad_policy_compat_off
done
VIEWER_BROWSER=1 FIREFOX_BIN=... ./mach python bench/test_http_viewer.py Runtime.test_browser_frame_ad_policy
```

The page is on `localhost`; its ads are `127.0.0.1` `/ads/` documents, which another site's rule matches. `test_frame_ad_policy` launches with two rules: one for `127.0.0.1` `/ads/` and one for `localhost` `/ads/`, which matches the page's own site and so never holds a frame. It checks that the held ads below the fold make no request and start no frame runtime, and that the copy shows their `about:blank`. Page script's `contentWindow` read and its own clicks leave them held. The viewer's click on one loads it once, in one frame runtime. A held frame whose `src` changes and is then made `loading="eager"` loads its latest `src` once; a held frame removed never loads. An ad inserted in view loads at the next tick. An eager ad, an unmatched `127.0.0.1` frame, the same-site `/ads/` frame and a `srcdoc` frame load at once, and the lazy ad stays lazy. Each of these decisions must appear as a `frame-policy` line in the runtime's log. `test_frame_ad_policy_off` runs the same page without rules: every frame loads at once except the lazy one, and there is no `frame-policy` line. `test_frame_ad_policy_legacy_frame` checks that a held legacy `frame` ad waits and that a legacy `frame` of the page's own site loads. `FrameAdRules` checks the rule file's validation and that the launcher and driver refuse a bad file. In Firefox, `test_browser_frame_ad_policy` checks that the copy's held frame has no `src` and that nothing requests the ad until the copy is scrolled to it, after which it is requested once.

The compatibility pair, `test_frame_ad_policy_compat` and `test_frame_ad_policy_compat_off`, runs `bench/http-viewer/frame-ads-compat.html` with the pilot on and off along one fixed path: load, then hibernate and wake (detach and attach), then two viewer clicks on one held ad and one on a sandboxed ad, then two page steps, then a reconnect. In step 1 a held ad is removed and reinserted far down, another held ad's `src` changes, and a nested scroller is scrolled to its ad. In step 2 the reinserted ad moves into view and the changed ad becomes `loading="eager"` and gets a new `src` at once. The page lists what its script can observe: one `WindowProxy` across repeated reads, by index and by name; a message to a held window; the same `WindowProxy` and no document access when a released ad loads; `srcdoc` winning over an ad `src`; and the answers of three non-ad frames it depends on (one `display: none`, one far down, one visible). With the pilot on, the page must see the same lines as without it, less the loads the pilot saved. Held ads make no request through hibernation, wake and reconnect. Two clicks give one request. A reinserted ad waits again. Only the last `src` loads. The ad never released is never requested and is not a remote frame of the reconnected copy.

`bench/frame_ad_measure.py` measures the pilot. It needs no Firefox and does not run in the test suite. For each case and run it starts the standalone driver with a fresh profile and a 1280 x 800 viewer, once with the pilot off and once with it on. It samples after load plus `--settle` seconds, and again after a fixed scroll path plus `--settle`. Each sample gives requests and bytes (`MRT_NET_TRACE`), frame runtimes started, CPU time and PSS of the runtime processes, and the page runtime's PSS:

```sh
python3 bench/frame_ad_measure.py --runs 3 --settle 10 --out heavy.json heavy
python3 bench/frame_ad_measure.py --runs 3 --settle 10 --modes on blank:40 none:40
python3 bench/frame_ad_measure.py --runs 3 --settle 15 https://www.yahoo.com/
python3 bench/frame_ad_measure.py --runs 3 --settle 10 --modes off,on,expanded heavy sync
python3 bench/frame_ad_measure.py --runs 3 --settle 10 --modes on,script,check many:200 heavy sync
```

Modes `script` and `check` measure the [scripted frame policy](viewer.md#scripted-frame-policy-opt-in). `script` runs the rules written as a script with no rules file: `bench/frame-policy/test-rules.js` for the local fixtures and `bench/frame-policy/reviewed-rules.js` for URLs, or the file given with `--script`. `check` runs the rules together with `bench/frame-policy/check-reviewed.js`. That script decides as the rules do and labels each hold `agree.<rule>` or `differ.*`, comparing its own decision with the built-in one in its facts. Each sample's `script` field counts the labels, the fallbacks and the `script-` lines. The `many:N` fixture inserts N ad frames far down in one loop. It then changes the first frame's `src` 2000 times. Each change is a decision that creates no new window. The loops' times are `insert_ms` and `swap_ms`.

`python3 bench/test_http_viewer.py -k frame_ad_policy` runs the pilot's fixture checks, including `test_frame_ad_policy_expanded` for `--frame-ad-expanded` (`VIEWER_FRAME_AD_EXPANDED=1`). `test_frame_ad_policy_compat_expanded` runs the compatibility path with the expansion. `test_frame_ad_policy_handshake_off` and `_handshake_expanded` cover hidden helper frames that exchange a `MessagePort` with the page. The expanded test records which helpers stay held today, so a fix changes its expected lists.

The [scripted frame policy](viewer.md#scripted-frame-policy-opt-in) has three checks on `bench/http-viewer/frame-ads-script.html`, whose policy `bench/http-viewer/frame-ads-script.js` answers by each frame's query. `test_frame_ad_policy_script` runs it with the rules. A held frame is released in view or by the viewer's click. The script's `load` overrides a rule. `pass`, a throw, an invalid answer, an invalid label and a busy loop fall back to the rule, each logged with its `script=` reason; the loop costs its 5 ms budget. `loading="eager"`, `loading="lazy"` and `srcdoc` frames are never asked. A same-site frame can be held. The facts match the documented fields. A probe finds no DOM, network or runtime names in the script's global. At the geometry check a hidden frame is held and released by a content read, a 1 × 1 one out of view is held, and a visible one loads. An ad's nested runtime passes the inherited rule in `adRuntime`. `test_frame_ad_policy_script_only` runs without rules, so a pass or a failure loads at once while the script's own holds remain. `test_frame_ad_policy_script_broken` uses a script that does not compile: one `script-off` line, and the rules decide alone. `test_frame_ad_policy_script_overrun` uses a `decide` that never returns. Three calls fall back with `script=budget`, then one `script-off` line follows and the remaining decisions are `script=off`. `_script_setup_loop` (a top level that never ends) and `_script_nodecide` turn the script off from the start.

The `*_equiv` tests run the pilot's tests again with the policy written as a script. They make the same assertions. `policy_log` maps each script line back to the built-in line it stands for, so `reason=script rule=X` is read as `reason=ad rule=X`. `test_frame_ad_policy_equiv`, `_legacy_frame_equiv` and `_compat_equiv` use `bench/frame-policy/test-rules.js` without the rules file. `_expanded_equiv`, `_compat_expanded_equiv` and `_handshake_expanded_equiv` use the rules plus `bench/frame-policy/test-expanded.js` in place of `--frame-ad-expanded`.

Mode `expanded` adds `VIEWER_FRAME_AD_EXPANDED` to the rules. Each sample counts decisions by reason and condition (`reasons`) and releases by trigger (`releases`), across the page's runtime and every frame runtime. It also records the ad responses, SafeFrame containers, creative files and interactive embed documents fetched (`ads`). `gpt.rendered` lists the GPT slots the viewer's copy shows resized to a creative. Check it in the `off` runs before comparing ad savings on a GPT page.

`heavy` is a local article with 12 ad documents, each with a working script, an image and a nested frame. `sync` is `heavy` plus 6 cookie-sync frames that no rule matches, 3 `display: none` and 3 1 × 1 at the end of the page, and two sync frames in each ad. `blank:N` holds N ad frames far down the page and `none:N` puts N boxes in their place; the page runtime's PSS difference is what the held frames' initial windows cost. A URL case uses `bench/frame-ad-rules/reviewed.json`.

## Direct WebGL batches

The standalone viewer and its MCP modes run the page runtime's WebGL batches in the API process over the direct channel, on the same WebGL thread as batches the launcher forwards. The runtime then hands each batch to the launcher for the viewer to draw. `MRT_DIRECT_WEBGL=0` selects the launcher route, which waits for the viewer's reply to each batch. Headless-only runs keep the launcher route. Run both routes and compare the printed values. The browser cases need Marionette, so run them with `./mach python` from a Firefox source tree:

```sh
for route in 1 0; do
  MRT_DIRECT_WEBGL=$route MRT_WEBGL_COMPARE=1 python3 bench/test_http_viewer.py Runtime.test_direct_webgl_values
  (cd /path/to/firefox && MRT_DIRECT_WEBGL=$route MRT_WEBGL_BENCHMARK=1 VIEWER_BROWSER=1 FIREFOX_BIN=/path/to/firefox \
    xvfb-run -a ./mach python /path/to/tabbraid/bench/test_http_viewer.py \
    Runtime.test_browser_webgl Runtime.test_browser_webgl_attached_timing)
done
python3 bench/test_http_viewer.py Protocol.test_webgl_direct_record
```

`test_direct_webgl_values` runs `bench/http-viewer/webgl-direct.html` with no viewer attached. The page reads WebGL 1 and 2 parameters, errors, shader and program state, active uniforms, pixels, a texture, `toDataURL`, a 256 by 256 upload, a lost and restored context, and a journal overflow with `VIEWER_GL_MAX_BATCHES=150`. The `WEBGL_COMPARE` lines of the two routes must have the same `values`. `test_browser_webgl` checks the viewer's pixels before and after attachment, a draw while detached, replay into a new tab and a context lost in the viewer browser. `test_browser_webgl_attached_timing` runs `bench/http-viewer/webgl-anim.html` with the viewer attached: 300 frames and 30 pixel reads after a viewer click, about 90 batches. The viewer must show the last frame. With `MRT_WEBGL_BENCHMARK=1` it prints a `WEBGL_ATTACHED` line with the batches' round trips and the page's tasks of 30 ms or more. The browser tests and `test_direct_webgl_values` check that every batch took the selected route. The protocol case checks the journal itself: no wait for a viewer, live jobs versus replays, a journal cleared under a running job, and overflow.

## Direct environment replies

The standalone viewer and its MCP modes answer the runtimes' `env` requests in the API process, over a connection the driver granted before the runtime started. `MRT_DIRECT_ENV=0` selects the driver route. Headless-only runs keep the driver route. Run both routes and compare the printed replies:

```sh
for route in 0 1; do
  MRT_DIRECT_ENV=$route MRT_ENV_COMPARE=1 python3 bench/test_http_viewer.py \
    Runtime.test_direct_env_replies Runtime.test_direct_env_explicit_profile
done
MRT_DIRECT_ENV=0 python3 bench/test_http_viewer.py
```

Both tests load `/nav-env`: a document with a Trusted Types CSP, a worker, a frame of another site in its own runtime, and a link to a cross-origin isolated document. They attach a second viewer session at another size and follow the link. `test_direct_env_explicit_profile` uses an `API_ENV` recording written by the test. With `MRT_ENV_TRACE=1` each runtime logs each reply with its route and round trip. The tests check that every reply took the selected route and that the driver counted it. The `ENV_COMPARE` lines of the two routes must have the same `replies`, apart from the test server's port. The last command runs the whole viewer suite on the driver route.

## Direct media loads

The viewer's `/media/` loads use the direct route by default: each response gets a connection of its own to the page site's API process, granted for media jobs only. `MRT_DIRECT_MEDIA=0` selects the pipe route, which polls the jobs over the API process's pipe every 20 ms. Run both routes:

```sh
for route in 0 1; do
  MRT_DIRECT_MEDIA=$route MRT_MEDIA_COMPARE=1 python3 bench/test_http_viewer.py \
    Runtime.test_media_resources Runtime.test_image_resources Runtime.test_direct_media_held Runtime.test_direct_media_long
  MRT_DIRECT_MEDIA=$route VIEWER_BROWSER=1 FIREFOX_BIN=/path/to/firefox xvfb-run -a .venv/bin/python bench/test_http_viewer.py \
    Runtime.test_browser_media_resources Runtime.test_browser_image_resources Runtime.test_browser_media
done
python3 bench/test_http_viewer.py Runtime.test_direct_media_fallback
MRT_DIRECT_MEDIA=0 python3 bench/test_http_viewer.py
(cd mrt-api && cargo test --release direct_fetch fetch_jobs)
```

With `MRT_MEDIA_TRACE=1`, which the media tests set, the driver logs each load with its route and time. Each test checks that every load took the selected route. `test_media_resources` checks the page's cookie, a CORS refusal and a CORS-allowed load, and ranges read in 8 KB chunks; `MRT_MEDIA_COMPARE=1` prints the loads' median and maximum time. `test_direct_media_held` holds six loads of one video at its server while the page fetches, loads an image and reads `document.cookie` every 100 ms; three of those rounds must finish while the loads are held, and the held loads must then return the right ranges. `test_direct_media_long` streams a 6.5 MiB resource whole in the default 1 MiB chunks and prints each chunk's time and the response's total. `test_direct_media_fallback` refuses the grant and checks that the loads go through the pipe with the same bytes and cookie. `MRT_DIRECT_MEDIA=0 python3 bench/test_http_viewer.py` runs the whole viewer suite on the pipe route. The browser tests play the cookie-gated video, show the copy's images and reconnect from a new tab. The native tests check that a media connection runs only media jobs, a runtime's connection runs none, held media loads leave a page fetch of the same host free, and closing the media connection removes its queued loads.

## Service discovery runs

`tools/discovery_run.py` writes the private records of a service discovery run (a plain-Firefox reference journey, then the same journey in the standalone viewer): run manifest and step results, timestamped events, screenshots, URLs, DOM, consoles, the identity of the runtime and API binaries actually running, and the launcher's logs, copied before cleanup. Runs live in `$XDG_DATA_HOME/mini-runtime/discovery/runs/`, outside the repository. Its module docstring lists the CLI (`recover`, `link-bug`, `report`, `check`).

```sh
python3 tools/test_discovery_run.py
VIEWER_BROWSER=1 FIREFOX_BIN=/path/to/firefox xvfb-run -a .venv/bin/python tools/test_discovery_run.py
```

The first form needs only the release binaries and a local HTTP server: step recording rules, run ids, redaction, dedicated profiles, running binary identity, launcher files kept after the launcher's own are deleted, and runs ended by SIGTERM or recovered after SIGKILL. The second adds a reference and viewer journey with a deliberate failure: screenshot, consoles, logs, a blocked dependent step and a bug linked after the run. Set `DISCOVERY_SCHEMAS` to a directory of the discovery record schemas to check every run's records against them as well; that needs `jsonschema` 4.18 or later, and when the browser environment's is older the test runs the check with `DISCOVERY_CHECK_PYTHON` (default `/usr/bin/python3`).

## Additional checks

```sh
# From the repository root; each subshell restores the original directory.
(cd mrt-js && cargo test --release --offline)
(cd mrt-layout && cargo test --release --offline --lib)
(cd mrt-api && cargo test --release --offline)
```

The counter reconstruction regression covers the layout failure previously triggered by closing Wikipedia's enlarged image. With the engine/SDK settings used for the build, run:

```sh
(cd mrt-layout && cargo test --release --offline --lib counter_reconstruction_tests)
```

It changes an ordered list's start value when both its marker and a nested link use that counter, checking that both keep live frames with updated text and no pending rebuilds. For a live check, follow [Wikipedia interactions](viewer.md#wikipedia-interactions), wait several seconds before closing the image, and repeat three times. Verify the article is usable after every close. The completed validation covered all 869 layout library tests and this live sequence. Broader recovery from other layout panics remains incomplete: the engine's process-wide Rust panic hook can terminate the runtime before its layout recovery handler runs.

`bench/compare_bridge.py` compares individual API fixtures with Firefox. For example, from this source repository:

```sh
API_PROCESS=all FIREFOX_BIN=/path/to/firefox xvfb-run -a .venv/bin/python \
  bench/compare_bridge.py history fetch-bytes compression
```

To add a case, add `NAME.html` to `bench/bridge-cases/`, and `NAME.case.json` beside it with what the case covers (`about`) and the settings it needs, such as a URL suffix or a longer wait. The comment at the top of the script lists the settings, and `--list` prints what every case covers. Nothing in the script changes for a new case.

Runtime tests require compatible binaries; they do not rebuild them automatically. Browser tests use Firefox only as the test driver and viewer. The standalone service itself still starts no Firefox or privileged bridge. A successful process exit is not sufficient for acceptance of a site flow; check its visible outcome as well.

## Automatic source setup acceptance

```sh
python3 tools/engine/test_build.py
python3 tools/build.py --fetch-only
python3 tools/build.py --fetch-only  # verify cache reuse, no new fetch
python3 tools/build.py --jobs 8
```

The lifecycle suite uses disposable local Git repositories. The live acquisition/build check uses the official repository and exact revision in tools/engine/source.json. Verify that the checkout is clean at that revision, only the JS project is built, and source/object/optional SDK reuse works without switching user checkouts. Setup may fetch the pinned cbindgen helper into its own cache if absent. It installs no OS packages. Run the standard standalone and viewer suites against the resulting binaries. The optional SDK-only namespace acceptance below checks a different path that has no source tree at all.

## SDK build acceptance

```sh
python3 tools/sdk/test_sdk.py
python3 tools/sdk/accept.py --sdk /absolute/path/to/sdk \
  --output /tmp/new-consumer-build --toolchain "$(rustc --print sysroot)"
```

The output directory must be absent. The acceptance runner copies only tracked source into a fresh directory, fetches locked public Rust inputs into a separate Cargo home, then uses bubblewrap to hide the producer filesystem, private Cargo configuration, recordings and all previous target caches. The namespace has only declared source/SDK/toolchain/system inputs and no network. It builds both release binaries, runs Rust, standalone and viewer protocol tests, then relocates the binaries and checks a standalone network flow with the SDK unmounted. The output remains for inspection. Linux user namespaces must be enabled.

Run the complete real-browser suite against those built binaries too:

```sh
REALSITE_BIN=/tmp/new-consumer-build/relocated/realsite \
  API_BIN=/tmp/new-consumer-build/relocated/mrt-api \
  VIEWER_BROWSER=1 FIREFOX_BIN=/path/to/firefox \
  xvfb-run -a .venv/bin/python bench/test_http_viewer.py
```

The manual [SDK acceptance workflow](../.github/workflows/sdk.yml) takes an explicit reviewed archive URL and digest; it does not select a newest release. The local full acceptance and ordinary-Python recording are separate checks from executing that remote workflow. SDK binary publication remains gated by [release checks](sdk-build-plan.md#release-checks).
