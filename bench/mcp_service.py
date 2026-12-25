"""MCP tool handlers for the standalone viewer and their HTTP and stdio hosts.

/mcp on the viewer's loopback origin, hosted by the ASGI frontend (viewer_asgi.py) beside the
viewer's own routes, in the driver's process. The official Python MCP SDK (pinned in
tools/requirements-mcp.txt) speaks the protocol: MCP 2026-07-28's single-exchange requests and the
2025-11-25 initialize handshake with its sessions, JSON or SSE responses, version checks and
cancellation. This module maps tools onto runtime control (runtime_control.Application and its
Broker) and exposes the viewer's child-window state as a resource. Neither transport runs in the
page runtime.

Stdio uses the same tool handlers through the SDK's pipe transport. The launching client owns the
session; stdin EOF stops the viewer and runtime.

- Access: every request needs the MCP bearer token (its own mode-600 file, not the renderer's URL
  token), the listener's Host and, when sent, its Origin; a query string is refused, so a renderer
  URL token is never accepted here. These are checked before the SDK sees the request.
- A protocol connection or session is not an owner: connecting or disconnecting never opens, closes
  or attaches anything. A tool call whose request goes away (a modern client closing its response
  stream, a legacy client's cancellation or session deletion) cancels only that call's operation in
  the broker; its outcome stays available to operation.status.
- Default logs (`log_file`) hold the tool, operation id, timing, sizes and outcome code; never the
  token, scripts, arguments, results or page content.
"""
import asyncio
from collections import OrderedDict
from contextlib import asynccontextmanager, nullcontext
import json
import logging
import threading
import time
from urllib.parse import urlsplit

import anyio
import jsonschema
import mcp_types as types
from mcp.server.lowlevel import Server
from mcp.server.stdio import stdio_server
from mcp.server.streamable_http_manager import StreamableHTTPSessionManager
from mcp.server.subscriptions import InMemorySubscriptionBus, ListenHandler, ResourceUpdated
from mcp.server.transport_security import TransportSecuritySettings
from mcp.shared.exceptions import MCPError

import runtime_control
from http_viewer import MAX_CHOICE_BYTES, MAX_CHOICE_FILES
from runtime_control import ACTIONS, ControlError, OperationFailed

VERSION = "1"
MAX_REQUEST = 1024 * 1024           # one incoming MCP request
MAX_RESPONSE = 3 * 1024 * 1024      # one tool result, structured value and text fallback together
MAX_SESSIONS = 16                   # legacy (2025-11-25) protocol sessions at once
SESSION_IDLE_S = 600                # a legacy session idle this long is ended
RETAIN_COUNT = runtime_control.RETAIN_COUNT
RETAIN_S = runtime_control.RETAIN_S
WINDOWS_URI = "mini-runtime://viewer/windows"

# ---- tool schemas ----

ID = {"type": "string", "minLength": 1, "maxLength": 128}
OPERATION = dict(ID, description="Caller-chosen id of this mutating operation: repeating it with the same arguments returns the "
                                 "same operation and outcome; operation.status and operation.cancel take it")
RUNTIME = dict(ID, description="The runtime's id, from runtime.open or runtime.list")
FRAME = dict(ID, default="main", description="main, or a child frame's id from page.info")
DOCUMENT = dict(ID, description="The frame's current document id, from page.info or the last result; a replaced document "
                                "fails with stale_document")
TIMEOUT = {"type": "integer", "minimum": 1, "maximum": runtime_control.MAX_DEADLINE_MS,
           "description": f"Total deadline from admission, in ms (default {runtime_control.DEADLINE_MS})"}
TARGET = {"type": "object", "description": "Exactly one element: a CSS selector matched in the document, or a node_ref from "
                                           "page.read (also one in a frame read by frame_ref) or context.ref", "minProperties": 1, "maxProperties": 1, "additionalProperties": False,
          "properties": {"selector": {"type": "string", "minLength": 1, "maxLength": 4096},
                         "node_ref": {"type": "string", "minLength": 1, "maxLength": 4096}}}
PATHS = {"type": "array", "minItems": 1, "maxItems": MAX_CHOICE_FILES, "items": {"type": "string", "minLength": 1, "maxLength": runtime_control.MAX_PATH},
         "description": "Absolute paths of regular files on the machine TabBraid runs on"}
MODIFIERS = {"type": "array", "items": {"enum": ["ctrl", "shift", "alt", "meta"]}, "uniqueItems": True}
PAIR = {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2}


