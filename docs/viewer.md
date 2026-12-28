# Viewer operation and limitations

Start with the [README quick start](../README.md#quick-start). This guide describes configuration, service behavior and current limits. Commands below run from the repository root.

## Launcher and profiles

Use `python3 tools/view.py URL` to open a single HTTP(S) site. It uses the built-in desktop environment and prints a tokenized viewer URL on a free IPv4 loopback port. The launcher starts no browser. Open that URL in an ordinary browser; Ctrl+C stops the service.

```sh
python3 tools/view.py https://en.wikipedia.org/wiki/Main_Page
python3 tools/view.py --port 8765 https://example.com/
python3 tools/view.py --profile /path/to/another-native-profile https://example.com/
```

The default native profile is `${XDG_DATA_HOME:-$HOME/.local/share}/mini-runtime/profiles/default`. It starts empty and does not import a personal Firefox profile. Native cookies, localStorage, IndexedDB and saved permissions persist in its `store/` directory across launches. Live page/JavaScript state, history and sessionStorage last only for the running service.

Each run writes captures, console/request logs and `report.json` under a new `${XDG_CACHE_HOME:-$HOME/.cache}/mini-runtime/sessions/viewer-*/` directory. The launcher prints the location; no generated state needs to be written into the repository. It ignores inherited benchmark mode/site/evaluator settings. `VIEWER_MEDIA_REPLAY_UNLIMITED` remains available as described below.

For an explicit comparison environment, use `--environment /path/to/recording.json`. Otherwise the built-in environment is used regardless of an inherited `API_ENV`. See [optional environment recording](build.md#recording-the-browser-environment). The sections below also show direct driver commands for benchmark and developer workflows.

### Profile already in use

`view.py` allows one running service per profile. If it reports `Profile already in use`, another service still holds the lock for that profile. Closing the browser tab, clicking **Disconnect**, or closing a page over MCP can leave that service running.

- To reconnect, open the full `VIEWER_URL` printed by the running service, including its token.
- To relaunch with the same profile, stop the existing service first. Press Ctrl+C in its terminal, or stop it through its service manager if it runs in the background. For a systemd user service named `tabbraid-viewer.service`, run `systemctl --user stop tabbraid-viewer.service`. Then run the launcher again and open the new `VIEWER_URL`. Your stored cookies and site data survive the restart.
- To run both services at once, launch the second one with `--profile /path/to/another-native-profile`. Each profile has its own cookies and site data.

### Runtime control

Both MCP modes start the viewer service before any page. An optional initial URL opens a page at launch. Omit it to start with an empty slot and use `runtime.open` to open a page. [MCP client setup](mcp.md)

- `tools/view.py --mcp [URL]` serves Streamable HTTP at `/mcp` on the viewer's loopback origin. Ctrl+C stops the service and releases the profile lock.
- `tools/view.py --mcp-stdio [URL]` lets the client launch the service and send MCP messages on its pipes. The launcher prints the browser viewer URL to stderr. Closing stdin stops the service and releases the profile lock.

The same operations are the driver's internal interface (`bench/runtime_control.py`). For the driver's own checks, `VIEWER_CONTROL=FILE` with `VIEWER_HTTP` (no launcher option) serves them on the standard-library frontend as `POST /control/<op>` with `Authorization: Bearer TOKEN` from the mode-600 FILE, where a tool failure is `{"error": ...}` with HTTP 200. The renderer's URL token is accepted at neither endpoint. `broker.execute` is only on `/control`; MCP's `runtime.open` and `runtime.close` also take an `operation_id`.

| Operation | Request | Result |
|---|---|---|
| `runtime.list` | `{}` | the open runtime (if any) with `runtime_id`, state, URL, PID and whether a renderer is attached; what became of the previous one |
| `runtime.open` | `url`, optional `viewport` | the new runtime and its frames once the document is ready (parsed, DOMContentLoaded); fails with `runtime_exists` while one is open |
| `runtime.close` | `runtime_id` | stops the runtime; the listener and renderer URL stay usable for another open |
| `page.info` | `runtime_id` | URL, state, viewport, renderer state and each frame's `frame_id` (`main` or an opaque child-runtime id) with its current `document_id` and `state`: its URL, title and history position (`can_go_back`, `can_go_forward`) as last read, at readiness and after each evaluation or action (a change the page makes later shows at the next one); and `injected`, whether a caller's script was admitted since the main document loaded ([MCP service](mcp.md#whether-a-script-was-sent-into-the-page)) |
| `page.read` | identity, optional `cursor` or `frame_ref`, `max_chars`, `timeout_ms` | the document's text, links, buttons, form fields and frames in page order, read by the helper's own code; no `operation_id`, and the outcome is not kept ([MCP service](mcp.md#reading-a-page)) |
| `page.evaluate` | `operation_id`, `runtime_id`, `frame_id` (default `main`), `document_id`, `script`, optional `args`, `timeout_ms`, `wait` | calls `script`, a function expression, once as `fn(args, context)` in that document's page realm and awaits a returned Promise; `result` is `{"kind":"value","value":...}` or `{"kind":"undefined"}` |
| `broker.execute` | `operation_id`, `runtime_id`, `frame_id`, `document_id`, `source`, optional `poll`, `timeout_ms`, `wait` | runs `source` (a function body returning a JSON string) in that document after the input accepted before it; with `poll`, a `{"pending": true}` result is polled until it settles |
| `page.click` | identity, `operation_id`, `target`, optional `button` (`left`, `middle`, `right`), `modifiers` | presses and releases the pointer at the centre of the target (see basic actions below) |
| `page.type` | identity, `operation_id`, `target`, `text` (1 to 1024 characters; a line break is Enter) | focuses the target if needed (caret at the end), then presses one key per character |
| `page.key` | identity, `operation_id`, `key` (one character, or `Enter`, `Backspace`, `Delete`, `Escape`, `ArrowLeft`, `ArrowRight`, `Home`, `End`), optional `modifiers`, `target` | one key, to the target (focused first) or the focused element |
| `page.scroll` | identity, `operation_id`, optional `target` (a scroll container; else the document), exactly one of `to: [x, y]` and `by: [dx, dy]` | the offsets before and after |
| `page.set_files` | identity, `operation_id`, `target` (a file input), `paths` (absolute paths) | gives the input files of this machine, from the folders named with `--mcp-files` only ([MCP service](mcp.md#give-a-page-files)); `result.value.files` has their `count` and `bytes` |
| `page.navigate` | identity (frame `main`), `operation_id`, `action` (`goto` with an http(s) `url`, `reload`, `back`, `forward`) | once the new document is ready, `result.value.document_id` is its id (with `previous_document_id`), or the same one for a navigation within the document; the call's own top-level `document_id` stays the document it was sent to |
| `page.diagnostics` | `runtime_id`, optional `cursor`, `limit` | console errors and warnings, uncaught errors and rejections, failed requests of the page and its frames, oldest first ([MCP service](mcp.md#page-diagnostics)) |
| `page.clear_history` | `runtime_id`, `document_id` (the main frame's), optional `timeout_ms` | drops the other history entries, sessionStorage of every origin, diagnostics and kept outcomes, and closes the windows the page opened; fails with `clear_incomplete`, naming what is left ([MCP service](mcp.md#clearing-what-earlier-documents-left)) |
| `operation.status` / `operation.cancel` | `operation_id` | the retained outcome, or cancels: a queued operation never runs; a started one is cancelled in the page (see below) and is not undone |

Every id is opaque and fresh: a new open gets a new `runtime_id`, a navigation a new `document_id`, and an operation on a replaced document fails with `stale_document` or `document_changed`. Control commands and the renderer's input share one order. Control never attaches, so a viewer tab stays connected; a hibernated page wakes for a command (logged as woken by `control`) without becoming visible, unless the service was started with [`--mcp-keep-visible`](mcp.md#keep-a-page-visible-while-tools-use-it). Bounds: 64 pending operations (4 MiB of sources), 8 asynchronous, 128 KiB per source, 1 MiB per result, deadlines of 1 to 60,000 ms (default 10,000) from admission; 32 finished outcomes are kept for up to 5 minutes.

**page.evaluate.** `args` is JSON data (at most 256 KiB encoded); it reaches the function as a copy and is never spliced into code. A value must be JSON data: null, booleans, strings, finite numbers (-0 becomes 0), dense arrays and plain objects (own enumerable data properties), nested at most 64 deep and at most 1 MiB encoded. Anything else is an error, never dropped or converted: `undefined` below the top, functions, symbols, BigInt, NaN and Infinity, cycles, getters, sparse arrays, nodes and other objects such as `Date` or `Map` (`unsupported_value`), or too big or deep (`result_too_large`). No `toJSON` or getter runs. A syntax error is `script_error` in phase `compile` (nothing ran); a throw or rejection is `script_error` in phase `execution`. `context` has `operation_id`, `onCleanup(fn)` (up to 64 handlers, run when the evaluation settles, is cancelled or times out), `signal` (aborted on cancellation), `cancelled`, `ref(node)` (an opaque reference to a node of this document) and `node(ref)` (the node, or a `stale_node` error when it was dropped or is no longer in the document; a document keeps its latest 1024 references, one given again counting as new). Same-origin iframes of the page's own runtime have no `frame_id`; reach them from their parent's document (`page.read` reads them by `frame_ref`). The page realm is not isolated: the helper uses built-ins captured before the page's scripts ran, but a proxy's traps run while its value is read.

**Basic actions.** "Identity" is `runtime_id`, `frame_id` (default `main`) and `document_id`, as for `page.evaluate`. A `target` is exactly one of `{"selector": css}` (matched in that document, not into frames or shadow trees; it must match one element) and `{"node_ref": ref}` (from `page.read` or `context.ref`; `page.read` also gives references inside same-origin frames without a `frame_id`, [how they behave](mcp.md#child-frames)). The action runs in the runtime's document as input, among the renderer's input in one order, with or without a renderer: a click is pointer and mouse over/move, then `pointerdown`, `mousedown` and the focus they move in one input task, then `pointerup`, `mouseup` and `click` (or `auxclick`) in the next, and a right click has a task for `contextmenu` between the two, as Firefox on Linux does; a key is `keydown`, `keypress` (a character or Enter), `beforeinput`, the edit, `input`, `keyup`, each key its own input task. A cancelled `pointerdown` skips the mouse events, a cancelled `mousedown` moves no focus, a cancelled `keydown`, `keypress` or `beforeinput` stops the edit. The events are trusted; no user activation is given, and a navigation an action starts is not a user one. Default actions: the focus, a checkbox's or radio's toggle (back if `click` is cancelled) with `input` and `change`, a label's control, a link, a submit button, Enter's implicit submission, Enter or Space on a button. Typing edits text inputs (text, search, url, tel, email, password, number) and textareas at the selection, and an editing host's text at a caret or a selection within one text node; Enter in an editing host inserts a `<br>` (Firefox would split the paragraph), and an edit across nodes is refused (`unsupported_edit`). A text control the action focuses gets its caret at the end: no text position is hit-tested. A chord (ctrl, alt, meta) fires its key events only (`default_action` says so); Tab and the up/down arrows are refused (`unsupported_key`). `<select>`, colour and date inputs are refused (`unsupported_target`): set them with `page.evaluate`. A file input is refused too: give it files with `page.set_files`. A target that is hidden or cannot be scrolled into view (`target_not_visible`), covered at its centre (`target_obscured`), disabled, read-only, not focusable or not a scroll container fails before any event. The result lists the events fired with whether each was cancelled, the target's and the focused element's value, selection or text afterwards, the page's URL, title and history, and `navigation_pending` when an action started a navigation; an action ends at the step that starts one (`stopped: "navigation"`). `page.navigate` fails with `no_history_entry`, `navigation_failed` (the load failed; the document stays) or `navigation_refused` (a cancelled `beforeunload`, or a reload that [would send a form again](#reloading-the-answer-to-a-form)); its deadline can pass while the destination loads, and the navigation may then still commit. With a renderer attached, an action's edit reaches the viewer tab as a change of the page's, and the owner's next key there is merged with it, not applied twice.

**Cancellation and runaway scripts.** Cancelling a started operation, or reaching its deadline, asks the page to stop: cleanup handlers run, the signal aborts, and the operation ends `cancelled` or `deadline_exceeded` with `execution_state: "started"`; the page keeps running. A command the runtime took must also answer within 1 second (one synchronous turn), and a cancellation must be answered within 1 second. A runtime that cannot answer (an endless loop, a flood of microtasks, a trap that never returns) is killed with its child-frame runtimes: the operation ends with `execution_state: "runtime_terminated"`, the page's state is lost, `runtime.list` reports the previous runtime as `terminated`, and nothing is reopened or replayed. The service keeps answering throughout; open the page again to go on.

## Choosing files for a page

Click a page's file input, or its own upload button, and your browser's file picker opens. The page gets the files as in Firefox, with an `input` and a `change` event; closing the picker without a choice gives `cancel`. Several files, a folder (`webkitdirectory`), an input's `accept` filter and dropping files on the input work too.

- **The Choose files button** in the toolbar stays while the page waits for a choice. Press it when no picker opened: browsers open one only shortly after a click, so not after a reconnect, for example.
- **Limits.** One choice can hold 64 MB and 4096 files. The page gets nothing from a larger one, and the status line says so.
- **Where the files go.** Their bytes go over the viewer's connection to the page's runtime and stay in its memory while the page keeps them. In a [restricted session](#restricted-browser-sessions) you can choose files too; the page can send them only to the approved origins.
- **Agents open no picker.** `page.click` refuses a file input, and a click by an agent on a page's upload button opens nothing. An agent can give an input files with `page.set_files`, from folders you name when you start TabBraid ([how](mcp.md#give-a-page-files)).
- **After Back or a reload** the page's inputs have their files again, as in Firefox. Meanwhile the bytes are in files beside the session's logs that only your user can read. They are removed when the service stops, with `page.clear_history`, or earlier when newer files need the room (256 MB for a tab). Files over 64 MB in one input are not kept.
- **Dropped files and folders** also fill the input's `webkitEntries`; a choice in the picker does not, as in Firefox. A dropped folder is read whole, and counts toward the limits with all its files and folders.

## Copy, cut and paste

Copy, cut and paste in the page as in any other page, with the keyboard or the browser's menu. The page gets the `copy`, `cut` and `paste` events with their data, also images and files, and can set what is copied.

- **When a page wants to read your clipboard** without a paste, a bar above the page asks you. Press **Allow**, which works after a second, or **Don't allow**. Firefox may then show its own **Paste** button; press that too.
- **A page can write your clipboard** only within 5 seconds of your last click or key in it, as in Firefox. If the browser refuses, the status line says so: click the page and copy again.
- **An agent's click does not count as yours,** so it lets a page neither write your clipboard nor ask to read it. Only you can press **Allow**.
- **Limits.** One paste can hold 64 MB. The page gets no data from a larger one, and the status line says so.
- **A page can stop a copy or cut,** as in Firefox. The viewer waits for the page's answer first, at most a second. If you press a key or click before that, or the page is busy for longer, your copy is made without it.

## Reloading the answer to a form

When a page, or a frame in it, is the answer to a form that was posted, a reload sends the form again. That can repeat an order, for example. So a bar over the page asks you first:

- **Send again** sends the same form and shows the new answer.
- **Cancel** leaves the page as it is.

The page goes on running while the bar is there. Leaving the page removes it.

- **Agents cannot agree for you.** `page.navigate` with `reload` fails with `navigation_refused` on such a page, and no question appears. If an agent clicks a page's own reload button, the question goes to you.
- **Where the form's data is.** In a file beside the session's logs that only your user can read, passwords included. It is removed when the service stops, or earlier when newer answers need the room. After that, or for forms over 64 MB, the page cannot be reloaded this way, and the status line says so.

## Page scripts that never return

A page script that has run for 10 seconds (Firefox's `dom.max_script_run_time`; time spent waiting for the network or a worker is not counted) no longer runs unseen:

- With a viewer attached, the status line says how long the script has been running and a **Stop script** button appears, before the first copy too. The script goes on until you press it. Firefox shows its notice only after you click or type; the viewer shows it at once.
- With no viewer attached there is nobody to ask, so the script is ended after 30 seconds.

Stopping ends that script and, as in Firefox, every other script of the same document: its timers, listeners, promises and scripts still to load do not run again. The page stays on screen, its links, forms and scrolling work, and the status line says that its scripts were stopped. Press **Reload**, or go to another page, to run scripts again. The console gets Firefox's line, `Script terminated by timeout at:` with the stack.

- Frames are separate: stopping a frame's script leaves the page around it running, and the other way round.
- A stopped worker is closed, and its page goes on. Firefox has no such limit for workers.
- `page.evaluate` still works on a stopped page.

Ctrl+C, SIGTERM or closing the session ends a runtime whose script does not let it answer within 5 seconds; the report then says so instead of holding measurements. If the service itself is killed, its runtimes exit about 2 seconds later.

## Environment and stores

For a finite run without a viewer:

```sh
NO_FIREFOX=1 \
  ONLY=example EXTRA_SITES='{"example":"http://localhost:8000/page.html"}' \
  MINI_OUT=mini_realsites_standalone.json python3 bench/mini_realsites.py
```

Serve a local source URL first; live sites need no local source server. By default, standalone mode uses a built-in mini-runtime desktop environment with a 1280x720 initial viewport, fixed navigator/screen values, English language preferences and no touch input. The HTTP viewer updates the runtime viewport on attachment. No installed Firefox, automation packages or recording is required. The profile covers insecure, secure and secure-plus-isolated contexts, while the page URL and response headers determine the actual context.

For Firefox compatibility comparisons, explicitly set `API_ENV=/path/to/recorded-env.json` to use a recording containing `entries` and `viewport`. Invalid recordings or missing contexts fail without fallback. Unset `API_ENV` to use defaults; standalone mode never selects recordings automatically. See [optional environment recording](build.md#recording-the-browser-environment).

`REALSITES_PROFILE=/path/to/profile` selects the Firefox profile used to seed native stores. Cookies, localStorage, saved permissions and supported IndexedDB databases are copied into partitioned API stores. The profile is read without starting Firefox; subsequent API writes do not update it. A fresh direct harness run recreates its stores, while navigation and API-process restarts within that run retain persisted data. The user-facing launcher instead keeps native stores in its profile across launches. Use distinct `MINI_DIR` and `MINI_OUT` values for runs whose artifacts you want to keep.

Standalone and HTTP viewer modes require `API_PROCESS=all`, which is their default. They cannot be combined with `INTERACTIVE`, `RENDER`, phone mode (`MRT_ADB`) or `API_ENV_CHECK`. Firefox-only frame bridge operations and other unavailable services fail explicitly. Reports include `unsupported_ops`, `firefox_started: false` and `bridge_tab: {"made": false}`; unsupported requests cause a nonzero driver exit status.

### Native services and limits

| Service | Current behavior |
|---|---|
| Network | Fetch, XHR, script loading and WebSockets use the API process with the original page's cookies and policy checks. Fetch/XHR preserve binary response bytes even under text MIME types. In HTTP viewer mode, asynchronous fetch/XHR, and a worker's `importScripts` and synchronous XHR, use completion jobs so input stays responsive during slow responses. Replies arrive as complete bodies; progressive streaming is not implemented. Jobs have a 120-second deadline, a 16 MiB body limit (none for those two of a worker) and a 16-job bound. |
| Storage | Partitioned SQLite stores provide cookies, localStorage and native IndexedDB. Supported profile IndexedDB data is imported once per origin and partition; the store is not shared with the browser afterwards. Quota, durability, locking, worker lifecycle and full API parity remain incomplete. |
| Images | PNG, JPEG, GIF, WebP, BMP, ICO, AVIF metadata and SVG intrinsic sizes are supported. Raster sizing uses metadata rather than decoding all pixels. Displayed images still load separately in the viewer browser, unless the launcher has [`--proxy-resources`](#fetch-display-resources-through-tabbraid-opt-in). Some intrinsic-size and painted-image behavior remains incomplete. |
| Permissions | Saved profile decisions, inherited host decisions and relevant default preferences seed API answers. Queries do not create grants or display original-site prompts in the viewer. Storage estimates cover localStorage payloads, not total browser quota usage. Frame policies, permission-change events and quota accounting remain incomplete; the origin-private file system (OPFS) is unavailable. |
| WebGL | Real OpenGL ES contexts execute in the API process, including while detached. The viewer replays a bounded command journal to display the result. Native calls do not depend on viewer attachment; detached execution is not a black-pixel dummy in this mode. |
| Media | Plain standalone mode has no playback decoder and reports negative media capabilities. HTTP viewer mode uses the attached browser's codecs, media elements and MediaSource backend. A document's capability checks made before any viewer has attached to it are answered from the native profile's `store/media-types.json` (the answers its viewers' browser gave before) or, for a type not there, wait for the first viewer, which answers them, [for a limited time](#media-type-queries-before-a-viewer); after that, capabilities are negative while detached. A wait holds the page's script, so its whole startup waits with it (Instagram's, task 9a0d7). Backend changes invalidate runtime caches. A media element outside the document (an `Audio()` object, or a detached clone a player uses to test the autoplay policy) plays in a detached element of the viewer's copy document, so the browser's autoplay policy settles its `play()`; one with a MediaSource does not play until it is in the document. |

## Local demo service

The [README quick start](../README.md#quick-start) opens live Wikipedia. For a synthetic local page, first serve the demonstration page in another terminal:

```sh
python3 -m http.server 8000 --bind 127.0.0.1 --directory bench/http-viewer
```

Then start the viewer service from the repository root:

```sh
python3 tools/view.py http://localhost:8000/demo.html
```

Open the complete printed `VIEWER_URL`, including its token, in an ordinary browser. The launcher chooses a free loopback port; use `--port 8765` for a fixed port. Ctrl+C stops the runtime and writes the report into the printed session directory. Stop the local page server separately with Ctrl+C.

A page's thread that waited 1 s in all for TabBraid's other processes, within about 5 s, leaves a `bridge-slow` line in its log in the session directory (`page*.log`; a frame's log has the frame's). Until such a wait ends the page runs no timer, input or IndexedDB event, and `performance.now()` leaves the time out. The line has the wall-clock time, the thread (`page`, or `mrt-worker` for a worker), the time per kind of request and the longest one with its address, without its query:

```text
bridge-slow 1766620000.123 page waited 8004 ms of 8004 ms: fetch 8004 ms in 1; longest fetch 8004 ms https://example.com/data.json
```

<a id="media-type-queries-before-a-viewer"></a>A media type query (`canPlayType`, `isTypeSupported`) made before any viewer has attached waits for the first viewer, unless the profile has the answer from an earlier one. The page runs nothing else meanwhile. The wait ends without a viewer:

- after 60 seconds;
- 5 seconds after an MCP command, such as `page.evaluate`, `page.navigate` or `runtime.open`, began to wait for the page;
- at once if the query comes from a command's own script.

The page then hears that the type does not play. After either of the first two, later queries and later pages do not wait until a viewer attaches. A page that asked before the viewer came may need **Reload** to play. The launcher says when a wait starts, `bridge-slow ... page waits for the first viewer: mediaType ...`, and when it gives up, `bridge-slow ... no viewer came: ...`.

Click, type and scroll in the viewer. Close its tab or use Disconnect, then open the same URL again: the current document's runtime, JavaScript state, form state and scroll position survive. Each attachment replaces the previous active viewer. A disconnected viewer's lease expires within five seconds; the runtime hibernates under its existing timer rules and wakes on attachment. A started page is visible while its first viewer comes, for up to 60 seconds, as a tab opened to be seen: hidden from the start, a page puts off the work it does for a visible document until the viewer has already shown it (Instagram's post-load reset to the top then undid the owner's first scroll, task 9a0d7). With `--mcp-keep-visible`, MCP page tools also keep a page without a viewer visible while they use it ([MCP service](mcp.md#keep-a-page-visible-while-tools-use-it)).

Snapshots include DOM/shadow trees, adopted stylesheets, CSSOM edits, CSS highlights, form state and scroll position, followed by incremental updates. Input waits for snapshot, viewport and scroll synchronization. Accepted input runs before a replacement snapshot, including its handlers and microtasks. Slow viewers resynchronize after the bounded update journal overflows (128 batches or 16 MiB of updates after the snapshot, enough for the 8 MiB of media segments the runtime sends before the viewer answers, as base64; the snapshot itself, which can carry a large media replay, is not counted). Input the viewer sent before it heard of a resynchronization is still taken; capture then pauses until the new snapshot is applied. If page execution falls behind, the viewer shows **Processing input** and pauses new input before its queue fills. It resumes automatically after queued input reaches the runtime, preserving the connection and accepted events. The browser also pauses immediately when a synchronous event burst fills its local batch, including pointer entry into deeply nested content; resuming does not send that entry again while the pointer rests there. Reload the viewer tab to load updated viewer JavaScript.

Page scripts execute in the runtime. The viewer renders a sandboxed copy with page scripts disabled. Firefox and Chromium disable them by the frame's `sandbox` and by the Content-Security-Policy of `/frame`. WebKit (Safari, and every browser on an iPad) would also stop the viewer's own input listeners in such a sandbox, so there the frame gets `allow-scripts` and the Content-Security-Policy alone disables page scripts. A proxy in front of the viewer must therefore pass that header on, for `/frame` and for `/media/`. Its document keeps the service's origin; it never acquires the source site's privileges. Linked images and styles load using the viewer browser's resource policies and cookies, separately from the API process. The viewer draws the page's 2D canvases itself, but the page cannot read their pixels back. In Chromium a large animated canvas shows fewer frames, and an image of another site that does not allow CORS is left out of the canvas.

Frames whose documents run in the page's runtime are shown with those documents. This covers same-origin frames, frames of another origin of the same site, `srcdoc` frames, `about:blank` frames and frames nested inside them. Each one is a frame of the sandboxed copy, so page scripts stay disabled there too. Clicks, typing and other input inside a frame reach the frame's own window in the runtime, and its audio and video play in the copy as the page's do (Dailymotion's player is such a frame). A frame of another site runs in a runtime of its own and is shown in the copy too, with input and media. It starts with its element's name as `window.name`, as in Firefox; Google's SafeFrame ads read their content from it. A frame whose `sandbox` attribute lacks `allow-same-origin` has an opaque origin, as in Firefox: no cookies or storage, and no access to the page. The other restrictions of `sandbox`, such as blocked scripts, are not enforced. Scrolling inside a frame, WebGL in frames, and frame navigation from the viewer are not supported.

### Ad frame pilot (opt-in)

`--frame-ad-rules FILE` holds back ad frames until they are needed. It is off unless the launch names a file of reviewed rules:

```json
{"rules": [{"id": "doubleclick", "host": "doubleclick.net"},
           {"id": "example-ads", "host": "example.com", "path": "/ads/"}]}
```

Rules match the destination URL of an embedded frame. Set `host` to a lowercase hostname. It matches the host itself and its subdomains, so `doubleclick.net` matches `ad.doubleclick.net`. Use the optional `path` to limit the rule to a URL path prefix. The launcher refuses a file with unknown keys, wildcards, schemes or ports.

A matching `iframe` (or legacy `frame`) waits when its destination is HTTP(S) and of another site than the page that embeds it. While it waits, nothing is requested and no frame runtime starts. The copy shows its empty `about:blank` placeholder, and the viewer's browser never fetches the source itself, because the copy's frames carry no `src`. The frame loads when it comes within 600 px of the viewport, or when you click it. Page script cannot release it: its own `click()` does nothing, and reading `contentWindow` or `contentDocument` returns the placeholder without loading. These frames load at once as usual: an iframe with `loading="eager"`, a frame of the page's own site, a `srcdoc` frame and any frame no rule matches. `loading="lazy"` keeps its standard behaviour. Each decision is a `frame-policy` line in the runtime's console log, with the rule or the reason it did not apply, what asked, and what happened. The same policy applies to legacy `frame` elements in a `frameset`.

Add `--frame-ad-expanded` (with `--frame-ad-rules`) to try a wider policy. It is off by default and is not ready to be turned on by default (see the known problems below). On top of the rules it also holds:

- **Hidden frames** (`reason=hidden`): an HTTP(S) frame of another site that is `display: none` (`cond=display-none`), or at most 1 × 1 px and more than 600 px from the viewport (`cond=tiny`). The check runs when the frame's runtime would start, after layout, so visible frames start as early as before. A held hidden frame does not delay the parent's `load` event. It loads when it gets a larger box or comes near the viewport (`by=visible`), when page script reads its `contentWindow` or `contentDocument` (`by=access`, so a hidden helper frame the page talks to still loads), or when you click it. A frame whose content the page read before that check is never held.
- **Frames of an ad's runtime** (`reason=ad-runtime`): every HTTP(S) frame created inside a frame that a rule matched, held or not, and inside those frames' own frames, whatever their site. The log line carries the inherited rule. These frames load as rule-matched ones do: near the viewport of the ad frame's runtime, or on a click.

Not held: frames of the page's own site, iframes with `loading="eager"`, frames inserted while the page is hibernated, and a frame that was just released.

Known problems, both opt-in only:

- A hidden helper frame that the page waits for in any way other than reading its content stays held for good. This covers a page that talks to it only from its `load` handler (`frame.onload = () => frame.contentWindow.postMessage(...)`) and a helper that posts to the page first. Seen live: Google One Tap's hidden prompt frame on Pinterest, and Stripe's hidden IBAN and iDEAL fields until they are shown. The fixture is `bench/http-viewer/frame-ads-handshake.html`.
- With the rules on, with or without the expansion, Yahoo's masthead ad and most right-side ads are not drawn. GPT's SafeFrame containers are held, and they are not resized to a creative after their release.

The Google homepage is a quick check that the pilot leaves a page without matching frames alone. Across three fresh-profile runs per mode with the reviewed rules, the policy deferred zero frames. Median runtime memory (PSS) was 99.9 MiB with the pilot off and 100.3 MiB with it on. CPU time was 0.71 s in both modes. The check covered startup on the homepage before entering a search.

### Scripted frame policy (opt-in)

`--frame-policy-script FILE` lets you decide frame loading with your own JavaScript. It is off unless the launch names a file. It works alone or with `--frame-ad-rules` and `--frame-ad-expanded`; those built-in rules decide whenever the script does not. The file must be UTF-8 and at most 64 KiB, and it must define a function `decide(facts)`. [`bench/frame-policy/reviewed-rules.js`](../bench/frame-policy/reviewed-rules.js) is an example: it holds the same frames as `bench/frame-ad-rules/reviewed.json`. Measured with that file, a script decision costs about 12 µs, and each runtime process spends about 0.3 MB on the script's global.

```js
function decide(facts) {
  if (facts.phase === "navigate" && facts.crossSite && facts.host.endsWith(".doubleclick.net"))
    return { decision: "defer", label: "doubleclick" };
  if (facts.phase === "geometry" && !facts.geometry.box && !facts.contentRead) return "defer";
  return "pass";
}
```

**Where it runs.** Each runtime process runs the script once at startup in a JavaScript global of its own. That global has only the standard ECMAScript objects (`JSON`, `Math`, `Date`, `RegExp`, `Map` and so on). It has no DOM, `URL`, `fetch`, timers, console, files, profile or access to the page's script, and it is set up before any page script runs. Values cross in both directions only as JSON text, so the script cannot hold a reference to anything of the page. It may keep its own state between calls in one process; each frame runtime has its own copy.

**When it is asked.** For each HTTP(S) navigation of an `iframe` or legacy `frame` that comes from the element's attributes, at two points:

| Phase | When | What the script can do |
|---|---|---|
| `navigate` | The frame is inserted, or its `src` changes (`trigger` is `insert` or `attribute`). No layout yet, so `geometry` is `null` | `defer`: hold it until it nears the viewport or you click it, as a rule-matched ad. `load`: start it now; the geometry check is skipped |
| `geometry` | Only for a frame of another site that the script neither loaded nor held in the navigate phase, at the refresh tick that would start its runtime, after layout | `defer`: hold it. A frame without a box or at most 1 × 1 px out of view waits as a hidden frame does: it loads when it gets a larger box or nears the viewport, when page script reads its content, or on a click. Any other frame waits for the viewport or a click. `load`: start it |

It is not asked about frames that standard rules or the page already decide: `loading="lazy"` iframes keep the HTML lazy-loading behaviour, `loading="eager"` iframes load at once, and `srcdoc`, `about:blank`, `javascript:` and `data:` frames load as usual. It is also not asked again about a navigation that a release started, or about frames inserted while the page is hibernated (at the geometry check). It is asked about frames of the page's own site, which the built-in rules never hold, so a script can hold those too.

**Facts.** One plain object per call:

| Field | Value |
|---|---|
| `version` | `1` |
| `phase`, `trigger` | as in the table above; `trigger` is `geometry` in the geometry phase |
| `url`, `host`, `path`, `site` | the resolved destination, its host name, its path, and its site (scheme and registrable domain) |
| `embedder` | `{ origin, site }` of the window that embeds the frame |
| `crossSite` | whether the destination's site differs from the embedder's (always `true` for an opaque embedder) |
| `element`, `loading` | `iframe` or `frame`; the author's `loading` value: `auto` or `lazy`/`eager` (only `auto` reaches the script) |
| `geometry` | `null` in the navigate phase; else `{ box, width, height, nearViewport }`: whether it has a layout box, its border-box size in CSS px, and whether it is within 600 px of the viewport |
| `contentRead` | whether page script has read its `contentWindow` or `contentDocument` |
| `adRule` | the `--frame-ad-rules` rule that matches the destination, or `null` |
| `adRuntime` | the rule inherited from an ad frame this window is inside, possibly in another runtime, or `null`. Only a `--frame-ad-rules` match marks a frame as an ad: a frame the script held is not, so without rules this is always `null` |
| `builtin` | what the built-in policy would decide: `{ decision: "load" \| "defer", reason }` |

**Answers.** `"load"`, `"defer"` or `"pass"`, or `{ decision, label }`, where `label` (1 to 64 letters, digits, `.`, `_` or `-`) names the decision in the log. `pass` leaves the decision to the built-in policy. So does any failure: another value or key, a thrown exception, or a run over the time budget. Without `--frame-ad-rules`, the built-in policy loads every frame at once.

**Budgets.** Each call may run for 5 ms and the script's top level for 100 ms. At the deadline the run is stopped, which the script cannot catch. After three overruns in a process, the script is off there for the rest of the session. A script that fails to compile or defines no `decide` is off from the start. Memory is limited only by the runtime's JavaScript heap. What the script keeps between calls stays allocated, even after the script is off.

**Log.** The `frame-policy` lines of the [ad pilot](#ad-frame-pilot-opt-in) record each decision. A script decision has `reason=script` and the label as `rule=`, for example `frame-policy defer reason=script rule=doubleclick trigger=insert frame=iframe id=ad url=...`. When the built-in policy decided instead, the line carries `script=pass`, `invalid`, `error`, `budget` or `off`. The first exception message and the reason the script is off each appear once per window as `frame-policy script-error message="..."` and `frame-policy script-off message="..."`.

Precedence, highest first: standard lazy loading; `loading="eager"`; the script's `load` or `defer`; the built-in rules (`--frame-ad-rules`, then `--frame-ad-expanded`). Without `--frame-policy-script` nothing changes.

### Fetch display resources through TabBraid (opt-in)

By default the browser that shows the viewer loads the page's images, stylesheets and fonts itself, straight from the page's site and from any other site they come from. Only media, and the images and stylesheets a site refuses to it, come through TabBraid. In Chromium that includes every image that a 2D canvas draws and whose server does not allow CORS, also one of the page's own site. With `--proxy-resources`, the browser sends no request to the page's site or any other, and does not look up or connect to their hosts:

```sh
python3 tools/view.py --proxy-resources https://en.wikipedia.org/wiki/Main_Page
```

The copy then loads every display resource from the viewer service. TabBraid fetches each one through its API process as the page would: with the page's origin, referrer and referrer policy, cookies, CORS and Cross-Origin-Resource-Policy checks. This covers:

- `<img>` `src` and `srcset`, `<picture>` sources, `<input type="image">`, video posters and `<track>` files
- SVG `<image>`, `<feImage>` and external `<use>` references
- stylesheet `<link>`s and their `@import`s, at any depth
- `url()` and `image-set()` in `<style>`, `style` attributes, edited and adopted sheets, including background images and `@font-face` fonts
- images that a 2D or WebGL canvas draws
- all of the above in mirrored frames and shadow trees, as the page has them now and as it changes

Audio and video keep the [media path](#media-and-replay-quota) (Range requests, MediaSource). Other `<link>`s (preload, prefetch, preconnect, icon) lose their `href` in the copy, so they load nothing.

Links (`<a>`, `<area>` and SVG `<a>`, in frames and shadow trees too) keep their targets, but without a host the browser could contact: a link to `https://example.com/page` has the `href` `about:blank#https://example.com/page` in the copy. Otherwise Firefox would look up every link's host as the copy loads and open a connection to it when a link is hovered, focused or pressed. Clicks, Enter and middle clicks still go to the page in TabBraid, which follows the link as before. The status bar shows the target after `about:blank#`. A middle click opens no tab in the browser, and the browser's own "Open Link in New Tab" opens `about:blank`. Page styles that select links by the start of their `href` (`a[href^="https:"]`) no longer match in the copy; those that match a part or the end (`*=`, `$=`) still do. The copy's frame also turns DNS prefetch off (`X-DNS-Prefetch-Control: off`). The copy's frame gets a Content-Security-Policy that allows only the service's own origin, `data:` and `blob:`. A URL that TabBraid did not rewrite therefore fails to load, as a refused load, rather than going to the site. A resource the page's site refuses, or that fails, shows the browser's normal load failure.

The service accepts these resource URLs only while a viewer is attached, and only for the current document. A reconnect gets new ones with its snapshot. Without the option nothing changes. The `report.json` `viewer` section counts `proxy_contexts`, `proxy_requests`, `proxy_refused` and `style_rewrites`.

Limits: each resource is fetched whole (32 MiB at most) and kept in memory while it fits the service's 64 MiB budget. There is no HTTP cache, so a reconnect fetches the resources again. CSS mask, filter and clip-path references to other files are rewritten as images. A stylesheet's own `@charset` other than UTF-8 is passed through byte for byte, but its URLs are read as Latin-1.

### Wikipedia interactions

Watch the [Wikipedia session demo](assets/README.md#wikipedia-session-demo) for browsing and search, closing the viewer tab, and reopening the same viewer URL with the unfinished search preserved. Keep the service running while the tab is closed; stopping it ends the live session.

From the [quick start](../README.md#quick-start), search for **Quicksort**, open its animated sorting image, and click the top-right **X**. Closing the enlarged image returns to the article while keeping the same runtime. Repeated image open/close cycles are validated.

Wikipedia search stays visible when its search widget initializes and supports typing and suggestions. Initial replacement of the static search field can require a second click before typing. More generally, page-requested focus changes do not yet reach the viewer.

After rebuilding the runtime, stop the old service with Ctrl+C, rerun `python3 tools/view.py URL` and open the newly printed viewer URL. Disconnecting and reconnecting retains the running executable. A service restart keeps native profile stores but starts fresh live page state.

### YouTube interactions

Searching **work music** and opening the first video has been checked with advancing playback and a subsequent **focus music** search. Rebuild and restart the service to use the selector performance fix; reconnecting alone keeps the old runtime executable.

Longer playback stops once the default media replay retention quota (32 MiB, 10,000 commands; see below) is used up: appends are then refused and the player shows an error, typically after about a minute of video. Launch with `VIEWER_MEDIA_REPLAY_UNLIMITED=1` to lift it. Separately, some runs stall at the end of their initial 60-second media buffer even with the quota lifted; that cause is still unknown. The short playback check above does not establish uninterrupted long-video playback.

Reloading the viewer tab, or opening the viewer URL in a new tab, while a YouTube video plays keeps it playing on the same live page. The sound stays off until you click the page (see [Media and replay quota](#media-and-replay-quota)).

Starting the viewer directly at a YouTube watch URL plays after one click on the player: the page's codec checks wait for the first viewer ([up to 60 seconds](#media-type-queries-before-a-viewer)) instead of hearing that nothing plays. After a search the results appear, but the status line and Back still show the home page.

### Navigation and history

Links, forms, `location` assignments, reloads and history traversal can load another document. The driver loads it into a new runtime and switches the viewer after it is ready. Same-document history changes keep the runtime. The service URL and sandbox frame stay on the viewer service throughout.

Fragment links such as `#Algorithm` scroll to the matching element ID or legacy named anchor. URLs opened with a fragment start at that target; encoded IDs and repeated clicks on the same fragment work too. An empty `#` or unmatched `#top` returns to the page start. Same-document Back/Forward restores saved scroll positions unless the page requests manual restoration. Nested scroll containers, CSS scroll offsets and text-fragment directives remain unsupported.

Use the toolbar's **Back** and **Forward** buttons to traverse runtime history. They show actual history availability and stay disabled while synchronizing, loading, disconnected or waiting for a command. Reconnect restores their state. The browser's own Back/Forward buttons and Alt+Left do not control runtime history. Older running runtimes leave the toolbar controls disabled until their service/runtime is restarted with the new executable.

The toolbar's **Reload** button loads the current page again, from any place in its history. Use it to run a page's scripts again after [Stop script](#page-scripts-that-never-return). It keeps the history position, cookies and storage. As in Firefox, form-associated custom elements get back the state they saved with `ElementInternals.setFormValue()`, on Reload, Back and Forward; the values of other form controls are not kept. The page is always requested with GET, so a submitted form is not sent again, and the scroll position is not restored. The browser's own reload button only reconnects the viewer to the same running page.

Failures or refused destinations keep the current document and show a reason on the status line. Downloads, non-HTML destinations, nested-frame navigation and a browser-style leave-page prompt remain unsupported. Cross-document history traversal reloads the URL as GET; it does not restore a back-forward cache, history state or a submitted form body. Cookies, localStorage, IndexedDB, permissions and per-origin sessionStorage persist across document navigation within the run.

### New windows and tabs

A link or form with `target="_blank"` (or a name no open window has), a Ctrl, Shift or Meta click on a link, and `window.open()` open a new browser tab. That tab shows a separate runtime page with its own viewer service on another loopback port; the original tab keeps its page running. Both pages use the same profile, so cookies, localStorage and IndexedDB are shared.

The viewer opens the tab empty ("Loading…") right after the click and loads the new viewer into it when the window's runtime is ready. If the browser blocks that tab, the toolbar shows **Open window**; click it to open the tab. As in Firefox, a page can open a window only shortly after your click or key press (5 seconds), so `window.open()` from a timer long after any input returns `null` and the status line says "pop-up blocked".

`target="_blank"` links and forms, modified clicks, `rel="noopener"`/`"noreferrer"` and `window.open(url, name, "noopener")` give the new page no `window.opener`. Otherwise `window.open()` returns a window object, and the two pages can `postMessage` each other, set each other's location, and the opener can `close()` the window. A `javascript:` URL set this way runs only if both pages are of the same origin; otherwise nothing happens, as in Firefox. A window can navigate the page that opened it only if both are of the same site (the port does not matter), or if that page was itself opened by a page of the window's origin. Otherwise setting the location throws a `SecurityError`, as in Firefox, whether or not you clicked in the window. A page in a window can close itself with `window.close()`, which also closes its tab. A link with the same target name as a window the page opened navigates that window.

MCP clients can discover new tabs and subscribe to changes. Tool control covers the original runtime. [Open-tabs resource](mcp.md#subscribe-to-new-tabs)

Limits: the two pages always behave as cross-origin to each other (no direct DOM access, even for the same origin); `window.open()` without a URL (`about:blank`) is refused; window size and position features are ignored (every window is a tab). Closing a browser tab leaves its runtime running, as for the original page; every window ends when the launcher stops. Each window writes its session files to `window-<n>/` inside the session directory.

A document can temporarily have no root element, for example after `document.open()`. The viewer stays connected in this state, supports reconnect and toolbar Back, and displays content if the document is recreated later. Pages that rely on parser-time `document.write`, including enable-javascript.com, can still render blank because that API is incomplete; they should no longer leave the viewer stuck at **Synchronizing**. Restart the launcher after rebuilding to use the fix.

Google Images previews also require stylesheets in temporary HTML documents. This is supported locally, along with queue backpressure for busy page handlers. Live CSS rule declaration edits used to switch an already-open preview are also supported. Restart an existing service to load these changes.

### Google Search

To open Google from the repository root:

```sh
python3 tools/view.py https://www.google.com/
```

Search form submission and immediate startup redirects are supported. Isolated live searches have opened results on javascript.com, Wikipedia, MDN, W3Schools and web.dev and returned with toolbar Back. Google can instead redirect a search to its unusual-traffic verification page; reference Firefox on the same network has received the same check.

reCAPTCHA's frames are of `www.google.com`, the page's own origin, so the viewer displays them and passes your input to them. Their names and named lookup (`parent.frames[name]`) work, as do the cross-window MessagePort and ArrayBuffer transfers they use. Solving the check is left to you; the runtime does not automate it. Whether Google then accepts the result is not established. Rebuild and restart the service to load runtime fixes; reconnecting alone keeps the running executable. These compatibility fixes do not remove Google's traffic verification.

### Gmail sign-in

From the repository root, open Gmail in the standalone viewer:

```sh
python3 tools/view.py https://mail.google.com/
```

With a fresh native profile, the Gmail and Google Accounts ServiceLogin entry points reached Google's **Email or phone** field and **Next** without the previous **401 (malformed)** response. The viewer now sends the first document request as a top-level navigation.

The viewer also honors the document's `<base href>` when resolving links. In a separate check with an already signed-in profile copy, Google's previously blank post-sign-in page rendered the home-address onboarding card. That check ended at the card. Google may still prompt for account verification during sign-in.

If your viewer service started before these fixes were built, stop the launcher and start it again from the rebuilt checkout. [Build instructions](build.md)

### Discord

From a current source build, open Discord in the standalone viewer:

```sh
python3 tools/view.py https://discord.com/login
```

In a signed-in test session, the viewer matched Firefox for opening servers and channels, reading and scrolling through message history, switching servers, and returning to Friends. A plain-text message sent with **Enter** in a test channel cleared the composer and appeared exactly once when the channel was reopened in Firefox. The editor uses `InputEvent.getTargetRanges()` to keep its internal text in sync with the displayed composer.

Discord opened without its red message display engine warning in four read-only checks after adding WebAssembly streaming and Cache Storage support. In a separate startup comparison, the median time to a usable signed-in home was 11.1 to 12.1 seconds in the viewer across cold and warm runs, compared with 4.6 to 4.9 seconds in Firefox. The first **Synchronizing** interval took 5.1 to 5.4 seconds in the viewer.

Rebuild and restart an older viewer service to load these changes. [Build instructions](build.md)

### CSS transition completion

Pages waiting for a CSS transition can proceed when its duration and delay expire. For example, submitting an email on the Gmail sign-in page removes its loading overlay and exposes the password screen. That check ended at the password screen.

Completion events run in the runtime and survive viewer detach/reconnect. Computed values still jump to their final values; interpolated CSS values, CSS keyframe animations, pseudo-element transitions and full CSS/Web Animations integration remain incomplete. Restart the service after rebuilding to use the change.

### Media and replay quota

HTTP media commands drive native browser video/audio and MediaSource/SourceBuffer objects, returning playback state, events and promise results. Media resource bytes come through the API process with the page's origin and cookies. Normal browser autoplay and codec restrictions apply.

Reconnect reconstructs logical MSE sources/buffers from retained commands and restores saved position and play intent. URL media restores its saved position paused. A new viewer tab has had no click yet, so Firefox's default autoplay policy refuses to resume an audible video there. The viewer then plays its copy muted and the status line adds "sound off until you click the page"; the first click or key press in the page turns the sound back on. The page itself sees neither a pause nor a mute. A `play()` the page makes while no viewer is attached (Instagram plays its first reel while the viewer is still opening) waits for the next viewer, as a visible tab's `play()` waits for its media; a `pause()` or new load before then rejects it with `AbortError`, as in Firefox. The same applies when the page itself calls `play()` on an audible video in the new tab, as Instagram does when its reel becomes visible again; with no earlier viewer, the page's own audible autoplay is refused as in Firefox, including a `play()` it made before the first viewer attached (YouTube's watch page on load): the page's promise rejects with `NotAllowedError` and the video stays paused, without a pause event. Such a waiting `play()` carries the page's muted value, so a muted autoplay (Instagram's feed video) plays in the first viewer. Replay retention defaults to **32 MiB** of command payload accounting and **10,000 commands**. To disable both retention quotas, add this setting when starting a new service:

```sh
VIEWER_MEDIA_REPLAY_UNLIMITED=1 python3 tools/view.py https://x.com/home
```

Unset or `0` retains the defaults. This setting does not change an existing session and permits unbounded replay retention. Live transport limits, browser resource limits and reconstruction limits (16 MiB, 10,000 commands, ten-second deadline) still apply. Live, an append goes to the viewer in pieces of at most 4 MiB, and at most 8 MiB of pieces are out unanswered; later ones wait in the runtime, so `appendBuffer` refuses only what Firefox refuses (an append over the buffer's eviction threshold, 150 MB for video, 20 MB for audio). The viewer counts the live page's queued bytes (8 MiB, 1,024 commands) apart from a new viewer's replay, so a large replay does not refuse the page's own appends. Unlimited retention can exceed what reconnect can reconstruct.

For the media fixture, serve `bench` instead of `bench/http-viewer` and use `http://localhost:8000/http-viewer/media-demo.html` as the source URL. Attach, play/pause/seek, reconnect, then try Rebuild MSE. Use `webgl-demo.html` from the original demo server to check drawing and WebGL replay. The WebGL journal has its own 32 MiB/10,000-batch bound; overflow loses the contexts.

### Developer harness: X with an imported login

For compatibility work using an existing Firefox login, the direct harness can seed native stores from that Firefox profile. This differs from the launcher's persistent native `--profile`. With a Firefox profile whose X login is current:

```sh
VIEWER_HTTP=127.0.0.1:8765 \
  REALSITES_PROFILE=/path/to/firefox-profile ONLY=x \
  MINI_DIR=realsites-mini-x-viewer MINI_OUT=mini_realsites_x_viewer.json \
  REALSITE_ARGS=--console python3 bench/mini_realsites.py
```

Live trials cover Home/Explore navigation, Back/Forward, scrolling, reconnect, video playback, unsent composer typing and consecutive Grok send-button prompts. Editable selection is preserved through mirror updates, and bounded native editable DOM snapshots reach runtime input handlers. Full rich editing, IME and posting remain unverified. Grok's agreement must be accepted through its visible controls; use the send button because Enter can restore a submitted draft.

Chat/Calls styles are mirrored, including shadow-root adopted sheets. Chat still needs OPFS support. Start an instant call can navigate to `call.x.com`, but capture/WebRTC is unavailable. Clean logs alone do not establish that a site feature works.

### Listener and access

The listener accepts IPv4 loopback addresses only. Its random URL token authorizes attachment, input and explicit stop (`POST /api/stop`); requests validate Host and Origin. One active viewer is served per service, with no external Python server package.

The viewer page sends its calls (attach, updates, input, media and WebGL replies, detach) over one WebSocket, `/api/ws`. The token is in that URL's query because a browser cannot set headers on a WebSocket; the Origin header must be the service's own. Page files, `/media/` resources, the runtime list and the page-close detach stay plain HTTP. Add `transport=` to the viewer URL to choose:

| `transport=` | Behavior |
|---|---|
| `auto` (default) | WebSocket; if it cannot open, HTTP long polling and JSON POSTs until the page is reloaded |
| `ws` | WebSocket only; a socket that cannot open shows "WebSocket unavailable" |
| `poll` | HTTP long polling and JSON POSTs only |
| `parent` | Viewer API calls go to the embedding page over `postMessage` and a transferred message port |

The transports share the viewer's snapshot gating, input ordering and backpressure, session replacement, navigation, media and WebGL rules. If a WebSocket or parent relay is lost, the runtime keeps running and **Connect** opens a new connection. The report's `viewer` section counts HTTP and WebSocket calls and bytes (`http_api_*`, `ws_*`). [Transport measurements](testing.md#transport-comparison)

### Embed a viewer with a parent relay

Load the iframe with `?transport=parent`. When the immediate parent has a different origin, set `VIEWER_PARENT_ORIGIN` when launching TabBraid and pass the same origin as the iframe URL's `parentOrigin`. Use the serialized origin including any non-default port, with no trailing slash. For example, with an app on `http://127.0.0.1:8080`:

```sh
VIEWER_PARENT_ORIGIN=http://127.0.0.1:8080 python3 tools/view.py --port 8765 https://example.org/
```

```html
<iframe id="viewer" title="TabBraid viewer"
  src="http://127.0.0.1:8765/?transport=parent&amp;parentOrigin=http%3A%2F%2F127.0.0.1%3A8080"></iframe>
```

The iframe URL can omit the viewer token. Keep the token from the launcher's viewer URL with the component that opens the upstream WebSocket. The iframe still loads its HTML, scripts, mirrored document and media from the viewer service. Its browser must be able to reach that service. If the app sandboxes the viewer iframe, the viewer needs script execution and its own origin to render and access its mirrored document.

#### Connect the parent page

Register the parent listener before assigning the iframe URL. The iframe sends `{type: "tabbraid-viewer:connect", version: 1}` and transfers one `MessagePort`. Validate the viewer's origin and the source window. Send `{type: "ready"}` when the upstream can accept requests and `{type: "closed"}` when it fails or disconnects. Forward text both ways, preserving the server's JSON envelopes. The viewer allows 10 seconds for the handshake and 30 seconds per unanswered request.

This same-origin example opens the upstream WebSocket in the parent. For a cross-origin app, wire the port to the corresponding logical stream on the app's connection instead. That stream should provide the same ready, text and close notifications.

```js
const frame = document.querySelector("#viewer");
const viewer = new URL(viewerURL); // The launcher's full viewer URL, including its token.
let socket;
window.addEventListener("message", (event) => {
  if (event.source !== frame.contentWindow || event.origin !== viewer.origin ||
      event.data?.type !== "tabbraid-viewer:connect" || event.data.version !== 1 ||
      event.ports.length !== 1) return;

  socket?.close();
  const port = event.ports[0];
  const endpoint = new URL("/api/ws", viewer);
  endpoint.protocol = viewer.protocol === "https:" ? "wss:" : "ws:";
  endpoint.searchParams.set("token", viewer.searchParams.get("token"));
  const relay = socket = new WebSocket(endpoint);
  relay.onopen = () => port.postMessage({type: "ready"});
  relay.onmessage = ({data}) => port.postMessage(data);
  relay.onclose = () => {
    port.postMessage({type: "closed"});
    port.close();
  };
  port.onmessage = ({data}) => {
    if (relay.readyState === WebSocket.OPEN && typeof data === "string") relay.send(data);
  };
});
frame.src = new URL("/?transport=parent", viewer);
```

#### Connect the app backend

For each viewer relay, the app backend opens an upstream connection to `ws://127.0.0.1:8765/api/ws?token=…` and supplies `Origin: http://127.0.0.1:8765`. Open it from a backend that can reach the loopback service, such as a process on the same machine. Authenticate the app's own connection and associate its relay with that viewer. Carry requests and replies independently so input can reach the service while a poll is waiting. Close the upstream when the app removes the viewer or ends its relay. Use a separate upstream per active relay so request IDs and outstanding polls stay scoped to that viewer. TabBraid continues to serve one active viewer per service.

## Restricted browser sessions

TobbyInbox should build a JSON array from the execution's authorized origins and
use the same trusted executable and array for both commands.

```sh
origins='["https://example.com","https://assets.example.com:8443"]'
profile=/path/to/native-profile
tabbraid --check-browser-origins --browser-origins "$origins"
tabbraid --browser-origins "$origins" --profile "$profile" https://example.com/
```

Require exit zero and exactly `https-origins-v1` on stdout from the probe.
The launcher repeats the check against its bundled API binary before startup.
On missing support, timeout, invalid configuration or launch failure, refuse
browser calls and keep non-browser operations available. Never retry without
the flag. An empty array denies all network destinations. Omitting the flag
starts an ordinary browser.

Name the profile with `--profile`. It may be empty or already hold data. Saved
sign-ins and site data in it are used, and changes made during the run stay in
it, including cookies the granted sites set or refresh. For a session without
saved sign-ins, pass a new private directory and discard it afterwards. Without
`--profile`, the launcher refuses a default profile that already has data. A
profile in use by another service is always refused.

The profile does not widen the origin list. It stores cookies, localStorage,
IndexedDB, Cache Storage, permissions and the viewer browser's media capability
answers. It stores no open tabs, history or sessionStorage, and TabBraid has no
service workers, so nothing in it loads a page or sends a request by itself.
A page that reads stored data still makes its requests under the list.

Keep the viewer token private and bind calls to this session and its pinned
actions. The host must still validate
the selected tab, frame, document and origin before evaluation.

Supply exact HTTPS origins without credentials, paths, trailing slash, query,
fragment or wildcards. URL parsing normalizes host names and default port 443.
Every API process inherits the fixed list before serving requests. The fetch
loop checks each destination before cache lookup, preflight or network access,
including redirects, top-level and popup navigations, frames, workers, scripts,
XHR, images and media. Display resources always use the viewer proxy and its
restrictive frame CSP. Both WS and WSS are disabled, even on approved hosts.
This mode grants no non-HTTPS fetches. Local synthetic documents do not grant
network access. The policy covers TabBraid, not external browsers or programs.
Do not forward links to an external opener.

After building the release binaries, run `python3 tools/test_browser_origins.py`
with OpenSSL installed to check the launcher and loopback TLS boundary.
