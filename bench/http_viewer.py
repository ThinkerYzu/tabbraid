"""Loopback HTTP transport for a runtime's DOM mirror and input. No browser dependency.

The runtime owns the document: detach discards transport state; attach requests a
new snapshot from the runtime. A bounded journal covers changes while the browser
applies it. Overrun requests another snapshot rather than retaining history.
"""
import base64
from collections import OrderedDict, deque
import contextlib
import hashlib
from webgl_dummy import DummyWebGL
import hmac
import http.server
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import signal
import socket
import socketserver
import struct
import sys
import threading
import time
from urllib.parse import parse_qs, urlsplit

ASSETS = Path(__file__).with_name("http-viewer")
MAX_BODY = 1024 * 1024
MAX_GL = 8 * 1024 * 1024
# The update journal's byte budget. It must hold the largest update the runtime sends: one flush may
# carry 8 MiB of media segments (what bridge.js sends before the viewer answers), 10.7 MiB as base64, and
# with an 8 MiB budget such a flush resynchronized on its own, even with nothing else unacknowledged
# (task d71f3).
JOURNAL_BYTES = 16 * 1024 * 1024
# The number of updates it holds. The bytes bound its memory; this bounds a poll's reply. 128 was
# about a second of a page with ~100 ad frames, each with a runtime of its own sending its changes:
# any pause of the viewer's poll loop that long resynchronized the whole copy, which took several
# seconds on such a page, during which the owner's wheel turns were dropped (Yahoo, B368, task d8d08).
JOURNAL_BATCHES = 4096
# Media element resources through the API process (GAPS B172): one API request's range, the handles
# a runtime may hold, the bytes kept in memory (runtime Blobs, and the whole answers of servers that
# ignore Range), the largest one kept, and the responses streaming at once (VIEWER_MEDIA_CHUNK: another
# range size, for the tests)
MEDIA_CHUNK = int(os.environ.get("VIEWER_MEDIA_CHUNK") or 1024 * 1024)
MAX_RESOURCES = 4096
MAX_RESOURCE_BYTES = 64 * 1024 * 1024
MAX_RESOURCE_ONE = 32 * 1024 * 1024
MAX_STREAMS = 8
# The files a person gives a page (GAPS B576): the bytes of one choice, its files, and the choices
# whose event has not come yet. The runtime keeps the bytes. (viewer.js has the first two.)
MAX_CHOICE_BYTES = 64 * 1024 * 1024
MAX_CHOICE_FILES = 4096
MAX_CHOICES = 4
FILE_PIECE = 512 * 1024     # one piece of the files a driver gives (hold_files), in bytes
# The viewer's proxy-resources option (task 6ba8a, VIEWER_PROXY_RESOURCES=1): the copy loads every
# display resource from this service, which fetches it through the API process. The kinds a
# context's derived URL may name, and the derived entries kept (their whole answers count against
# MAX_RESOURCE_BYTES), oldest dropped first.
PROXY_KINDS = ("image", "style", "font", "track")
MAX_DERIVED = 4096


def proxy_enabled():
    return os.environ.get("VIEWER_PROXY_RESOURCES") == "1"