def obj(properties, required=(), extra=False):
    return {"type": "object", "properties": properties, "required": list(required), "additionalProperties": extra}


def document_tool(properties, required=()):
    return obj(dict({"runtime_id": RUNTIME, "frame_id": FRAME, "document_id": DOCUMENT, "operation_id": OPERATION,
                     "timeout_ms": TIMEOUT}, **properties), ("runtime_id", "document_id", "operation_id") + tuple(required))


OUTCOME = obj({"operation_id": {"type": "string"}, "runtime_id": {"type": "string"}, "frame_id": {"type": "string"},
               "document_id": {"type": "string"}, "sequence": {"type": "array", "items": {"type": "integer"}},
               "state": {"type": "string"}, "result": {"type": "object"}},
              ("operation_id", "runtime_id", "frame_id", "document_id", "state", "result"), extra=True)
RUNTIME_INFO = obj({"runtime_id": {"type": "string"}, "state": {"type": "string"}, "url": {"type": ["string", "null"]},
                    "pid": {"type": ["integer", "null"]}, "renderer": {"type": "object"}},
                   ("runtime_id", "state", "url", "pid", "renderer"), extra=True)
PAGE_INFO = dict(RUNTIME_INFO, required=RUNTIME_INFO["required"] + ["frames", "injected"],
                 properties=dict(RUNTIME_INFO["properties"], frames={"type": "array", "items": {"type": "object"}},
                                 injected={"type": "boolean", "description": "Whether a caller's script (page.evaluate) was admitted "
                                           "for the current main document or a frame of it, or an earlier one can still act in it"}))

READ_ONLY = types.ToolAnnotations(read_only_hint=True, open_world_hint=False)
MUTATING = types.ToolAnnotations(read_only_hint=False, destructive_hint=True, idempotent_hint=False, open_world_hint=True)

