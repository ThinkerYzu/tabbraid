# Architecture

mini-runtime separates a page's execution from the browser that displays it. Its main use here is an interactive standalone page with an HTTP viewer; the same runtime also supports headless measurement and Firefox-backed comparisons.

## Processes and responsibilities

```mermaid
flowchart LR
    Browser[Browser: sandboxed viewer] <-->|HTTP snapshots and input| Driver[Python driver and HTTP service]
    Driver <-->|requests and replies| Runtime[realsite: JavaScript, DOM, style, layout]
    Driver <-->|document loading and other API calls| API[mrt-api: network, storage, crypto, WebGL]
    Runtime <-->|live fetch and image jobs over a private Unix socket| API
    API <--> Network[Page servers]
    API <--> Store[Partitioned SQLite stores]
```

`realsite` embeds SpiderMonkey through a C++ interface. JavaScript DOM objects refer to node ids in the arena DOM. Firefox's HTML parser populates that arena; Stylo computes styles, and translated layout code builds frames and geometry. The runtime does not paint.

`tools/view.py` accepts a URL, locks a native profile, assigns private session output paths and launches the driver. Native profile stores survive service restarts; live document state and sessionStorage do not. `bench/mini_realsites.py` loads the page, launches runtimes and API processes, routes requests, controls navigation and collects reports. `bench/http_viewer.py` serves the viewer and manages its active session. A service selects one top-level runtime; embedded contexts can require additional runtime/API processes. A new window the page opens (`target=_blank`, `window.open`) is another driver process started by `bench/viewer_windows.py`, with its own listener, runtime and API processes on the same profile store, linked to its opener's driver by a socket pair.

`mrt-api` handles supported browser APIs without a privileged Firefox tab: HTTP requests, WebSockets, cookies, storage, cryptography, environment answers, image metadata, permissions and native WebGL. Stores are partitioned by site and top-level site. Original page URLs and origins govern API requests; attaching a viewer does not change that origin. The native process supplies a built-in desktop environment, also exported through `mrt-api --default-env` for the driver's initial viewport and network identity. Explicit `API_ENV` selects an optional comparison recording.

In the standalone viewer and its MCP modes, `realsite` starts, polls and cancels live fetch and image jobs directly in `mrt-api`. The driver grants the document a private Unix socket connection scoped to its site, top-level partition and document policy. When the document disconnects, the API process releases its job handles and removes its queued jobs. Python handles document loads and other API calls. Set `MRT_DIRECT_FETCH=0` to forward those jobs through Python as well.

A window's `document.cookie` reads and writes use the same connection; set `MRT_DIRECT_COOKIE=0` to forward them through Python. The API process serves them with the same code as forwarded calls (`mrt-api/src/sync_api.rs`, the dispatcher that synchronous API calls share), in the partition of the grant's site and top-level site. A call holds the stores lock only for itself. Inline network loads on the forwarded route take that lock only while they read or write cookies, so a cookie call never waits for a network response. The calls of one runtime are synchronous, so a write is in the jar before the page's next fetch starts. Cookies that a WebSocket handshake set are added to the jar before each call, as on the forwarded route. A call made for an older bridge generation answers `bridgeNew`. If the connection fails, the runtime asks the driver.

The document's WebGL batches use the same connection; set `MRT_DIRECT_WEBGL=0` to forward them through the launcher, which waits for the viewer's reply to each batch. The API process keeps every WebGL context on one thread, which runs the batches of both routes in arrival order. The page gets the native answer. The runtime then passes each batch to the launcher, attached to its next request. The viewer journal therefore receives batches in the same order relative to DOM updates. The launcher journals each batch for replay without waiting for the viewer. The attached viewer draws the batches in order. Overflow and context loss reported by the viewer reach the page on its next event-loop wait. The channel's 10 s read timeout also bounds a WebGL batch, the same bound as the launcher's wait for the viewer; a batch that exceeds it loses the batch's contexts. Batches over 7 MiB, and frame runtimes' batches, keep the launcher route.

