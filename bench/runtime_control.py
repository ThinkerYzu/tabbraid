"""Runtime control for the standalone viewer: one runtime slot, its identities and an ordered,
bounded operation broker, independent of any renderer (DESIGN "Standalone viewer HTTP MCP service").

The application (`Application`) owns the viewer's HTTP listener, the slot and the broker for the
whole service lifetime; a runtime is opened into the slot, closed and opened again without the
listener going away. A renderer still attaches through the viewer API as before; control never
attaches, so it never displaces one.

Control commands reach the runtime as `control` records in the same per-runtime list as the
renderer's accepted input (http_viewer.Viewer.control), so one lock orders both and the runtime
runs them as input tasks in that order (bridge.js runControl). The runtime only runs a function
body and returns a string; what the string means, deadlines, retention and identity checks are
here. Asynchronous work stays pending here and is polled through the same path, so it never holds
the ingress lock while page timers, network completions and human input go on.

page.evaluate is built on that path: its in-page half is runtime_control.js, injected before the
page's scripts in each runtime document (mini_realsites.py sets MRT_EVAL_BEFORE in control mode),
which compiles the caller's function, awaits it and encodes its value strictly; here its envelope
becomes a result or a structured error. The basic actions (page.click, page.type, page.key,
page.scroll, page.navigate) use the same path: the helper runs each step of an action as one input
task, and page.navigate then waits here for the driver's evidence (the new document's commit, a
failed load or a refusal).

page.read returns the document's content (text, links, buttons, form fields, frames) as the helper's
own code reads it: the caller gives data only, nothing in the page changes, and its outcome is not
kept. The helper names a child frame by the driver's number and a link by its attribute; `_read_value`
makes them the frame's ids and an absolute URL.

page.diagnostics collects, on each call, what each document's helper recorded (console errors and
warnings, uncaught errors and rejections) and the failed requests the driver saw (request_outcome),
into one bounded ring per runtime, numbered in the order they happened (Diagnostics).

page.clear_history drops what is left of the documents before the current one (Broker.clear_history):
child windows, the session history and sessionStorage in the runtimes and in the driver,
diagnostics, and finished operations' outcomes. Every part is tried, and a part that was not
cleared is named in the error.

A started operation that is cancelled or passes its deadline is not just forgotten: a cancel record
goes to the runtime (the helper's cancel for an evaluation, a no-op for a plain execute) and the
runtime must answer it within CANCEL_GRACE_S. So must a record the runtime took, within
SYNC_TURN_S: a synchronous turn that long is cancelled the same way. A runtime that cannot answer
(an endless loop, a microtask flood, a trap that never returns) is killed with its child-frame
runtimes; its operations then end with execution_state "runtime_terminated". Nothing is reopened or
replayed.

page.set_files gives a file input files of this machine (`FileFolders`): only from the folders the
service was started with, none by default. The service reads them before the action is admitted; the
action's steps then fetch the bytes in the pieces of http_viewer.py's `hold_files`.

Locks: `Broker.lock` may be held while taking `Viewer.lock`, never the reverse; the viewer calls
its observer (this module) only outside its own lock.
"""
from collections import OrderedDict
from contextlib import contextmanager
import hashlib
import hmac
import json
import mimetypes
import os
import secrets
import stat
import threading
import time
from urllib.parse import quote, urljoin, urlsplit

from http_viewer import FILE_PIECE, MAX_CHOICE_BYTES, MAX_CHOICE_FILES

# Bounds (DESIGN "Bounds, authentication and evidence")
MAX_QUEUED = 64                     # operations admitted and not finished, async ones excepted
MAX_QUEUED_BYTES = 4 * 1024 * 1024  # their sources and arguments
MAX_AWAITING = 8                    # asynchronous operations not finished
MAX_SOURCE = 128 * 1024             # one source (or poll source), in characters
MAX_RESULT = 1024 * 1024            # one result string, in characters
RETAIN_COUNT = 32                   # finished operations kept for status/deduplication
RETAIN_BYTES = 8 * 1024 * 1024
RETAIN_S = 300
DEADLINE_MS = 10000                 # default total deadline, from admission
MAX_DEADLINE_MS = 60000
POLL_S = 0.05                       # how often a pending asynchronous operation is polled
SYNC_TURN_S = 1.0                   # longest a record the runtime took may go unanswered
CANCEL_GRACE_S = 1.0                # how long the runtime has to answer a cancel record
TERMINATE_WAIT_S = 15               # how long a killed runtime may take to be seen gone
MAX_ARGS = 256 * 1024               # page.evaluate's arguments, encoded, in characters
MAX_DEPTH = 64                      # nesting of a page.evaluate value
OPEN_TIMEOUT_S = 120                # an open waits this long for document readiness
CLOSE_GRACE_S = 15                  # a close waits this long for the runtime to stop before killing it
DIAG_MAX = 1000                     # page.diagnostics: records kept per runtime
DIAG_BYTES = 1024 * 1024            # and their encoded size
DIAG_PAGE = 100                     # records returned by one call, at most
DIAG_DRAIN_S = 2.0                  # how long a call waits for the documents' helpers to hand over their records
DIAG_DRAIN_BYTES = 1024 * 1024      # one helper's hand-over, at most (the rest waits for the next call)
CLEAR_PARTS = ("windows", "history", "session_storage", "diagnostics", "operations")   # page.clear_history's parts
DIAG_JOBS = 4096                    # live request jobs remembered for their URL until their last poll

FINAL = ("done", "failed", "cancelled")

# the codes a helper envelope may carry (runtime_control.js); anything else is a protocol failure
HELPER_CODES = ("script_error", "unsupported_value", "result_too_large", "stale_node", "invalid_request", "queue_full", "execution_unknown",
                # (page.read's)
                "stale_cursor", "frame_not_found",
                # (the basic actions')
                "target_not_found", "ambiguous_target", "target_not_visible", "target_obscured", "target_disabled", "target_not_editable",
                "target_not_focusable", "target_not_scrollable", "unsupported_target", "unsupported_key", "unsupported_edit",
                "focus_lost", "no_history_entry")

# the operations that run a caller's own code: page.evaluate and broker.execute (page.info's `injected`)
SCRIPT_TOOLS = ("evaluate", "execute")
# the basic actions (DESIGN "Basic interaction semantics"): tool -> the helper's action name
ACTIONS = {"page.click": "click", "page.type": "type", "page.key": "key", "page.scroll": "scroll", "page.navigate": "navigate",
           "page.set_files": "set_files"}
HELPER_TOOLS = ("evaluate", "page.read") + tuple(ACTIONS)
MAX_TYPE = 1024                     # page.type's text, in characters
READ_CHARS = 20000                  # page.read: characters of items in one answer, encoded, by default
READ_MIN_CHARS, READ_MAX_CHARS = 500, 200000

# the evaluation half of the helper's protocol: present, or a clear error instead of a ReferenceError
HELPER_GUARD = ("if (typeof __mrtControl !== 'object' || __mrtControl === null) return "
                "'{\"s\":\"error\",\"code\":\"execution_unknown\",\"phase\":\"admission\",\"message\":\"the control helper is not in this document\"}';\n")


class ControlError(Exception):
    """A tool failure: `code` from the design's list, the `phase` it failed in and whether the
    runtime may have run any of it (`execution_state`: not_started, started, unknown)."""

    def __init__(self, code, message, phase="admission", execution_state="not_started"):
        super().__init__(message)
        self.code, self.message, self.phase, self.execution_state = code, message, phase, execution_state

    def to_json(self):
        return {"code": self.code, "message": self.message, "phase": self.phase, "execution_state": self.execution_state}


class OperationFailed(ControlError):
    """An operation's own failure, reported with its identities and dispatch sequence."""

    def __init__(self, outcome):
        e = outcome["error"]
        super().__init__(e["code"], e["message"], e["phase"], e["execution_state"])
        self.outcome = outcome

    def to_json(self):
        return dict(super().to_json(), **{k: v for k, v in self.outcome.items() if k not in ("error", "result")})


class ClearIncomplete(ControlError):
    """page.clear_history left something: `failed` says why, by part (CLEAR_PARTS)."""

    def __init__(self, identity, cleared, failed):
        super().__init__("clear_incomplete", "not cleared: " + "; ".join(f"{part} ({failed[part]})" for part in CLEAR_PARTS if part in failed),
                         "execution", "started")
        self.report = dict(identity, cleared=cleared, not_cleared=failed)

    def to_json(self):
        return dict(super().to_json(), **self.report)


def opaque(prefix):
    """A fresh opaque identifier; never derived from a PID, a connection or a viewer node id."""
    return prefix + secrets.token_hex(8)