TOOLS = {
    "runtime.list": ("The open runtime (none or one) with its state, URL, PID and whether a viewer tab is attached; and what "
                     "became of the previous one.", obj({}), obj({"runtimes": {"type": "array", "items": RUNTIME_INFO},
                                                                   "previous": {"type": "object"}}, ("runtimes",)), READ_ONLY),
    "runtime.open": ("Open an http(s) page in the empty runtime slot; returns once its document is ready (parsed, "
                     "DOMContentLoaded; after 2 s even if one of its scripts is still loading) with the runtime, frame and document ids and the viewer URL a person can open. Fails "
                     "with runtime_exists while a runtime is open. Not cancelled when the request goes away.",
                     obj({"url": {"type": "string", "format": "uri", "pattern": "^https?://", "maxLength": 8192},
                          "viewport": dict(PAIR, items={"type": "integer", "minimum": 1, "maximum": 8192},
                                           description="[width, height] in CSS pixels until a viewer tab sets its own"),
                          "operation_id": OPERATION}, ("url", "operation_id")),
                     dict(PAGE_INFO, required=PAGE_INFO["required"] + ["operation_id", "viewer_url"],
                          properties=dict(PAGE_INFO["properties"], operation_id={"type": "string"}, viewer_url={"type": "string"})),
                     types.ToolAnnotations(read_only_hint=False, destructive_hint=False, idempotent_hint=False, open_world_hint=True)),
    "runtime.close": ("Close the runtime and its frames; page state is lost. The MCP endpoint and the viewer URL stay for "
                      "another open.", obj({"runtime_id": RUNTIME, "operation_id": OPERATION}, ("runtime_id", "operation_id")),
                      obj({"runtime_id": {"type": "string"}, "state": {"const": "closed"}, "forced": {"type": "boolean"},
                           "operation_id": {"type": "string"}}, ("runtime_id", "state", "operation_id"), extra=True), MUTATING),
    "page.info": ("The page's URL, state, viewport, viewer state, and each frame's frame_id with its current document_id and "
                  "last-read URL, title and history position; and `injected`, whether a script was sent into the page since "
                  "its main document loaded.", obj({"runtime_id": RUNTIME}, ("runtime_id",)), PAGE_INFO, READ_ONLY),
    "page.read": ("Read the document as a person sees it, without running any script of yours: visible text (with its heading "
                  "level), links, buttons, form fields (label, type, choices, required, current value; a password field says only "
                  "whether it is filled) and child frames, in page order. Changes nothing. Each link, button and field has a "
                  "node_ref for page.click, page.type and page.key. A long page comes in parts: pass next_cursor as cursor for the "
                  "next one. Read a child frame with its frame_id and document_id, or, when it has none, with its frame_ref.",
                  obj({"runtime_id": RUNTIME, "frame_id": FRAME, "document_id": DOCUMENT,
                       "cursor": dict(ID, description="A previous call's next_cursor: go on from there (stale_cursor when the page "
                                                      "changed at that place: start again)"),
                       "frame_ref": dict(ID, description="A frame item's frame_ref: read that frame's document"),
                       "max_chars": {"type": "integer", "minimum": runtime_control.READ_MIN_CHARS,
                                     "maximum": runtime_control.READ_MAX_CHARS, "default": runtime_control.READ_CHARS,
                                     "description": "About how much to return, in characters of JSON"},
                       "timeout_ms": TIMEOUT}, ("runtime_id", "document_id")),
                  obj({"runtime_id": {"type": "string"}, "frame_id": {"type": "string"}, "document_id": {"type": "string"},
                       "url": {"type": "string"}, "title": {"type": "string"},
                       "items": {"type": "array", "items": obj({"type": {"enum": ["text", "link", "button", "field", "frame"]}},
                                                               ("type",), extra=True)},
                       "next_cursor": {"type": ["string", "null"]}, "has_more": {"type": "boolean"}},
                      ("runtime_id", "frame_id", "document_id", "url", "title", "items", "next_cursor", "has_more")), READ_ONLY),
    "page.evaluate": ("Call `script`, a JavaScript function expression, once as fn(args, context) in the document's page realm "
                      "and await a returned Promise. The value must be JSON data (null, booleans, strings, finite numbers, "
                      "dense arrays, plain objects): result is {kind: 'value', value} or {kind: 'undefined'}; anything else is "
                      "an error, never converted. context has operation_id, onCleanup(fn), signal, cancelled, ref(node) and "
                      "node(ref). May change the page.",
                      document_tool({"script": {"type": "string", "minLength": 1, "maxLength": runtime_control.MAX_SOURCE},
                                     "args": {"description": "JSON data passed to the function as its first argument "
                                                             "(default null)"}}, ("script",)), OUTCOME, MUTATING),
    "page.click": ("Press and release the pointer at the centre of the target as runtime input (pointer and mouse events, "
                   "focus, default action). The target must be visible and not covered.",
                   document_tool({"target": TARGET, "button": {"enum": ["left", "middle", "right"], "default": "left"},
                                  "modifiers": MODIFIERS}, ("target",)), OUTCOME, MUTATING),
    "page.type": ("Focus the target if needed (caret at the end) and type `text` one key at a time through the editing path "
                  "(keydown, beforeinput, the edit, input, keyup); a line break is Enter.",
                  document_tool({"target": TARGET, "text": {"type": "string", "minLength": 1, "maxLength": runtime_control.MAX_TYPE}},
                                ("target", "text")), OUTCOME, MUTATING),
    "page.key": ("Press one key (a character, or Enter, Backspace, Delete, Escape, ArrowLeft, ArrowRight, Home, End) on the "
                 "target, focused first, or on the focused element.",
                 document_tool({"key": {"type": "string", "minLength": 1, "maxLength": 16}, "modifiers": MODIFIERS,
                                "target": TARGET}, ("key",)), OUTCOME, MUTATING),
    "page.scroll": ("Scroll the document, or a scroll-container target, to [x, y] or by [dx, dy]; returns the offsets before "
                    "and after.", dict(document_tool({"target": TARGET, "to": PAIR, "by": PAIR}),
                                       oneOf=[{"required": ["to"]}, {"required": ["by"]}]), OUTCOME, MUTATING),
    "page.set_files": ("Set the files of a file input to files of the machine TabBraid runs on, as if a person had chosen them: the "
                       "page gets input and change events, but no user activation. Only regular files in the folders given with "
                       "--mcp-files when TabBraid was started, after following symbolic links; files_disabled when none was "
                       f"given. At most {MAX_CHOICE_BYTES // 1048576} MB and {MAX_CHOICE_FILES} files. The input may be hidden, as "
                       "behind a page's own upload button, but not disabled, and a folder input (webkitdirectory) is refused. "
                       "Give only files the user wants this site to have.",
                       document_tool({"target": TARGET, "paths": PATHS}, ("target", "paths")), OUTCOME, MUTATING),
    "page.navigate": ("Navigate the main frame: goto a URL, reload, back or forward. Returns the new document_id once the new "
                      "document is ready (as runtime.open), or the same one for a navigation within the document.",
                      document_tool({"action": {"enum": ["goto", "reload", "back", "forward"]},
                                     "url": {"type": "string", "pattern": "^https?://", "maxLength": 8192}}, ("action",)),
                      OUTCOME, MUTATING),
    "page.clear_history": ("Drop what is left of the documents before the current one: the other back and forward entries, "
                           "sessionStorage of every origin, page.diagnostics records, kept operation outcomes "
                           "(operation.status then answers unknown) and windows opened from the page, which are closed. Cookies, "
                           "localStorage, IndexedDB, Cache Storage and permissions stay. Go to another document first: the "
                           "current one keeps its content. Fails with clear_incomplete, naming each part in not_cleared, when "
                           "anything is left; calling again is safe. Not cancelled when the request goes away.",
                           obj({"runtime_id": RUNTIME, "document_id": dict(ID, description="The main frame's current document id"),
                                "timeout_ms": dict(TIMEOUT, description="Total deadline, in ms "
                                                   f"(default {runtime_control.DEADLINE_MS})")}, ("runtime_id", "document_id")),
                           obj({"runtime_id": {"type": "string"}, "document_id": {"type": "string"},
                                "cleared": {"type": "array", "items": {"enum": list(runtime_control.CLEAR_PARTS)}},
                                "windows_closed": {"type": "integer"}},
                               ("runtime_id", "document_id", "cleared", "windows_closed")),
                           types.ToolAnnotations(read_only_hint=False, destructive_hint=True, idempotent_hint=True, open_world_hint=False)),
    "page.diagnostics": ("The page's console errors and warnings, uncaught errors, unhandled promise rejections and failed "
                         "requests (network errors, HTTP error statuses, images that did not load, WebSockets that did not "
                         "open), of the top document and its frames, oldest first. Records since the last call are collected "
                         f"first. Pass the previous next_cursor as cursor to read on; at most {runtime_control.DIAG_PAGE} per "
                         f"call. The service keeps the latest {runtime_control.DIAG_MAX} records (1 MiB): `missed` counts records "
                         "evicted after your cursor, and records_dropped/records_lost entries say where a page lost its own. "
                         "Read-only; the records can contain page data.",
                         obj({"runtime_id": RUNTIME,
                              "cursor": {"type": "integer", "minimum": 0, "default": 0,
                                         "description": "Return records after this seq: 0 for the oldest kept, else the "
                                                        "previous call's next_cursor"},
                              "limit": {"type": "integer", "minimum": 1, "maximum": runtime_control.DIAG_PAGE,
                                        "default": runtime_control.DIAG_PAGE}}, ("runtime_id",)),
                         obj({"runtime_id": {"type": "string"},
                              "entries": {"type": "array", "items": obj({"seq": {"type": "integer"}, "time": {"type": "integer"},
                                                                         "kind": {"enum": ["console", "uncaught_error", "unhandled_rejection",
                                                                                           "request_failed", "records_dropped", "records_lost"]},
                                                                         "frame_id": {"type": "string"},
                                                                         "document_id": {"type": ["string", "null"]}},
                                                                        ("seq", "time", "kind", "frame_id"), extra=True)},
                              "next_cursor": {"type": "integer"}, "has_more": {"type": "boolean"},
                              "missed": {"type": "integer"}, "evicted_total": {"type": "integer"},
                              "page_lost_total": {"type": "integer"},
                              "unanswered": {"type": "array", "items": {"type": "string"}}},
                             ("runtime_id", "entries", "next_cursor", "has_more", "missed")),
                         READ_ONLY),
    "operation.status": ("An operation's state and retained outcome (up to 32, for 5 minutes); 'unknown' once evicted. Do "
                         "not retry an unknown mutating operation automatically.",
                         obj({"operation_id": ID}, ("operation_id",)),
                         obj({"operation_id": {"type": "string"}, "state": {"type": "string"}}, ("operation_id", "state"), extra=True),
                         READ_ONLY),
    "operation.cancel": ("Cancel an operation: a queued one never runs; a started one is asked to stop and is not undone "
                         "(or its runtime is terminated when it cannot answer).",
                         obj({"operation_id": ID}, ("operation_id",)),
                         obj({"operation_id": {"type": "string"}, "state": {"type": "string"}}, ("operation_id", "state"), extra=True),
                         types.ToolAnnotations(read_only_hint=False, destructive_hint=False, idempotent_hint=True, open_world_hint=False)),
}