A runtime asks for its environment (navigator, screen, window sizes and the document's settings) from its API process; set `MRT_DIRECT_ENV=0` to ask the driver instead. Environment is the runtime's first request, before it could ask the driver for a grant. The driver therefore grants the connection before it starts the runtime: the page, each frame runtime and each navigation's new runtime. The grant carries the viewport the runtime starts at and the driver's part of the reply: the document's Trusted Types directives, navigation state and viewer capabilities. The API process puts that part over its profile entry for the global's secure and isolated context, as the driver does on its own route. The runtime's windows and workers share the connection. If no grant was given, or the connection fails, or the profile has no entry for the context, the runtime asks the driver, whose reply and errors stay the reference. A later resize reaches the runtime at its next wait on both routes. A frame runtime's grant is made before the driver takes the lock that serves frames, because it is a round trip to the API process. If the frame was resized, or the bridge was dropped, before its runtime starts, the grant is not passed and the runtime asks the driver.

The environment connection is not the document's fetch, image, cookie and WebGL connection, which the runtime still asks for with its first live job. The environment connection is one per runtime process, shared by its windows and worker threads under a lock. Fetch connections are one per document and host, so a worker's fetch never waits for a window's. A WebGL batch can hold its connection for up to 10 s. A failed fetch or WebGL connection is made again from a new grant, while the startup grant can be used once, so sharing would send every later environment request to the driver. Sharing would save one grant round trip, about 0.2 to 0.3 ms, per runtime.

The viewer's `/media/` loads use a private connection of the launcher's own; set `MRT_DIRECT_MEDIA=0` to start and poll their jobs over the API process's pipe. These are the ranges of a media element's resource and the images the copy could not load itself. The service still checks the viewer token and attached session for each `/media/` request, and the runtime still registers each resource with the launcher. Each response asks the API process for a connection granted for media jobs only and scoped to the page's site, top-level partition and document. The response then starts each range's job and waits on it there, instead of polling the job every 20 ms over the API process's pipe. A runtime's connection cannot start these jobs, because their replies carry response bytes the page itself may not read. The jobs keep the viewer's queue, apart from the page's fetches and images. When the browser closes the response, the connection closes and the API process drops its job handles and queued jobs; a transfer already running keeps its deadline. If the grant or the connection fails, the response loads through the pipe. Media capability answers, playback and MediaSource stay in the viewer browser.

The browser adapter rebuilds a sandboxed document from runtime snapshots and incremental changes. Page scripts do not execute there. The browser supplies painting, user input and media playback. Native WebGL runs in the API process; the viewer replays commands to display graphics. The displayed document still has the service's origin, so browser resource behavior is not identical to loading the original site directly.

## Attaching, input and reconnect

A new attachment replaces the previous viewer session. It receives a snapshot of DOM/shadow trees, styles, form state, scroll and history availability, then incremental updates. The viewer acknowledges a synchronized snapshot and viewport before input is accepted. Scroll restoration waits for resource layout to settle.

Input records identify runtime nodes and are processed in order. Accepted events and their handlers run before a replacement viewer takes a snapshot. Editable caret/selection is preserved across compatible mirror updates; bounded native editable snapshots let runtime handlers observe browser edits. This covers tested text-editing flows, not all rich-editor or input-method behavior.

Session ids and backend epochs reject stale input and media replies. A bounded update journal prevents a slow viewer from accumulating unlimited DOM updates; overflow causes a new snapshot. Media and WebGL have separate replay journals because their browser objects cannot be reconstructed from DOM alone.

The viewer's calls (updates, input, lifecycle and media/WebGL replies) go over one WebSocket as request/answer pairs, falling back to HTTP long polling and JSON POSTs when the socket cannot open ([transport options](viewer.md#listener-and-access)). Both transports call the same viewer state, so gating, ordering and backpressure rules do not depend on the transport. The service accepts IPv4 loopback connections, validates Host and Origin, and requires a random token. The token authorizes input and stop as well as viewing.

## Document navigation

A runtime's document global and origin are fixed at startup. For another document, the driver fetches the destination, launches a new runtime and switches the viewer after it is ready. By default the API process that fetched the document keeps its bytes, and the new runtime takes them once over its direct channel; the driver sees the status, headers and the document's head, and makes its decisions from those. Once the new runtime is ready, the driver shuts down the old runtime and its API processes. Same-document history changes keep the current runtime. If the destination requests another navigation during startup, the driver holds that request until the destination becomes the current page, then handles it normally. Immediate script redirects therefore retain history and storage state through the same commit path.

The first document and a new window's first document load the same way. Because no old document exists to keep, the driver waits until the runtime reports the take; if the take fails, the run ends as a failed document fetch does. `MRT_DIRECT_DOCUMENT=0` makes the driver write each document to a file instead. Frame documents always go through a file.

The driver preserves session history and per-origin sessionStorage, while native persisted stores carry cookies and supported storage across document changes. Toolbar Back/Forward commands traverse that runtime history through ordered input. Cross-document traversal reloads the URL as GET; there is no back-forward document cache or form-body resubmission.

During a load, input and history controls are disabled. Failed or refused destinations retain the old document and show a notice. New windows and non-HTML destinations do not open ordinary-browser fallbacks. See [viewer operation](viewer.md#navigation-and-history) for limits.

## Hibernation and memory

When the viewer disconnects and its lease expires, the runtime can discard rebuildable frame and style data while retaining DOM and JavaScript state. Attachment wakes it and rebuilds the required layout. Existing timer rules still apply while detached; detachment is not equivalent to terminating the page. Media promises tied to a lost browser backend are rejected, and supported media state is reconstructed when another viewer attaches.

The system still uses a browser to display a page. Memory comparisons must account for the runtime, API processes and viewer browser, rather than assuming the runtime's own memory equals the entire cost. [Measurement tools](measurements.md) explain the comparison paths.

## Other execution modes

`NO_FIREFOX=1` runs finite standalone measurements without an attached viewer. HTTP viewer mode keeps the runtime on its real clock until the service is stopped. Both use the native API process for supported services. Headless-only runs use Python forwarding by default.

Firefox bridge mode starts a Marionette-controlled Firefox and forwards selected calls to a privileged browser tab. It is used for reference comparisons and services unavailable natively. Standalone use supplies its own desktop environment by default. An explicit API_ENV recording is optional for comparisons and does not keep a bridge running.