def b64url(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def proxy_url(ctx_url, url, kind, referrer=None, cross_origin=None):
    """The service URL of `url` (absolute, http or https) loaded as `kind` through a context handle
    whose URL is `ctx_url`: bridge.js proxyURL's format, a base64url JSON payload, the fragment
    outside it for the copy"""
    base, hashmark, fragment = url.partition("#")
    payload = {"u": base, "k": kind}
    if cross_origin is not None:
        payload["c"] = cross_origin
    if referrer is not None:
        payload["r"] = referrer
    return f"{ctx_url}/{b64url(json.dumps(payload, separators=(',', ':')).encode())}{hashmark}{fragment}"


# A stylesheet's URLs (bridge.js cssURLPattern): a comment, an @import's string, image-set()'s
# arguments, url() in its three forms, and any other string (left as it is)
CSS_URL = re.compile("|".join([
    r"/\*[\s\S]*?(?:\*/|$)",
    r"""@import\s+("(?:[^"\\\n]|\\[\s\S])*"|'(?:[^'\\\n]|\\[\s\S])*')""",
    r"""((?:-webkit-)?image-set\()([^()"']*(?:(?:\([^()]*\)|"(?:[^"\\\n]|\\[\s\S])*"|'(?:[^'\\\n]|\\[\s\S])*')[^()"']*)*)\)""",
    r"""\burl\(\s*(?:"((?:[^"\\\n]|\\[\s\S])*)"|'((?:[^'\\\n]|\\[\s\S])*)'|((?:[^)\s\\"']|\\[\s\S])*))\s*\)""",
    r""""(?:[^"\\\n]|\\[\s\S])*"|'(?:[^'\\\n]|\\[\s\S])*'""",
]), re.I)
CSS_ESCAPE = re.compile(r"\\([0-9a-fA-F]{1,6})[ \t\n]?|\\\n|\\([\s\S])")
CSS_SET_ITEM = re.compile(r""""(?:[^"\\\n]|\\[\s\S])*"|'(?:[^'\\\n]|\\[\s\S])*'|\burl\([^)]*\)""", re.I)


def proxy_css(text, base, to_url):
    """`text` (CSS) with each URL it loads made `to_url(absolute url, kind)`: an @import's (url() or
    string) kind "style", a url() inside @font-face "font", any other "image". Comments, other
    strings and fragment-only URLs (SVG references) are kept as written; so is a URL to_url returns
    None for. bridge.js proxyCSS does the same for the runtime's texts."""
    from urllib.parse import urljoin
    fonts = []
    for m in re.finditer(r"@font-face\s*\{", text, re.I):
        end = text.find("}", m.start())
        fonts.append((m.start(), len(text) if end < 0 else end))

    def resolve(raw, kind):
        def unescape(m):
            if m.group(1):
                code = int(m.group(1), 16)
                return chr(code) if 0 < code <= 0x10FFFF and not 0xD800 <= code <= 0xDFFF else "\ufffd"
            return "" if m.group(2) is None else m.group(2)
        value = CSS_ESCAPE.sub(unescape, raw).strip()
        if value == "" or value.startswith("#"):
            return None
        try:
            absolute = urljoin(base, value)
        except ValueError:
            return None
        if not re.match(r"(?i)https?://", absolute):
            return None
        out = to_url(absolute, kind)
        return None if out is None else '"' + re.sub(r'[\\"]', lambda c: "\\" + c.group(0), out).replace("\n", "\\a ") + '"'

    def item(m):
        whole = m.group(0)
        if whole[0] in "\"'":
            r = resolve(whole[1:-1], "image")
            return whole if r is None else r
        return proxy_css(whole, base, to_url)

    def each(m):
        whole, imported, set_name, set_args, dq, sq, bare = m.group(0, 1, 2, 3, 4, 5, 6)
        if imported is not None:
            r = resolve(imported[1:-1], "style")
            return whole if r is None else "@import " + r
        if set_name is not None:
            return set_name + CSS_SET_ITEM.sub(item, set_args) + ")"
        raw = dq if dq is not None else sq if sq is not None else bare
        if raw is None:
            return whole
        at = m.start()
        kind = "style" if re.search(r"@import\s*$", text[max(0, at - 32):at], re.I) else \
            "font" if any(s < at < e for s, e in fonts) else "image"
        r = resolve(raw, kind)
        return whole if r is None else "url(" + r + ")"
    return CSS_URL.sub(each, text)
# The WebSocket transport (DESIGN "WebSocket transport"): RFC 6455's handshake GUID, and the seconds
# a socket may send nothing, or an answer may wait to be written, before the socket is closed
WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
WS_TIMEOUT = 15


# A frame runtime's ids (B201, task d0ea9): its mirror's node ids and its media ids (MediaSource,
# SourceBuffer, play) start at its frame id times this, so the copy keeps one id space across the
# page's runtime and its frames' (bridge.js env.remoteFrame)
REMOTE_BASE = 10 ** 9


# The events of a press (or of Tab or an arrow key) that can go to another runtime than the press, when it
# moves the focus from the page to a frame of another site or back (Viewer.presses), and the seconds they
# wait at most for the other runtime's answer
FOCUS_MOVE = {"change", "blur", "focusout", "focus", "focusin"}
FOCUS_KEYS = {"Tab", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"}
PRESS_ANSWER = 1


def runtime_of(ident):
    """The frame id whose runtime an id of the copy belongs to, or None for the page's."""
    return ident // REMOTE_BASE if type(ident) is int and ident >= REMOTE_BASE else None


def after_notice(viewer):
    """Whether a poll has news beyond batches: a notice, or a navigation's start or end, it has not
    given yet"""
    return (viewer.polled_notice != viewer.notice_seq or viewer.polled_navigating != viewer.navigating or
            viewer.polled_windows != viewer.windows_seq or viewer.polled_slow != viewer.slow_seq or
            viewer.polled_question != viewer.question_seq)


# (GAPS B448) How long a page script may run with no viewer attached, in seconds of script time: there
# is nobody to ask, so it is then ended
# (VIEWER_UNATTENDED_SCRIPT_S for a test). An attached viewer is asked from the runtime's own limit on
# (MRT_SLOW_SCRIPT_MS, Firefox's 10 s) and its script never ended without its user's word.
UNATTENDED_SCRIPT_S = float(os.environ.get("VIEWER_UNATTENDED_SCRIPT_S") or 30)

# the capability answers a profile keeps (Viewer media_cache)
MAX_MEDIA_CACHE = 256


def load_media_cache(path):
    """The capability answers kept at `path`, by media type: {type: [isTypeSupported, canPlayType]};
    empty when there is no file or it is not such a map."""
    try:
        with open(path) as f:
            data = json.load(f)
    except (OSError, ValueError, TypeError):
        return {}
    if not isinstance(data, dict):
        return {}
    return {k: v for k, v in list(data.items())[:MAX_MEDIA_CACHE]
            if isinstance(k, str) and len(k) <= 4096 and isinstance(v, list) and len(v) == 2
            and type(v[0]) is bool and v[1] in ("", "maybe", "probably")}


class Viewer:
    def __init__(self, name, page_url, viewport, *, lease=5, first_attach=60, tools_keep_visible=False, media_cache=None, max_batches=JOURNAL_BATCHES,
                 max_bytes=JOURNAL_BYTES, gl_max_bytes=32 * 1024 * 1024, gl_max_batches=10000):
        self.name, self.page_url = name, page_url
        self.viewport = list(viewport)
        self.lease, self.max_batches, self.max_bytes = lease, max_batches, max_bytes
        # The started page is a tab opened to be seen (task 9a0d7, GAPS B216): it stays visible while
        # its first viewer comes, up to `first_attach` seconds. Hidden from the start, a page put off
        # its work for the visible document (Instagram's post-load scrollTo(0, 0)) until the viewer
        # had shown the feed and taken the owner's first scroll, which it then undid.
        self.started_at, self.first_attach = time.monotonic(), first_attach
        # The MCP page tools' use of the page (tool_use, task d71c6): with `tools_keep_visible`, the
        # page is visible without a viewer while it is in use. Off, use does not count.
        self.tools_keep_visible = tools_keep_visible
        self.tools_running, self.tool_ended_at = 0, None
        # The frame runtimes' waits (wait_frame) each have a condition of their own on this lock: a
        # page's update woke every waiting frame thread, ~100 on Yahoo, which then took the lock and
        # the GIL from the page's (B368, task d8d08). The page's updates wake the viewer's poll only.
        self._mutex = threading.RLock()
        self.lock = threading.Condition(self._mutex)
        self.session = None
        self.last_seen = 0
        self.visible = True
        self.ready = False
        # the session's viewer has applied a snapshot at the current viewport: the node ids of the
        # input it captures stay valid through a later resynchronization (task d71f3)
        self.viewport_applied = False
        self.snapshot_needed = False
        self.awaiting_snapshot = False
        self.snapshot_seq = None
        self.seq = 0
        self.journal = deque()
        # The update budget: the bytes and the number of the journal's updates. A snapshot (the page's,
        # or a frame runtime's document, "free") is not counted in either: after a resynchronization
        # each of Yahoo's ~100 ad frames sends one, and counting them filled the 128 batches before the
        # viewer acknowledged them, so the next small update resynchronized again (B368, task d8d08).
        self.journal_bytes = 0
        self.journal_updates = 0
        self.events = []
        # The last presses whose focus events may belong to another runtime (task 0b2cd): {"fid", "task",
        # "until", "refused": None until the runtime of the press has handled it}. The page may cancel the
        # press, and then the document that had the focus must hear nothing: its focus events wait in its
        # queue ("press", _due) for that answer (press_handled). `pressing`: the newest of them, while the
        # events that come are its focus events.
        self.presses = deque(maxlen=16)
        self.pressing = None
        self.choices = {}       # by the viewer's number: its number for the runtime, target and bytes so far
        self.choice_count = 0
        self.file_pieces = {}
        self.stop_requested = False
        self.stop_event = threading.Event()  # set with stop_requested, for the driver's stop watch
        # (GAPS B448) the runtimes whose page script is past the limit, by frame id (None: the page's):
        # {"id", "ms", "stop": its user said so}, until the script ends or the runtime waits again
        self.slow_scripts = {}
        self.slow_seq = 0
        self.polled_slow = 0
        # the frame runtimes beside the page's (B201): by frame id, what each one's waits get, as the
        # page's fields below give the page's: input and media events for its nodes, and whether it
        # owes the session a snapshot of its document (`needed`: asked at its next wait; `awaiting`:
        # its updates are dropped until that snapshot, which follows the page's)
        self.frames = {}
        self.runtime_pid = None
        self.media_epoch = 0
        self.media_query = None
        # whether a viewer has attached since this document began: until one has, a capability
        # query waits for it instead of answering negative (task 6416e)
        self.document_attached = False
        # whether a query may still wait like that: not after a wait that no viewer ended, for this
        # document or a later one, until a viewer attaches (_await_first_viewer)
        self.viewer_expected = True
        # the viewer browsers' capability answers, by media type, kept in the native profile's store
        # (task 9a0d7, GAPS B216): a query before the first viewer gets the answer the profile's
        # browser gave before, at once, as Firefox answers from its own codecs; the wait froze
        # Instagram's whole startup until the viewer came
        self.media_cache_path = media_cache
        self.media_cache = load_media_cache(media_cache)
        self.media_next = 0
        self.media_events = []
        self.media_bytes = 0
        self.gl_dummy = DummyWebGL()
        # the runtime's live context ids (made and not dropped), whichever backend answers
        self.gl_live = set()
        self.gl_history = []
        self.gl_bytes = 0
        self.gl_max_bytes, self.gl_max_batches = gl_max_bytes, gl_max_batches
        self.gl_cursor = 0
        # the history's length when this viewer attached: batches after it were journaled while it
        # was attached, and go to it as live batches, not replays (direct WebGL, task f6d0a)
        self.gl_attach_len = 0
        self.gl_epoch = 0
        self.gl_job = None
        self.gl_next = 0
        self.gl_lost = set()
        # handle -> a media element's resource (B172): {"url", "crossOrigin", "kind", "site", "top",
        # "origin", "referrer", "doc"} for a network one, with "data" and "type" once its bytes are
        # held (a runtime Blob, or a server's whole answer)
        self.resources = {}
        self.resource_bytes = 0
        # (task 6ba8a) the proxy-resources option, and the entries derived from a context handle's
        # URLs ("x/<context>/<payload>" -> entry), most recently used last
        self.proxy_resources = proxy_enabled()
        self.derived = OrderedDict()
        # the service origin the handles' URLs are on (Service), and the driver's API-process call
        # for a network resource's byte range: fetch(entry, range) -> the `media` op's reply
        self.resource_base = ""
        self.media_fetch = None
        # MRT_DIRECT_MEDIA (task 2b7f7): entry -> the loads of one /media/ response, a callable like
        # media_fetch with close(), which the response calls when it ends; None: media_fetch
        self.media_loader = None
        self.streams = threading.BoundedSemaphore(MAX_STREAMS)
        # a navigation (DESIGN "Top-level navigation in the HTTP viewer"): the URL loading, the last
        # message for the status line (a failure or refusal) with its number, and the sessions the
        # last commit ended, which are told so, and when it was
        self.navigating = None
        self.notice = None
        self.notice_seq = 0
        # whether to send a form again to reload its answer (ask_to_send_form): {"id", "url", "fid": the
        # runtime that asked, "agreed"}, until it is answered or the document is left
        self.question = None
        self.question_seq = 0
        self.polled_question = 0
        self.navigated_sessions = set()
        self.committed_at = None
        self.polled_notice = 0
        self.polled_navigating = None
        # the top-level windows the page opened (DESIGN "Top-level windows in the HTTP viewer", GAPS
        # B188): by number, each one's state ("opening", "ready" with its viewer URL, "failed" with
        # why, "closed") and the change's number; a session is given the changes after its attach.
        # `closed`: this window's own page closed it (window.close()), and its viewer may close its tab
        self.windows = {}
        self.windows_seq = 0
        self.windows_floor = 0
        self.navigating_windows = False     # whether any was open when the current navigation started
        self.polled_windows = 0
        self.closed = False
        # runtime control (bench/runtime_control.py): the broker told of waits, frames and document
        # changes (called outside this lock), the main document's channel epoch (a navigation's
        # commit starts a new one, so a control record never reaches the next document), and the
        # one dispatch sequence that orders accepted input batches and control records
        self.observer = None
        self.on_windows_changed = None
        self.doc_epoch = 0
        self.dispatch_seq = 0
        self.stats = {"media_resources": 0, "media_resource_requests": 0, "media_resource_bytes": 0, "media_resource_chunks": 0, "media_resource_cancels": 0, "media_direct_loads": 0, "media_direct_fallbacks": 0, "media_pipe_loads": 0, "image_resource_fetches": 0, "image_resource_errors": 0, "proxy_contexts": 0, "proxy_requests": 0, "proxy_refused": 0, "style_rewrites": 0, "media_ops": 0, "media_replays": 0, "media_bytes": 0, "media_events": 0, "media_queries": 0, "media_attach_waits": 0, "media_cache_answers": 0, "media_resets": 0, "media_stale_events": 0, "webgl_jobs": 0, "webgl_timeouts": 0, "webgl_dummy": 0, "webgl_native": 0, "webgl_direct": 0, "webgl_replays": 0, "webgl_overflows": 0, "attachments": 0, "snapshots": 0, "resyncs": 0, "events": 0,
                      "navigations": 0, "navigation_failures": 0, "navigation_refusals": 0, "navigation_input_dropped": 0,
                      "resync_input": 0, "slow_scripts": 0, "scripts_stopped": 0, "update_peak_bytes": 0, "journal_peak_bytes": 0, "journal_peak_batches": 0, "last_overflow": None,
                      "http_api_calls": 0, "http_api_bytes_in": 0, "http_api_bytes_out": 0,
                      "ws_connections": 0, "ws_calls": 0, "ws_bytes_in": 0, "ws_bytes_out": 0}

    @classmethod
    def idle(cls):
        """The empty runtime slot's stand-in (runtime control): no runtime to list or attach to."""
        return cls(None, None, [800, 600])

    def _detach(self):
        self._media_reset()
        self.gl_epoch += 1
        self.gl_job = None
        self.gl_cursor = 0
        self.session = None
        for choice in list(self.choices):
            self._drop_choice(choice)
        self.ready = self.viewport_applied = False
        self.snapshot_needed = self.awaiting_snapshot = False
        self.snapshot_seq = None
        self.journal.clear()
        self.journal_bytes = 0
        self.journal_updates = 0
        for ch in self.frames.values():
            ch.update(needed=False, awaiting=True, asked=False, sent_ask=False)
        # Accepted input remains owned by the runtime across viewer changes.
        self._notify_all()

    def _expire(self):
        if self.session and time.monotonic() - self.last_seen > self.lease:
            self._detach()

    def _check(self, session):
        self._expire()
        if session and session in self.navigated_sessions:
            raise ValueError("Document replaced by a navigation; attach again")
        if not self.session or session != self.session:
            raise ValueError("Viewer replaced, disconnected or expired; attach again")
        self.last_seen = time.monotonic()

    def _media_reset(self):
        self.media_epoch += 1
        self.media_query = None
        self.media_events.clear()
        for ch in self.frames.values():
            ch["media"].clear()
        self.media_bytes = 0
        self.stats["media_resets"] += 1

    def _resync(self):
        self.ready = False
        self.snapshot_needed = self.awaiting_snapshot = True
        self.snapshot_seq = None
        # Accepted input remains owned by the runtime across viewer changes.
        self.journal.clear()
        self.journal_bytes = 0
        self.journal_updates = 0
        # (each frame's document follows the page's new snapshot)
        for ch in self.frames.values():
            ch.update(needed=False, awaiting=True, asked=False, sent_ask=False)

    def add_frame(self, fid):
        """A frame runtime started (mini_realsites.py Frames.open_standalone): its channel; with a
        viewer attached and synchronized, it owes its snapshot at once."""
        with self.lock:
            self.frames[fid] = {"events": [], "media": [], "needed": bool(self.session) and not self.awaiting_snapshot,
                                "awaiting": True, "cond": threading.Condition(self._mutex)}
            self._notify_all()
        if self.observer:
            self.observer.frame_added(fid)

    def frame_viewport(self, fid, viewport, dark):
        """A frame runtime's frame was laid out at a new size, or gives its document another color scheme
        to prefer (`dark` or not): its next wait tells it."""
        with self.lock:
            ch = self.frames.get(fid)
            if ch is not None:
                ch["viewport"], ch["prefersDark"] = list(viewport), bool(dark)
                self._notify_all()

    def remove_frame(self, fid):
        with self.lock:
            ch = self.frames.pop(fid, None)
            for press in self.presses:
                if press["fid"] == fid and press["refused"] is None:
                    press["refused"] = False
            self._forget_pieces(lambda of, data, at: of == fid)
            if self.question and self.question["fid"] == fid:
                self._ask(None)
            self._script_ended(fid)
            for ev in (ch or {}).get("events", []):
                if ev.get("type") == "control":
                    ev["dropped"] = True
        if self.observer:
            self.observer.frame_removed(fid)

    def control(self, fid, record, epoch):
        """Queue a control record (runtime_control.py) for the page's runtime (`fid` None) or a
        frame runtime's, after the input accepted so far: its dispatch sequence, or None when that
        channel is gone or (the page's) its document is no longer `epoch`."""
        with self.lock:
            if fid is None:
                if epoch != self.doc_epoch:
                    return None
                queue = self.events
            else:
                ch = self.frames.get(fid)
                if ch is None:
                    return None
                queue = ch["events"]
            self.dispatch_seq += 1
            queue.append(record)
            self._notify_all()
            return self.dispatch_seq

    def withdraw(self, fid, record):
        """Take back a control record its runtime has not taken: whether it was still queued."""
        with self.lock:
            queue = self.events if fid is None else (self.frames.get(fid) or {}).get("events", [])
            for i, ev in enumerate(queue):
                if ev is record:
                    del queue[i]
                    return True
            return False

    def _taken(self, fid, events):
        """(outside the lock) tell the broker which control records a runtime's wait took."""
        if self.observer:
            self.observer.waited(fid)
            for ev in events:
                if ev.get("type") == "control":
                    self.observer.taken(ev)

    def _notify_all(self):
        """Wake every waiter: the viewer's poll, the page's wait and each frame runtime's (held lock)."""
        self.lock.notify_all()
        for ch in self.frames.values():
            ch["cond"].notify_all()

    def wake(self):
        """Something for a runtime's wait came from elsewhere (a message from another runtime)."""
        with self.lock:
            self._notify_all()

    @staticmethod
    def size(viewport):
        if not isinstance(viewport, list) or len(viewport) != 2 or any(type(n) is not int or not 1 <= n <= 8192 for n in viewport):
            raise ValueError("viewport must be [width, height], 1..8192 CSS pixels")
        return viewport

    def attach(self, viewport):
        viewport = self.size(viewport)
        with self.lock:
            self._detach()
            self.session = secrets.token_urlsafe(24)
            self.gl_attach_len = len(self.gl_history)
            self.last_seen = time.monotonic()
            self.viewport = viewport
            self.visible = True
            self._resync()
            self.document_attached = self.viewer_expected = True
            self.stats["attachments"] += 1
            self.committed_at = None
            self.windows_floor = self.windows_seq
            return {"session": self.session, "runtime": self.name, "url": self.page_url, "pid": self.runtime_pid, "mediaEpoch": self.media_epoch}

    def detach(self, session):
        with self.lock:
            self._check(session)
            self._detach()

    def publish(self, ops, snapshot=None, frame=None):
        if frame is not None:
            return self._publish_frame(frame, ops, snapshot)
        with self.lock:
            # the document's URL after pushState or replaceState (bridge.js `u`), whether or not a viewer
            # takes these ops: /api/runtimes and the next attachment report it (B203)
            for o in ops:
                if o[0] == "u":
                    self.page_url = o[1]
            self._expire()
            if not self.session or (snapshot and snapshot != self.session):
                return
            if self.awaiting_snapshot and not snapshot:
                return
            self.stats["media_ops"] += sum(o[0] == "m" for o in ops)
            self.stats["media_replays"] += sum(o[0] == "m" and o[1].get("o") == "attach" and o[1].get("replay", False) for o in ops)
            self.stats["media_bytes"] += sum(len(o[1].get("b64", "")) * 3 // 4 for o in ops if o[0] == "m")
            size = len(json.dumps(ops))
            if not snapshot:
                self.stats["update_peak_bytes"] = max(self.stats["update_peak_bytes"], size)
            if not snapshot and (self.journal_updates >= self.max_batches or self.journal_bytes + size > self.max_bytes):
                self.stats["resyncs"] += 1
                # (what overflowed: the unacknowledged batches and bytes, and the update that did not fit)
                self.stats["last_overflow"] = {"batches": len(self.journal), "updates": self.journal_updates, "bytes": self.journal_bytes, "update_bytes": size,
                                               "media_b64": sum(len(o[1].get("b64", "")) for o in ops if o[0] == "m")}
                # (the launcher's stderr keeps it when the driver is killed before its report is written)
                print(f"viewer: update journal overflow ({json.dumps(self.stats['last_overflow'])}); resynchronizing",
                      file=sys.stderr, flush=True)
                self._media_reset()
                self._resync()
                self._notify_all()
                return
            if snapshot:
                self.journal.clear()
                self.journal_bytes = 0
                self.journal_updates = 0
                self.awaiting_snapshot = False
                self.stats["snapshots"] += 1
                # the copy is new: each frame runtime's document goes in again, after this
                for ch in self.frames.values():
                    ch.update(needed=True, awaiting=True, asked=False, sent_ask=False)
            self.seq += 1
            # The budget bounds the updates after a snapshot, not the snapshot itself: one that carries
            # a large media replay may exceed it, and counting it made the next update resynchronize
            # again before the viewer could acknowledge it, without end (task 3450e).
            self.journal.append({"seq": self.seq, "snapshot": bool(snapshot), "ops": ops})
            self.journal_bytes += 0 if snapshot else size
            self.journal_updates += 0 if snapshot else 1
            self.stats["journal_peak_bytes"] = max(self.stats["journal_peak_bytes"], self.journal_bytes)
            self.stats["journal_peak_batches"] = max(self.stats["journal_peak_batches"], len(self.journal))
            if snapshot:
                self.snapshot_seq = self.seq
            if snapshot:
                # (a snapshot asks every frame runtime for its document: they wake too)
                self._notify_all()
            else:
                self.lock.notify_all()

    def _publish_frame(self, fid, ops, snapshot):
        """A frame runtime's mirror ops (its document as ["rf", fid, spec], then its changes): in
        the session's journal after the page's snapshot, as ordinary batches. Its snapshot is not
        the copy's (the viewer resets nothing for it) but, like the page's, it is not counted in
        the update budget; its updates before that snapshot are dropped."""
        with self.lock:
            self._expire()
            ch = self.frames.get(fid)
            if ch is None or not self.session or self.awaiting_snapshot:
                return
            if snapshot:
                if snapshot != self.session or not ch.get("asked"):
                    return
                ch.update(awaiting=False, asked=False, sent_ask=False)
            elif ch["awaiting"]:
                return
            self.stats["media_ops"] += sum(o[0] == "m" for o in ops)
            self.stats["media_bytes"] += sum(len(o[1].get("b64", "")) * 3 // 4 for o in ops if o[0] == "m")
            size = len(json.dumps(ops))
            if not snapshot and (self.journal_updates >= self.max_batches or self.journal_bytes + size > self.max_bytes):
                self.stats["resyncs"] += 1
                self.stats["last_overflow"] = {"batches": len(self.journal), "updates": self.journal_updates, "bytes": self.journal_bytes, "update_bytes": size, "frame": fid}
                print(f"viewer: update journal overflow ({json.dumps(self.stats['last_overflow'])}); resynchronizing",
                      file=sys.stderr, flush=True)
                self._media_reset()
                self._resync()
                self._notify_all()
                return
            self.seq += 1
            self.journal.append({"seq": self.seq, "snapshot": False, "free": bool(snapshot), "ops": ops})
            if snapshot:
                self.stats["frame_snapshots"] = self.stats.get("frame_snapshots", 0) + 1
            else:
                self.journal_bytes += size
                self.journal_updates += 1
            self.lock.notify_all()

    def _trim(self, upto):
        """Drop the journal's batches up to `upto`, which the viewer has applied."""
        while self.journal and self.journal[0]["seq"] <= upto:
            batch = self.journal.popleft()
            if not batch["snapshot"] and not batch.get("free"):
                self.journal_bytes -= len(json.dumps(batch["ops"]))
                self.journal_updates -= 1

    def poll(self, session, after, timeout=1):
        with self.lock:
            self._check(session)
            # The viewer polls again only after applying what its last poll returned: those batches
            # are delivered. Its input acknowledges them too, but not while it restores a snapshot's
            # offset (its readiness waits on that); the frames' updates meanwhile filled the journal,
            # a resynchronization, whose snapshot made another such wait, without end (Yahoo, B368).
            if type(after) is int and 0 <= after <= self.seq:
                self._trim(after)
            end = time.monotonic() + timeout
            while not self.stop_requested:
                self._check(session)
                batches = [b for b in self.journal if b["seq"] > after]
                self._gl_prepare_replay()
                job = self.gl_job
                query = self.media_query
                if batches or (job and not job["sent"]) or (query and not query["sent"]) or after_notice(self):
                    result = {"batches": batches, "ready": self.ready, "mediaEpoch": self.media_epoch}
                    self._state(result)
                    if query and not query["sent"]:
                        query["sent"] = True
                        result["mediaType"] = {"id": query["id"], "type": query["type"]}
                    if job and not job["sent"]:
                        job["sent"] = True
                        result["webgl"] = {"id": job["id"], "request": job["request"]}
                    return result
                left = end - time.monotonic()
                if left <= 0:
                    break
                self.lock.wait(left)
            return self._state({"batches": [], "stopped": self.stop_requested, "mediaEpoch": self.media_epoch,
                                **({"closed": True} if self.closed else {})})

    def _state(self, result):
        """A poll's navigation fields: the load in progress, and the latest notice; and the script
        past the limit that its user is asked about"""
        slow = next((s for s in self.slow_scripts.values() if not s["stop"]), None)
        if slow:
            result["slowScript"] = {"id": slow["id"], "seconds": slow["ms"] // 1000}
        self.polled_slow = self.slow_seq
        if self.navigating:
            result["navigation"] = {"state": "loading", "url": self.navigating}
        if self.notice:
            result["notice"] = {"seq": self.notice_seq, "text": self.notice}
        if self.question:
            result["question"] = {"id": self.question["id"], "url": self.question["url"]}
        self.polled_question = self.question_seq
        changed = [w for w in self.windows.values() if w["seq"] > self.windows_floor]
        if changed:
            result["windows"] = sorted((dict(w) for w in changed), key=lambda w: w["seq"])
        self.polled_notice, self.polled_navigating, self.polled_windows = self.notice_seq, self.navigating, self.windows_seq
        return result

    def window_event(self, n, state, **fields):
        """A window the page opened changed state (bench/viewer_windows.py): the session's viewer opens,
        points or closes its browser tab; a failure is also the status line's notice."""
        with self.lock:
            self.windows_seq += 1
            entry = self.windows.setdefault(n, {"id": n})
            entry.update({k: v for k, v in fields.items() if v is not None}, state=state, seq=self.windows_seq)
            self.stats["windows_" + state] = self.stats.get("windows_" + state, 0) + 1
            if state == "failed":
                self._notice(f"New window for {entry.get('url')} failed: {fields.get('why')}")
            self._notify_all()
        if self.on_windows_changed:
            self.on_windows_changed()

    def open_windows(self):
        """Snapshot child windows independently of the renderer's poll cursor."""
        with self.lock:
            return [dict(window) for window in self.windows.values() if window["state"] in ("opening", "ready")]

    def windows_outlive_navigation(self):
        """For the document a navigation just committed: whether a window an earlier document opened is
        open, or was when the navigation started (its last message may have reached the new page)."""
        with self.lock:
            return self.navigating_windows or bool(self.open_windows())

    def slow_script(self, fid, ms, worker=False):
        """Runtime `fid`'s page script has run for `ms` (its SlowScriptInterrupt asks each second from
        the limit on): whether to end it. A stopping session ends it; an attached viewer's user is
        asked, and it goes on until they say so; with no viewer it ends after UNATTENDED_SCRIPT_S. The
        document's other scripts are blocked with it, or the `worker` it ran in is closed, which a
        notice says: a user who attaches later sees a page that no longer answers to its scripts."""
        with self.lock:
            self._expire()
            slow = self.slow_scripts.get(fid)
            if self.stop_requested or (slow and slow["stop"]) or (not self.session and ms >= UNATTENDED_SCRIPT_S * 1000):
                self._script_ended(fid)
                self.stats["scripts_stopped"] += 1
                if not self.stop_requested:
                    self._notice("A worker of this page was stopped" if worker else
                                 "The scripts of " + ("this page" if fid is None else "a frame of this page") + " were stopped; they run again when it is loaded again")
                return True
            if slow is None:
                self.stats["slow_scripts"] += 1
                slow = self.slow_scripts[fid] = {"id": self.stats["slow_scripts"], "stop": False}
            slow["ms"] = ms
            self.slow_seq += 1
            self._notify_all()
            return False

    def _script_ended(self, fid):
        """Runtime `fid` runs no script past the limit any more (held lock)."""
        if self.slow_scripts.pop(fid, None):
            self.slow_seq += 1
            self._notify_all()

    def stop_script(self, session, ident):
        """The viewer's Stop script button: the script ends at the runtime's next question, within a
        second. Nothing when it has ended by itself meanwhile."""
        with self.lock:
            self._check(session)
            for slow in self.slow_scripts.values():
                if slow["id"] == ident:
                    slow["stop"] = True
            self.slow_seq += 1
            self._notify_all()
            return {}

    def close_window(self):
        """This window's page closed it (window.close()), or its opener's driver ended: the runtime
        stops, and the session's viewer is told so"""
        with self.lock:
            self.closed = True
        self.stop()

    def ask_to_send_form(self, fid, url, agreed):
        """Ask the user whether to send the form again whose answer is at `url` in runtime `fid`, in
        place of any earlier question. If they agree, the runtime gets the event `agreed()`. The question
        waits for a viewer to attach, and goes with the page's or the frame's document."""
        with self.lock:
            self._ask({"id": self.question_seq + 1, "url": str(url)[:2000], "fid": fid, "agreed": agreed, "notice": self.notice_seq})

    def _ask(self, question):
        self.question, self.question_seq = question, self.question_seq + 1
        self._notify_all()

    def answer_question(self, session, ident, agree):
        """The user's answer. Nothing when the question is gone, or another has taken its place: they
        agreed to the one they saw."""
        with self.lock:
            self._check(session)
            question = self.question
            if question is None or type(ident) is not int or question["id"] != ident:
                return {}
            self._ask(None)
            if question["notice"] == self.notice_seq:
                self.notice = None      # (it says why the reload was not made: the user knows)
            fid = question["fid"]
            if agree is True and (fid is None or fid in self.frames):
                (self.events if fid is None else self.frames[fid]["events"]).append(question["agreed"]())
            return {}

    def navigation_started(self, url):
        with self.lock:
            self.navigating = url
            if self.question:
                self._ask(None)
            self.navigating_windows = bool(self.open_windows())
            self._notify_all()

    def navigation_failed(self, url, why):
        with self.lock:
            self.navigating = None
            self.stats["navigation_failures"] += 1
            self._notice(f"Navigation to {url} failed: {why}")
        if self.observer:
            self.observer.navigation_outcome("failed", url, f"the load of {url} failed: {why}; the document stays")

    def navigation_notice(self, text, url=None):
        """A navigation was not made, and `text` says why; whether it was a control client's
        (page.navigate), which is told."""
        with self.lock:
            self.stats["navigation_refusals"] += 1
            self._notice(text)
        return bool(self.observer and self.observer.navigation_outcome("refused", url, text))

    def _notice(self, text):
        self.notice, self.notice_seq = text[:2000], self.notice_seq + 1
        self._notify_all()

    def navigation_committed(self, url, pid, made_by_page=False):
        """The page is a new runtime's document: the session ends (its viewer attaches again and gets
        a snapshot of the new document), and everything kept for the old document goes: accepted
        input, media handles and bytes, the WebGL history and contexts. `made_by_page`: the new
        document is a javascript: URL's result, a string the old one's script made"""
        with self.lock:
            if self.session:
                self.navigated_sessions.add(self.session)
            self._detach()
            for ev in self.events:
                if ev.get("type") == "control":
                    ev["dropped"] = True
            self.events.clear()
            self.file_pieces.clear()
            self.resources.clear()
            self.derived.clear()
            self.resource_bytes = 0
            self.gl_dummy = DummyWebGL()
            self.gl_live.clear()
            self._gl_clear()
            self.gl_lost.clear()
            self.page_url, self.runtime_pid = url, pid
            self.document_attached = False
            self.navigating = None
            self.notice = None
            self.slow_scripts.clear()
            self.committed_at = time.monotonic()
            self.stats["navigations"] += 1
            self.doc_epoch += 1
            self._notify_all()
        if self.observer:
            self.observer.document_replaced(None, pid, made_by_page)

    def input(self, session, ack, events, viewport=None, visible=None):
        if not isinstance(events, list) or len(events) > 256 or any(not isinstance(e, dict) for e in events):
            raise ValueError("events must be an array of at most 256 records")
        if viewport is not None:
            self.size(viewport)
        with self.lock:
            self._check(session)
            if type(ack) is not int or ack < 0 or ack > self.seq:
                raise ValueError("invalid sequence acknowledgement")
            if viewport is not None and viewport != self.viewport:
                self.viewport = viewport
                self.viewport_applied = False
                self._resync()
            if visible is not None:
                self.visible = bool(visible)
            if self.snapshot_seq is not None and ack >= self.snapshot_seq:
                self.ready = self.viewport_applied = True
            # The browser acknowledged applying these batches. Keep no delivered history.
            self._trim(ack)
            if events and not self.viewport_applied:
                raise ValueError("snapshot and viewport must be applied before input")
            if events and not self.ready:
                # Input the viewer captured before it heard of a resynchronization (a journal overflow,
                # a media queue reset) refers to node ids the new snapshot keeps, so it is taken as any
                # input that lags the copy is; refusing it disconnected the viewer (task d71f3). The
                # reply's ready false pauses capture until the new snapshot is applied.
                self.stats["resync_input"] += len(events)
            events = [self._chosen_files(ev) if ev.get("type") == "viewer-files" else
                      self._clipboard(ev) if "clipboard" in ev else ev for ev in events]
            if events and self.navigating:
                # (the old document is frozen and about to go: its input is dropped, not an error
                # that would disconnect the viewer). A toolbar Back, Forward or Reload is kept: if the load
                # fails, the document stays and the command runs; a commit drops it with the old
                # document. Dropping it here left the viewer waiting for its answer (task 1a148).
                # So are the files a person chose, and what the page asked of the clipboard.
                history = [ev for ev in events if ev.get("type") in ("viewer-history", "viewer-files", "viewer-clipboard")]
                self.events.extend(history)
                self.stats["navigation_input_dropped"] += len(events) - len(history)
                if history:
                    self._notify_all()
                return {"ready": False}
            if len(self.events) + len(events) > 1024:
                raise ValueError("input queue full")
            # (an event on a node of a frame runtime's document is that runtime's: without the page's
            # scroll and focus, which are the page's; B201)
            for ev in events:
                fid = runtime_of(ev.get("target"))
                ch = self.frames.get(fid)
                ev = self._press_event(ev, fid if ch else None)
                if ch is None:
                    self.events.append(ev)
                    continue
                ev = dict(ev, scroll=None)
                ev.pop("outerActive", None)
                ch["events"].append(ev)
                self.stats["frame_events"] = self.stats.get("frame_events", 0) + 1
            self.stats["events"] += len(events)
            if events:
                self.dispatch_seq += 1
            self._notify_all()
            # Allow for this batch crossing the pause threshold plus the one captured
            # while its reply was in flight (both at most 256 records).
            # Snapshot readiness stays true so that already-captured input is accepted.
            pending = len(self.events) >= 512
            return {"ready": self.ready and not pending, "inputPending": pending}

    def file_data(self, session, choice, target, data):
        """The next bytes (base64) of the files a person chose for `target`, all of them in a row.

        The runtime is told at once, by an event for each piece, and fetches the piece in a turn of its own
        (`file_piece`): one that takes 60 MB in one turn answers nothing for longer than an MCP call
        waits. The choice's "viewer-files" event follows."""
        size = len(base64.b64decode(data, validate=True))
        with self.lock:
            self._check(session)
            if type(choice) is not int or type(target) is not int:
                raise ValueError("invalid file choice")
            if choice not in self.choices:
                if len(self.choices) >= MAX_CHOICES:
                    raise ValueError("too many file choices")
                self.choice_count += 1
                self.choices[choice] = {"data": self.choice_count, "target": target, "size": 0}
            held = self.choices[choice]
            if held["target"] != target:
                raise ValueError("invalid file choice")
            if held["size"] + size > MAX_CHOICE_BYTES:
                self._drop_choice(choice)
                raise ValueError("the chosen files are too large")
            self._queue({"type": "viewer-file-data", "target": target, "data": held["data"], "at": held["size"],
                         "task": f"files {held['data']} {held['size']}"})
            self.file_pieces[runtime_of(target), held["data"], held["size"]] = data
            held["size"] += size
            return {}

    def file_piece(self, fid, req):
        """A runtime's `filePiece` op: the piece at `at` of its choice `data`, once, as base64."""
        with self.lock:
            piece = self.file_pieces.pop((fid, req.get("data"), req.get("at")), None)
        return {"ok": base64.b64encode(piece).decode() if isinstance(piece, memoryview) else piece}

    def hold_files(self, fid, content):
        """Hold `content`, the bytes of files a driver gives (page.set_files), for `file_piece`, in
        pieces of FILE_PIECE: their number, as `data` of a person's choice."""
        with self.lock:
            self.choice_count += 1
            view = memoryview(content)
            for at in range(0, len(content), FILE_PIECE):
                self.file_pieces[fid, self.choice_count, at] = view[at:at + FILE_PIECE]
            return self.choice_count

    def forget_files(self, number):
        with self.lock:
            self._forget_pieces(lambda fid, data, at: data == number)

    def _forget_pieces(self, forget):
        """Drop the pieces not fetched whose key (runtime, choice, offset) `forget` accepts (held lock)."""
        for key in [key for key in self.file_pieces if forget(*key)]:
            del self.file_pieces[key]

    def _drop_choice(self, choice):
        """Let the runtime forget the bytes of a choice that is not completed (held lock)."""
        held = self.choices.pop(choice)
        self._forget_pieces(lambda fid, data, at: data == held["data"])
        self._queue({"type": "viewer-files", "target": held["target"], "data": held["data"], "drop": True,
                     "task": f"files {held['data']} dropped"})

    def _queue(self, ev):
        """Add an event for the runtime whose copy has the node id `target` (held lock)."""
        fid = runtime_of(ev["target"])
        ch = self.frames.get(fid)
        if fid is None or ch is not None:
            queue = self.events if fid is None else ch["events"]
            if len(queue) >= 1024 and not ev.get("drop"):
                raise ValueError("input queue full")
            queue.append(ev)
        self._notify_all()

    def _chosen_files(self, ev):
        """The "viewer-files" event for the runtime, checked against the bytes sent before it (held
        lock): `data` is their number there. One without files is a closed picker. `dropped` ones can have
        folders among them: `folder`, with a path and no bytes."""
        files, target = ev.get("files"), ev.get("target")
        out = {"type": ev["type"], "target": target, "files": files, "task": ev.get("task")}
        if ev.get("dropped"):
            out["dropped"] = True
        if files is None:
            return out
        held = self.choices.get(ev.get("choice")) or {"data": None, "target": target, "size": 0}
        if not isinstance(files, list) or not 0 < len(files) <= MAX_CHOICE_FILES or held["target"] != target or any(
                not isinstance(f, dict) or type(f.get("size")) is not int or f["size"] < 0
                or type(f.get("lastModified")) not in (int, float)
                or any(not isinstance(f.get(k), str) for k in ("name", "type", "path"))
                or ("folder" in f and (f["folder"] is not True or f["size"] or not f["path"] or not ev.get("dropped"))) for f in files):
            raise ValueError("invalid file choice")
        if sum(f["size"] for f in files) != held["size"]:
            raise ValueError("the chosen files are incomplete")
        self.choices.pop(ev.get("choice"), None)
        return dict(out, data=held["data"])

    def _clipboard(self, ev):
        """The "paste" event of a person or the "viewer-clipboard" answer for the runtime, its `clipboard`
        entries checked (held lock): each has its `text`, or its `size` in bytes sent before it as those of a
        choice of files (`choice`), whose number there becomes `data`."""
        entries = ev["clipboard"]
        if ev.get("type") not in ("paste", "viewer-clipboard") or not isinstance(entries, list) or len(entries) > MAX_CHOICE_FILES or any(
                not isinstance(e, dict) or not isinstance(e.get("type"), str)
                or ("text" in e) == ("size" in e) or not isinstance(e.get("text", ""), str)
                or type(e.get("size", 0)) is not int or e.get("size", 0) < 0
                or ("name" in e and (not isinstance(e["name"], str) or type(e.get("lastModified")) not in (int, float))) for e in entries):
            raise ValueError("invalid clipboard data")
        out = {k: v for k, v in ev.items() if k not in ("choice", "data")}
        if any("size" in e for e in entries):
            held = self.choices.get(ev.get("choice")) or {"data": None, "target": ev.get("target"), "size": 0}
            if held["target"] != ev.get("target") or sum(e.get("size", 0) for e in entries) != held["size"]:
                raise ValueError("the clipboard data is incomplete")
            self.choices.pop(ev.get("choice"), None)
            out["data"] = held["data"]
        return out

    def _press_event(self, ev, fid):
        """The viewer's event `ev` for the runtime `fid`, with what `presses` needs (held lock)."""
        # (these are the service's own words)
        ev = {k: v for k, v in ev.items() if k not in ("press", "answers", "refusedPress")}
        kind = ev.get("type")
        if kind in FOCUS_MOVE:
            press = self.pressing
            return dict(ev, press=press) if press and press["fid"] != fid else ev
        self.pressing = None
        fields = ev.get("fields")
        if not self.frames or not (kind == "mousedown" or kind == "keydown" and isinstance(fields, dict) and fields.get("key") in FOCUS_KEYS):
            return ev
        self.pressing = {"fid": fid, "task": ev.get("task"), "until": time.monotonic() + PRESS_ANSWER, "refused": None}
        self.presses.append(self.pressing)
        return dict(ev, answers=True)

    def press_handled(self, fid, task, refused):
        """A runtime has handled the press `task`: whether its page cancelled it."""
        with self.lock:
            fid = fid if fid in self.frames else None
            for press in self.presses:
                if press["fid"] == fid and press["task"] == task and press["refused"] is None:
                    press["refused"] = refused
            self._notify_all()

    @staticmethod
    def _held(ev):
        """Whether an event waits for the answer of the runtime that has its press."""
        press = ev.get("press")
        return press is not None and press["refused"] is None and time.monotonic() < press["until"]

    def _due(self, queue):
        """The events of `queue` a runtime's wait takes now, and the rest: at most two pieces of files
        (`file_data`) at a time, so that each of its turns stays short, and none from the first that waits
        for a press's answer on."""
        due, pieces = [], 0
        for ev in queue:
            pieces += ev.get("type") == "viewer-file-data"
            if pieces > 2 or self._held(ev):
                break
            if "press" in ev:
                ev = dict(ev, refusedPress=ev["press"]["task"] if ev["press"]["refused"] else 0)
                del ev["press"]
            due.append(ev)
        return due, queue[len(due):]

    def media_type(self, req, timeout=5):
        """A media capability query of the runtime ([isTypeSupported, canPlayType, epoch, attached]),
        answered by the attached viewer's browser. A document that no viewer has attached to yet waits
        for the first one: a page opened at its URL checks its codecs while it loads, before anyone
        opens the viewer, and a player that hears "nothing plays" then never asks again (YouTube,
        task 6416e), unless the profile kept that type's answer from an earlier viewer (media_cache).
        The wait is bounded (_await_first_viewer). With no viewer after it, or once a viewer has
        attached and gone, the answer is negative, and the runtime does not keep it."""
        kind = req.get("type", "")
        if not isinstance(kind, str) or len(kind) > 4096:
            return {"err": "Invalid media type"}
        with self.lock:
            self._expire()
            if not self.document_attached and kind in self.media_cache:
                self.stats["media_cache_answers"] += 1
                return {"ok": [*self.media_cache[kind], self.media_epoch, True]}
        self._await_first_viewer(kind)
        with self.lock:
            self._expire()
            epoch, session = self.media_epoch, self.session
            if not session or self.stop_requested:
                return {"ok": [False, "", epoch, False]}
            if self.media_query:
                return {"err": "Media capability request already pending"}
            self.media_next += 1
            query = {"id": self.media_next, "type": kind, "sent": False, "reply": None}
            self.media_query = query
            self.stats["media_queries"] += 1
            self._notify_all()
            end = time.monotonic() + timeout
            while self.session == session and self.media_epoch == epoch and not self.stop_requested and query["reply"] is None:
                self._expire()
                left = end - time.monotonic()
                if left <= 0:
                    self._detach()
                    break
                self.lock.wait(min(left, 0.1))
            if self.media_query is query:
                self.media_query = None
            if self.session != session or self.media_epoch != epoch or query["reply"] is None:
                return {"ok": [False, "", self.media_epoch, False]}
            self._remember_media_type(kind, query["reply"])
            return {"ok": [*query["reply"], epoch, True]}

    def _await_first_viewer(self, kind):
        """Hold a media type query until the document's first viewer attaches, or none is expected.

        The page's thread and the driver's main thread stand still meanwhile, so no command of an
        MCP client reaches the page (GAPS B432). The wait ends without a viewer:
        - after `first_attach` seconds;
        - a lease after a command was first seen waiting for the page: a client is driving it, and
          a viewer that opens at the same time still has those seconds;
        - at once while a command's own turn asks, since a turn over a second ends the runtime.
        Call it without the lock: the broker's lock is never taken under it."""
        began, waiting_since, waited = time.monotonic(), None, False
        while True:
            need = self.observer.page_needed() if self.observer else None
            with self.lock:
                if self.document_attached or self.stop_requested or not self.viewer_expected or need == "now":
                    return
                now = time.monotonic()
                if need and waiting_since is None:
                    waiting_since = now
                if now - began >= self.first_attach or waiting_since is not None and now - waiting_since >= self.lease:
                    self.viewer_expected = False
                    print(f"bridge-slow {time.time():.3f} no viewer came: media types are answered negative until one attaches", file=sys.stderr, flush=True)
                    return
                if not waited:
                    waited = True
                    self.stats["media_attach_waits"] += 1
                    # (said as it starts: the runtime's own line comes only when the wait ends)
                    print(f"bridge-slow {time.time():.3f} page waits for the first viewer: mediaType {kind[:200]!r}", file=sys.stderr, flush=True)
                self.lock.wait(0.1)

    def _remember_media_type(self, kind, reply):
        """Keeps a viewer browser's answer in the profile's capability file (media_cache)."""
        if not self.media_cache_path or self.media_cache.get(kind) == reply:
            return
        if kind not in self.media_cache and len(self.media_cache) >= MAX_MEDIA_CACHE:
            return
        self.media_cache[kind] = list(reply)
        try:
            os.makedirs(os.path.dirname(self.media_cache_path), mode=0o700, exist_ok=True)
            tmp = self.media_cache_path + ".tmp"
            with open(tmp, "w") as f:
                json.dump(self.media_cache, f)
            os.replace(tmp, self.media_cache_path)
        except OSError:
            pass

    def media_type_reply(self, session, ident, reply):
        with self.lock:
            self._check(session)
            query = self.media_query
            if not query or query["id"] != ident or not query["sent"] or query["reply"] is not None:
                raise ValueError("Stale media capability reply")
            if not isinstance(reply, list) or len(reply) != 2 or type(reply[0]) is not bool or reply[1] not in ("", "maybe", "probably"):
                raise ValueError("Invalid media capability reply")
            query["reply"] = reply
            self._notify_all()
            return {}

    def media_input(self, session, epoch, events):
        if not isinstance(events, list) or len(events) > 256 or any(not isinstance(e, dict) or e.get("k") not in ("el", "ms", "sb", "play", "loss") for e in events):
            raise ValueError("Invalid media events")
        size = len(json.dumps(events))
        with self.lock:
            self._check(session)
            if type(epoch) is not int or epoch > self.media_epoch:
                raise ValueError("Stale media backend")
            if epoch < self.media_epoch:
                # The events of a backend reset (resynchronization, a full queue) while this session
                # stays attached, sent before its poll brought the new epoch: they are dropped, and the
                # viewer goes on with the new backend (task 3450e)
                self.stats["media_stale_events"] += len(events)
                return {"stale": True}
            if len(self.media_events) + len(events) > 1024 or self.media_bytes + size > MAX_BODY:
                self._media_reset()
                self._resync()
                self._notify_all()
                raise ValueError("Media event queue full; backend reset")
            # (a frame runtime's element, source, buffer or play is its own, by id; B201)
            for ev in events:
                # (a twin's event names its element by `d`, task 4fee0)
                key = "d" if "d" in ev else {"el": "el", "play": "p", "sb": "sb"}.get(ev.get("k"), "ms")
                ch = self.frames.get(runtime_of(ev.get(key)))
                (ch["media"] if ch is not None else self.media_events).append(ev)
            self.media_bytes += size
            self.stats["media_events"] += len(events)
            self._notify_all()
            return {}

    def media_resource(self, req, context):
        """A runtime's `mediaResource` op: register a media element's resource and get the URL the
        viewer loads it from, or release handles. `context` is the driver's {site, top, doc} of the
        runtime, with its foreign-ancestor bit (`ancestor`) when it has one; the request carries the URL, its crossorigin, the element kind, origin and
        referrer, or a runtime Blob's bytes (`b64`, `type`)."""
        with self.lock:
            for handle in req.get("release") or []:
                entry = self.resources.pop(handle, None)
                if entry and entry.get("data") is not None:
                    self.resource_bytes -= len(entry["data"])
            if req.get("kind") == "context":
                return self._proxy_context(req, context)
            if not req.get("url"):
                return {"ok": None}
            if len(self.resources) >= MAX_RESOURCES:
                return {"err": "Too many media resources"}
            entry = {k: req.get(k) for k in ("url", "crossOrigin", "origin", "referrer", "metaReferrer", "referrerPolicy")}
            # (an <img> the copy could not load itself, GAPS B229, is "image")
            entry["kind"] = req.get("kind") if req.get("kind") in ("audio", "image") else "video"
            entry.update(context)
            if req.get("b64") is not None:
                data = base64.b64decode(req["b64"])
                if len(data) > MAX_RESOURCE_ONE or self.resource_bytes + len(data) > MAX_RESOURCE_BYTES:
                    return {"err": "Media Blob too large for the viewer"}
                entry.update(data=data, type=req.get("type") or "", blob=True)
                self.resource_bytes += len(data)
            elif not re.match(r"(?i)https?:", entry["url"] or ""):
                return {"err": "Unsupported media URL"}
            handle = secrets.token_urlsafe(18)
            self.resources[handle] = entry
            self.stats["media_resources"] += 1
            return {"ok": {"url": f"{self.resource_base}/media/{handle}", "handle": handle}}

    def _proxy_context(self, req, context):
        """(task 6ba8a) A runtime document's context handle: what its loads need of the document
        (origin, referrer and its policies, the driver's site, top and doc), under one handle whose
        URL bridge.js and proxy_css extend with a resource's payload. Without the proxy-resources
        option it serves only images, for the 2d canvases (B692, _derive). Called with the lock held."""
        if len(self.resources) >= MAX_RESOURCES:
            return {"err": "Too many media resources"}
        entry = {k: req.get(k) for k in ("origin", "referrer", "metaReferrer", "referrerPolicy")}
        entry.update(context, kind="context")
        handle = secrets.token_urlsafe(18)
        self.resources[handle] = entry
        self.stats["proxy_contexts"] += 1
        return {"ok": {"url": f"{self.resource_base}/media/x/{handle}", "handle": handle}}

    def _derive(self, handle):
        """The entry of a context's derived URL ("x/<context>/<payload>", proxy_url), or None when the
        context is not one of this document's or the payload is not a resource of PROXY_KINDS (without
        the proxy-resources option, an image) at an http(s) URL. Kept, so that an answer
        held for it serves the copy's next load. Lock held."""
        entry = self.derived.get(handle)
        if entry is not None:
            self.derived.move_to_end(handle)
            return entry
        parts = handle.split("/")
        if len(parts) != 3 or parts[0] != "x":
            return None
        ctx = self.resources.get(parts[1])
        if not ctx or ctx.get("kind") != "context":
            return None
        try:
            payload = json.loads(base64.urlsafe_b64decode(parts[2] + "=" * (-len(parts[2]) % 4)))
        except (ValueError, TypeError):
            return None
        kinds = PROXY_KINDS if self.proxy_resources else ("image",)
        if not isinstance(payload, dict) or payload.get("k") not in kinds or not isinstance(payload.get("u"), str) \
                or not re.match(r"(?i)https?://[^\s#]+$", payload["u"]):
            return None
        referrer = payload.get("r") if isinstance(payload.get("r"), str) else ctx.get("referrer")
        policy = payload.get("p") if isinstance(payload.get("p"), str) else ctx.get("referrerPolicy")
        cross = payload.get("c") if isinstance(payload.get("c"), str) else None
        entry = dict(ctx, url=payload["u"], kind=payload["k"], crossOrigin=cross, referrer=referrer, referrerPolicy=policy,
                     context=parts[1])
        self.derived[handle] = entry
        while len(self.derived) > MAX_DERIVED:
            _, old = self.derived.popitem(last=False)
            if old.get("data") is not None:
                self.resource_bytes -= len(old["data"])
        return entry

    def resource(self, handle):
        """The resource and the viewer session a /media/ request is served for; only an attached
        viewer loads them."""
        with self.lock:
            self._expire()
            if not self.session or self.stop_requested:
                raise PermissionError("No viewer attached")
            self.stats["media_resource_requests"] += 1
            if handle.startswith("x/"):
                entry = self._derive(handle)
                self.stats["proxy_requests" if entry else "proxy_refused"] += 1
                return entry, self.session
            entry = self.resources.get(handle)
            # (a context handle is no resource of its own)
            return (None if entry and entry.get("kind") == "context" else entry), self.session

    def resource_live(self, handle, session, entry):
        with self.lock:
            held = self.derived.get(handle) if handle.startswith("x/") else self.resources.get(handle)
            return self.session == session and not self.stop_requested and held is entry

    def resource_keep(self, entry, data, kind):
        """Keep a server's whole answer (one that ignored Range) to serve its ranges, if it fits."""
        with self.lock:
            if entry.get("data") is None and len(data) <= MAX_RESOURCE_ONE and self.resource_bytes + len(data) <= MAX_RESOURCE_BYTES:
                entry.update(data=data, type=kind)
                self.resource_bytes += len(data)

    def gl_state(self):
        return {"epoch": self.gl_epoch, "attached": bool(self.session), "lost": list(self.gl_lost)}

    def _gl_prepare_replay(self):
        """The next journaled batch the attached viewer has not run, as its job: a replay of what was
        journaled before it attached, or a live batch the direct route journaled since (task f6d0a)"""
        if not self.gl_job and self.gl_cursor < len(self.gl_history):
            self.gl_next += 1
            live = self.gl_cursor >= self.gl_attach_len
            self.gl_job = {"id": self.gl_next, "request": self.gl_history[self.gl_cursor],
                           "replay": not live, "queued": True, "sent": False, "reply": None}
            self.stats["webgl_jobs" if live else "webgl_replays"] += 1

    def _gl_clear(self):
        """Empty the journal. A queued batch the viewer is running is from the old journal: its
        answer moves nothing."""
        self.gl_history.clear()
        self.gl_bytes = self.gl_cursor = self.gl_attach_len = 0
        if self.gl_job and self.gl_job.get("queued"):
            self.gl_job["stale"] = True

    @staticmethod
    def _gl_valid(req):
        cmds = req.get("cmds")
        return not (not isinstance(cmds, list) or len(cmds) > 100000 or
                    any(not isinstance(c, list) or len(c) != 5 or type(c[0]) is not int or
                        not isinstance(c[2], str) or not isinstance(c[3], list) for c in cmds) or
                    len(json.dumps(req)) > MAX_GL)

    def _gl_journal(self, cmds, req):
        """Journal a batch for replay, whichever route answered it. Returns the context ids lost to
        an overflow (the journal emptied; the runtime is told through gl_lost or the reply), or None,
        and the ids the batch dropped."""
        for c in cmds:
            if c[2] == "$create":
                self.gl_live.add(c[0])
            elif c[2] == "$drop":
                self.gl_live.discard(c[0])
        # Keep cross-canvas texture dependencies in order, including drops:
        # an earlier upload may have copied a subsequently dropped canvas.
        dropped = {c[0] for c in cmds if c[2] == "$drop"}
        record = {"cmds": cmds,
                  "bin": req.get("bin"), "sync": bool(req.get("sync"))}
        size = len(json.dumps(record))
        if self.gl_bytes + size > self.gl_max_bytes or len(self.gl_history) >= self.gl_max_batches:
            ids = list(self.gl_live | {c[0] for c in cmds})
            self.gl_lost.update(ids)
            self.gl_live.clear()
            self.gl_dummy = DummyWebGL()
            self._gl_clear()
            self.stats["webgl_overflows"] += 1
            return ids, dropped
        self.gl_history.append(record)
        self.gl_bytes += size
        return None, dropped

    def webgl_record(self, req):
        """A batch the API process already answered over the runtime's direct channel (task f6d0a):
        journaled as webgl() journals one, and drawn by the attached viewer as its next job, without
        waiting for it. An overflow reaches the runtime as lost contexts in the next wait."""
        if not self._gl_valid(req):
            return
        with self.lock:
            self._expire()
            _, dropped = self._gl_journal(req["cmds"], req)
            self.stats["webgl_native"] += 1
            self.stats["webgl_direct"] += 1
            if dropped and not self.gl_live:
                self._gl_clear()
                self.gl_dummy.objects.clear()
            self.lock.notify_all()

    def webgl(self, req, timeout=10, native=None):
        """A runtime's WebGL batch. `native` (the API process's real contexts, GAPS B169) answers
        when given, attached or not; an attached viewer still runs the batch, for its pixels only.
        Without it, an attached viewer answers and the detached dummy stands in."""
        cmds = req.get("cmds")
        if not self._gl_valid(req):
            return {"err": "Invalid or oversized WebGL batch"}
        with self.lock:
            self._expire()
            end = time.monotonic() + timeout
            # Attachment can replay even while the runtime is idle. A new batch
            # waits for the retained prefix before it is appended or dispatched.
            while self.session and (self.gl_job or self.gl_cursor < len(self.gl_history)) and not self.stop_requested:
                self.lock.notify_all()
                self.lock.wait(0.05)
                self._expire()
                if time.monotonic() >= end:
                    self.stats["webgl_timeouts"] += 1
                    self._detach()
            if native:
                fallback = self._gl_native(native, req)
            else:
                try:
                    fallback = self.gl_dummy.execute(req)
                except (ValueError, KeyError, IndexError, TypeError) as e:
                    return {"err": str(e)}
            lost, dropped = self._gl_journal(cmds, req)
            overflow = lost is not None
            if overflow:
                fallback.update(result=None, lost=lost, outs=[])
            job = None
            session = self.session
            if session and not self.stop_requested and not overflow:
                self.gl_next += 1
                job = {"id": self.gl_next, "request": req, "replay": False, "sent": False, "reply": None}
                self.gl_job = job
                self.stats["webgl_jobs"] += 1
                self.lock.notify_all()
                while self.session == session and not self.stop_requested and job["reply"] is None:
                    self._expire()
                    left = end - time.monotonic()
                    if left <= 0:
                        self.stats["webgl_timeouts"] += 1
                        self._detach()
                        break
                    self.lock.wait(min(left, 0.1))
                if self.gl_job is job:
                    self.gl_job = None
            viewed = job and self.session == session and job["reply"] is not None
            reply = job["reply"] if viewed and not native else fallback
            if viewed:
                self.gl_cursor = len(self.gl_history)
            if native:
                self.stats["webgl_native"] += 1
            elif reply is fallback:
                self.stats["webgl_dummy"] += 1
            if dropped and not self.gl_live:
                self._gl_clear()
                self.gl_dummy.objects.clear()
            reply["viewer"] = self.gl_state()
            # (each loss reaches the runtime once, here or in its wait: a context the page restored
            # before its next wait must not be lost again by a later reply; task f6d0a)
            self.gl_lost.clear()
            return {"ok": reply}

    @staticmethod
    def _gl_native(native, req):
        """The API process's answer; a process that is gone has lost every context of the batch."""
        r = native(req)
        if "ok" in r:
            return r["ok"]
        return {"result": None, "outs": [], "throws": [], "lost": sorted({c[0] for c in req["cmds"]}), "lastThrew": None}

    def webgl_reply(self, session, ident, reply):
        with self.lock:
            self._check(session)
            job = self.gl_job
            if not job or job["id"] != ident or not job["sent"] or job["reply"] is not None:
                raise ValueError("Stale WebGL reply")
            if (not isinstance(reply, dict) or not all(k in reply for k in ("result", "outs", "throws", "lost", "lastThrew")) or
                    not all(isinstance(reply[k], list) for k in ("outs", "throws", "lost")) or len(json.dumps(reply)) > MAX_GL):
                raise ValueError("Invalid WebGL reply")
            job["reply"] = reply
            if job.get("stale"):
                self.gl_job = None
            elif job.get("queued") and not job["replay"]:
                # a live batch of the direct route: the API process answered the page; the viewer
                # only draws (as a live batch with a native answer on the launcher's route)
                self.gl_cursor += 1
                self.gl_job = None
            elif job["replay"]:
                self.gl_lost.update(reply["lost"])
                # A real context creation failure cannot be a successful replay.
                req = job["request"]
                if req["cmds"] and req["cmds"][-1][2] == "$create" and reply["result"] is None:
                    self.gl_lost.add(req["cmds"][-1][0])
                self.gl_cursor += 1
                self.gl_job = None
            self.lock.notify_all()
            return {}

    def webgl_lost(self, session, ids):
        if not isinstance(ids, list) or len(ids) > 1024 or any(type(i) is not int for i in ids):
            raise ValueError("Invalid context ids")
        with self.lock:
            self._check(session)
            self.gl_lost.update(ids)
            self.lock.notify_all()
            return {}

    @contextlib.contextmanager
    def tool_use(self):
        """An MCP page tool is at work on the page, for the length of the `with` block (`_hidden`).

        Only the MCP service's event loop calls this, so the count needs no lock; taking `lock` there
        would hold up every client while a wait has it."""
        self.tools_running += 1
        try:
            yield
        finally:
            # (the time first: a wait between the two must not see the page unused)
            self.tool_ended_at = time.monotonic()
            self.tools_running -= 1

    def _hidden(self):
        """Whether the page is hidden, and so may hibernate; its frames are hidden with it (held lock).

        With a viewer attached, its tab's visibility decides. Without one the page is hidden, except
        in the cases below."""
        if self.session:
            return not self.visible
        now = time.monotonic()
        # In use by MCP page tools, or within a lease of it, where the option is on. `visible` does not
        # count here: it is what the last viewer's tab said before it went, possibly hidden.
        if self.tools_keep_visible and (self.tools_running or
                                        self.tool_ended_at is not None and now - self.tool_ended_at < self.lease):
            return False
        # a just navigated page waits a lease for its viewer to attach again before hibernating
        reattaching = self.committed_at is not None and now - self.committed_at < self.lease
        # the started page, before any viewer has attached: see first_attach
        awaited = not self.document_attached and self.committed_at is None and now - self.started_at < self.first_attach
        return not (reattaching or awaited) or not self.visible

    def wait(self, req, pending=None):
        with self.lock:
            self._expire()
            self._script_ended(None)
            due = 0.1 if req.get("until") is None else max(0, (req["until"] - req["now"]) / 1000)
            if not req.get("busy") and not (self.events and not self._held(self.events[0])) and not self.snapshot_needed and not self.stop_requested and not (pending and pending()):
                self.lock.wait(min(due, 0.1))
                self._expire()
            events, self.events = self._due(self.events)
            state = {"stop": self.stop_requested, "events": events,
                     "hidden": self._hidden(), "mirror": bool(self.session),
                     "viewport": self.viewport, "webgl": self.gl_state(),
                     "mediaBackend": {"epoch": self.media_epoch, "attached": bool(self.session)}, "media": self.media_events}
            self.media_events = []
            self.media_bytes = 0
            self.gl_lost.clear()
            if self.session and self.snapshot_needed:
                state["snapshot"] = self.session
                self.snapshot_needed = False
            for ev in events:
                if ev.get("type") == "control":
                    ev["taken"] = True
        self._taken(None, events)
        return {"ok": state}

    def wait_frame(self, fid, req, pending=None):
        """A frame runtime's wait (B201): as the page's, from its own channel; hidden with the page,
        its viewport its own (its frame's size), no WebGL (not built in frames)."""
        with self.lock:
            self._expire()
            self._script_ended(fid)
            ch = self.frames.get(fid)
            if ch is None:
                return {"ok": {"stop": True}}
            due = 0.1 if req.get("until") is None else max(0, (req["until"] - req["now"]) / 1000)
            if not req.get("busy") and not (ch["events"] and not self._held(ch["events"][0])) and not ch["needed"] and not self.stop_requested and not (pending and pending()):
                # (its own condition: what is for it, and `_notify_all`, wake it; not every update, B368)
                ch["cond"].wait(min(due, 0.1))
                self._expire()
            events, ch["events"] = self._due(ch["events"])
            if self.session and ch["needed"]:
                ch["needed"], ch["asked"] = False, True
            # (its mirror is on from the snapshot the session asked of it: a flush before that would be
            # dropped, and its media sources with it, which the snapshot would then not replay)
            mirrored = bool(self.session) and (not ch["awaiting"] or ch.get("asked", False))
            state = {"stop": self.stop_requested, "events": events,
                     "hidden": self._hidden(), "mirror": mirrored,
                     "mediaBackend": {"epoch": self.media_epoch, "attached": bool(self.session)}, "media": ch["media"]}
            ch["media"] = []
            if ch.get("viewport"):
                state["viewport"], state["prefersDark"] = ch["viewport"], ch["prefersDark"]
            if ch.get("asked") and ch["awaiting"] and not ch.get("sent_ask"):
                state["snapshot"] = self.session
                ch["sent_ask"] = True
            for ev in events:
                if ev.get("type") == "control":
                    ev["taken"] = True
        self._taken(fid, events)
        return {"ok": state}

    def stop(self):
        with self.lock:
            self.stop_requested = True
            self._notify_all()
        self.stop_event.set()


class NotFound(Exception):
    """An unknown API op or runtime (HTTP 404)"""


class SocketClosed(Exception):
    """The WebSocket ended: a close frame, a protocol error or a lost connection. `code` is the
    close status to send back, or None when nothing can be sent."""
    def __init__(self, code=None):
        super().__init__(code)
        self.code = code


def media_range(header):
    """A request's single byte range: (start, end or None), (None, suffix length), or None for the
    whole resource (no header, or one this does not serve: several ranges, another unit)."""
    got = re.fullmatch(r"\s*bytes\s*=\s*(\d*)\s*-\s*(\d*)\s*", header or "")
    if not got or (not got[1] and not got[2]):
        return None
    if not got[1]:
        return (None, int(got[2]))
    start, end = int(got[1]), (int(got[2]) if got[2] else None)
    return None if end is not None and end < start else (start, end)


class Headers(dict):
    """Request headers with case-insensitive get, for frontends whose headers are plain pairs."""
    def __init__(self, pairs):
        super().__init__()
        for k, v in pairs:
            k = k.lower()
            self[k] = v if k not in self else self[k] + ", " + v

    def get(self, key, default=None):
        return super().get(key.lower(), default)


ASSET_TYPES = {"/": ("index.html", "text/html; charset=utf-8"), "/media.js": ("media.js", "text/javascript; charset=utf-8"),
               "/webgl.js": ("webgl.js", "text/javascript; charset=utf-8"), "/canvas2d.js": ("canvas2d.js", "text/javascript; charset=utf-8"),
               "/adopted.js": ("adopted.js", "text/javascript; charset=utf-8"), "/viewer.js": ("viewer.js", "text/javascript; charset=utf-8")}


def parent_origin():
    origin = os.environ.get("VIEWER_PARENT_ORIGIN", "")
    if not origin:
        return ""
    # An exact CSP host source, with no path, wildcard, credentials or header syntax.
    try:
        if re.fullmatch(r"https?://(?:[a-z0-9.-]+|\[[0-9a-f:.]+\])(?::[0-9]+)?", origin):
            parsed = urlsplit(origin)
            default_port = 443 if parsed.scheme == "https" else 80
            if parsed.port != default_port:
                return origin
    except ValueError:
        pass
    raise ValueError("VIEWER_PARENT_ORIGIN must be an exact HTTP(S) origin, e.g. https://app.example")


class BaseService:
    """What every frontend of the viewer service shares (DESIGN "Standalone viewer HTTP MCP
    service", hosting): the viewer it serves, the renderer's token, the access policy, the API ops,
    the routes' answers, /media streaming and the WebSocket's calls. A frontend only moves bytes:
    `Service` (below) is the stdlib one, viewer_asgi.Service the ASGI one that can also host /mcp.

    `viewer` is the runtime it serves; with runtime control (bench/runtime_control.py) the
    listener outlives runtimes: set_viewer swaps them, and an idle viewer (`Viewer.idle()`) stands
    for the empty slot."""

    def __init__(self, address, viewer):
        host, port = address.rsplit(":", 1)
        if host == "localhost":
            host = "127.0.0.1"
        if not ipaddress.ip_address(host).is_loopback or ":" in host:
            raise ValueError("VIEWER_HTTP must bind to an IPv4 loopback address, e.g. 127.0.0.1:8765")
        self.host, self.port = host, int(port)
        self.parent_origin = parent_origin()
        self.viewer = viewer
        self.token = secrets.token_urlsafe(32)
        # the open WebSockets' connections, ended by drop_sockets and close
        self.sockets = set()
        self.sockets_lock = threading.Lock()
        self.old_sigint = self.old_sigterm = None
        # runtime control: control(op, req) -> result (raises runtime_control.ControlError), and the
        # bearer token its /control/<op> requests carry; separate from the renderer's token
        self.control = None
        self.control_token = None
        self.on_windows_changed = None
        # (a check's switch) answer /api/ws with 404, as a server without WebSockets would
        self.websocket_refused = False
        self.idle_viewer = viewer if viewer.name is None else None

    def bound(self, port):
        """The listener is bound to `port`: the origin and the renderer's URL follow."""
        self.origin = f"http://{self.host}:{port}"
        self.viewer.resource_base = self.origin
        self.url = f"{self.origin}/?token={self.token}"

    def drop_sockets(self):
        """End every open WebSocket's connection without a close frame, as a lost network does."""
        with self.sockets_lock:
            for conn in list(self.sockets):
                try:
                    conn.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass

    def set_viewer(self, viewer):
        """Serve another runtime's viewer (runtime control): renderer sessions of the old one end."""
        viewer.resource_base = self.origin
        viewer.on_windows_changed = self.notify_windows_changed
        self.viewer = viewer
        self.notify_windows_changed()

    def notify_windows_changed(self):
        callback = self.on_windows_changed
        if callback is not None:
            callback()

    def call(self, op, req):
        """One API op shared by the transports. Raises NotFound for an unknown op or
        runtime, and ValueError, KeyError or TypeError for a refused call (HTTP 409)."""
        viewer = self.viewer
        if op == "runtimes":
            return [{"id": viewer.name, "url": viewer.page_url, "pid": viewer.runtime_pid}] if viewer.name is not None else []
        if op == "attach":
            if viewer.name is None or req.get("runtime") != viewer.name:
                raise NotFound("Unknown runtime")
            return viewer.attach(req["viewport"])
        if op == "poll":
            after = req.get("after", 0)
            if type(after) is not int:
                raise ValueError("after must be an integer")
            return viewer.poll(req.get("session", ""), after)
        if op == "media-type":
            return viewer.media_type_reply(req["session"], req["id"], req["reply"])
        if op == "media-events":
            return viewer.media_input(req["session"], req["epoch"], req["events"])
        if op == "webgl":
            return viewer.webgl_reply(req["session"], req["id"], req["reply"])
        if op == "webgl-lost":
            return viewer.webgl_lost(req["session"], req["ids"])
        if op == "input":
            return viewer.input(req["session"], req["ack"], req.get("events", []), req.get("viewport"), req.get("visible"))
        if op == "file-data":
            return viewer.file_data(req["session"], req["choice"], req["target"], req["data"])
        if op == "detach":
            viewer.detach(req["session"])
            return {}
        if op == "answer":
            return viewer.answer_question(req["session"], req["id"], req["agree"])
        if op == "stop-script":
            return viewer.stop_script(req["session"], req["id"])
        if op == "stop":
            viewer.stop()
            return {}
        raise NotFound("Not found")

    # ---- the routes, for any frontend ----

    def response_headers(self, path, content_type, length):
        """The headers of every answer but /media's"""
        if path == "/frame" and self.viewer.proxy_resources:
            # (task 6ba8a) the copy loads only from this service: a URL bridge.js did not make one of
            # its own fails as a refused load and asks the page's site for nothing
            policy = (f"default-src {self.origin} data: blob:; script-src 'none'; style-src {self.origin} data: 'unsafe-inline'; "
                      "object-src 'none'; frame-src 'none'; form-action 'none'")
        elif path == "/frame":
            policy = "default-src http: https: data: blob:; script-src 'none'; style-src http: https: data: 'unsafe-inline'; object-src 'none'; frame-src 'none'; form-action 'none'"
        else:
            policy = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; frame-src 'self'; object-src 'none'"
        policy += "; frame-ancestors 'self'"
        if self.parent_origin and path in ("/", "/frame"):
            policy += " " + self.parent_origin
        headers = [("Content-Type", content_type), ("Content-Length", str(length)), ("Cache-Control", "no-store"),
                   ("Referrer-Policy", "no-referrer"), ("X-Content-Type-Options", "nosniff"), ("Content-Security-Policy", policy)]
        if path == "/frame" and self.viewer.proxy_resources:
            # (GAPS B437) nor does it look up a host name it shows: bridge.js leaves links no host,
            # and this keeps any other name out of the copy's DNS prefetch
            headers.append(("X-DNS-Prefetch-Control", "off"))
        return headers

    def host_ok(self, headers):
        return headers.get("Host") == urlsplit(self.origin).netloc

    def refusal(self, headers, api=False):
        """The access policy of the viewer's pages and API: None, or the (status, body) refusing it"""
        if not self.host_ok(headers):
            return 403, {"error": "Unexpected Host"}
        if headers.get("Origin", self.origin) != self.origin:
            return 403, {"error": "Unexpected Origin"}
        if api and not hmac.compare_digest(headers.get("X-Viewer-Token", ""), self.token):
            return 403, {"error": "Invalid viewer token"}
        return None

    def count_request(self, size):
        """Count an HTTP API call of `size` bytes: its request line, headers and body (DESIGN
        "WebSocket transport", counters); its answer is counted as it is written."""
        stats = self.viewer.stats
        stats["http_api_calls"] += 1
        stats["http_api_bytes_in"] += size

    def get(self, path, query, headers):
        """A GET of a page or API route (not /media, /api/ws or /mcp): (status, body, content type);
        a dict body is JSON."""
        refused = self.refusal(headers, api=path.startswith("/api/"))
        if refused:
            return refused + ("application/json",)
        try:
            if path in ASSET_TYPES:
                name, kind = ASSET_TYPES[path]
                return 200, (ASSETS / name).read_bytes(), kind
            if path == "/frame":
                # the copy in the page's mode (task 32304): ?mode=quirks without a doctype
                quirks = parse_qs(query).get("mode") == ["quirks"]
                return 200, (b"" if quirks else b"<!doctype html>") + b"<html><head></head><body></body></html>", "text/html; charset=utf-8"
            if path == "/api/runtimes":
                return 200, self.call("runtimes", {}), "application/json"
            if path == "/api/poll":
                q = parse_qs(query)
                return 200, self.call("poll", {"session": q.get("session", [""])[0], "after": int(q.get("after", ["0"])[0])}), "application/json"
            return 404, {"error": "Not found"}, "application/json"
        except (ValueError, KeyError) as e:
            return 409, {"error": str(e)}, "application/json"

    def post(self, path, headers, length, read):
        """A POST to an API route (not /control or /mcp): (status, JSON body). `read(n)` reads the
        request body, only once its size is accepted."""
        refused = self.refusal(headers, api=True)
        if refused:
            return refused
        try:
            limit = MAX_GL if path == "/api/webgl" else MAX_BODY
            if not 0 < length <= limit:
                return 413, {"error": "Invalid request size"}
            req = json.loads(read(length))
            if not isinstance(req, dict):
                raise ValueError("request must be an object")
            if not path.startswith("/api/") or path in ("/api/poll", "/api/runtimes"):
                raise NotFound("Not found")
            return 200, self.call(path[len("/api/"):], req)
        except NotFound as e:
            return 404, {"error": str(e)}
        except (ValueError, KeyError, TypeError) as e:
            return 409, {"error": str(e)}

    # ---- /media/<handle> ----

    def media(self, handle, range_header):
        """GET /media/<handle> (GAPS B172): a media element's resource, as the page's origin and
        cookie jar get it through the API process. The browser's Range picks the bytes; a network
        resource streams in MEDIA_CHUNK ranges, each one API request, until the range ends, the
        browser closes the connection or the viewer detaches.

        A generator: first (status, headers), then the body's chunks. A frontend that loses the
        connection closes it, which counts as a cancelled stream."""
        viewer = self.viewer
        try:
            entry, session = viewer.resource(handle)
        except PermissionError as e:
            yield from self._media_reply(409, body=str(e).encode())
            return
        if not entry:
            yield from self._media_reply(404)
            return
        # (an image does not ask again after a 503, as the media cache does: it waits its turn; nor
        # does the proxy-resources option's other whole loads, task 6ba8a)
        image = entry.get("kind") in PROXY_KINDS
        if not (viewer.streams.acquire(timeout=30) if image else viewer.streams.acquire(blocking=False)):
            yield from self._media_reply(503, [("Retry-After", "1")])
            return
        # (the loads of this response: one direct connection, closed with the response, task 2b7f7)
        load = viewer.media_loader(entry) if viewer.media_loader and viewer.media_fetch else viewer.media_fetch
        try:
            if entry.get("kind") == "style":
                yield from self._style_stream(viewer, entry, load)
            elif image:
                yield from self._image_stream(viewer, entry, media_range(range_header), load)
            else:
                yield from self._media_stream(viewer, handle, session, entry, media_range(range_header), load)
        except GeneratorExit:
            viewer.stats["media_resource_cancels"] += 1
            raise
        finally:
            if hasattr(load, "close"):
                load.close()
            viewer.streams.release()

    @staticmethod
    def _media_reply(code, headers=(), body=b""):
        # (the bytes are the site's, at this service's origin: should one ever be opened as a document,
        # HTML or SVG, it runs no script and has an origin of its own)
        headers = list(headers) + [("Cache-Control", "no-store"), ("Referrer-Policy", "no-referrer"),
                                   ("Content-Security-Policy", "script-src 'none'; sandbox")]
        if not any(k == "Content-Length" for k, _ in headers):
            headers.append(("Content-Length", str(len(body))))
        yield code, headers
        if body:
            yield body

    def _media_held(self, viewer, data, kind, wanted):
        total = len(data)
        if wanted is None:
            yield from self._media_reply(200, [("Content-Type", kind), ("Accept-Ranges", "bytes")], data)
            viewer.stats["media_resource_bytes"] += total
            return
        start, end = wanted
        if start is None:
            start, end = max(0, total - end), total - 1
        if start >= total:
            yield from self._media_reply(416, [("Content-Range", f"bytes */{total}")])
            return
        end = total - 1 if end is None else min(end, total - 1)
        yield from self._media_reply(206, [("Content-Type", kind), ("Accept-Ranges", "bytes"),
                                           ("Content-Range", f"bytes {start}-{end}/{total}")], data[start:end + 1])
        viewer.stats["media_resource_bytes"] += end + 1 - start

    def _image_stream(self, viewer, entry, wanted, load):
        """An <img>'s resource (GAPS B229): one API request without Range, its whole answer kept for
        the copy's next load of it. The status and type are the server's (Gecko shows an image body
        whatever the status); a network error, a refusal by the page's CORP or CORS among them, is a
        502, so the copy's image fails as the page's does."""
        if entry.get("data") is None:
            if viewer.media_fetch is None:
                yield from self._media_reply(502, body=b"No API process")
                return
            reply = load(entry, None)
            viewer.stats["image_resource_fetches"] += 1
            ok = reply.get("ok")
            if not isinstance(ok, dict) or ok.get("pending"):
                viewer.stats["image_resource_errors"] += 1
                yield from self._media_reply(504 if isinstance(ok, dict) else 502, body=str(reply.get("err", "pending"))[:500].encode())
                return
            headers = {k.lower(): v for k, v in ok.get("headers") or []}
            data = base64.b64decode(ok.get("bodyBase64") or "")
            status = ok.get("status") if isinstance(ok.get("status"), int) and 200 <= ok.get("status") < 600 else 502
            if status != 200:
                yield from self._media_reply(status, [("Content-Type", headers.get("content-type", ""))], data)
                viewer.stats["media_resource_bytes"] += len(data)
                return
            viewer.resource_keep(entry, data, headers.get("content-type", ""))
            if entry.get("data") is None:
                yield from self._media_held(viewer, data, headers.get("content-type", ""), wanted)
                return
        yield from self._media_held(viewer, entry["data"], entry.get("type") or "", wanted)

    def _style_stream(self, viewer, entry, load):
        """(task 6ba8a) A stylesheet or @import for the proxy-resources option: fetched whole through
        the API process as the page's sheet, its URLs made URLs of the same context (proxy_css), each
        with the sheet as its referrer, so its imports, fonts and images come this way too. The
        answer is kept for the copy's next load. A failure is the server's status, or 502."""
        if entry.get("data") is None:
            if viewer.media_fetch is None:
                yield from self._media_reply(502, body=b"No API process")
                return
            reply = load(entry, None)
            viewer.stats["image_resource_fetches"] += 1
            ok = reply.get("ok")
            if not isinstance(ok, dict) or ok.get("pending"):
                viewer.stats["image_resource_errors"] += 1
                yield from self._media_reply(504 if isinstance(ok, dict) else 502, body=str(reply.get("err", "pending"))[:500].encode())
                return
            headers = {k.lower(): v for k, v in ok.get("headers") or []}
            status = ok.get("status") if isinstance(ok.get("status"), int) and 200 <= ok.get("status") < 600 else 502
            if status != 200:
                yield from self._media_reply(status)
                return
            data = base64.b64decode(ok.get("bodyBase64") or "")
            # (the bytes as they are, the URLs ASCII: UTF-8 when it decodes, else Latin-1, both kept)
            try:
                text, codec = data.decode("utf-8"), "utf-8"
            except UnicodeDecodeError:
                text, codec = data.decode("latin-1"), "latin-1"
            sheet = ok.get("url") if isinstance(ok.get("url"), str) and ok.get("url") else entry["url"]
            ctx_url = f"{viewer.resource_base}/media/x/{entry['context']}"
            data = proxy_css(text, sheet, lambda url, kind: proxy_url(ctx_url, url, kind, referrer=sheet)).encode(codec)
            viewer.stats["style_rewrites"] += 1
            kind = headers.get("content-type", "") or "text/css"
            viewer.resource_keep(entry, data, kind)
            yield from self._media_reply(200, [("Content-Type", kind)], data)
            return
        yield from self._media_reply(200, [("Content-Type", entry.get("type") or "text/css")], entry["data"])

    def _media_stream(self, viewer, handle, session, entry, wanted, load):
        if entry.get("data") is not None:
            yield from self._media_held(viewer, entry["data"], entry.get("type") or "", wanted)
            return
        if viewer.media_fetch is None:
            yield from self._media_reply(502, body=b"No API process")
            return
        if wanted and wanted[0] is None:
            first = f"bytes=-{min(wanted[1], MEDIA_CHUNK)}" if wanted[1] else None
            start, end = None, None
        else:
            start, end = wanted or (0, None)
            first = f"bytes={start}-{start + MEDIA_CHUNK - 1 if end is None else min(end, start + MEDIA_CHUNK - 1)}"
        if first is None:
            yield from self._media_reply(416, [("Content-Range", "bytes */*")])
            return
        reply = load(entry, first)
        viewer.stats["media_resource_chunks"] += 1
        ok = reply.get("ok")
        if not isinstance(ok, dict) or ok.get("pending"):
            yield from self._media_reply(504 if isinstance(ok, dict) else 502, body=str(reply.get("err", "pending"))[:500].encode())
            return
        headers = {k.lower(): v for k, v in ok.get("headers") or []}
        kind = headers.get("content-type", "")
        data = base64.b64decode(ok.get("bodyBase64") or "")
        status = ok.get("status")
        if status == 200:
            # the server ignored Range: its whole answer, kept when it fits
            viewer.resource_keep(entry, data, kind)
            yield from self._media_held(viewer, data, kind, wanted)
            return
        if status == 416:
            yield from self._media_reply(416, [("Content-Range", headers.get("content-range", "bytes */*"))])
            return
        got = re.match(r"bytes (\d+)-(\d+)/(\d+|\*)", headers.get("content-range", ""))
        if status != 206 or not got:
            yield from self._media_reply(status if isinstance(status, int) and 400 <= status < 600 else 502)
            return
        at, last, total = int(got[1]), int(got[2]), got[3]
        total = None if total == "*" else int(total)
        if start is None:
            start, end = at, last
        if at != start or last < at or len(data) != last + 1 - at:
            yield from self._media_reply(502, body=b"Mismatched range answer")
            return
        if end is None or (total is not None and end >= total):
            end = total - 1 if total is not None else None
        # one response for the whole range the browser asked for (all of it without a Range), its
        # bytes fetched a chunk at a time
        out = [("Content-Type", kind), ("Accept-Ranges", "bytes")]
        if wanted is not None:
            out.append(("Content-Range", f"bytes {start}-{'' if end is None else end}/{total if total is not None else '*'}"))
        if end is not None:
            out.append(("Content-Length", str(end + 1 - start)))
        yield from self._media_reply(206 if wanted is not None else 200, out, data)
        viewer.stats["media_resource_bytes"] += len(data)
        at = last + 1
        while end is None or at <= end:
            if not viewer.resource_live(handle, session, entry):
                viewer.stats["media_resource_cancels"] += 1
                return
            stop = at + MEDIA_CHUNK - 1 if end is None else min(end, at + MEDIA_CHUNK - 1)
            reply = load(entry, f"bytes={at}-{stop}")
            viewer.stats["media_resource_chunks"] += 1
            ok = reply.get("ok") or {}
            got = re.match(r"bytes (\d+)-(\d+)/", dict((k.lower(), v) for k, v in ok.get("headers") or []).get("content-range", ""))
            data = base64.b64decode(ok.get("bodyBase64") or "")
            if ok.get("status") != 206 or not got or int(got[1]) != at or len(data) != int(got[2]) + 1 - at or not data:
                return  # the connection closes short; the browser asks again from where it got to
            yield data
            viewer.stats["media_resource_bytes"] += len(data)
            at += len(data)

    # ---- /api/ws ----

    def websocket_refusal(self, headers, query):
        """The WebSocket handshake's access policy: None, or the (status, body) refusing it"""
        if not self.host_ok(headers):
            return 403, {"error": "Unexpected Host"}
        if headers.get("Origin") != self.origin:
            return 403, {"error": "Unexpected Origin"}
        if not hmac.compare_digest(parse_qs(query).get("token", [""])[0], self.token):
            return 403, {"error": "Invalid viewer token"}
        return None

    def socket_calls(self, send):
        """The calls of one WebSocket (DESIGN "WebSocket transport"): a function taking each text
        message, as bytes, that answers it with `send(text bytes)`. Polls wait in their own thread,
        one at a time; every other call is answered in the caller's thread, so an answer that
        cannot be written stops the socket's reader. Raises SocketClosed(code) for a message that
        ends the socket."""
        stats = self.viewer.stats
        polling = threading.Event()

        def answer(ident, op, body):
            try:
                if not isinstance(body, dict):
                    raise TypeError("request must be an object")
                out = {"id": ident, "ok": self.call(op, body)}
            except (NotFound, ValueError, KeyError, TypeError) as e:
                out = {"id": ident, "error": str(e)}
            try:
                send(json.dumps(out).encode())
            except OSError:
                pass  # the reader sees the socket end

        def poll(ident, body):
            try:
                answer(ident, "poll", body)
            finally:
                polling.clear()

        def message(payload):
            stats["ws_calls"] += 1
            try:
                call = json.loads(payload)
                ident, op, body = call["id"], call["op"], call.get("body", {})
                if type(ident) is not int or not isinstance(op, str):
                    raise TypeError
            except (ValueError, KeyError, TypeError):
                raise SocketClosed(1007)
            limit = MAX_GL if op == "webgl" else MAX_BODY
            if len(payload) > limit:
                raise SocketClosed(1009)
            if op == "poll":
                if polling.is_set():
                    send(json.dumps({"id": ident, "error": "A poll is already waiting"}).encode())
                    return
                polling.set()
                threading.Thread(target=poll, args=(ident, body), daemon=True).start()
            else:
                answer(ident, op, body)
        return message


class _LoopbackHTTPServer(http.server.ThreadingHTTPServer):
    def server_bind(self):
        # HTTPServer resolves a hostname here. The viewer binds a numeric loopback address
        # and uses it for its origin, so a reverse lookup can only delay startup.
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address


class Service(BaseService):
    """The viewer's loopback HTTP listener on the standard library (ThreadingHTTPServer): the
    frontend of ordinary runs, which need no third-party package."""
    def __init__(self, address, viewer):
        super().__init__(address, viewer)
        self.server = _LoopbackHTTPServer((self.host, self.port), self.handler())
        self.server.daemon_threads = True
        self.bound(self.server.server_port)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def handler(self):
        service = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass  # Do not log bearer tokens or viewer input.

            def flush_headers(self):
                if getattr(self, "counted", False):
                    service.viewer.stats["http_api_bytes_out"] += sum(map(len, getattr(self, "_headers_buffer", [])))
                super().flush_headers()

            def count_request(self, body=0):
                self.counted = True
                service.count_request(len(self.raw_requestline) + body + 2 + sum(len(k) + len(v) + 4 for k, v in self.headers.items()))

            def reply(self, code, data, content_type="application/json"):
                body = json.dumps(data).encode() if content_type == "application/json" else data
                self.send_response(code)
                for k, v in service.response_headers(urlsplit(self.path).path, content_type, len(body)):
                    self.send_header(k, v)
                self.end_headers()
                self.wfile.write(body)
                if getattr(self, "counted", False):
                    service.viewer.stats["http_api_bytes_out"] += len(body)

            def media(self, handle):
                parts = service.media(handle, self.headers.get("Range"))
                try:
                    code, headers = next(parts)
                    self.send_response(code)
                    for k, v in headers:
                        self.send_header(k, v)
                    self.end_headers()
                    for chunk in parts:
                        self.wfile.write(chunk)
                except (BrokenPipeError, ConnectionResetError):
                    parts.close()

            def websocket(self):
                """GET /api/ws (DESIGN "WebSocket transport"): check the handshake, then answer the
                browser's calls until the socket ends."""
                stats = service.viewer.stats
                key = self.headers.get("Sec-WebSocket-Key", "")
                refused = service.websocket_refusal(self.headers, urlsplit(self.path).query)
                if refused:
                    self.reply(*refused)
                    return
                if (self.headers.get("Upgrade", "").lower() != "websocket" or
                        "upgrade" not in self.headers.get("Connection", "").lower().replace(" ", "").split(",") or
                        self.headers.get("Sec-WebSocket-Version") != "13" or not key):
                    self.reply(400, {"error": "Expected a WebSocket handshake"})
                    return
                accept = base64.b64encode(hashlib.sha1((key + WS_GUID).encode()).digest()).decode()
                handshake = (f"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                             f"Sec-WebSocket-Accept: {accept}\r\n\r\n").encode()
                self.close_connection = True
                self.connection.settimeout(WS_TIMEOUT)
                # (answers are small frames written back to back by two threads: without this,
                # Nagle's algorithm holds the second one for the browser's delayed ACK, ~40 ms)
                self.connection.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                sending = threading.Lock()
                # set once an answer could not be written: nothing more is read or answered
                ended = threading.Event()
                stats["ws_connections"] += 1
                stats["ws_bytes_in"] += len(self.raw_requestline) + 2 + sum(len(k) + len(v) + 4 for k, v in self.headers.items())

                def send(opcode, payload):
                    n = len(payload)
                    head = bytes([0x80 | opcode]) + (bytes([n]) if n < 126 else struct.pack("!BH", 126, n) if n < 65536 else struct.pack("!BQ", 127, n))
                    with sending:
                        try:
                            self.connection.sendall(head + payload)
                        except OSError:
                            # (a timed-out write may have sent part of the frame: end the socket)
                            ended.set()
                            try:
                                self.connection.shutdown(socket.SHUT_RDWR)
                            except OSError:
                                pass
                            raise
                        stats["ws_bytes_out"] += len(head) + n

                message = service.socket_calls(lambda payload: send(1, payload))
                with service.sockets_lock:
                    service.sockets.add(self.connection)
                try:
                    with sending:
                        self.connection.sendall(handshake)
                        stats["ws_bytes_out"] += len(handshake)
                    while True:
                        opcode, payload = self.ws_read(send)
                        if ended.is_set():
                            break
                        message(payload)
                except SocketClosed as e:
                    if e.code is not None:
                        try:
                            send(8, struct.pack("!H", e.code))
                        except OSError:
                            pass
                except (OSError, ValueError):
                    pass  # a lost or timed-out connection, or a file closed under the reader
                finally:
                    with service.sockets_lock:
                        service.sockets.discard(self.connection)

            def ws_read(self, send):
                """The browser's next text message, as bytes; answers pings, and raises SocketClosed
                for a close frame, a binary message, an unmasked or oversized frame, or a lost
                connection. Fragmented messages are joined, up to MAX_GL."""
                stats = service.viewer.stats
                message = None
                while True:
                    head = self.rfile.read(2)
                    if len(head) < 2:
                        raise SocketClosed()
                    fin, opcode, masked, n = head[0] & 0x80, head[0] & 0x0F, head[1] & 0x80, head[1] & 0x7F
                    if head[0] & 0x70 or not masked:
                        raise SocketClosed(1002)
                    extra = 0
                    if n == 126:
                        extra, n = 2, struct.unpack("!H", self.ws_exact(2))[0]
                    elif n == 127:
                        extra, n = 8, struct.unpack("!Q", self.ws_exact(8))[0]
                    if opcode >= 8 and (not fin or n > 125):
                        raise SocketClosed(1002)
                    if n + len(message or b"") > MAX_GL:
                        raise SocketClosed(1009)
                    mask = self.ws_exact(4)
                    data = self.ws_exact(n)
                    stats["ws_bytes_in"] += 2 + extra + 4 + n
                    if n:
                        data = (int.from_bytes(data, "big") ^ int.from_bytes((mask * (n // 4 + 1))[:n], "big")).to_bytes(n, "big")
                    if opcode == 8:
                        raise SocketClosed(1000)
                    if opcode == 9:
                        send(10, data)
                        continue
                    if opcode == 10:
                        continue
                    if opcode == 2 or (opcode == 1) == (message is not None) or opcode not in (0, 1):
                        raise SocketClosed(1003 if opcode == 2 else 1002)
                    message = (message or b"") + data
                    if fin:
                        return 1, message

            def ws_exact(self, n):
                data = self.rfile.read(n)
                if len(data) < n:
                    raise SocketClosed()
                return data

            def do_GET(self):
                url = urlsplit(self.path)
                path = url.path
                if path.startswith("/media/"):
                    # a media element's own load: no token header, the handle is the capability
                    if not service.host_ok(self.headers):
                        self.reply(403, {"error": "Unexpected Host"})
                        return
                    try:
                        self.media(path[len("/media/"):])
                    except (BrokenPipeError, ConnectionResetError):
                        pass
                    return
                if path == "/api/ws" and not service.websocket_refused:
                    self.websocket()
                    return
                if path.startswith("/api/"):
                    self.count_request()
                try:
                    if path == "/api/ws":
                        self.reply(404, {"error": "Not found"})
                        return
                    self.reply(*service.get(path, url.query, self.headers))
                except (BrokenPipeError, ConnectionResetError):
                    pass

            def control(self, length):
                """POST /control/<op> (runtime control): the bearer token, Host and Origin checked;
                the renderer's token is not accepted. A tool failure is {"error": ...} with 200."""
                if service.control is None:
                    self.reply(404, {"error": "Not found"})
                    return
                if not service.host_ok(self.headers):
                    self.reply(403, {"error": "Unexpected Host"})
                    return
                if self.headers.get("Origin", service.origin) != service.origin:
                    self.reply(403, {"error": "Unexpected Origin"})
                    return
                header = self.headers.get("Authorization", "")
                if not (header.startswith("Bearer ") and hmac.compare_digest(header[7:].encode(), service.control_token.encode())) \
                        or urlsplit(self.path).query:
                    self.reply(401, {"error": "Invalid control token"})
                    return
                if not 0 < length <= MAX_BODY:
                    self.reply(413, {"error": "Invalid request size"})
                    return
                try:
                    req = json.loads(self.rfile.read(length))
                except ValueError:
                    self.reply(400, {"error": "Invalid JSON"})
                    return
                if not isinstance(req, dict):
                    self.reply(400, {"error": "request must be an object"})
                    return
                try:
                    result = service.control(urlsplit(self.path).path[len("/control/"):], req)
                except Exception as e:
                    to_json = getattr(e, "to_json", None)
                    if to_json is None:
                        raise
                    self.reply(200, {"error": to_json()})
                    return
                self.reply(200, {"result": result})

            def do_POST(self):
                try:
                    length = int(self.headers.get("Content-Length", "0"))
                except ValueError:
                    length = 0
                path = urlsplit(self.path).path
                if path.startswith("/control/"):
                    try:
                        self.control(length)
                    except (BrokenPipeError, ConnectionResetError):
                        pass
                    return
                self.count_request(max(length, 0))
                try:
                    self.reply(*service.post(path, self.headers, length, self.rfile.read))
                except (BrokenPipeError, ConnectionResetError):
                    pass

        return Handler

    def start(self, on_signal=None):
        """Listen; in the main thread SIGINT and SIGTERM stop the viewer's runtime, or call
        `on_signal` (runtime control: the whole service stops)."""
        self.thread.start()
        if threading.current_thread() is threading.main_thread():
            stop = on_signal or (lambda: self.viewer.stop())
            self.old_sigint = signal.signal(signal.SIGINT, lambda *_: stop())
            self.old_sigterm = signal.signal(signal.SIGTERM, lambda *_: stop())
        return self

    def close(self):
        self.viewer.stop()
        self.drop_sockets()
        self.server.shutdown()
        self.server.server_close()
        self.thread.join()
        if self.old_sigint is not None:
            signal.signal(signal.SIGINT, self.old_sigint)
            signal.signal(signal.SIGTERM, self.old_sigterm)