INSTRUCTIONS = ("Controls one mini-runtime page. Open one with runtime.open (or find it with runtime.list), read frame and "
                "document ids with page.info, read the page with page.read, then use page.evaluate for custom "
                "inspection, waiting and scripted interaction, page.click/type/key/scroll/navigate for basic input, page.set_files for a file input, and page.diagnostics for the page's "
                "errors and failed requests. Every page tool needs the current document_id; mutating tools need a fresh "
                "operation_id. A person can watch the same page at the viewer URL. Discover child tabs by reading "
                "mini-runtime://viewer/windows or subscribing to its changes.")


class Lifecycle:
    """A runtime.open or runtime.close kept for deduplication and operation.status, beside the
    broker's operations (those are the broker's)."""

    def __init__(self, op_id, tool, fp):
        self.id, self.tool, self.fingerprint = op_id, tool, fp
        self.state = "running"
        self.result = self.error = None
        self.finished = None
        self.done = threading.Event()

    def outcome(self):
        out = {"operation_id": self.id, "tool": self.tool, "state": self.state}
        if self.error is not None:
            out["error"] = self.error
        elif self.result is not None:
            out["result"] = self.result
        return out


class ToolServer:
    """Share tool schemas, dispatch and operation tracking across MCP transports."""

    def __init__(self, app, log_file=None):
        self.app, self.broker = app, app.broker
        self.subscriptions = InMemorySubscriptionBus()
        self.server = Server("mini-runtime-viewer", version=VERSION, instructions=INSTRUCTIONS,
                             on_list_tools=self.list_tools, on_call_tool=self.call_tool,
                             on_list_resources=self.list_resources, on_read_resource=self.read_resource,
                             on_subscriptions_listen=ListenHandler(self.subscriptions, max_subscriptions=16,
                                                                   max_buffered_events=32))
        self.tools = [types.Tool(name=name, description=description, input_schema=params, output_schema=output, annotations=hints)
                      for name, (description, params, output, hints) in TOOLS.items()]
        self.validators = {name: jsonschema.Draft202012Validator(spec[1]) for name, spec in TOOLS.items()}
        # (worker threads: operations wait in `work`; status, cancel, list, info and close in `quick`,
        # so they stay available when the queue is full)
        self.work = anyio.CapacityLimiter(runtime_control.MAX_QUEUED + runtime_control.MAX_AWAITING + 8)
        self.quick = anyio.CapacityLimiter(16)
        self.lock = threading.Lock()
        self.lifecycle = OrderedDict()
        app.other_outcomes.append(self.forget_outcomes)
        self.log = logging.getLogger("mrt.mcp")
        self.log.propagate = False
        self.log.setLevel(logging.INFO)
        if log_file:
            handler = logging.FileHandler(log_file)
            handler.setFormatter(logging.Formatter("%(asctime)s %(message)s"))
            self.log.addHandler(handler)
        # (the SDK's own request logging stays at warnings)
        for name in ("mcp", "httpx2", "uvicorn"):
            logging.getLogger(name).setLevel(logging.WARNING)

    # ---- resources ----

    def windows(self):
        windows = self.app.service.viewer.open_windows()
        return [
            {"id": window["id"], "state": window["state"], "url": window["url"],
             **({"viewer_url": window["viewer"]} if window.get("viewer") else {})}
            for window in windows
        ]

    async def list_resources(self, ctx, params):
        return types.ListResourcesResult(resources=[
            types.Resource(uri=WINDOWS_URI, name="viewer-windows", title="Open viewer tabs",
                           description="Child tabs opened by the current runtime, with their viewer URLs when ready.",
                           mime_type="application/json"),
        ])

    async def read_resource(self, ctx, params):
        if str(params.uri) != WINDOWS_URI:
            raise MCPError(-32002, "Unknown resource")
        return types.ReadResourceResult(contents=[
            types.TextResourceContents(uri=WINDOWS_URI, mime_type="application/json",
                                       text=json.dumps({"windows": self.windows()})),
        ])

    @asynccontextmanager
    async def window_updates(self):
        """Coalesce driver-thread window changes into an SDK resource invalidation."""
        service = self.app.service
        loop = asyncio.get_running_loop()
        changed = asyncio.Event()
        lock = threading.Lock()
        watching, pending = True, False

        def notify():
            nonlocal pending
            with lock:
                if watching and not pending:
                    pending = True
                    loop.call_soon_threadsafe(changed.set)

        async def publish():
            nonlocal pending
            previous = self.windows()
            while True:
                await changed.wait()
                with lock:
                    pending = False
                    changed.clear()
                windows = self.windows()
                if windows != previous:
                    previous = windows
                    await self.subscriptions.publish(ResourceUpdated(WINDOWS_URI))

        service.on_windows_changed = notify
        try:
            async with anyio.create_task_group() as tasks:
                tasks.start_soon(publish)
                try:
                    yield
                finally:
                    tasks.cancel_scope.cancel()
        finally:
            with lock:
                watching = False
            service.on_windows_changed = None

    # ---- tools ----

    async def list_tools(self, ctx, params):
        return types.ListToolsResult(tools=self.tools)

    async def call_tool(self, ctx, params):
        name, args = params.name, params.arguments or {}
        if name not in TOOLS:
            raise MCPError(-32602, f"Unknown tool: {name}")
        started = time.monotonic()
        code = "ok"
        size = 0
        try:
            error = next(iter(sorted(self.validators[name].iter_errors(args), key=lambda e: list(e.absolute_path))), None)
            if error is not None:
                where = "/".join(map(str, error.absolute_path)) or "arguments"
                raise ControlError("invalid_request", f"{where}: {error.message}"[:500])
            with self.page_use(name, args):
                result = await self.run(name, args)
            out, size = self.result(result, False)
            return out
        except ControlError as e:
            code = e.code
            body = e.to_json()
            error = {k: body.pop(k) for k in ("code", "message", "phase", "execution_state")}
            out, size = self.result(dict(body, error=error), True)
            return out
        except anyio.get_cancelled_exc_class():
            code = "request_cancelled"
            raise
        except Exception as e:
            code = "internal_error"
            self.log.info("internal error in %s: %s", name, type(e).__name__)
            out, size = self.result({"error": {"code": "internal_error", "message": "internal error in the MCP service",
                                               "phase": "service", "execution_state": "unknown"}}, True)
            return out
        finally:
            self.log.info("tool %s op=%s %s %.0fms in=%d out=%d", name, args.get("operation_id", "-") if isinstance(args, dict) else "-",
                          code, (time.monotonic() - started) * 1000, len(json.dumps(args)), size)

    @staticmethod
    def result(value, error):
        """A CallToolResult: `value` as structured content and as JSON text, the text dropped to a
        note when both would pass MAX_RESPONSE. A lone surrogate in it, which a page's strings can
        hold and UTF-8 cannot, becomes U+FFFD; `value` itself is not changed."""
        text = json.dumps(value, separators=(",", ":"), ensure_ascii=False)
        try:
            text.encode()
        except UnicodeEncodeError:
            # Every tool's reply passes here, so no transport meets a string it cannot encode: the
            # SDK's stdio writer would end the service. Through UTF-16, two halves that meet
            # become their character.
            text = text.encode("utf-16-le", "surrogatepass").decode("utf-16-le", "replace")
            value = json.loads(text)
        if 2 * len(text) > MAX_RESPONSE:
            text = json.dumps({"note": "the value is in structuredContent only (too large to repeat as text)"})
        return types.CallToolResult(content=[types.TextContent(type="text", text=text)], structured_content=value,
                                    is_error=error), len(text)

    def blocking(self, fn, *args, limiter=None):
        return anyio.to_thread.run_sync(fn, *args, limiter=limiter or self.quick, abandon_on_cancel=True)

    def page_use(self, name, args):
        """A context manager that counts a page.* call as use of the open page while the call runs
        (Viewer.tool_use); entered before the call reaches the page, so a visible page does not
        hibernate under it. Any other call, or one for a runtime that is not open, counts as nothing."""
        slot = self.broker.slot
        if not name.startswith("page.") or slot is None or slot["id"] != args["runtime_id"] or slot["viewer"] is None:
            return nullcontext()
        return slot["viewer"].tool_use()

    async def run(self, name, args):
        app, broker = self.app, self.broker
        if name == "runtime.list":
            return await self.blocking(broker.list)
        if name == "page.info":
            return await self.blocking(broker.info, args["runtime_id"])
        if name == "page.diagnostics":
            return await self.blocking(broker.diagnostics, args["runtime_id"], args.get("cursor", 0),
                                       args.get("limit", runtime_control.DIAG_PAGE))
        if name == "page.read":
            return await self.run_read(args)
        if name == "page.clear_history":
            return await self.blocking(self.app.clear_history, args, limiter=self.work)
        if name == "operation.status":
            return await self.blocking(self.status, args["operation_id"])
        if name == "operation.cancel":
            with self.lock:
                entry = self.lifecycle.get(args["operation_id"])
            if entry is not None:
                raise ControlError("invalid_request", f"{entry.tool} cannot be cancelled; read its outcome with operation.status")
            return await self.blocking(broker.cancel, args["operation_id"])
        if name in ("runtime.open", "runtime.close"):
            return await self.run_lifecycle(name, args)
        return await self.run_operation(name, args)

    def status(self, op_id):
        with self.lock:
            self.trim()
            entry = self.lifecycle.get(op_id)
            if entry is not None:
                return entry.outcome()
        return self.broker.status(op_id)

    def trim(self):
        """(under self.lock) forget finished lifecycle outcomes past the retention bounds"""
        now = time.monotonic()
        finished = [k for k, e in self.lifecycle.items() if e.finished is not None]
        for k in finished:
            entry = self.lifecycle[k]
            if now - entry.finished > RETAIN_S or len(finished) > RETAIN_COUNT:
                del self.lifecycle[k]
                finished.remove(k)

    def forget_outcomes(self):
        """page.clear_history: forget the kept runtime.open and runtime.close outcomes, which have the
        page's URL and title; how many are still running."""
        with self.lock:
            for op_id in [k for k, e in self.lifecycle.items() if e.finished is not None]:
                del self.lifecycle[op_id]
            return len(self.lifecycle)

    async def run_lifecycle(self, name, args):
        """runtime.open and runtime.close: deduplicated by operation_id, run to their end in a
        thread of their own whether or not the request stays (an open cannot be taken back)."""
        op_id = args["operation_id"]
        fp = runtime_control.fingerprint(name, {k: v for k, v in args.items() if k != "operation_id"})
        with self.lock:
            self.trim()
            entry = self.lifecycle.get(op_id)
            if entry is None:
                if self.broker.status(op_id).get("state") != "unknown":
                    raise ControlError("operation_conflict", "operation_id is already used by another operation")
                entry = self.lifecycle[op_id] = Lifecycle(op_id, name, fp)
                threading.Thread(target=self.lifecycle_thread, args=(entry, args), daemon=True, name="mcp-" + name).start()
            elif entry.fingerprint != fp:
                raise ControlError("operation_conflict", "operation_id was used with other arguments")
        await self.blocking(entry.done.wait, limiter=self.work)
        with self.lock:
            if entry.error is not None:
                raise ControlError(entry.error["code"], entry.error["message"], entry.error["phase"], entry.error["execution_state"])
            return dict(entry.result, operation_id=op_id)

    def lifecycle_thread(self, entry, args):
        try:
            if entry.tool == "runtime.open":
                req = {"url": args["url"], **({"viewport": args["viewport"]} if "viewport" in args else {})}
                result, state = self.app.open(req), "done"
            else:
                result, state = self.app.close({"runtime_id": args["runtime_id"]}), "done"
            error = None
        except ControlError as e:
            result, error, state = None, e.to_json(), "failed"
        except Exception as e:
            result, state = None, "failed"
            error = {"code": "internal_error", "message": type(e).__name__, "phase": "service", "execution_state": "unknown"}
        with self.lock:
            entry.result, entry.error, entry.state = result, error, state
            entry.finished = time.monotonic()
        entry.done.set()

    async def run_read(self, args):
        """page.read: an operation without a caller's id, cancelled when its request goes away"""
        broker = self.broker
        op = await self.blocking(lambda: broker.read(args["runtime_id"], args.get("frame_id", "main"), args["document_id"],
                                                     args.get("cursor"), args.get("frame_ref"), args.get("max_chars"), args.get("timeout_ms")))
        try:
            return await self.blocking(broker.read_outcome, op, limiter=self.work)
        except anyio.get_cancelled_exc_class():
            with anyio.CancelScope(shield=True):
                await anyio.to_thread.run_sync(broker.cancel, op.id, limiter=self.quick)
            raise

    async def run_operation(self, name, args):
        """page.evaluate and the basic actions: admitted by the broker, then awaited; a request that
        goes away cancels its operation (and only it), whose outcome stays for operation.status."""
        broker = self.broker
        op_id = args["operation_id"]
        with self.lock:
            if op_id in self.lifecycle:
                raise ControlError("operation_conflict", "operation_id is already used by another operation")
        identity = (op_id, args["runtime_id"], args.get("frame_id", "main"), args["document_id"])
        if name == "page.evaluate":
            op = await self.blocking(lambda: broker.evaluate(*identity, args["script"], args.get("args"), args.get("timeout_ms")))
        else:
            params = {k: v for k, v in args.items() if k not in runtime_control.IDENTITY_KEYS}
            op = await self.blocking(lambda: broker.act(name, *identity, params, args.get("timeout_ms")))
        try:
            outcome = await self.blocking(broker.wait, op, limiter=self.work)
        except anyio.get_cancelled_exc_class():
            with anyio.CancelScope(shield=True):
                await anyio.to_thread.run_sync(broker.cancel, op.id, limiter=self.quick)
            raise
        if "error" in outcome:
            raise OperationFailed(outcome)
        return outcome


