# MCP service

TabBraid supports the [Model Context Protocol](https://modelcontextprotocol.io/) over stdio and Streamable HTTP. Clients can open a page, read it, inspect it with JavaScript, click, type, scroll and navigate while a person uses the same page in the browser viewer. Run commands that use `tools/` from the source checkout root.

## Install and launch

For a source checkout, install the official MCP Python SDK and the ASGI server used by Streamable HTTP into a virtual environment (Python 3.11 or later, tested with 3.14.4). For a PyPI install, see [Run from PyPI with uvx](#run-from-pypi-with-uvx).

```sh
python3 -m venv ~/.local/share/mini-runtime/mcp-venv
~/.local/share/mini-runtime/mcp-venv/bin/pip install -r tools/requirements-mcp.txt
```

For Streamable HTTP, start the launcher with that environment's Python.

```sh
~/.local/share/mini-runtime/mcp-venv/bin/python tools/view.py --mcp
~/.local/share/mini-runtime/mcp-venv/bin/python tools/view.py --mcp https://en.wikipedia.org/wiki/Main_Page
```

Without a URL the service starts with no page; with one, it opens that page as usual. The launcher prints the viewer URL and a line such as:

```
MCP http://127.0.0.1:41235/mcp token file /home/me/.cache/mini-runtime/sessions/viewer-x1y2/mcp-token
```

Press Ctrl+C in the service terminal to stop it. Closing a page keeps the endpoint, the viewer URL and the profile lock. Pick a fixed port with `--port 8765` when a client configuration should keep working across restarts (the token changes on every launch). Run with a Python that lacks the packages, and `--mcp` stops with the install commands above. [Profile lock troubleshooting](viewer.md#profile-already-in-use)

## Connect over stdio

### Run from PyPI with uvx

The Linux x86_64 wheel requires glibc 2.39 or newer. The Apple Silicon wheel requires macOS 15 or later. Both need Python 3.11 or newer, Fontconfig, and system fonts. The files for each PyPI version show which wheels are available. [PyPI package files](https://pypi.org/project/tabbraid/#files) · [macOS wheel instructions](build.md#install-the-macos-wheel-from-github-actions)

**Codex**

```sh
codex mcp add tabbraid -- uvx tabbraid --mcp-stdio
```

**Claude Code**

```sh
claude mcp add --transport stdio tabbraid -- uvx tabbraid --mcp-stdio
```

Run the command for your client, then start a new session. For other MCP clients, use `uvx` as the command and `["tabbraid", "--mcp-stdio"]` as the arguments.

### Run from a source checkout

Configure your client to launch `tools/view.py --mcp-stdio` using the Python from the MCP environment. Use absolute paths so the client can launch it from any working directory.

```json
{
  "mcpServers": {
    "tabbraid": {
      "command": "/absolute/path/to/mcp-venv/bin/python",
      "args": ["/absolute/path/to/tabbraid/tools/view.py", "--mcp-stdio"]
    }
  }
}
```

### Open a page and stop the server

Use `runtime.open` to open a page or append an initial URL to the arguments and use `runtime.list` to find it. The launcher writes `VIEWER_URL` to stderr, and `runtime.open` also returns it as `viewer_url`. The client pipes carry MCP directly and require no bearer token. The browser viewer keeps its own URL token.

Closing the client's stdin shuts down the runtime and browser viewer and releases the profile lock. Use `--profile DIRECTORY` to run concurrent launches with distinct profiles. The stdio and HTTP MCP options are mutually exclusive.

The pinned SDK supports the 2026-07-28 per-request protocol and the 2025-11-25 initialization handshake over stdio.

For a built TabBraid wheel, use `uvx` as the command and `["--from", "/absolute/path/to/wheel.whl", "tabbraid", "--mcp-stdio"]` as the arguments. [Build the viewer wheel](build.md#build-a-viewer-wheel-for-uvx)

## Keep a page visible while tools use it

A page with no viewer attached becomes hidden: 5 seconds after a navigation, or 60 seconds after it was opened if it has not navigated. A hidden page gets its timers late (a 100 ms timer fires about once a second) and hibernates. A tool call wakes it, and it hibernates again after the call. A sign-in or another page that works on its own between your calls can stall this way.

Add `--mcp-keep-visible` to `--mcp` or `--mcp-stdio` to keep the page visible while you use it:

```sh
~/.local/share/mini-runtime/mcp-venv/bin/python tools/view.py --mcp --mcp-keep-visible
```

- The page and its frames stay visible while a `page.*` call for it runs, however long it takes, and for 5 seconds after the last one ends. Then the page hides and hibernates as before, so poll at least every 5 seconds (`page.info` is enough) while you wait for the page to do something.
- `runtime.*` and `operation.*` calls do not count.
- While a viewer is attached, its browser tab decides: if that tab is hidden, so is the page.
- The option is off by default, and a launcher without it refuses it as an unknown argument.

## Give a page files

An agent can fill a page's file input with files of the machine TabBraid runs on, but only from folders you name. Without a folder, the `page.set_files` tool answers `files_disabled`.

```sh
~/.local/share/mini-runtime/mcp-venv/bin/python tools/view.py --mcp --mcp-files ~/uploads
```

Repeat `--mcp-files DIR` for more folders. It needs `--mcp` or `--mcp-stdio`, and works in a [restricted session](viewer.md#restricted-browser-sessions) too, where the page can send the files only to the approved origins.

**Name only folders whose every file any page the agent opens may have.** Text on a page can mislead an agent into uploading something else than you asked for. A folder made for uploads is safest; your home folder is not.

```json
{"name": "page.set_files", "arguments": {"runtime_id": "r-…", "document_id": "d-…", "operation_id": "upload-1",
 "target": {"selector": "input[type=file]"}, "paths": ["/home/me/uploads/report.pdf"]}}
```

- **What it can read.** Regular files in the folders and their subfolders. Symbolic links are followed first, and what counts is where the file really is: a link to a file outside is `file_not_allowed`. The answer for a path outside is the same whether or not something is there. A hard link counts as a file of the folder it is in.
- **What the page gets.** The files' names, types, dates and contents, never their paths, with an `input` and a `change` event, as when a person chooses them. They replace the files the input had. The page gets no user activation.
- **The input.** It can be hidden, as it often is behind a page's own upload button; `page.read` does not list a hidden one, so use a `selector`, or a reference from `context.ref` in `page.evaluate`. A disabled input is `target_disabled`. Several files for an input without `multiple`, and an input that takes a folder (`webkitdirectory`), are `unsupported_target`.
- **An input in no document cannot be reached.** Some pages make one only when their upload button is clicked. A person at the viewer can use such a button.
- **Limits.** 64 MB and 4096 files a call (`files_too_large`), and one call at a time (`queue_full`). All of the files are given, or none.

## Media in a page without a viewer

The viewer's browser decides which media types play. With no viewer attached, the first page that asks holds your command for about 5 seconds, in case a viewer is opening, and then hears that nothing plays. Later pages do not wait. To play media, open the viewer at the `VIEWER_URL` that the launcher printed before or while you open the page. If you open it later, reload the page. [Details](viewer.md#media-type-queries-before-a-viewer)

## Subscribe to new tabs

The resource `mini-runtime://viewer/windows` lists the current page's open child tabs. Each entry has an `id`, the destination `url` from opening the tab, and `state` (`opening` or `ready`). A ready tab includes a tokenized `viewer_url` you can open in a browser. Closed and failed tabs disappear from the snapshot.

With MCP 2026-07-28, subscribe using `subscriptions/listen` over stdio or Streamable HTTP. The server sends `notifications/resources/updated` as tabs open, become ready or disappear. Read the resource once after subscribing and again after each update. Updates may be coalesced. After a disconnect, subscribe again and read the current snapshot. To try the flow, click a link with `target="_blank"` in the browser viewer while the subscription is open.

```python
uri = "mini-runtime://viewer/windows"
async with client.listen(resource_subscriptions=[uri]) as changes:
    print((await client.read_resource(uri)).contents[0].text)
    async for change in changes:
        print((await client.read_resource(uri)).contents[0].text)
```

Clients using the 2025-11-25 handshake can read the resource. Push requires the modern subscription protocol. The MCP host decides when to surface a notification to its agent.

## Connect a client

The endpoint speaks MCP's Streamable HTTP transport. Authenticate every request with `Authorization: Bearer TOKEN`, where `TOKEN` is the contents of the printed token file (mode 600). This token is separate from the viewer URL's token: page evaluation is a stronger capability than viewing, and the viewer token is refused at `/mcp` (as a bearer token, and in any query string).

A client configuration that takes a URL and headers looks like:

```json
{
  "mcpServers": {
    "tabbraid": {
      "type": "http",
      "url": "http://127.0.0.1:8765/mcp",
      "headers": {"Authorization": "Bearer PASTE-THE-TOKEN-FILE-CONTENTS"}
    }
  }
}
```

With Claude Code, for example: `claude mcp add --transport http tabbraid http://127.0.0.1:8765/mcp --header "Authorization: Bearer $(cat TOKEN-FILE)"`.

From Python, with the pinned SDK:

```python
import asyncio, httpx2
from mcp import Client
from mcp.client.streamable_http import streamable_http_client

async def main(token):
    http = httpx2.AsyncClient(headers={"Authorization": "Bearer " + token})
    async with Client(streamable_http_client("http://127.0.0.1:8765/mcp", http_client=http)) as client:
        opened = (await client.call_tool("runtime.open", {"url": "https://example.com/", "operation_id": "open-1"})).structured_content
        doc = opened["frames"][0]["document_id"]
        links = await client.call_tool("page.evaluate", {
            "runtime_id": opened["runtime_id"], "document_id": doc, "operation_id": "links-1",
            "script": "({selector}) => Array.from(document.querySelectorAll(selector), a => ({text: a.textContent, href: a.href}))",
            "args": {"selector": "a"}})
        print(links.structured_content["result"]["value"])

asyncio.run(main(open("TOKEN-FILE").read().strip()))
```

### Protocol versions

| Client | Protocol | Tested |
|---|---|---|
| MCP Python SDK 2.3.0, default mode | 2026-07-28 (single requests, no session; JSON answers, an event stream once a call takes longer than 15 s) | yes |
| MCP Python SDK 2.3.0, `mode="legacy"` | 2025-11-25 (initialize handshake, `Mcp-Session-Id`, event-stream answers) | yes |
| MCP Python SDK 1.30.0 (`ClientSession`) | 2025-11-25 | yes |

Older handshake versions (2024-11-05 to 2025-06-18) are whatever the pinned SDK negotiates; they are not tested here. An unknown version is refused by the SDK. A protocol session is only a transport detail: ending it (or a client disconnecting) never opens, closes or takes over a page.

## Tools

Every page tool takes `runtime_id`, `frame_id` (default `main`) and the frame's current `document_id`, from `runtime.open`, `page.info` or the previous result. A document replaced by a navigation fails later calls with `stale_document`; an operation it interrupts ends with `document_changed`. After `page.navigate`, take the new document's id from `result.value.document_id`; the top-level `document_id` of every outcome is the document the call was sent to. Mutating tools take a caller-chosen `operation_id`: repeating it with the same arguments returns the same operation and outcome instead of running it again, and different arguments fail with `operation_conflict`. Arguments are checked against each tool's input schema before anything runs (`invalid_request`).

| Tool | What it does |
|---|---|
| `runtime.list` | The open runtime (none or one): id, state, URL, PID, whether a viewer tab is attached; what became of the previous one |
| `runtime.open` | Open an http(s) URL into the empty slot (`runtime_exists` otherwise); returns once the document is parsed and DOMContentLoaded ran, or after 2 s when a script it waits for is still loading (if the page reloads or leaves before that, once the next document is), with its ids and the `viewer_url` a person can open |
| `runtime.close` | Close the page and its frames; the endpoint and viewer URL stay |
| `page.info` | URL, state, viewport, viewer state; each frame's id, document id, and last-read URL, title and Back/Forward availability; and `injected`, whether a script was sent into the page ([below](#whether-a-script-was-sent-into-the-page)). While a URL given to the launcher is still opening, the state is `starting` and the frame list may be empty: ask again until it is `ready` (`runtime.open` waits for this itself) |
| `page.read` | The document as a person sees it: text, links, buttons, form fields and child frames in page order, without running any script of yours ([below](#reading-a-page)) |
| `page.evaluate` | Call a JavaScript function expression as `fn(args, context)` in the page and await its Promise ([details](viewer.md#runtime-control)) |
| `page.click`, `page.type`, `page.key`, `page.scroll`, `page.navigate` | Basic input through the runtime's own event and default-action path, with or without a viewer tab ([details](viewer.md#runtime-control)) |
| `page.set_files` | Give a file input files from the folders named with `--mcp-files` ([above](#give-a-page-files)) |
| `page.diagnostics` | The page's console errors and warnings, uncaught errors, unhandled rejections and failed requests, of the page and its frames, oldest first, 100 at a time ([below](#page-diagnostics)) |
| `page.clear_history` | Drop what is left of the documents before the current one: history, sessionStorage, diagnostics, kept outcomes and open windows ([below](#clearing-what-earlier-documents-left)) |
| `operation.status` | An operation's state and kept outcome; `unknown` after eviction (32 outcomes, 5 minutes) |
| `operation.cancel` | A queued operation never runs; a started one is asked to stop, and is not undone |

### Reading a page

`page.read` returns a document's content using only TabBraid's own code. You pass data options, never a script, and the page does not change: no event, focus, scroll or attribute. It takes no `operation_id`, and its answer is not kept for `operation.status`.

| Argument | Meaning |
|---|---|
| `runtime_id`, `frame_id`, `document_id` | As for the other page tools, with the same `stale_document`, `frame_not_found` and `runtime_not_found` errors |
| `max_chars` | About how much to return, in characters of JSON: 500 to 200,000, default 20,000 |
| `cursor` | A previous answer's `next_cursor`: go on from there |
| `frame_ref` | Read the document of a frame that has no `frame_id` ([child frames](#child-frames)). Not together with `cursor` |
| `timeout_ms` | As for the other page tools |

```json
{"runtime_id": "r-…", "frame_id": "main", "document_id": "d-…", "url": "https://shop.example/login", "title": "Sign in",
 "items": [
  {"type": "text", "heading": 1, "text": "Sign in"},
  {"type": "field", "field": "email", "label": "Email", "name": "user", "autocomplete": "username", "required": true, "value": "", "node_ref": "n-1"},
  {"type": "field", "field": "password", "label": "Password", "name": "pw", "required": true, "filled": false, "node_ref": "n-2"},
  {"type": "field", "field": "select", "label": "Country", "required": false, "value": "fr",
   "options": [{"text": "France", "value": "fr", "selected": true}, {"text": "Taiwan", "value": "tw"}], "node_ref": "n-3"},
  {"type": "button", "text": "Continue", "node_ref": "n-4"},
  {"type": "link", "text": "Forgot password?", "href": "https://shop.example/reset", "node_ref": "n-5"},
  {"type": "frame", "name": "Captcha", "frame_id": "f-…", "document_id": "d-…", "url": "https://captcha.example/"}],
 "next_cursor": null, "has_more": false}
```

| `type` | Members |
|---|---|
| `text` | `text`, and `heading` (its level) in a heading. White space is collapsed except in preformatted text; a `<br>` is a line break. `continued` marks the rest of a text the previous part cut ([long pages](#long-pages)) |
| `link` | `text`, `href` (absolute, but as written in an `about:srcdoc` frame without a `<base>`), `heading` when the link is in a heading or holds one |
| `button` | `text`, `heading`, `disabled`. Includes `<summary>` and elements with a button, tab, menu item or option role |
| `field` | `field` (the input's type, or `select`, `textarea`, `contenteditable`, or a role: `checkbox`, `radio`, `switch`), `label`, `name`, `placeholder`, `autocomplete`, `required`, `disabled`, `readonly`, then its value: `value`; `checked` for a checkbox, radio or switch; `options` (and `multiple`) for a select; nothing for a file input |
| `frame` | A child frame ([below](#child-frames)) |

Members that do not apply are left out; `required` is always there for a field, and `disabled`, `readonly`, `multiple` and an option's `selected` only when true. Text cut at its bound is marked, for example `value_truncated` (values 20,000 characters, URLs 4,096, other names 1,000); a select with more than 1,000 choices says how many it leaves out in `options_omitted`.

- **Values.** An input that nobody has set has the value its `value` property gives, not its `value` attribute as written: `<input type=date value=bad>` has `""`, and `<input type=range>` has `"50"`. Text typed into a number or email input is given as typed.
- **Passwords.** A password field has `filled`, true or false, and never its value. The same goes for a field with `autocomplete` `current-password` or `new-password`, which a "show password" button may have turned into a text field. Text the page itself shows or copies elsewhere, such as a password written into a paragraph, is page text like any other.
- **References.** Each link, button and field has a `node_ref` for the `target` of `page.click`, `page.type` and `page.key`, also inside open shadow trees. The document keeps its latest 1,024 references, and one call gives at most 500. What those tools refuse, they still refuse: `page.click` on a `<select>` is `unsupported_target`. `page.set_files` takes a file input's reference.
- **What counts as visible.** Elements that are not displayed, or whose `visibility` is hidden, are left out, as is the content of a closed `<details>`. Text that is covered, transparent, off screen or clipped is included. Not included: images other than their alternative text inside a link or button, CSS generated text, canvas content and closed shadow trees.
- **Page code does not run.** Getters, methods and built-ins the page replaced are neither called nor believed.

#### Long pages

A call stops at `max_chars`, at 500 references, or after about 0.3 s, and then has `has_more: true` and a `next_cursor`. Repeat the call with that `cursor` until `has_more` is false. An answer can have few or no items and still have more to come. The page may change between calls. A cursor fails with `stale_cursor` when its place has left the document, when the document was replaced, or once eight newer cursors exist: start again without one.

A part can end in the middle of a text, even in the middle of a word. The next part's text item then has `"continued": true`: append its `text` to the previous part's last `text` item as it is, adding no space.

#### Child frames

Frames are listed where they are in the page, and each is read by its own call.

- A frame of another site has `frame_id`, `document_id` and `url`. Read it with those. Its references work with the other page tools and the same `frame_id`.
- A same-origin frame that shares its parent's runtime has no `frame_id`. It has a `frame_ref` and `url`. Read it with the parent's `frame_id` and `document_id` and that `frame_ref`. Frames inside it are listed the same way.
- A frame with neither has no document to read yet, for example while it loads. It has its `src`.

The links, buttons and fields in a frame read by `frame_ref` have a `node_ref` too. Use it with `page.click`, `page.type` and `page.key` and the same `frame_id` and `document_id` as for the read, however deep the frame is:

- The page is scrolled so that the target shows. A frame covered there by something of the page around it is `target_obscured`; a hidden one is `target_not_visible`.
- The runtime does not scroll such a frame's own document. A target below or beside the part of it that shows is `target_not_visible`, with nothing done.
- The focus moves into the frame, and out of it with the next click or typing elsewhere. `page.key` without a target goes to the focused element, also in such a frame.
- When the frame loads another document or is removed, its references fail with `stale_node`, although the page's `document_id` stays the same: read the frame again. During an action the same happens with `execution_state: "started"`.
- A `selector` matches the page's own document only.

### Whether a script was sent into the page

`page.info` (and `runtime.open`'s answer) has `injected`, true or false: whether a caller's script was admitted for the current main document, or for any frame in it, since that document loaded. A program that takes over a page from another client can check it before it types something private.

| | |
|---|---|
| Counts | `page.evaluate`, and `broker.execute` of the [control interface](viewer.md#runtime-control). They count once admitted, also when the script is still queued, was cancelled before it ran, or failed |
| Does not count | `page.read`, `page.click`, `page.type`, `page.key`, `page.scroll`, `page.set_files`, `page.navigate`, `page.diagnostics`; a script refused before admission (`stale_document`, `invalid_request`, `queue_full`); repeating an `operation_id` whose outcome is still kept |
| Stays true | When the URL changes within the document (a fragment, `history.pushState`), when the frame navigates or is removed, and when a navigation fails |
| Becomes false | When another document replaces the main one, also by `page.navigate` with `reload`, `back` or `forward`, except in the cases below; and in a new runtime |

**Can an earlier script act in a later document?** Mostly not. Every new main document runs in a new process, also after Back or Forward, which load the page again. The old process is killed with its timers, promises, workers, shared workers and channels before the new document gets its `document_id`, and so are its frames' processes. Operations sent to the old document end with it. There are no service workers. In these cases an earlier script can still act, and `injected` stays true in the new document:

- **The script wrote the new document.** Setting `location` to a `javascript:` URL that returns a string makes a new document from that string, at the same URL.
- **A window opened from the page is still open.** It keeps running when the page that opened it is replaced, and it can navigate its opener to a `javascript:` URL, which runs in the main window's current document if that document and the window's are of the same origin. As in Firefox, the URL does nothing otherwise. The main window can come back to that origin later, so the origins do not matter here: `injected` stays true if the document before had it and any such window was open when the navigation started or finished, whoever opened it. Close the windows, for example with [`page.clear_history`](#clearing-what-earlier-documents-left), then load the page again. The [open-tabs resource](#subscribe-to-new-tabs) lists them.
- **The script went to a frame while a navigation was loading.** The frame may belong to the page that is loading. Such a script counts for both documents.

`injected` is about code, not data. A script can leave cookies, localStorage, sessionStorage, IndexedDB and Cache Storage behind, and can choose the URL that loads next. The site's own code in a later document may act on those.

Stop the other clients' calls before you read `injected`: it says nothing about a script sent afterwards. If `navigation` is not null, a new document is on its way; wait for it and read again.

### Clearing what earlier documents left

`page.clear_history` drops what the running service still holds of the documents before the current one, so that the next client cannot read it. Use it after a program has typed something private and has moved the page elsewhere with `page.navigate`. The current document keeps its content, so go to another one first.

It takes `runtime_id`, the main frame's current `document_id` and optionally `timeout_ms` (default 10,000). It has no `operation_id`: calling it again is safe.

```json
{"runtime_id": "r-…", "document_id": "d-…", "cleared": ["windows", "history", "session_storage", "diagnostics", "operations"], "windows_closed": 1}
```

| Part | What goes |
|---|---|
| `windows` | Every window opened from the page is closed, whichever document opened it, and the windows those opened. A window that has not ended after half of `timeout_ms` counts as not cleared |
| `history` | Back and forward entries other than the current one, with their `pushState` state. `document.referrer`, the previous page's address, becomes empty, and so does `window.name` if it is still the one that the previous page left |
| `session_storage` | sessionStorage of every origin, in the page, its frames and the service. What the current document stored goes too |
| `diagnostics` | All `page.diagnostics` records, also those not collected from the documents yet. `seq` goes on from where it was, and `missed` counts the cleared records for an older cursor |
| `operations` | The kept outcomes of all operations, `runtime.open` and `runtime.close` included: `operation.status` answers `unknown`, and a repeated `operation_id` is a new operation. Also the `previous` runtime in `runtime.list` |

Cookies, localStorage, IndexedDB, Cache Storage and permissions stay.

**Failure.** Every part is tried. If any is not cleared, the call fails with `clear_incomplete`, and `not_cleared` gives the reason for each such part:

```json
{"error": {"code": "clear_incomplete", "message": "not cleared: windows (still open: 1)", "phase": "execution", "execution_state": "started"},
 "runtime_id": "r-…", "document_id": "d-…", "cleared": ["history", "session_storage", "diagnostics", "operations"], "not_cleared": {"windows": "still open: 1"}}
```

Reasons are a window that did not end, a page or frame that did not answer, an operation still unfinished, and a page that navigated meanwhile. For windows, the numbers in `still open: 2, 3` are their `id`s in the [open-tabs resource](#subscribe-to-new-tabs), not how many there are. With any other error, such as `stale_document`, nothing was cleared. Treat every error, and a lost reply, as not cleared: call again or close the browser. A request that goes away does not stop the command.

Stop other clients' calls first. An operation sent while the command runs, or afterwards, is kept as usual.

**Not cleared:**

- What the current document already read, for example a script that copied `document.referrer`.
- `injected` in `page.info`. If a window was open when the current document loaded, it can stay true; load the page again after clearing.
- Files in the [session directory](viewer.md), such as saved documents, request logs and `mcp.log`. No tool reads them. Delete the directory after the service stops.

### Pages that replace a field while you type

`page.type` sends its keys to its target and stops with `focus_lost` (`execution_state: "started"`; the keys typed so far stay) when the focus leaves it. Some sites do this on purpose: Wikipedia's search box is replaced by the search app's own input once that loads, with the value and the focus carried over. Find the new field with `page.read`, or read `document.activeElement` with `page.evaluate` (`context.ref` gives its `node_ref`), type the rest into it, and send Enter with `page.key` and no `target`, which goes to the focused element as a person's key would.

### Results and errors

A successful call returns the outcome as `structuredContent`, with the same JSON as text. For page operations it is:

```json
{"operation_id": "links-1", "runtime_id": "r-…", "frame_id": "main", "document_id": "d-…", "sequence": [7], "state": "done",
 "result": {"kind": "value", "value": [{"text": "More information...", "href": "https://www.iana.org/domains/example"}]}}
```

`result` is `{"kind": "undefined"}` when the function returned nothing. A failure is a tool result with `isError: true` and

```json
{"error": {"code": "script_error", "message": "Error: boom", "phase": "execution", "execution_state": "started"},
 "operation_id": "…", "runtime_id": "…", "frame_id": "main", "document_id": "…", "state": "failed"}
```

`execution_state` says whether any of the operation ran: `not_started`, `started` (it may have changed the page), `unknown`, or `runtime_terminated` (the runtime was killed; its page state is gone). Codes include `invalid_request`, `operation_conflict`, `clear_incomplete`, `runtime_not_found`, `runtime_exists`, `frame_not_found`, `stale_document`, `document_changed`, `target_not_found`, `ambiguous_target`, `target_not_visible`, `target_obscured`, `unsupported_value`, `result_too_large`, `script_error`, `stale_node`, `stale_cursor`, `focus_lost`, `files_disabled`, `file_not_allowed`, `file_not_readable`, `files_too_large`, `deadline_exceeded`, `cancelled`, `queue_full`, `navigation_failed`, `navigation_refused`, `no_history_entry`, `runtime_exited` and `execution_unknown`. Wrong credentials, hosts and malformed protocol messages are HTTP or protocol errors, not tool results.

A JavaScript string can hold half of a surrogate pair (`'\ud800'`), which UTF-8 cannot encode. In every tool's result or error, each such half arrives as U+FFFD (�). The page keeps its own string. To get the exact code units, return them as numbers from `page.evaluate`, for example with `charCodeAt`.

### Page diagnostics

`page.diagnostics` takes `runtime_id` and optionally `cursor` and `limit` (1 to 100, default 100). Each call first collects what the page's documents and the service recorded since the last call, then returns the records after `cursor`. Start with `cursor` 0 and pass each answer's `next_cursor` to the next call; `has_more` says another page is ready now.

```json
{"runtime_id": "r-…", "next_cursor": 3, "has_more": false, "missed": 0, "evicted_total": 0, "page_lost_total": 0,
 "entries": [
  {"seq": 1, "time": 1793646575860, "kind": "console", "level": "warn", "frame_id": "main", "document_id": "d-…", "message": "warned 1 {\"a\":[1,2]}"},
  {"seq": 2, "time": 1793646575862, "kind": "uncaught_error", "frame_id": "main", "document_id": "d-…",
   "message": "uncaught exception in a timer: Error: timer threw", "stack": "@http://…/diag.html:7:30\n…"},
  {"seq": 3, "time": 1793646575901, "kind": "request_failed", "frame_id": "f-…", "document_id": "d-…",
   "resource": "fetch", "method": "GET", "url": "http://…/missing.json", "status": 404}]}
```

| `kind` | Recorded when |
|---|---|
| `console` | The page calls `console.error` or `console.warn` (`level`); `console.log` and `console.info` are not recorded |
| `uncaught_error` | A script, listener, timer, observer or custom element callback throws and nothing catches it, or `reportError` reports an error, and the page did not cancel the window's `error` event (an `onerror` returning true cancels it, as in Firefox); with `filename`, `line`, `column` when known |
| `unhandled_rejection` | A Promise is rejected with no handler (the `unhandledrejection` event) |
| `request_failed` | A `fetch` or `XMLHttpRequest` ends in a network error or an HTTP status of 400 or more, an image does not load, a WebSocket does not open, or a top-level navigation's load fails (`resource`: `fetch`, `image`, `websocket`, `document`; `status` or `error`) |
| `records_dropped` | A page made more records between two calls than its own buffer holds (500 records or 512 KiB); `count` of the oldest were dropped |
| `records_lost` | A document was replaced or its frame removed before its records were read; `count` is at least how many |

`time` is the wall clock in milliseconds; records of the page, its frames and the service are in time order, and `seq` follows it. A frame that cannot hand over its records within 2 seconds (a busy page) is listed in `unanswered`; its records come with a later call, after the ones already numbered. The service keeps the latest 1000 records (1 MiB) of the open runtime; `missed` counts records evicted between your cursor and the first one returned, `evicted_total` all evicted so far and `page_lost_total` the counts of `records_dropped` and `records_lost`. A closed or exited runtime's records stay readable with its `runtime_id` until the next `runtime.open`, which starts over at `seq` 1; `runtime.close` collects the documents' records first (for up to a second).

Messages are bounded (4 KiB, stacks 8 KiB) and made without running page code: an error argument is "Name: message", plain data is JSON, other objects are `[object Class]`. The runtime's own reports (uncaught exceptions, failed script loads, navigation warnings) are recorded even when the page replaces `console.error`, as Firefox shows them. Same-origin frames that share their parent's runtime have no `frame_id` of their own: their records carry the parent's `frame_id` and `document_id` and the frame's `url`. Not recorded: what a page logs after replacing `console.error` with a function that does not call the previous one (Firefox does not show it either), and the runtime's `uncaught (in promise)` line (its `unhandled_rejection` record stands for it). The records can contain page data; they are returned to the client and never written to `mcp.log`.

### Cancellation and lost replies

A call whose request goes away cancels its own operation, and only that one: a 2026-07-28 client closing the response stream, or a 2025-11-25 client's `notifications/cancelled`. A cancelled operation that had started is asked to stop in the page (its cleanup handlers run); it is not rolled back. A runtime that cannot answer within a second is killed, as described in [cancellation and runaway scripts](viewer.md#runtime-control). `runtime.open`, `runtime.close` and `page.clear_history` are not cancelled by a lost request; they finish.

A lost reply is not evidence that nothing happened. Ask `operation.status` with the same `operation_id`; do not retry a mutating operation whose status is `unknown`.

## Limits and access

| Bound | Value |
|---|---|
| Request body | 1 MiB (HTTP 413, or connection close on stdio, above the limit) |
| Script source | 128 KiB; arguments 256 KiB encoded |
| Result value | 1 MiB, depth 64; a whole result over 3 MiB keeps the value in `structuredContent` only |
| Pending operations | 64 (4 MiB of sources), 8 awaiting Promises |
| Deadline | 1 to 60,000 ms from admission, default 10,000 |
| Legacy HTTP protocol sessions | 16 at once, ended after 10 idle minutes |
| Page read | 20,000 characters of items by default, 200,000 at most; 500 references and about 0.3 s per call; 8 cursors per document |
| Page diagnostics | 1000 records / 1 MiB kept per runtime, 100 per call; 500 records / 512 KiB per document between calls |

The HTTP endpoint listens on IPv4 loopback with the viewer. Before the SDK reads the request, the endpoint requires the listener's own `Host`, an `Origin` (when sent) equal to the viewer's origin, an empty query string and the bearer token. Each service controls one top-level page. Use the open-tabs resource to discover child viewer URLs. Not supported: remote hosting, OAuth, screenshots, isolated script worlds and scripts that run on every new document.

The service writes one line per call to `mcp.log` in the session directory: time, tool, operation id, outcome code, duration and sizes. Tokens, scripts, arguments, results and page content are not logged. Values an authenticated client asks for can contain page data; keep client transcripts as private as the profile.

## How it is hosted

`--mcp` serves the viewer on its ASGI frontend (`bench/viewer_asgi.py`, uvicorn on a thread of the driver process). `--mcp-stdio` serves the viewer on the standard-library frontend and runs the SDK's stdio server on a driver thread. Both MCP transports share the tool handlers in `bench/mcp_service.py` and the broker in `bench/runtime_control.py`. Run the checks with the environment's Python.

```sh
~/.local/share/mini-runtime/mcp-venv/bin/python bench/test_mcp_service.py
~/.local/share/mini-runtime/mcp-venv/bin/python bench/test_mcp.py Stdio
VIEWER_FRONTEND=asgi ~/.local/share/mini-runtime/mcp-venv/bin/python bench/test_http_viewer.py
```