def fingerprint(tool, args):
    return hashlib.sha256(json.dumps([tool, args], sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def http_url(value):
    try:
        parsed = urlsplit(value)
        ok = isinstance(value, str) and parsed.scheme in ("http", "https") and parsed.hostname and not any(c.isspace() for c in value)
        parsed.port
    except (ValueError, TypeError, AttributeError):
        ok = False
    if not ok:
        raise ControlError("invalid_request", "url must be an absolute http:// or https:// URL")
    return value


IDENTITY_KEYS = ("operation_id", "runtime_id", "frame_id", "document_id", "timeout_ms", "wait")
ACTION_KEYS = {"page.click": {"target", "button", "modifiers"}, "page.type": {"target", "text"},
               "page.key": {"key", "modifiers", "target"}, "page.scroll": {"target", "to", "by"},
               "page.navigate": {"action", "url"}, "page.set_files": {"target", "paths"}}
MAX_PATH = 4096                     # one path of page.set_files, in characters


def action_params(tool, frame_id, params):
    """A basic action's parameters, checked before admission (the helper checks them again)."""
    def bad(message):
        raise ControlError("invalid_request", message)
    if not isinstance(params, dict):
        bad("parameters must be an object")
    extra = set(params) - ACTION_KEYS[tool]
    if extra:
        bad(f"{tool} does not take {', '.join(sorted(extra))}")
    target = params.get("target")
    if target is not None or tool in ("page.click", "page.type", "page.set_files"):
        if not isinstance(target, dict) or len(target) != 1 or not set(target) <= {"selector", "node_ref"} \
                or not isinstance(next(iter(target.values())), str) or not 1 <= len(next(iter(target.values()))) <= 4096:
            bad("target must be {\"selector\": css} or {\"node_ref\": ref}")
    modifiers = params.get("modifiers", [])
    if not isinstance(modifiers, list) or any(m not in ("ctrl", "shift", "alt", "meta") for m in modifiers) or len(set(modifiers)) != len(modifiers):
        bad("modifiers must be a list of ctrl, shift, alt, meta")
    if tool == "page.click" and params.get("button", "left") not in ("left", "middle", "right"):
        bad("button must be left, middle or right")
    if tool == "page.type" and (not isinstance(params.get("text"), str) or not 1 <= len(params["text"]) <= MAX_TYPE):
        bad(f"text must be a string of 1 to {MAX_TYPE} characters")
    if tool == "page.key" and (not isinstance(params.get("key"), str) or not 1 <= len(params["key"]) <= 16):
        bad("key must be one character or a key name such as Enter")
    if tool == "page.scroll":
        given = [k for k in ("to", "by") if k in params]
        pair = params.get(given[0]) if len(given) == 1 else None
        if not isinstance(pair, list) or len(pair) != 2 or any(type(n) not in (int, float) or n != n or n in (float("inf"), float("-inf")) for n in pair):
            bad("give exactly one of to: [x, y] and by: [dx, dy], finite numbers")
    if tool == "page.set_files":
        paths = params.get("paths")
        if not isinstance(paths, list) or not 1 <= len(paths) <= MAX_CHOICE_FILES or any(
                not isinstance(p, str) or not 1 <= len(p) <= MAX_PATH or "\0" in p or not os.path.isabs(p) for p in paths):
            bad(f"paths must be a list of 1 to {MAX_CHOICE_FILES} absolute paths")
    if tool == "page.navigate":
        if frame_id != "main":
            bad("only the main frame navigates")
        action = params.get("action")
        if action not in ("goto", "reload", "back", "forward"):
            bad("action must be goto, reload, back or forward")
        if action == "goto":
            http_url(params.get("url"))
        elif "url" in params:
            bad("url is only for goto")
    return params


class FileFolders:
    """The folders whose files page.set_files may give a page (tools/view.py --mcp-files).

    A caller may be misled by the page it reads, so a path decides nothing by itself: what counts is
    where the file is once every symbolic link is followed. An answer about a path outside the folders
    is the same whether or not something is there."""

    def __init__(self, folders=()):
        self.folders = [os.path.realpath(folder) for folder in folders]

    def _holds(self, real):
        return any(os.path.commonpath([folder, real]) == folder for folder in self.folders)

    def _open(self, path):
        """A descriptor of the regular file at `path`, and its status.

        Checked before it is opened, because opening a device can do something, and again on the
        descriptor, because a link or a folder can be replaced in between."""
        outside = ControlError("file_not_allowed", f"{path} is not in a folder given with --mcp-files: {', '.join(self.folders)}")
        real = os.path.realpath(path)
        if not self._holds(real):
            raise outside
        fd = None
        try:
            if not stat.S_ISREG(os.lstat(real).st_mode):
                raise ControlError("file_not_allowed", f"{path} is not a regular file")
            fd = os.open(real, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_NOCTTY | os.O_CLOEXEC)
            status = os.fstat(fd)
            if not stat.S_ISREG(status.st_mode):
                raise ControlError("file_not_allowed", f"{path} is not a regular file")
            if not self._holds(os.readlink(f"/proc/self/fd/{fd}")):
                raise outside
            return fd, status
        except BaseException as e:
            if fd is not None:
                os.close(fd)
            if isinstance(e, OSError):
                raise ControlError("file_not_readable", f"{path} cannot be read: {e.strerror}") from None
            raise

    def read(self, paths):
        """The files at `paths` as bridge.js filesChosen takes them ({name, type, lastModified, path,
        size}), and their bytes in a row. All of them, or a ControlError."""
        if not self.folders:
            raise ControlError("files_disabled", "this service gives pages no files: start TabBraid with --mcp-files DIR to allow those in DIR")
        files, data = [], bytearray()
        for path in paths:
            fd, status = self._open(path)
            with open(fd, "rb") as f:
                left = MAX_CHOICE_BYTES - len(data)
                try:
                    content = f.read(left + 1) if status.st_size <= left else None
                except OSError as e:
                    raise ControlError("file_not_readable", f"{path} cannot be read: {e.strerror}") from None
            if content is None or len(content) > left:
                raise ControlError("files_too_large", f"the files are larger than {MAX_CHOICE_BYTES // 1048576} MB together")
            data += content
            name = os.path.basename(path)
            files.append({"name": name, "type": file_type(name), "lastModified": status.st_mtime_ns // 1000000, "path": "",
                          "size": len(content)})
        return files, data


def file_type(name):
    """The MIME type of a file by its name's extension, "" when it is not known, as a browser gives it."""
    if not mimetypes.inited:
        mimetypes.init()
    ext = os.path.splitext(name)[1].lower()
    packed = {".gz": "application/gzip", ".bz2": "application/x-bzip2", ".xz": "application/x-xz"}
    return packed.get(ext) or mimetypes.types_map.get(ext, "")


def absolute_url(base, href):
    """`href`, a link's attribute, as an absolute URL against `base`, as the URL Standard reads it:
    white space and control characters at its ends and line breaks and tabs in it dropped, "\\" as "/"
    in an http(s) URL, other than ASCII percent-encoded after the host. What cannot be resolved is
    returned as it was."""
    text = href.strip("".join(map(chr, range(33)))).translate({9: None, 10: None, 13: None})
    try:
        scheme = urlsplit(text).scheme or urlsplit(base).scheme
        if scheme in ("http", "https"):
            end = min([i for i in (text.find("?"), text.find("#")) if i >= 0] or [len(text)])
            text = text[:end].replace("\\", "/") + text[end:]
        url = urljoin(base, text) if text else base.split("#")[0]
        parts = urlsplit(url)
        if parts.scheme not in ("http", "https"):
            return url
        kept = "".join(map(chr, range(33, 127))).translate({ord(c): None for c in '"<>`'})
        path, query, fragment = (quote(part, safe=kept, errors="replace") for part in (parts.path or "/", parts.query, parts.fragment))
        # (put together by hand: urlunsplit drops an empty query or fragment, which the URL keeps)
        rest = url.split("#", 1)
        return (f"{parts.scheme}://{parts.netloc}{path}" + ("?" + query if "?" in rest[0] else "") +
                ("#" + fragment if len(rest) > 1 else ""))
    except ValueError:
        return href


class Operation:
    """One admitted operation: its arguments' fingerprint for deduplication, its target identity,
    its state (queued, running, awaiting, done, failed, cancelled) and its outcome."""

    def __init__(self, op_id, tool, fp, target, source, poll, deadline_s, limit, cancel_source=None):
        self.id, self.tool, self.fingerprint = op_id, tool, fp
        self.cancel_source = cancel_source or 'return "{}"'
        self.taken_at = None        # when the runtime took its outstanding record
        self.ack = None             # the cancel record sent and not answered
        self.ack_deadline = None
        self.cancel_error = None    # (code, message) the cancellation ends it with
        self.runtime_id, self.frame_id, self.document_id = target
        self.source, self.poll, self.limit = source, poll, limit
        self.state = "queued"
        self.admitted = time.monotonic()
        self.deadline = self.admitted + deadline_s
        self.sequence = []          # the dispatch sequences of its records (start, then polls)
        self.record = None          # its record in the runtime's list while not answered
        self.started = False        # a record of it has been taken by the runtime
        self.next_poll = None
        self.result = None
        self.error = None
        self.finished = None
        self.done = threading.Event()
        self.release = None         # (page.set_files) lets go of the files' bytes; called as it finishes
        self.bytes = len(source or "") + len(poll or "")

    def outcome(self):
        base = {"operation_id": self.id, "runtime_id": self.runtime_id, "frame_id": self.frame_id,
                "document_id": self.document_id, "sequence": list(self.sequence), "state": self.state}
        if self.error is not None:
            return dict(base, error=self.error)
        if self.result is not None:
            return dict(base, result=self.result)
        return base


class Document:
    """A frame's current document: its opaque epoch, and the viewer channel epoch it belongs to."""

    def __init__(self, fid, epoch):
        self.fid, self.epoch = fid, epoch
        self.id = opaque("d-")
        self.ready = False
        self.state = None           # its URL, title and history position, as last read: {..., "sequence"}
        self.diag_captured = 0      # diagnostics its helper had recorded, as last read (state or drain)
        self.diag_drained = 0       # of those, handed over to the runtime's ring
        self.cleared = None         # whether its helper did what page.clear_history last asked of it
        # (the main document's) a caller's script was admitted for it or a frame of it, or one
        # admitted earlier can still act in it: page.info's `injected`
        self.injected = False


class Diagnostics:
    """page.diagnostics' records for one runtime (DESIGN "Bounds, authentication and evidence"):
    console errors and warnings, uncaught errors and rejections (handed over by each document's
    helper, runtime_control.js drain) and failed requests (seen here: Broker.request_outcome,
    navigation_outcome), in a ring of DIAG_MAX records / DIAG_BYTES with increasing `seq`. New
    records are staged and merged by their wall-clock time when a call collects them, so the
    frames' records and the driver's interleave as they happened; the oldest are evicted first and
    a cursor before them is told how many it missed."""

    def __init__(self):
        self.ring = OrderedDict()   # seq -> (record, encoded size)
        self.bytes = 0
        self.next_seq = 1
        self.evicted = 0
        self.lost = 0               # records pages dropped or lost before handing them over (counted)
        self.staged = []            # (time, arrival, record) not in the ring yet
        self.arrival = 0
        self.jobs = OrderedDict()   # (driver frame, op, job) -> (method, url) of a live request job

    def stage(self, rec, t=None):
        if rec["kind"] in ("records_dropped", "records_lost"):
            self.lost += rec["count"]
        self.arrival += 1
        rec["time"] = round(t if t is not None else time.time() * 1000)
        self.staged.append((rec["time"], self.arrival, rec))

    def commit(self):
        for _, _, rec in sorted(self.staged, key=lambda x: (x[0], x[1])):
            rec = dict(seq=self.next_seq, **rec)
            size = len(json.dumps(rec, separators=(",", ":")))
            self.ring[self.next_seq] = (rec, size)
            self.next_seq += 1
            self.bytes += size
            while len(self.ring) > DIAG_MAX or self.bytes > DIAG_BYTES:
                _, (_, old) = self.ring.popitem(last=False)
                self.bytes -= old
                self.evicted += 1
        self.staged.clear()

    def clear(self):
        """Forget every record. `seq` goes on, so a caller's cursor stays valid."""
        self.ring.clear()
        self.staged.clear()
        self.bytes = self.evicted = self.lost = 0

    def read(self, cursor, limit):
        last = self.next_seq - 1
        if cursor > last:
            raise ControlError("invalid_request", f"cursor {cursor} is past the newest record ({last})")
        first = next(iter(self.ring), self.next_seq)
        entries = []
        for seq in range(max(cursor + 1, first), last + 1):
            if len(entries) >= limit:
                break
            entries.append(self.ring[seq][0])
        return {"entries": entries, "next_cursor": entries[-1]["seq"] if entries else max(cursor, first - 1),
                "has_more": bool(entries) and entries[-1]["seq"] < last,
                # (records evicted from the ring between the cursor and the first returned)
                "missed": max(0, first - 1 - cursor), "evicted_total": self.evicted, "page_lost_total": self.lost}


class Broker:
    """The slot, its identities and the operations on it. Every method is safe from any thread."""

    def __init__(self):
        self.lock = threading.Condition()
        # the slot: None, or {"id", "url", "state", "viewer", "frames", "pid", "opened"}
        self.slot = None
        self.previous = None        # what became of the last runtime: {"runtime_id", "state", "error"}
        self.documents = {}         # frame id ("main" or an opaque child id) -> Document
        self.frame_ids = {}         # driver frame number -> opaque frame id
        self.loading_injected = False   # a script was admitted for a frame while a navigation loads (_mark_injected)
        self.kill_runtime = self._kill_runtime   # (the checks replace it)
        self.ops = {}               # operation id -> Operation, not finished
        self.records = {}           # record id -> Operation, records sent and not answered
        self.probes = {}            # record id -> Document, page-state reads sent and not answered
        self.drains = {}            # record id -> Document, diagnostics hand-overs sent and not answered
        self.clears = {}            # record id -> Document, page.clear_history's records sent and not answered
        self.file_folders = FileFolders()   # what page.set_files may read; the driver sets it
        self.files_busy = False     # a page.set_files reads files or has not finished: one at a time, for the memory
        self.diag = Diagnostics()   # the slot's runtime's page.diagnostics records
        self.retained = OrderedDict()   # operation id -> Operation, finished
        self.retained_bytes = 0
        self.stats = {"admitted": 0, "deduplicated": 0, "rejected_full": 0, "dispatched": 0, "polls": 0, "late_results": 0,
                      "cancelled_queued": 0, "cancelled_running": 0, "deadlines": 0, "document_changes": 0, "runtime_exits": 0,
                      "sync_turns": 0, "cancel_acks": 0, "terminations": 0}
        self.stopping = False
        self.open_calls = 0         # Application.open calls that wait for their document
        self.supervisor = threading.Thread(target=self._supervise, name="runtime-control", daemon=True)
        self.supervisor.start()

    # ---- identities ----

    def runtime_opening(self, url):
        """A new runtime for `url` is being started into the empty slot: its fresh runtime_id."""
        with self.lock:
            if self.slot is not None:
                raise ControlError("runtime_exists", "a runtime is already open; close it first")
            self.slot = {"id": opaque("r-"), "url": url, "state": "starting", "viewer": None, "frames": None, "pid": None,
                         "opened": time.time(), "close": False, "error": None, "terminating": None}
            self.documents.clear()
            self.frame_ids.clear()
            self.loading_injected = False
            self.diag = Diagnostics()
            self.drains.clear()
            self.clears.clear()
            self.lock.notify_all()
            return self.slot["id"]

    def runtime_started(self, viewer, frames):
        """run() made the runtime's viewer channel and started its process: the main document."""
        with self.lock:
            slot = self.slot
            slot.update(viewer=viewer, frames=frames, pid=viewer.runtime_pid, url=viewer.page_url)
            self.documents["main"] = Document(None, viewer.doc_epoch)
            close = slot["close"]
            self.lock.notify_all()
        viewer.observer = self
        if close:
            viewer.stop()

    def runtime_ended(self, error=None):
        """The slot's runtime is gone (closed, exited or failed to start): its operations fail."""
        with self.lock:
            slot = self.slot
            if slot is None:
                return
            terminating = slot["terminating"]
            state = "terminated" if terminating else "closed" if slot["close"] else "failed" if slot["state"] == "starting" else "exited"
            self.previous = {"runtime_id": slot["id"], "state": state, "url": slot["url"], **({"error": error} if error else {}),
                             **({"terminated_by": terminating} if terminating else {})}
            if slot["viewer"] is not None:
                slot["viewer"].observer = None
            for frame, doc in list(self.documents.items()):
                self._diag_lost(frame, doc, "the runtime ended")
            if state != "closed":
                self.stats["runtime_exits"] += 1
            for op in list(self.ops.values()):
                if terminating and op.cancel_error is not None:
                    # (its cancellation could not be answered: the runtime was killed for it)
                    code, message = op.cancel_error
                    self._fail(op, code, message + "; the runtime did not answer and was terminated; page state is lost",
                               "execution", "runtime_terminated", state="cancelled" if code == "cancelled" else "failed")
                elif terminating:
                    self._fail(op, "runtime_exited", "the runtime was terminated for another operation", "execution",
                               "runtime_terminated" if self._started(op) else "not_started")
                else:
                    self._fail(op, "runtime_exited", "the runtime ended", "execution", "unknown" if self._started(op) else "not_started")
            self.slot = None
            self.documents.clear()
            self.frame_ids.clear()
            self.lock.notify_all()

    def frame_id(self, fid):
        return "main" if fid is None else self.frame_ids.get(fid)

    # viewer observer callbacks (http_viewer.Viewer calls these outside its lock)

    def waited(self, fid):
        """A runtime of the slot waits for input: its document is ready (parsed, DOMContentLoaded)."""
        with self.lock:
            doc = self.documents.get(self.frame_id(fid) or "")
            if doc is not None and not doc.ready:
                doc.ready = True
                if fid is None and self.slot and self.slot["state"] == "starting":
                    self.slot["state"] = "ready"
                self._probe(doc)
                self.lock.notify_all()

    def frame_added(self, fid):
        with self.lock:
            if self.slot is None:
                return
            self.frame_ids[fid] = opaque("f-")
            self.documents[self.frame_ids[fid]] = Document(fid, None)
            self.lock.notify_all()

    def frame_removed(self, fid):
        with self.lock:
            frame = self.frame_ids.pop(fid, None)
            if frame is not None:
                self._diag_lost(frame, self.documents.pop(frame, None), "the frame was removed")
                self._document_gone(frame)

    def document_replaced(self, fid, pid=None, made_by_page=False):
        """A navigation committed: the frame's document is a new one, under a fresh document_id.
        `made_by_page`: its HTML is a string the old document's script made (a javascript: URL)."""
        with self.lock:
            frame = self.frame_id(fid)
            if frame is None or self.slot is None:
                return
            old = self.documents.get(frame)
            self._diag_lost(frame, old, "the document was replaced")
            navigating = [op for op in self.ops.values() if op.state == "navigating" and op.frame_id == frame]
            self._document_gone(frame)
            viewer = self.slot["viewer"]
            doc = self.documents[frame] = Document(fid, viewer.doc_epoch if fid is None else None)
            # (the new page is served from its first wait, which it has already sent: Frames.switch_page)
            doc.ready = True
            if fid is None:
                self.slot.update(pid=pid, url=viewer.page_url)
                if self.slot["state"] == "starting":    # (the first document left before its first wait)
                    self.slot["state"] = "ready"
                doc.injected = self._injection_outlives(old, made_by_page)
                self.loading_injected = False
            # a page.navigate waiting for this document: done, with the new identity
            for op in navigating:
                value = dict(op.result["value"]) if op.result else {}
                value["navigation"] = dict(value.get("navigation") or {}, kind="new_document", to=viewer.page_url if fid is None else None)
                value.update(document_id=doc.id, previous_document_id=old.id if old else None)
                value.pop("page", None)
                op.result = {"kind": "value", "value": value}
                self._finish(op, "done")
            self._probe(doc)
            self.lock.notify_all()

    def page_needed(self):
        """What the operations need of a page whose thread is held up: "now" when a runtime took a
        record, or was sent a cancel record, and is killed if it does not answer within a second;
        "waiting" when a record is not taken yet, or a page.navigate or runtime.open waits for its page
        to load; None. The broker's own page-state reads do not count."""
        with self.lock:
            ops = [op for op in self.ops.values() if op.state != "terminating"]
            if any(op.ack is not None or op.record is not None and op.record.get("taken") for op in ops):
                return "now"
            return "waiting" if self.open_calls or any(op.record is not None or op.state == "navigating" for op in ops) else None

    def navigation_outcome(self, kind, url, message):
        """The viewer's navigation did not commit (`kind` failed: its load failed; refused: the runtime
        did not start it, as when beforeunload is cancelled): a page.navigate waiting for it fails,
        and the document it started from stays. Returns whether there was one."""
        waited = False
        with self.lock:
            if kind == "failed" and self.slot is not None:
                self.loading_injected = False   # (the destination is gone, with its frames)
                doc = self.documents.get("main")
                self.diag.stage({"kind": "request_failed", "frame_id": "main", "document_id": doc.id if doc else None,
                                 "resource": "document", "method": "GET", "url": str(url)[:8192], "error": str(message)[:4096]})
            for op in list(self.ops.values()):
                if op.state == "navigating" and op.frame_id == "main":
                    self._fail(op, "navigation_failed" if kind == "failed" else "navigation_refused",
                               str(message)[:2000], "navigation", "started")
                    waited = True
        return waited

    def control_result(self, fid, req):
        """A runtime answered a control record (bridge.js runControl)."""
        with self.lock:
            doc = self.probes.pop(req.get("id"), None)
            if doc is not None:
                self._probed(doc, req)
                return
            doc = self.drains.pop(req.get("id"), None)
            if doc is not None:
                self._drained(doc, req)
                self.lock.notify_all()
                return
            doc = self.clears.pop(req.get("id"), None)
            if doc is not None:
                self._cleared(doc, req)
                self.lock.notify_all()
                return
            op = self.records.pop(req.get("id"), None)
            if op is None or op.state in FINAL:
                self.stats["late_results"] += 1
                return
            if op.ack is not None and op.ack["id"] == req.get("id"):
                # the runtime answered the cancel record: it is alive and the helper has let go
                op.ack = None
                self.stats["cancel_acks"] += 1
                if op.state == "cancelling":
                    code, message = op.cancel_error
                    self._fail(op, code, message, "execution", "started", state="cancelled" if code == "cancelled" else "failed")
                return
            op.record = None
            op.taken_at = None
            op.started = True
            if op.state == "cancelling":
                # (its cancel record is on its way; this answer is discarded)
                self.stats["late_results"] += 1
                return
            doc = self.documents.get(op.frame_id)
            if doc is None or doc.id != op.document_id:
                self._fail(op, "document_changed", "the document was replaced before the result was delivered", "result", "started")
                return
            if "error" in req:
                if req["error"] == "threw":
                    self._fail(op, "script_error", str(req.get("message", ""))[:4096], "execution", "started")
                else:
                    self._fail(op, "unsupported_value", str(req["error"])[:4096], "result", "started")
                return
            value = req.get("value")
            if not isinstance(value, str) or len(value) > op.limit:
                self._fail(op, "unsupported_value", "the result is not a bounded string", "result", "started")
                return
            try:
                parsed = json.loads(value)
            except ValueError:
                self._fail(op, "unsupported_value", "the result is not JSON", "result", "started")
                return
            if op.tool in HELPER_TOOLS:
                self._envelope(op, parsed)
                return
            if op.poll is not None and parsed == {"pending": True}:
                op.state = "awaiting"
                op.next_poll = time.monotonic() + POLL_S
                return
            op.result = {"kind": "value", "value": parsed}
            self._finish(op, "done")

    def _envelope(self, op, env):
        """(under the lock) a runtime_control.js envelope for evaluation `op`."""
        kind = env.get("s") if isinstance(env, dict) else None
        if kind == "pending":
            if op.state != "awaiting":
                awaiting = sum(1 for o in self.ops.values() if o.tool in HELPER_TOOLS and o.state == "awaiting")
                if awaiting >= MAX_AWAITING:
                    self._begin_cancel(op, "queue_full", f"more than {MAX_AWAITING} evaluations or actions would be awaiting")
                    return
            op.state = "awaiting"
            # (an action's next step is its next input task: polled at once, behind what is queued)
            op.next_poll = time.monotonic() + (0 if op.tool in ACTIONS else POLL_S)
            self.lock.notify_all()
        elif kind == "done" and env.get("k") == "undefined":
            op.result = {"kind": "undefined"}
            self._finish(op, "done")
            doc = self.documents.get(op.frame_id)
            if op.tool == "evaluate" and doc is not None and doc.id == op.document_id:
                self._probe(doc)
        elif kind == "done" and env.get("k") == "value" and "v" in env:
            op.result = {"kind": "value", "value": env["v"]}
            value = env["v"]
            doc = self.documents.get(op.frame_id)
            if op.tool in ACTIONS and isinstance(value, dict) and isinstance(value.get("page"), dict) and doc is not None \
                    and doc.id == op.document_id:
                doc.state = dict(value["page"], sequence=op.sequence[-1] if op.sequence else None)
            if op.tool == "page.navigate" and isinstance(value, dict) and (value.get("navigation") or {}).get("kind") == "new_document":
                # (the document is replaced once the destination is ready: Broker.document_replaced;
                # or the load fails or is refused: navigation_outcome)
                op.state = "navigating"
                return
            self._finish(op, "done")
            if op.tool == "evaluate" and doc is not None and doc.id == op.document_id:
                self._probe(doc)
        elif kind == "error" and env.get("code") in HELPER_CODES:
            phase = env.get("phase") if env.get("phase") in ("admission", "compile", "execution", "result") else "execution"
            self._fail(op, env["code"], str(env.get("message", ""))[:4096], phase,
                       "not_started" if phase in ("admission", "compile") else "started")
        else:
            self._fail(op, "execution_unknown", "the control helper's reply is malformed", "result", "unknown")

    # ---- operations ----

    def list(self):
        with self.lock:
            runtimes = [self._runtime_info()] if self.slot else []
            return {"runtimes": runtimes, **({"previous": self.previous} if self.previous else {})}

    def _runtime_info(self):
        slot = self.slot
        viewer = slot["viewer"]
        state = slot["state"]
        if slot["close"]:
            state = "closing"
        elif viewer is not None and viewer.navigating:
            state = "navigating"
        if slot["terminating"]:
            state = "terminating"
        return {"runtime_id": slot["id"], "state": state, "url": viewer.page_url if viewer else slot["url"], "pid": slot["pid"],
                "renderer": {"attached": bool(viewer and viewer.session)}}

    def info(self, runtime_id):
        with self.lock:
            self._require_runtime(runtime_id)
            slot = self.slot
            viewer, frames = slot["viewer"], slot["frames"]
            out = self._runtime_info()
            docs = []
            for frame, doc in self.documents.items():
                url = out["url"] if doc.fid is None else (frames.frame_url.get(doc.fid) if frames else None)
                docs.append({"frame_id": frame, "document_id": doc.id, "url": url, "ready": doc.ready,
                             **({"parent": "main"} if doc.fid is not None else {}),
                             # (as the helper last read it: at readiness, after an evaluation or an action)
                             "state": doc.state})
            main = self.documents.get("main")
            out.update(frames=docs, injected=bool(main and main.injected), viewport=list(viewer.viewport) if viewer else None,
                       navigation={"state": "loading", "url": viewer.navigating} if viewer and viewer.navigating else None)
            return out

    def _mark_injected(self, frame_id):
        """(under the lock) a caller's script is admitted for `frame_id`: the main document has it from
        now on, whatever becomes of the operation or the frame.

        While a navigation loads, the frame may be the destination's (its frames are listed before it
        commits), so the next main document has it too."""
        main = self.documents.get("main")
        if main is not None:
            main.injected = True
        viewer = self.slot["viewer"]
        # (the epoch differs when the commit is done and document_replaced has not run yet)
        if frame_id != "main" and viewer is not None and (viewer.navigating or main is None or viewer.doc_epoch != main.epoch):
            self.loading_injected = True

    def _injection_outlives(self, old, made_by_page):
        """(under the lock) whether a script admitted before main document `old` was replaced can still
        act in the new one, which otherwise starts clean: its runtime is a new process, and the old
        one was killed with its frames and workers.

        Three ways are left. The script made the new document's HTML (a javascript: URL); a window
        opened from the page is still open, which can navigate this one to a javascript: URL; or the
        script went to a frame of the new document while that was loading."""
        if self.loading_injected:
            return True
        return bool(old is not None and old.injected and (made_by_page or self.slot["viewer"].windows_outlive_navigation()))

    def _require_runtime(self, runtime_id):
        if self.slot is None or self.slot["id"] != runtime_id:
            raise ControlError("runtime_not_found", "no such runtime: it was closed, exited or never opened")

    def _target(self, runtime_id, frame_id, document_id):
        self._require_runtime(runtime_id)
        doc = self.documents.get(frame_id)
        if doc is None:
            raise ControlError("frame_not_found", "no such frame in this runtime")
        if doc.id != document_id:
            raise ControlError("stale_document", "document_id is not the frame's current document")
        if self.slot["close"] or self.slot["terminating"]:
            raise ControlError("runtime_exited", "the runtime is closing or being terminated")
        return doc

    def execute(self, op_id, runtime_id, frame_id, document_id, source, poll=None, timeout_ms=None, limit=MAX_RESULT):
        """Admit a control operation: `source` (a function body returning a JSON string) runs in the
        frame's document at its place in the ingress order. With `poll`, a result of {"pending":
        true} keeps the operation pending and `poll` runs every POLL_S until it returns anything
        else. Returns the Operation (an existing one for a repeated id with the same arguments)."""
        args = {"runtime_id": runtime_id, "frame_id": frame_id, "document_id": document_id, "source": source,
                "poll": poll, "timeout_ms": timeout_ms}
        if not isinstance(op_id, str) or not 1 <= len(op_id) <= 128:
            raise ControlError("invalid_request", "operation_id must be a string of 1 to 128 characters")
        for name, value in (("source", source), ("poll", poll)):
            if value is not None and (not isinstance(value, str) or len(value) > MAX_SOURCE):
                raise ControlError("invalid_request", f"{name} must be a string of at most {MAX_SOURCE} characters")
        if source is None:
            raise ControlError("invalid_request", "source is required")
        return self._admit(op_id, "execute", fingerprint("execute", args), (runtime_id, frame_id, document_id), source, poll,
                           timeout_ms, limit, None)

    def evaluate(self, op_id, runtime_id, frame_id, document_id, script, args=None, timeout_ms=None):
        """Admit page.evaluate: `script`, a function expression, is called once as fn(args, context)
        in the frame's document by runtime_control.js; a returned Promise is awaited. `args` is JSON
        data, sent as JSON text and never spliced into code."""
        if not isinstance(script, str) or not script.strip() or len(script) > MAX_SOURCE:
            raise ControlError("invalid_request", f"script must be a non-empty string of at most {MAX_SOURCE} characters")
        try:
            encoded = json.dumps(args, allow_nan=False, separators=(",", ":"))
        except (TypeError, ValueError):
            raise ControlError("invalid_request", "args must be JSON data")
        if len(encoded) > MAX_ARGS:
            raise ControlError("invalid_request", f"args are larger than {MAX_ARGS} characters encoded")
        ident = opaque("e-")    # the helper's key: never the caller's id, so a reused id cannot meet an old entry
        request = {"id": ident, "operation": op_id, "script": script, "args": encoded, "name": op_id, "maxBytes": MAX_RESULT, "maxDepth": MAX_DEPTH}
        source = HELPER_GUARD + "return __mrtControl.start(" + json.dumps(request) + ");"
        poll = HELPER_GUARD + "return __mrtControl.poll(" + json.dumps(ident) + ");"
        cancel = HELPER_GUARD + "return __mrtControl.cancel(" + json.dumps(ident) + ", 'cancelled');"
        fp = fingerprint("evaluate", {"runtime_id": runtime_id, "frame_id": frame_id, "document_id": document_id,
                                      "script": script, "args": encoded, "timeout_ms": timeout_ms})
        # (the envelope: the value's bound plus its wrapping)
        return self._admit(op_id, "evaluate", fp, (runtime_id, frame_id, document_id), source, poll, timeout_ms,
                           MAX_RESULT + 4096, cancel)

    def act(self, tool, op_id, runtime_id, frame_id, document_id, params, timeout_ms=None):
        """Admit a basic action (`tool`, one of ACTIONS) with its validated `params`: run by
        runtime_control.js in the frame's document as input, one step per input task."""
        params = action_params(tool, frame_id, params)
        fp = fingerprint(tool, {"runtime_id": runtime_id, "frame_id": frame_id, "document_id": document_id,
                                "params": params, "timeout_ms": timeout_ms})
        target = (runtime_id, frame_id, document_id)
        if tool == "page.set_files":
            return self._set_files(op_id, fp, target, params, timeout_ms)
        return self._admit_action(tool, op_id, fp, target, params, timeout_ms)

    def _set_files(self, op_id, fp, target, params, timeout_ms):
        """Read page.set_files' files and admit the action, which gets their names and the number their
        bytes are held under. The page never sees a path. A repeated operation reads nothing."""
        with self.lock:
            existing = self._repeated(op_id, fp)
            if existing is not None:
                return existing
            doc = self._target(*target)
            if self.files_busy:
                raise ControlError("queue_full", "another page.set_files is not finished; retry later")
            self.files_busy = True
            viewer = self.slot["viewer"]
        data = None

        def release():
            if data is not None:
                viewer.forget_files(data)
            self.files_busy = False
        try:
            files, content = self.file_folders.read(params["paths"])
            data = viewer.hold_files(doc.fid, content)
            return self._admit_action("page.set_files", op_id, fp, target, {
                "target": params["target"], "files": files, "data": data, "size": len(content), "piece": FILE_PIECE}, timeout_ms, release)
        except BaseException:
            release()
            raise

    def _admit_action(self, tool, op_id, fp, target, params, timeout_ms, release=None):
        encoded = json.dumps(params, separators=(",", ":"))
        ident = opaque("a-")
        request = {"id": ident, "operation": op_id, "action": ACTIONS[tool], "params": encoded}
        source = HELPER_GUARD + "return __mrtControl.act(" + json.dumps(request) + ");"
        poll = HELPER_GUARD + "return __mrtControl.poll(" + json.dumps(ident) + ");"
        cancel = HELPER_GUARD + "return __mrtControl.cancel(" + json.dumps(ident) + ", 'cancelled');"
        return self._admit(op_id, tool, fp, target, source, poll, timeout_ms, MAX_RESULT + 4096, cancel, release)

    def read(self, runtime_id, frame_id, document_id, cursor=None, frame_ref=None, max_chars=None, timeout_ms=None):
        """Admit page.read: the frame's document's content from the start, or on from `cursor` (a
        previous read's next_cursor); `frame_ref` reads a same-runtime child frame's document
        instead. Only this data reaches the page's helper. The operation's id is the broker's own,
        and its outcome is not kept (_finish): `read_outcome` gives it to the waiting caller."""
        for name, value in (("cursor", cursor), ("frame_ref", frame_ref)):
            if value is not None and (not isinstance(value, str) or not 1 <= len(value) <= 128):
                raise ControlError("invalid_request", f"{name} must be a string of 1 to 128 characters")
        if cursor is not None and frame_ref is not None:
            raise ControlError("invalid_request", "give cursor or frame_ref, not both: a cursor goes on in the document it came from")
        if max_chars is None:
            max_chars = READ_CHARS
        if type(max_chars) is not int or not READ_MIN_CHARS <= max_chars <= READ_MAX_CHARS:
            raise ControlError("invalid_request", f"max_chars must be an integer from {READ_MIN_CHARS} to {READ_MAX_CHARS}")
        request = {"cursor": cursor, "frame_ref": frame_ref, "maxChars": max_chars}
        source = HELPER_GUARD + "return __mrtControl.read(" + json.dumps(request) + ");"
        return self._admit(opaque("read-"), "page.read", None, (runtime_id, frame_id, document_id), source, None, timeout_ms,
                           MAX_RESULT + 4096, None)

    def read_outcome(self, op):
        """Wait for page.read `op`: its result, or its failure raised."""
        outcome = self.wait(op)
        where = {k: outcome[k] for k in ("runtime_id", "frame_id", "document_id")}
        if "error" in outcome:
            raise OperationFailed(dict(where, state=outcome["state"], error=outcome["error"]))
        return dict(where, **self._read_value(outcome["result"]["value"]))

    def _read_value(self, value):
        """The helper's page.read value with each child frame's driver number as its frame_id, current
        document_id and URL, and each link's address made absolute."""
        base = absolute_url(value["url"], value["base"]) if value["base"] is not None else value["url"]
        with self.lock:
            frames = self.slot["frames"] if self.slot else None
            for item in value["items"]:
                if item["type"] == "link" and "href" in item and not item.get("href_truncated"):
                    item["href"] = absolute_url(base, item["href"])
                if item["type"] != "frame":
                    continue
                if "src" in item and not item.get("src_truncated"):
                    item["src"] = absolute_url(base, item["src"])
                fid = item.pop("frame", None)
                doc = self.documents.get(self.frame_ids.get(fid) or "") if fid is not None else None
                if doc is not None:
                    url = (doc.state or {}).get("url") or (frames.frame_url.get(fid) if frames else None)
                    item.update(frame_id=self.frame_ids[fid], document_id=doc.id, url=url)
        return {"url": value["url"], "title": value["title"], "items": value["items"], "next_cursor": value["next_cursor"],
                "has_more": value["next_cursor"] is not None}

    def _probe(self, doc):
        """(under the lock) read `doc`'s URL, title and history position (page.info's state) at its
        place in the order; not an operation: nothing waits for it."""
        viewer = self.slot["viewer"] if self.slot else None
        if viewer is None or len(self.probes) >= MAX_QUEUED:
            return
        ident = opaque("p-")
        record = {"type": "control", "id": ident, "task": "control:" + ident,
                  "source": HELPER_GUARD + "return __mrtControl.state();", "limit": 64 * 1024}
        if viewer.control(doc.fid, record, doc.epoch) is not None:
            self.probes[ident] = doc

    def _probed(self, doc, req):
        if self.documents.get(self.frame_id(doc.fid) or "") is not doc:
            return
        try:
            env = json.loads(req.get("value") or "")
        except ValueError:
            return
        if isinstance(env, dict) and env.get("s") == "done" and isinstance(env.get("v"), dict):
            captured = env["v"].pop("diagnostics", None)
            if type(captured) is int:
                doc.diag_captured = max(doc.diag_captured, captured)
            doc.state = dict(env["v"], sequence=None)

    # ---- page.diagnostics ----

    def _diag_lost(self, frame, doc, why):
        """(under the lock) `doc` of `frame` is gone with its helper: records it had and did not
        hand over are lost; how many, as far as the last read of it knew, is recorded."""
        if doc is None:
            return
        for sent in (self.drains, self.clears):
            for ident in [i for i, d in sent.items() if d is doc]:
                del sent[ident]
        # (its unfinished requests' URLs, which would be taken for those of the frame's next document)
        for job in [j for j in self.diag.jobs if j[0] == doc.fid]:
            del self.diag.jobs[job]
        unread = doc.diag_captured - doc.diag_drained
        if unread > 0:
            self.diag.stage({"kind": "records_lost", "frame_id": frame, "document_id": doc.id, "count": unread,
                             "message": f"{why} before at least {unread} of its records were read"})

    def _drained(self, doc, req):
        """(under the lock) a helper's hand-over (runtime_control.js drain): its records, staged."""
        frame = self.frame_id(doc.fid)
        if frame is None or self.documents.get(frame) is not doc:
            return
        try:
            env = json.loads(req.get("value") or "")
            out = env["v"] if env.get("s") == "done" else None
        except (ValueError, TypeError, AttributeError, KeyError):
            out = None
        if not isinstance(out, dict) or not isinstance(out.get("records"), list):
            return
        if type(out.get("captured")) is int:
            doc.diag_captured = max(doc.diag_captured, out["captured"])
        records = [r for r in out["records"] if isinstance(r, dict) and r.get("kind") in ("console", "uncaught_error", "unhandled_rejection")]
        doc.diag_drained += len(out["records"])
        dropped = out.get("dropped") if type(out.get("dropped")) is int else 0
        if dropped > 0:
            doc.diag_drained += dropped
            t = records[0].get("t") if records and isinstance(records[0].get("t"), (int, float)) else None
            self.diag.stage({"kind": "records_dropped", "frame_id": frame, "document_id": doc.id, "count": dropped,
                             "message": f"the page made {dropped} records more than its buffer holds between reads; the oldest were dropped"}, t)
        for r in records:
            t = r.pop("t", None)
            rec = {"kind": r["kind"], "frame_id": frame, "document_id": doc.id}
            for key in ("level", "message", "stack", "url", "filename", "line", "column"):
                if key in r and isinstance(r[key], (str, int)) and not isinstance(r[key], bool):
                    rec[key] = r[key]
            self.diag.stage(rec, t if isinstance(t, (int, float)) else None)

    def request_outcome(self, fid, op, req, reply):
        """The driver served a request of runtime `fid` (None: the page) that the network answered:
        a failed one (a network error, an HTTP error status, an image that did not load, a
        WebSocket that did not open) becomes a page.diagnostics record. Live jobs are polled: their
        method and URL are kept from their start until their last poll."""
        ok = reply.get("ok") if isinstance(reply.get("ok"), dict) else {}
        call = req.get("call")
        if (op == "ws" and call != "open") or "bridgeNew" in reply:
            # (a global sent back to make its request again is not an answer)
            return
        with self.lock:
            if self.slot is None:
                return
            frame = self.frame_id(fid)
            doc = self.documents.get(frame or "")
            if frame is None or doc is None:
                return
            jobs = self.diag.jobs
            if call == "cancel":
                jobs.pop((fid, op, req.get("id")), None)
                return
            if call == "start" and ok.get("job") is not None and "err" not in reply:
                jobs[(fid, op, ok["job"])] = (req.get("method") or "GET", req.get("url"))
                while len(jobs) > DIAG_JOBS:
                    jobs.popitem(last=False)
                return
            if ok.get("pending") or ok.get("job") is not None:
                return
            method, url = (jobs.pop((fid, op, req.get("id")), None) or (None, None)) if call in ("poll", "body") else (req.get("method") or "GET", req.get("url"))
            url = url or ok.get("url")
            error, status = reply.get("err"), ok.get("status")
            if op == "fetch":
                failed = error is not None or (type(status) is int and status >= 400)
                resource = "fetch"
            elif op == "image":
                failed = error is not None or ok.get("ok") is False
                method, resource = "GET", "image"
            elif op == "ws":
                events = [e.get("type") for e in ok.get("events") or [] if isinstance(e, dict)]
                throws = ok.get("throws") if isinstance(ok.get("throws"), dict) else None
                failed = error is not None or throws is not None or "error" in events
                if throws is not None and error is None:
                    error = f"{throws.get('name')}: {throws.get('message')}"
                elif "error" in events and error is None:
                    error = "the connection failed"
                method, url, resource = "GET", req.get("url"), "websocket"
            else:
                return
            if not failed:
                return
            rec = {"kind": "request_failed", "frame_id": frame, "document_id": doc.id, "resource": resource, "method": method,
                   "url": str(url)[:8192] if url else None}
            if type(status) is int and status:
                rec["status"] = status
            if error is not None:
                rec["error"] = str(error)[:4096]
            self.diag.stage(rec)

    def diagnostics(self, runtime_id, cursor=0, limit=DIAG_PAGE):
        """page.diagnostics: collect the records the runtime's documents and the driver have made
        since the last call, then return those after `cursor` (a seq; 0 for the oldest kept), at
        most `limit`. A document that does not hand over within DIAG_DRAIN_S is named in
        `unanswered`; its records come with a later call."""
        if type(cursor) is not int or cursor < 0:
            raise ControlError("invalid_request", "cursor must be a non-negative integer (a seq, or 0)")
        if type(limit) is not int or not 1 <= limit <= DIAG_PAGE:
            raise ControlError("invalid_request", f"limit must be an integer from 1 to {DIAG_PAGE}")
        with self.lock:
            if self.slot is None or self.slot["id"] != runtime_id:
                # (the last runtime's records stay readable until the next open)
                if self.slot is not None or not self.previous or self.previous["runtime_id"] != runtime_id:
                    self._require_runtime(runtime_id)
                self.diag.commit()
                return dict({"runtime_id": runtime_id}, **self.diag.read(cursor, limit))
            unanswered = self._collect(runtime_id, DIAG_DRAIN_S)
            self.diag.commit()
            out = self.diag.read(cursor, limit)
            return dict({"runtime_id": runtime_id}, **out, **({"unanswered": unanswered} if unanswered else {}))

    def collect_diagnostics(self, runtime_id, wait_s):
        """Have the runtime's documents hand over their records now (before a close stops them)."""
        with self.lock:
            if self.slot is not None and self.slot["id"] == runtime_id:
                self._collect(runtime_id, wait_s)

    def _collect(self, runtime_id, wait_s):
        """(under the lock) send each ready document of the slot's runtime a hand-over record and
        wait up to `wait_s` for them: the frames that did not answer."""
        viewer = self.slot["viewer"]
        sent = {}
        if viewer is not None and not self.slot["close"] and not self.slot["terminating"]:
            outstanding = {}
            for ident, doc in self.drains.items():
                outstanding[id(doc)] = ident
            for frame, doc in self.documents.items():
                if not doc.ready:
                    continue
                if id(doc) in outstanding:
                    # (an earlier call's hand-over is still queued or running there: wait for it)
                    sent[outstanding[id(doc)]] = frame
                    continue
                ident = opaque("g-")
                record = {"type": "control", "id": ident, "task": "control:" + ident,
                          "source": HELPER_GUARD + f"return __mrtControl.drain({DIAG_DRAIN_BYTES - 4096});",
                          "limit": DIAG_DRAIN_BYTES}
                if viewer.control(doc.fid, record, doc.epoch) is not None:
                    self.drains[ident] = doc
                    sent[ident] = frame
        end = time.monotonic() + wait_s
        while any(i in self.drains for i in sent) and time.monotonic() < end and self.slot and self.slot["id"] == runtime_id:
            self.lock.wait(0.05)
        # (a runtime that ended meanwhile: its records are read as the previous runtime's)
        return sorted({frame for i, frame in sent.items() if i in self.drains})

    # ---- page.clear_history ----

    def clear_history(self, runtime_id, document_id, timeout_ms=None, other_outcomes=()):
        """page.clear_history: drop what is left of the documents before main document
        `document_id`, which stays as it is but for the history and sessionStorage it can see.

        Every part is tried; ClearIncomplete names those that were not cleared within the deadline.
        The windows go first, since one can still send the page somewhere; then each runtime, then
        the driver, whose copies come from the runtimes. `other_outcomes`: functions that forget
        outcomes kept outside the broker and return how many are unfinished."""
        if timeout_ms is None:
            timeout_ms = DEADLINE_MS
        if type(timeout_ms) is not int or not 1 <= timeout_ms <= MAX_DEADLINE_MS:
            raise ControlError("invalid_request", f"timeout_ms must be an integer from 1 to {MAX_DEADLINE_MS}")
        end = time.monotonic() + timeout_ms / 1000
        failed = {}
        with self.lock:
            main = self._target(runtime_id, "main", document_id)
            frames = self.slot["frames"]
        # (not under the lock: a window's end is told to the viewer. At most half the time: the
        # documents need the rest, whatever a window does)
        closed, _ = frames.close_windows(timeout_ms / 2000) if frames else (0, [])
        # (nor under this one: the MCP service takes the broker's lock under its own)
        unfinished = sum(forget() for forget in other_outcomes)
        with self.lock:
            unanswered = self._clear_documents(main, end)
            if unanswered:
                failed["history"] = failed["session_storage"] = failed["diagnostics"] = "no answer from " + ", ".join(unanswered)
                if "main" not in unanswered:
                    del failed["history"]       # (a frame's document has no part of the tab's history)
            if frames:
                frames.forget_history()
            while self.ops and self._is_current(main) and time.monotonic() < end:
                self.lock.wait(0.05)
            unfinished += len(self.ops)
            self.retained.clear()
            self.retained_bytes = 0
            self.previous = None
            if unfinished:
                failed["operations"] = f"{unfinished} unfinished"
            self.diag.clear()
            # (looked at last: a window can open, and the page can navigate, while this runs)
            running = frames.running_windows() if frames else []
            if running:
                failed["windows"] = "still open: " + ", ".join(map(str, running))
            if not self._is_current(main):
                reason = "the page navigated or ended meanwhile"
                failed.update(history=reason, session_storage=reason, diagnostics=reason)
            identity = {"runtime_id": runtime_id, "document_id": document_id}
            cleared = [part for part in CLEAR_PARTS if part not in failed]
            if failed:
                raise ClearIncomplete(identity, cleared, failed)
            return dict(identity, cleared=cleared, windows_closed=closed)

    def _is_current(self, main):
        """(under the lock) whether `main` is still the page's document, with no navigation loading."""
        return self.documents.get("main") is main and self.slot is not None and not self.slot["viewer"].navigating \
            and not self.slot["close"] and not self.slot["terminating"]

    def _clear_documents(self, main, end):
        """(under the lock) have the helper of the main document and of each ready frame's clear its
        part, until `end`: the frames that did not. A frame still loading has nothing to clear: its
        runtime is new, and starts with no sessionStorage."""
        viewer = self.slot["viewer"] if self.slot else None
        if viewer is None:
            return ["main"]
        asked = {}
        for frame, doc in self.documents.items():
            if doc is not main and not doc.ready:
                continue
            ident = opaque("h-")
            record = {"type": "control", "id": ident, "task": "control:" + ident,
                      "source": HELPER_GUARD + "return __mrtControl.clear();", "limit": 4096}
            doc.cleared = False
            asked[frame] = doc
            if viewer.control(doc.fid, record, doc.epoch) is not None:
                self.clears[ident] = doc
        while any(d in asked.values() for d in self.clears.values()) and time.monotonic() < end:
            self.lock.wait(0.05)
        for ident in [i for i, d in self.clears.items() if d in asked.values()]:
            del self.clears[ident]
        # (a frame that went meanwhile took its data with it)
        return [frame for frame, doc in asked.items() if not doc.cleared and (doc is main or self.documents.get(frame) is doc)]

    def _cleared(self, doc, req):
        """(under the lock) a helper's answer to page.clear_history (runtime_control.js clear)."""
        try:
            env = json.loads(req.get("value") or "")
            out = env["v"] if env.get("s") == "done" else {}
            doc.cleared = out.get("cleared") is True
            captured = out.get("captured")
        except (ValueError, TypeError, AttributeError, KeyError):
            return
        if type(captured) is int:
            doc.diag_captured = doc.diag_drained = captured

    def _repeated(self, op_id, fp):
        """(under the lock) the operation `op_id` already names, or None; one with other arguments is
        a conflict."""
        if not isinstance(op_id, str) or not 1 <= len(op_id) <= 128:
            raise ControlError("invalid_request", "operation_id must be a string of 1 to 128 characters")
        existing = self.ops.get(op_id) or self.retained.get(op_id)
        if existing is not None:
            if existing.fingerprint != fp:
                raise ControlError("operation_conflict", "operation_id was used with other arguments")
            self.stats["deduplicated"] += 1
        return existing

    def _admit(self, op_id, tool, fp, target, source, poll, timeout_ms, limit, cancel_source, release=None):
        runtime_id, frame_id, document_id = target
        if timeout_ms is None:
            timeout_ms = DEADLINE_MS
        if type(timeout_ms) is not int or not 1 <= timeout_ms <= MAX_DEADLINE_MS:
            raise ControlError("invalid_request", f"timeout_ms must be an integer from 1 to {MAX_DEADLINE_MS}")
        with self.lock:
            existing = self._repeated(op_id, fp)
            if existing is not None:
                return existing
            doc = self._target(runtime_id, frame_id, document_id)
            active = [o for o in self.ops.values() if o.state in ("queued", "running")]
            # (an evaluation counts once it awaits: most return at once)
            asynchronous = [o for o in self.ops.values() if o.poll is not None and (o.tool != "evaluate" or o.state == "awaiting")]
            op = Operation(op_id, tool, fp, target, source, poll, timeout_ms / 1000, limit, cancel_source)
            if len(active) >= MAX_QUEUED or sum(o.bytes for o in active) + op.bytes > MAX_QUEUED_BYTES or (poll is not None and len(asynchronous) >= MAX_AWAITING):
                self.stats["rejected_full"] += 1
                raise ControlError("queue_full", "too many operations are pending; retry later")
            op.release = release
            self.ops[op_id] = op
            self.stats["admitted"] += 1
            if tool in SCRIPT_TOOLS:
                self._mark_injected(frame_id)
            self._dispatch(op, doc, source)
            return op

    def _dispatch(self, op, doc, source, ack=False):
        """Append one record of `op` to its runtime's list (under Broker.lock); `ack`: its cancel record."""
        ident = opaque("c-")
        # (its own input task: bridge.js inputEvents groups records of one `task`)
        record = {"type": "control", "id": ident, "task": "control:" + ident, "source": source, "limit": op.limit}
        viewer = self.slot["viewer"]
        seq = viewer.control(doc.fid, record, doc.epoch)
        if seq is None:
            # (the channel is gone or its document changed since the check: never run in another one)
            self._fail(op, "stale_document", "the document changed before dispatch", "dispatch", "started" if op.started else "not_started")
            return
        if ack:
            op.ack = record
        else:
            op.record = record
        op.sequence.append(seq)
        self.records[record["id"]] = op
        self.stats["dispatched"] += 1

    def wait(self, op, timeout=None):
        """Block until `op` finishes (or `timeout`): its outcome. Past its deadline it may still be
        cancelling or terminating its runtime; that is waited for too, within bounds."""
        if timeout is not None:
            op.done.wait(timeout)
        else:
            op.done.wait(max(0, op.deadline - time.monotonic()) + SYNC_TURN_S + CANCEL_GRACE_S + 1)
            end = time.monotonic() + TERMINATE_WAIT_S
            while not op.done.is_set() and op.state in ("cancelling", "terminating") and time.monotonic() < end:
                op.done.wait(0.1)
        with self.lock:
            return op.outcome()

    def status(self, op_id):
        with self.lock:
            op = self.ops.get(op_id) or self.retained.get(op_id)
            return op.outcome() if op else {"operation_id": op_id, "state": "unknown"}

    def cancel(self, op_id):
        """Cancel an operation: a queued one is withdrawn before the runtime takes it (it never
        runs); a started one stops being awaited, with no promise that nothing happened."""
        with self.lock:
            op = self.ops.get(op_id)
            if op is None:
                return self.status(op_id)
            if op.state == "queued" and op.record is not None and not self._started(op):
                viewer = self.slot["viewer"]
                if viewer.withdraw(self.documents[op.frame_id].fid, op.record):
                    self.records.pop(op.record["id"], None)
                    self.stats["cancelled_queued"] += 1
                    self._fail(op, "cancelled", "cancelled before dispatch", "queue", "not_started", state="cancelled")
                    return op.outcome()
            if op.state in ("cancelling", "terminating"):
                return op.outcome()
            self.stats["cancelled_running"] += 1
            if op.state == "navigating":
                self._fail(op, "cancelled", "no longer awaited; the navigation was started and is not stopped", "navigation",
                           "started", state="cancelled")
                return op.outcome()
            self._begin_cancel(op, "cancelled", "cancelled after dispatch; its effects are not undone")
            # (the runtime answers within the grace period, or is being terminated: either is reported)
            end = time.monotonic() + CANCEL_GRACE_S + 1
            while op.state == "cancelling" and time.monotonic() < end:
                self.lock.wait(0.05)
            return op.outcome()

    def taken(self, record):
        """The runtime took a record (Viewer.wait): its operation has started."""
        with self.lock:
            op = self.records.get(record["id"])
            if op is not None and op.record is record:
                op.taken_at = time.monotonic()
            if op is not None and op.state == "queued":
                op.state, op.started = "running", True
            elif op is not None:
                op.started = True

    @staticmethod
    def _started(op):
        """Whether the runtime may have run any of `op`: a record of it was taken (Viewer.wait marks
        it under its lock, before the runtime can see it)."""
        return op.started or bool(op.record and op.record.get("taken"))

    def _document_gone(self, frame):
        """(under the lock) every operation on `frame`'s document ends: queued ones never ran."""
        self.stats["document_changes"] += 1
        for op in list(self.ops.values()):
            if op.frame_id == frame and op.state not in ("terminating", "navigating"):
                if self._started(op):
                    self._fail(op, "document_changed", "the document was replaced or removed", "execution", "started")
                else:
                    self._fail(op, "stale_document", "the document was replaced or removed before dispatch", "dispatch", "not_started")

    def _fail(self, op, code, message, phase, execution_state, state="failed"):
        op.error = ControlError(code, message, phase, execution_state).to_json()
        self._finish(op, state)

    def _finish(self, op, state):
        op.state = state
        op.finished = time.monotonic()
        for record in (op.record, op.ack):
            if record is not None:
                self.records.pop(record["id"], None)
        op.record = op.ack = None
        if op.release is not None:
            op.release()
            op.release = None
        self.ops.pop(op.id, None)
        op.bytes += len(json.dumps(op.result)) if op.result is not None else 0
        # (page.read changes nothing, so nobody needs its outcome again: the page's text does not stay
        # here, and reads do not push out what operation.status is asked for)
        if op.tool != "page.read":
            self.retained[op.id] = op
            self.retained_bytes += op.bytes
        self._trim()
        op.done.set()
        self.lock.notify_all()

    def _trim(self):
        now = time.monotonic()
        while self.retained and (len(self.retained) > RETAIN_COUNT or self.retained_bytes > RETAIN_BYTES
                                 or now - next(iter(self.retained.values())).finished > RETAIN_S):
            _, old = self.retained.popitem(last=False)
            self.retained_bytes -= old.bytes

    def _begin_cancel(self, op, code, message):
        """(under the lock) end started `op` with `code`: withdraw its record if not taken and send a
        cancel record, which the runtime must answer within CANCEL_GRACE_S or be terminated."""
        op.cancel_error = (code, message)
        op.state = "cancelling"
        op.next_poll = None
        doc = self.documents.get(op.frame_id)
        viewer = self.slot["viewer"] if self.slot else None
        if op.record is not None and not op.record.get("taken") and viewer is not None and doc is not None \
                and viewer.withdraw(doc.fid, op.record):
            self.records.pop(op.record["id"], None)
            op.record = None
        if doc is None or doc.id != op.document_id or viewer is None:
            self._fail(op, "document_changed", "the document was replaced", "execution", "started")
            return
        op.ack_deadline = time.monotonic() + CANCEL_GRACE_S
        self._dispatch(op, doc, op.cancel_source, ack=True)

    def _terminate(self, op):
        """(under the lock) `op`'s runtime did not answer in time: kill it and its child-frame
        runtimes. Until it is seen gone (runtime_ended), the outcome is unknown."""
        op.state = "terminating"
        op.error = ControlError("execution_unknown", "the runtime did not answer; it is being terminated", "execution", "unknown").to_json()
        slot = self.slot
        if slot is None or slot["terminating"]:
            return
        slot["terminating"] = {"operation_id": op.id, "reason": op.cancel_error[0]}
        self.stats["terminations"] += 1
        self.kill_runtime()
        self.lock.notify_all()

    def _kill_runtime(self):
        """(under the lock) SIGKILL the slot's runtime processes: the page's, a navigation's next
        page and every child-frame runtime. run() then sees the page gone and the slot ends."""
        frames = self.slot["frames"] if self.slot else None
        if frames is None:
            return
        runtimes = list(frames.runtimes) + [frames.page, getattr(frames, "pending_page", None)]
        for rt in runtimes:
            proc = getattr(rt, "proc", None)
            if proc is not None and proc.poll() is None:
                proc.kill()

    def _supervise(self):
        """Deadlines, polls of pending asynchronous operations and retention expiry."""
        while True:
            with self.lock:
                if self.stopping:
                    return
                now = time.monotonic()
                for op in list(self.ops.values()):
                    if op.state == "terminating":
                        continue
                    if op.state == "cancelling":
                        if now >= op.ack_deadline:
                            self._terminate(op)
                        continue
                    if op.state == "navigating":
                        # (the old runtime is blocked while the destination loads: no cancel record)
                        if now >= op.deadline:
                            self.stats["deadlines"] += 1
                            self._fail(op, "deadline_exceeded", "the navigation did not commit, fail or get refused in time; "
                                       "it may still commit (see page.info)", "navigation", "started")
                        continue
                    if now >= op.deadline:
                        self.stats["deadlines"] += 1
                        if not self._started(op) and op.record is not None and self.slot and self.slot["viewer"] and \
                                self.slot["viewer"].withdraw(self.documents[op.frame_id].fid, op.record):
                            self._fail(op, "deadline_exceeded", "the deadline passed before dispatch", "queue", "not_started")
                        else:
                            self._begin_cancel(op, "deadline_exceeded", "the deadline passed; what already ran is not undone")
                    elif op.record is not None and op.taken_at is not None and now - op.taken_at > SYNC_TURN_S:
                        self.stats["sync_turns"] += 1
                        self._begin_cancel(op, "deadline_exceeded", f"a synchronous turn ran longer than {SYNC_TURN_S:g} s")
                    elif op.state == "awaiting" and op.record is None and now >= op.next_poll:
                        doc = self.documents.get(op.frame_id)
                        if doc is None or doc.id != op.document_id:
                            self._fail(op, "document_changed", "the document was replaced", "execution", "started")
                            continue
                        op.next_poll = None
                        self.stats["polls"] += 1
                        self._dispatch(op, doc, op.poll)
                self._trim()
                self.lock.wait(POLL_S / 2)

    def stop(self):
        with self.lock:
            self.stopping = True
            self.lock.notify_all()


class Application:
    """The control-capable viewer service: the listener, the profile it serves, the slot and the
    broker. `serve(run_slot)` runs each opened runtime in the calling (main) thread."""

    def __init__(self, service, token_file):
        self.service = service
        self.broker = Broker()
        self.pending = None          # (runtime_id, url, viewport) to start
        self.shutdown = False
        self.interrupt_open = None
        self.open_viewport = None
        self.other_outcomes = []     # Broker.clear_history's: the MCP service's own kept outcomes
        self.token = None
        self.token_file = token_file
        if token_file is not None:
            self.token = secrets.token_urlsafe(32)
            fd = os.open(token_file, os.O_CREAT | os.O_WRONLY | os.O_TRUNC, 0o600)
            os.fchmod(fd, 0o600)
            with os.fdopen(fd, "w") as f:
                f.write(self.token + "\n")
            service.control = self.call
            service.control_token = self.token

    # ---- the slot's lifetime, in the main thread ----

    def request_open(self, url, viewport=None):
        broker = self.broker
        with broker.lock:
            if self.shutdown:
                raise ControlError("runtime_exited", "the service is shutting down")
            runtime_id = broker.runtime_opening(url)
            self.pending = (runtime_id, url, viewport)
            broker.lock.notify_all()
        return runtime_id

    def serve(self, run_slot):
        """Run each opened runtime with run_slot(url) until shutdown; then close the listener."""
        broker = self.broker
        try:
            while True:
                with broker.lock:
                    while self.pending is None and not self.shutdown:
                        broker.lock.wait(0.5)
                    if self.pending is None:
                        return
                    runtime_id, url, self.open_viewport = self.pending
                    self.pending = None
                error = None
                try:
                    out = run_slot(url) or {}
                    error = out.get("error")
                except Exception as e:  # a failed open must not end the service
                    error = repr(e)[:300]
                broker.runtime_ended(error)
                self.service.set_viewer(self.service.idle_viewer)
        finally:
            broker.stop()
            self.service.close()

    def runtime_started(self, viewer, frames):
        """run() made the runtime's viewer: the listener serves it from now on."""
        self.service.set_viewer(viewer)
        self.broker.runtime_started(viewer, frames)

    @contextmanager
    def opening_document(self, interrupt):
        """Let shutdown interrupt the first document fetch before a viewer exists."""
        with self.broker.lock:
            if self.shutdown:
                raise ControlError("runtime_exited", "the service is shutting down")
            self.interrupt_open = interrupt
        try:
            yield
        finally:
            with self.broker.lock:
                self.interrupt_open = None

    def stop(self):
        """Stop the runtime and service on a signal or stdio disconnect."""
        broker = self.broker
        with broker.lock:
            self.shutdown = True
            self.pending = None
            interrupt, self.interrupt_open = self.interrupt_open, None
            viewer = broker.slot["viewer"] if broker.slot else None
            if broker.slot:
                broker.slot["close"] = True
            broker.lock.notify_all()
        if viewer is not None:
            viewer.stop()
        if interrupt is not None:
            interrupt()

    # ---- the control interface (Service /control/<op>) ----

    def open(self, req):
        url = http_url(req.get("url"))
        viewport = req.get("viewport")
        if viewport is not None and (not isinstance(viewport, list) or len(viewport) != 2 or
                                     any(type(n) is not int or not 1 <= n <= 8192 for n in viewport)):
            raise ControlError("invalid_request", "viewport must be [width, height], 1..8192 CSS pixels")
        broker = self.broker
        runtime_id = self.request_open(url, viewport)
        end = time.monotonic() + OPEN_TIMEOUT_S
        with broker.lock:
            broker.open_calls += 1
            try:
                while True:
                    slot = broker.slot
                    if slot is None or slot["id"] != runtime_id:
                        prev = broker.previous or {}
                        raise ControlError("runtime_exited", f"the runtime ended while opening: {prev.get('error') or prev.get('state')}",
                                           "open", "unknown")
                    if slot["state"] == "ready":
                        break
                    if time.monotonic() >= end:
                        raise ControlError("deadline_exceeded", "the document did not become ready in time; the runtime stays open", "open", "started")
                    broker.lock.wait(0.2)
            finally:
                broker.open_calls -= 1
            out = broker.info(runtime_id)
        out["viewer_url"] = self.service.url
        return out

    def close(self, req):
        broker = self.broker
        runtime_id = req.get("runtime_id")
        with broker.lock:
            broker._require_runtime(runtime_id)
            slot = broker.slot
            viewer, frames = slot["viewer"], slot["frames"]
        # (what the documents recorded stays readable with page.diagnostics after the close)
        broker.collect_diagnostics(runtime_id, 1.0)
        with broker.lock:
            broker._require_runtime(runtime_id)
            slot["close"] = True
        if viewer is not None:
            viewer.stop()
        end = time.monotonic() + CLOSE_GRACE_S
        killed = False
        with broker.lock:
            while broker.slot is not None and broker.slot["id"] == runtime_id:
                if time.monotonic() >= end and not killed and frames is not None:
                    # (a runtime that cannot reach its next wait is ended; its report is lost)
                    proc = frames.page.proc
                    if proc and proc.poll() is None:
                        proc.kill()
                    killed = True
                    end = time.monotonic() + CLOSE_GRACE_S
                elif time.monotonic() >= end and killed:
                    raise ControlError("execution_unknown", "the runtime did not stop", "close", "unknown")
                broker.lock.wait(0.2)
        return {"runtime_id": runtime_id, "state": "closed", "forced": killed}

    def clear_history(self, req):
        return self.broker.clear_history(req.get("runtime_id"), req.get("document_id"), req.get("timeout_ms"), self.other_outcomes)

    def call(self, op, req):
        """One control call: its JSON result; a ControlError is a tool failure. Status, cancel,
        list and info never wait behind queued work."""
        broker = self.broker
        if op == "runtime.list":
            return broker.list()
        if op == "runtime.open":
            return self.open(req)
        if op == "runtime.close":
            return self.close(req)
        if op == "page.info":
            return broker.info(req.get("runtime_id"))
        if op == "page.diagnostics":
            return broker.diagnostics(req.get("runtime_id"), req.get("cursor", 0), req.get("limit", DIAG_PAGE))
        if op == "page.clear_history":
            return self.clear_history(req)
        if op == "page.read":
            return broker.read_outcome(broker.read(req.get("runtime_id"), req.get("frame_id", "main"), req.get("document_id"),
                                                   req.get("cursor"), req.get("frame_ref"), req.get("max_chars"), req.get("timeout_ms")))
        if op == "operation.status":
            return broker.status(req.get("operation_id"))
        if op == "operation.cancel":
            return broker.cancel(req.get("operation_id"))
        if op == "page.evaluate":
            operation = broker.evaluate(req.get("operation_id"), req.get("runtime_id"), req.get("frame_id", "main"),
                                        req.get("document_id"), req.get("script"), req.get("args"), req.get("timeout_ms"))
            outcome = broker.status(operation.id) if req.get("wait", True) is False else broker.wait(operation)
            if "error" in outcome:
                raise OperationFailed(outcome)
            return outcome
        if op in ACTIONS:
            operation = broker.act(op, req.get("operation_id"), req.get("runtime_id"), req.get("frame_id", "main"),
                                   req.get("document_id"), {k: v for k, v in req.items() if k not in IDENTITY_KEYS}, req.get("timeout_ms"))
            outcome = broker.status(operation.id) if req.get("wait", True) is False else broker.wait(operation)
            if "error" in outcome:
                raise OperationFailed(outcome)
            return outcome
        if op == "broker.execute":
            # (the broker's generic dispatch; page.evaluate and the basic actions are built on it)
            operation = broker.execute(req.get("operation_id"), req.get("runtime_id"), req.get("frame_id", "main"),
                                       req.get("document_id"), req.get("source"), req.get("poll"), req.get("timeout_ms"))
            outcome = broker.status(operation.id) if req.get("wait", True) is False else broker.wait(operation)
            if "error" in outcome:
                raise OperationFailed(outcome)
            return outcome
        raise ControlError("unknown_tool", f"no such operation: {op}")

    @staticmethod
    def authorized(header, token):
        return isinstance(header, str) and header.startswith("Bearer ") and hmac.compare_digest(header[7:], token)