class Endpoint(ToolServer):
    """Mount on viewer_asgi.Service before it starts to serve /mcp on the viewer origin."""

    def __init__(self, app, service, log_file=None):
        super().__init__(app, log_file)
        self.service = service
        self.token = app.token
        self.netloc = urlsplit(service.origin).netloc
        self.manager = StreamableHTTPSessionManager(
            app=self.server, json_response=False, stateless=False, max_request_body_size=MAX_REQUEST,
            session_idle_timeout=SESSION_IDLE_S, max_sessions=MAX_SESSIONS,
            security_settings=TransportSecuritySettings(enable_dns_rebinding_protection=True, allowed_hosts=[self.netloc],
                                                        allowed_origins=[service.origin]))

    @asynccontextmanager
    async def lifespan(self):
        async with self.window_updates(), self.manager.run():
            yield

    # ---- HTTP: access policy, then the SDK ----

    async def __call__(self, scope, receive, send):
        if scope["type"] != "http":
            if scope["type"] == "websocket":
                await send({"type": "websocket.close"})
            return
        headers = {k.decode("latin-1").lower(): v.decode("latin-1") for k, v in scope["headers"]}
        path = scope.get("raw_path", b"").decode("latin-1").split("?", 1)[0]
        refused = None
        if path != "/mcp":
            refused = 404, "Not found"
        elif headers.get("host") != self.netloc:
            refused = 403, "Unexpected Host"
        elif headers.get("origin", self.service.origin) != self.service.origin:
            refused = 403, "Unexpected Origin"
        elif scope.get("query_string"):
            # (the renderer's URL token is never a credential here; nor is any query)
            refused = 400, "No query parameters: send the MCP token in Authorization"
        else:
            auth = headers.get("authorization", "")
            if not runtime_control.Application.authorized(auth, self.token):
                refused = 401, "Invalid or missing MCP bearer token"
            else:
                try:
                    if int(headers.get("content-length", "0")) > MAX_REQUEST:
                        refused = 413, "Request too large"
                except ValueError:
                    refused = 400, "Invalid Content-Length"
        if refused:
            body = json.dumps({"error": refused[1]}).encode()
            extra = [(b"www-authenticate", b'Bearer realm="mini-runtime-viewer"')] if refused[0] == 401 else []
            await send({"type": "http.response.start", "status": refused[0],
                        "headers": [(b"content-type", b"application/json"), (b"content-length", str(len(body)).encode()),
                                    (b"cache-control", b"no-store")] + extra})
            await send({"type": "http.response.body", "body": body})
            self.log.info("http %s %s %d", scope["method"], path[:64], refused[0])
            return
        await self.manager.handle_request(scope, receive, send)

async def serve_stdio(app, stdin, stdout, log_file=None):
    tools = ToolServer(app, log_file)

    async def request_lines():
        while line := await anyio.to_thread.run_sync(stdin.readline, MAX_REQUEST + 2, abandon_on_cancel=True):
            if len(line.removesuffix(b"\n")) > MAX_REQUEST:
                tools.log.info("stdio request too large; closing connection")
                break
            if not line.endswith(b"\n"):  # EOF in the middle of a message
                break
            yield line.decode("utf-8", errors="replace")
        # Start viewer cleanup on EOF even if the client stopped reading responses.
        app.stop()

    try:
        async with tools.window_updates(), stdio_server(stdin=request_lines(), stdout=anyio.wrap_file(stdout)) as (read, write):
            await tools.server.run(read, write, tools.server.create_initialization_options())
    except* BrokenPipeError:
        pass  # The client closed its read end.


assert set(ACTIONS) <= set(TOOLS)
