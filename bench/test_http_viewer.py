"""Protocol and runtime integration checks: python3 bench/test_http_viewer.py.

Optional real-browser check, from a Firefox tree under xvfb-run:
VIEWER_BROWSER=1 FIREFOX_BIN=... ./mach python .../bench/test_http_viewer.py
VIEWER_TRANSPORT=poll (or ws) loads the browser viewer with that ?transport= instead of the default.
VIEWER_FRONTEND=asgi runs every check on the ASGI frontend (bench/viewer_asgi.py, the one that hosts
/mcp; it needs tools/requirements-mcp.txt) instead of the standard library's; the driver's runs too.
"""
import base64
import collections
import contextlib
import functools
import http.server
from http import HTTPStatus
import json
import os
from pathlib import Path
import re
import resource
import hashlib
import selectors
import shutil
import socket
import sqlite3
import statistics
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from urllib.error import HTTPError
from urllib.parse import parse_qs, unquote, urlencode, urlsplit
from urllib.request import Request, urlopen
from unittest.mock import patch

import http_viewer
import page_transition
import ws_echo
from http_viewer import Service, Viewer
if os.environ.get("VIEWER_FRONTEND") == "asgi":
    from viewer_asgi import Service

HERE = Path(__file__).resolve().parent
TRANSPORT = os.environ.get("VIEWER_TRANSPORT")

# The buttons of nav-win-name.html that Runtime.test_windows_name_* click from a new tab's first document on;
# the last one of each step leads to the next document, which reports. "open" opens the window that the rest
# is about. Then what that document reports in Firefox 162: its origin, window.name, history.length and
# whether it has an opener.
NAME_STEPS = {
    "tab": [
        ("name-one go-same", "same", "one", 2, False),
        ("reload", "same", "one", 2, False),
        ("replace-same", "same", "one", 2, False),
        ("link", "same", "one", 2, False),
        ("go-other", "other", "", 3, False),
        ("back", "same", "", 3, False),
        ("back", "same", "", 3, False),
        ("forward", "same", "", 3, False),
        ("name-two forward", "other", "", 3, False),
        ("back", "same", "", 3, False),
        ("back", "same", "", 3, False),
        ("name-three go-port", "port", "", 2, False),
        ("name-one go-same", "same", "", 3, False),
        ("back", "port", "one", 3, False),
        ("back", "same", "three", 3, False),
        ("pagehide-same", "same", "pagehide", 2, False),
        ("unload-same", "same", "unload", 2, False),
        ("pagehide-port", "port", "", 3, False),
        ("back", "same", "pagehide", 3, False),
        ("unload-other", "other", "", 3, False),
        ("back", "same", "", 3, False),
        ("name-two replace-other", "other", "", 3, False),
        ("back", "same", "", 3, False),
        ("forward", "other", "", 3, False),
    ],
    "opener": [
        ("name-one go-port", "port", "", 2, False),
        ("replace-same", "same", "", 2, False),
        ("back", "same", "one", 2, False),
        ("name-two go-port", "port", "", 2, False),
        ("replace-same", "same", "", 2, False),
        ("go-other", "other", "", 3, False),
        ("back", "same", "", 3, False),
        ("back", "same", "", 3, False),
        ("aside name-one go-other", "other", "", 2, False),
        ("back", "same", "", 2, False),
        ("name-two go-port", "port", "", 2, False),
        ("back", "same", "two", 2, False),
        ("aside-noopener name-one go-other", "other", "", 2, False),
        ("back", "same", "", 2, False),
        ("open", "same", "w", 1, True),
        ("go-same", "same", "w", 1, True),
        ("go-other", "other", "w", 2, True),
        ("name-one go-port", "port", "one", 3, True),
        ("back", "other", "one", 3, True),
        ("name-two back", "same", "w", 3, True),
        ("forward", "other", "two", 3, True),
        ("forward", "port", "one", 3, True),
        ("disown go-same", "same", "", 4, False),
        ("back", "port", "one", 4, False),
        ("back", "other", "two", 4, False),
        ("back", "same", "w", 4, False),
        ("name-three go-other", "other", "", 2, False),
        ("back", "same", "", 2, False),
    ],
}


def page_url(url):
    """The viewer's URL with VIEWER_TRANSPORT's ?transport=, when set"""
    return url + "&transport=" + TRANSPORT if TRANSPORT else url


def bridge_tab_apply():
    """The script that applies the runtime's ops to the bridge tab's copy: mini_realsites.py's
    MIRROR_APPLY, read without importing the driver (which launches a session)."""
    import ast
    tree = ast.parse((HERE / "mini_realsites.py").read_text())
    value = next(n.value for n in tree.body if isinstance(n, ast.Assign)
                 and any(isinstance(t, ast.Name) and t.id == "MIRROR_APPLY" for t in n.targets))
    return (HERE / "http-viewer" / "adopted.js").read_text() + ast.literal_eval(value.right)


class Socket:
    """A WebSocket client of the viewer service, for the protocol checks: `status` is the
    handshake's HTTP status; frames are masked unless told otherwise."""
    def __init__(self, service, token=None, origin=None, rcvbuf=None):
        host, port = urlsplit(service.origin).netloc.split(":")
        self.sock = socket.socket()
        if rcvbuf:
            self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, rcvbuf)
        self.sock.settimeout(10)
        self.sock.connect((host, int(port)))
        key = base64.b64encode(os.urandom(16)).decode()
        origin = service.origin if origin is None else origin
        self.sock.sendall((f"GET /api/ws?token={service.token if token is None else token} HTTP/1.1\r\n"
                           f"Host: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                           f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n" +
                           (f"Origin: {origin}\r\n" if origin else "") + "\r\n").encode())
        self.buf = b""
        while b"\r\n\r\n" not in self.buf:
            data = self.sock.recv(4096)
            if not data:
                break
            self.buf += data
        head, _, self.buf = self.buf.partition(b"\r\n\r\n")
        lines = head.decode().split("\r\n")
        self.status = int(lines[0].split()[1])
        self.headers = dict(line.split(": ", 1) for line in lines[1:])
        self.accept = base64.b64encode(hashlib.sha1((key + http_viewer.WS_GUID).encode()).digest()).decode()
        self.next = 0

    def frame(self, payload, opcode=1, mask=True):
        n = len(payload)
        head = bytes([0x80 | opcode]) + bytes([(0x80 if mask else 0) | (n if n < 126 else 126 if n < 65536 else 127)])
        head += b"" if n < 126 else struct.pack("!H", n) if n < 65536 else struct.pack("!Q", n)
        if not mask:
            return head + payload
        key = os.urandom(4)
        return head + key + bytes(b ^ key[i % 4] for i, b in enumerate(payload))

    def send(self, payload, opcode=1, mask=True):
        self.sock.sendall(self.frame(payload, opcode, mask))

    def exact(self, n):
        while len(self.buf) < n:
            data = self.sock.recv(65536)
            if not data:
                raise EOFError
            self.buf += data
        data, self.buf = self.buf[:n], self.buf[n:]
        return data

    def recv(self):
        """The next frame: (opcode, payload)"""
        head = self.exact(2)
        n = head[1] & 0x7F
        if n == 126:
            n = struct.unpack("!H", self.exact(2))[0]
        elif n == 127:
            n = struct.unpack("!Q", self.exact(8))[0]
        return head[0] & 0x0F, self.exact(n)

    def request(self, op, body):
        self.next += 1
        self.send(json.dumps({"id": self.next, "op": op, "body": body}).encode())
        return self.next

    def answer(self, ident):
        opcode, payload = self.recv()
        assert opcode == 1, (opcode, payload)
        answer = json.loads(payload)
        assert answer["id"] == ident, answer
        return answer

    def call(self, op, body):
        return self.answer(self.request(op, body))

    def close(self):
        self.sock.close()


class WebSocketTransport(unittest.TestCase):
    def setUp(self):
        self.viewer = Viewer("demo", "https://example.test/", [800, 600])
        self.service = Service("127.0.0.1:0", self.viewer).start()
        self.sockets = []

    def tearDown(self):
        for ws in self.sockets:
            ws.close()
        self.service.close()

    def open(self, **kw):
        ws = Socket(self.service, **kw)
        self.sockets.append(ws)
        return ws

    def attached(self, ws):
        """Attach over `ws`, publish an empty snapshot and acknowledge it: the session"""
        session = ws.call("attach", {"runtime": "demo", "viewport": [800, 600]})["ok"]["session"]
        self.viewer.wait({"now": 0, "busy": True})
        self.viewer.publish([["c", 0, []]], session)
        seq = ws.call("poll", {"session": session, "after": 0})["ok"]["batches"][0]["seq"]
        self.assertTrue(ws.call("input", {"session": session, "ack": seq, "events": []})["ok"]["ready"])
        return session, seq

    def test_handshake_access_policy(self):
        for kw, code in (({"token": "wrong"}, 403), ({"origin": ""}, 403), ({"origin": "http://elsewhere.test"}, 403)):
            self.assertEqual(self.open(**kw).status, code, kw)
        ws = self.open()
        self.assertEqual(ws.status, 101)
        self.assertEqual(ws.headers["Sec-WebSocket-Accept"], ws.accept)
        self.assertEqual(self.viewer.stats["ws_connections"], 1)
        # a plain request to the endpoint, and an unknown runtime or op
        with self.assertRaises(HTTPError) as error:
            urlopen(Request(self.service.origin + "/api/ws?token=" + self.service.token, headers={"Origin": self.service.origin}))
        self.assertEqual(error.exception.code, 400)
        error.exception.close()
        self.assertEqual(ws.call("attach", {"runtime": "other", "viewport": [800, 600]})["error"], "Unknown runtime")
        self.assertEqual(ws.call("nonsense", {})["error"], "Not found")

    def test_calls_match_http_semantics(self):
        ws = self.open()
        session, seq = self.attached(ws)
        self.assertEqual(ws.call("input", {"session": session, "ack": seq, "events": [{"type": "click"}]})["ok"],
                         {"ready": True, "inputPending": False})
        self.assertEqual(len(self.viewer.wait({"now": 0, "busy": True})["ok"]["events"]), 1)
        # stale sessions, navigation and the snapshot gate give the HTTP errors
        self.assertIn("attach again", ws.call("input", {"session": "stale", "ack": 0, "events": []})["error"])
        self.viewer.navigation_committed("https://example.test/next", 7)
        self.assertRegex(ws.call("poll", {"session": session, "after": seq})["error"], "^Document replaced by a navigation")
        replacement = ws.call("attach", {"runtime": "demo", "viewport": [800, 600]})["ok"]["session"]
        self.assertIn("snapshot", ws.call("input", {"session": replacement, "ack": 0, "events": [{"type": "click"}]})["error"])
        # the same Viewer through HTTP, on the same session
        req = Request(self.service.origin + "/api/input", data=json.dumps({"session": replacement, "ack": 0}).encode(),
                      headers={"X-Viewer-Token": self.service.token, "Content-Type": "application/json"})
        with urlopen(req) as response:
            self.assertEqual(json.load(response), {"ready": False, "inputPending": False})
        stats = self.viewer.stats
        self.assertEqual(stats["http_api_calls"], 1)
        self.assertGreater(stats["http_api_bytes_in"], 0)
        self.assertGreater(stats["http_api_bytes_out"], 0)
        self.assertEqual(stats["ws_calls"], 8)
        self.assertGreater(stats["ws_bytes_out"], stats["ws_calls"] * 10)

    def test_document_url_follows_push_state(self):
        # B203: /api/runtimes and an attachment report the URL pushState moved the document to
        def runtimes():
            req = Request(self.service.origin + "/api/runtimes", headers={"X-Viewer-Token": self.service.token})
            with urlopen(req) as response:
                return json.load(response)[0]["url"]
        ws = self.open()
        session, seq = self.attached(ws)
        self.viewer.publish([["u", "https://example.test/results?q=1"]])
        self.assertEqual(runtimes(), "https://example.test/results?q=1")
        ws.call("detach", {"session": session})
        self.viewer.publish([["u", "https://example.test/watch?v=2"]])
        self.assertEqual(runtimes(), "https://example.test/watch?v=2")
        self.assertEqual(ws.call("attach", {"runtime": "demo", "viewport": [800, 600]})["ok"]["url"], "https://example.test/watch?v=2")
        self.viewer.navigation_committed("https://example.test/next", 7)
        self.assertEqual(runtimes(), "https://example.test/next")

    def test_one_poll_waits_while_other_calls_answer(self):
        ws = self.open()
        session, seq = self.attached(ws)
        waiting = ws.request("poll", {"session": session, "after": seq})
        second = ws.request("poll", {"session": session, "after": seq})
        self.assertEqual(ws.answer(second)["error"], "A poll is already waiting")
        started = time.monotonic()
        self.assertTrue(ws.call("input", {"session": session, "ack": seq, "events": []})["ok"]["ready"])
        self.assertLess(time.monotonic() - started, 0.5, "input waited for the poll")
        self.viewer.publish([["d", 1, "x"]])
        batches = ws.answer(waiting)["ok"]["batches"]
        self.assertEqual([b["seq"] for b in batches], [seq + 1])

    def test_frames(self):
        ws = self.open()
        ws.send(b"hello", opcode=9)
        self.assertEqual(ws.recv(), (10, b"hello"))
        # a message in two fragments
        call = json.dumps({"id": 5, "op": "nonsense", "body": {}}).encode()
        ws.sock.sendall(ws.frame(call[:7], opcode=1)[:1].replace(b"\x81", b"\x01") + ws.frame(call[:7])[1:])
        ws.send(call[7:], opcode=0)
        self.assertEqual(ws.answer(5)["error"], "Not found")
        for opcode, payload, mask, code in ((2, b"binary", True, 1003), (1, b"{}", False, 1002), (1, b"not json", True, 1007),
                                            (1, json.dumps({"id": 1, "op": "input", "body": {"pad": "x" * (2 << 20)}}).encode(), True, 1009)):
            ws = self.open()
            ws.send(payload, opcode, mask)
            # (the close status; a frontend's WebSocket library may add a reason after it)
            closed = ws.recv()
            self.assertEqual((closed[0], closed[1][:2]), (8, struct.pack("!H", code)), opcode)
            with self.assertRaises(EOFError):
                ws.recv()
        ws = self.open()
        ws.send(b"", opcode=8)
        # (a close without a status is answered with 1000, or echoed without one: RFC 6455 allows both)
        self.assertIn(ws.recv(), ((8, struct.pack("!H", 1000)), (8, b"")))

    def test_slow_reader_is_not_buffered(self):
        """A browser that stops reading stops the service reading its calls, and is closed"""
        old = http_viewer.WS_TIMEOUT
        http_viewer.WS_TIMEOUT = 1
        try:
            ws = self.open(rcvbuf=4096)
            session, seq = self.attached(ws)
            self.viewer.publish([["d", 1, "x" * (4 << 20)]])
            ws.request("poll", {"session": session, "after": seq})
            ws.sock.setblocking(False)
            sent = 0
            try:
                for _ in range(20000):
                    ws.sock.send(ws.frame(json.dumps({"id": 1, "op": "input", "body": {"session": session, "ack": seq}}).encode()))
                    sent += 1
            except (BlockingIOError, ConnectionResetError, BrokenPipeError):
                pass  # (the service may already have timed the socket out)
            time.sleep(0.3)
            answered = self.viewer.stats["ws_calls"]
            self.assertLess(answered, sent, "the service kept reading calls it could not answer")
            end = time.monotonic() + 5
            while self.service.sockets and time.monotonic() < end:
                time.sleep(0.05)
            self.assertFalse(self.service.sockets, "a stalled socket stayed open")
            self.assertLessEqual(self.viewer.stats["ws_calls"], answered + 1)
            self.assertEqual(self.viewer.session, session)  # the lease still holds the session
        finally:
            http_viewer.WS_TIMEOUT = old

    def test_connection_loss_keeps_the_session(self):
        ws = self.open()
        session, seq = self.attached(ws)
        waiting = ws.request("poll", {"session": session, "after": seq})
        self.service.drop_sockets()
        with self.assertRaises((EOFError, OSError)):
            ws.answer(waiting)
        again = self.open()
        self.assertTrue(again.call("input", {"session": session, "ack": seq, "events": [{"type": "click"}]})["ok"]["ready"])
        self.assertEqual(self.viewer.stats["attachments"], 1)
        self.assertEqual(self.viewer.stats["ws_connections"], 2)



class Protocol(unittest.TestCase):
    def test_snapshot_gate_replacement_and_resize(self):
        v = Viewer("demo", "http://example.test/", [800, 600])
        a = v.attach([800, 600])["session"]
        self.assertEqual(v.wait({"now": 0, "busy": True})["ok"]["snapshot"], a)
        with self.assertRaises(ValueError):
            v.input(a, 0, [{"type": "click"}])
        v.publish([["c", 0, []]], a)
        seq = v.poll(a, 0)["batches"][0]["seq"]
        self.assertTrue(v.input(a, seq, [])['ready'])
        v.input(a, seq, [{"type": "click"}])
        self.assertEqual(len(v.wait({"now": 0, "busy": True})["ok"]["events"]), 1)
        self.assertFalse(v.input(a, seq, [], [900, 700])["ready"])
        self.assertEqual(v.wait({"now": 0, "busy": True})["ok"]["viewport"], [900, 700])
        b = v.attach([900, 700])["session"]
        with self.assertRaises(ValueError):
            v.input(a, seq, [{"type": "click"}])
        v.publish([["c", 0, []]], a)  # obsolete snapshot in flight
        self.assertEqual(len(v.journal), 0)
        v.detach(b)
        v.publish([["d", 1, "detached update"]])
        self.assertEqual(len(v.journal), 0)
        self.assertTrue(v.wait({"now": 0, "busy": True})["ok"]["hidden"])
        self.assertFalse(v.snapshot_needed)

    def test_clipboard(self):
        """What a person pastes, and the answer to a page's read, reach the runtime checked, with the number
        of the bytes sent before them (B598)."""
        v = Viewer("demo", "https://example.test/", [800, 600])
        session = v.attach([800, 600])["session"]
        v.wait({"now": 0, "busy": True})
        v.publish([["c", 0, []]], session)
        taken = lambda: v.wait({"now": 0, "busy": True})["ok"]["events"]
        paste = lambda *entries, **more: {"type": "paste", "target": 7, "clipboard": list(entries), **more}
        text, sized = {"type": "text/plain", "text": "words"}, {"type": "text/html", "size": 3}
        image = {"type": "image/png", "size": 2, "name": "image.png", "lastModified": 5}
        v.input(session, 1, [paste(text, data=99), paste(), {"type": "copy", "target": 7}])
        self.assertEqual(taken(), [paste(text), paste(), {"type": "copy", "target": 7}])
        v.file_data(session, 4, 7, base64.b64encode(b"<b>PN").decode())
        for bad in ([sized], [sized, dict(image, size=3)], [dict(image, size=-1)], [dict(image, name=1)], [dict(image, lastModified=None)],
                    [dict(text, size=5)], [{"type": "a"}], [{"text": "a"}], [dict(text, text=1)], "text", [text] * 4097):
            with self.assertRaises(ValueError):
                v.input(session, 1, [dict(paste(choice=4), clipboard=bad)])
        for event in (paste(sized, image, choice=5), paste(sized, image, choice=4, target=8), dict(paste(sized, image, choice=4), type="copy")):
            with self.assertRaises(ValueError):
                v.input(session, 1, [event])
        v.input(session, 1, [paste(sized, image, choice=4)])
        self.assertEqual(taken()[1:], [paste(sized, image, data=1)])
        # while a navigation loads, input is dropped, but for the answer, which the page may still wait for
        v.navigating = "https://example.test/next"
        reply = {"type": "viewer-clipboard", "target": 9, "clipboard": [text]}
        v.input(session, 1, [paste(text), reply])
        self.assertEqual(list(v.events), [reply])

    def test_chosen_files(self):
        """The bytes of the files a person chose go to the runtime piece by piece, before the event that
        names them, and are dropped when that does not come (B576)."""
        v = Viewer("demo", "https://example.test/", [800, 600])
        session = v.attach([800, 600])["session"]
        v.wait({"now": 0, "busy": True})
        v.publish([["c", 0, []]], session)
        one = base64.b64encode(b"one").decode()
        meta = lambda name, size: {"name": name, "type": "", "lastModified": 1, "path": "", "size": size}
        event = lambda choice, *files, target=7: {"type": "viewer-files", "target": target, "choice": choice, "files": list(files), "task": 5}
        taken = lambda: v.wait({"now": 0, "busy": True})["ok"]["events"]
        piece = lambda data, at, target=7: {"type": "viewer-file-data", "target": target, "data": data, "at": at, "task": f"files {data} {at}"}
        for _ in range(3):
            v.file_data(session, 1, 7, one)
        files = [meta("a", 4), meta("b", 5), meta("empty", 0)]
        v.input(session, 1, [{"type": "click"}, event(1, *files)])
        # (two pieces a turn)
        self.assertEqual(taken(), [piece(1, 0), piece(1, 3)])
        self.assertEqual(taken(), [piece(1, 6), {"type": "click"}, {"type": "viewer-files", "target": 7, "files": files, "task": 5, "data": 1}])
        # each piece is given once, to its own runtime
        self.assertEqual([v.file_piece(fid, {"data": 1, "at": at}) for fid, at in ((2, 0), (None, 0), (None, 0), (None, 3), (None, 6), (None, 9))],
                         [{"ok": got} for got in (None, one, None, one, one, None)])
        # a picker closed without a choice, and files without bytes
        v.input(session, 1, [{"type": "viewer-files", "target": 7, "files": None}, event(9, meta("empty", 0))])
        self.assertEqual([(e["files"], e.get("data")) for e in taken()], [(None, None), ([meta("empty", 0)], None)])
        # a drop, with a folder; no folder in a choice, none with bytes or without a path
        folder = dict(meta("d", 0), path="d", folder=True)
        v.input(session, 1, [dict(event(9, folder, meta("empty", 0)), dropped=True)])
        self.assertEqual([(e["files"], e["dropped"]) for e in taken()], [([folder, meta("empty", 0)], True)])
        for files, more in (([folder], {}), ([dict(folder, size=1)], {"dropped": True}), ([dict(folder, path="")], {"dropped": True}), ([dict(folder, folder=1)], {"dropped": True})):
            with self.assertRaises(ValueError):
                v.input(session, 1, [dict(event(9, *files), **more)])
        # sizes that do not add up, and what is no file
        v.file_data(session, 2, 7, one)
        for bad in ([meta("a", 2)], [meta("a", 4)], [], [{"name": "a"}], [meta("a", -1)], "files"):
            with self.assertRaises(ValueError):
                v.input(session, 1, [dict(event(2), files=bad)])
        with self.assertRaises(ValueError):
            v.input(session, 1, [event(2, meta("a", 3), target=8)])
        for args in (("other", 3, 7, one), (session, 2, 8, one), (session, 3, 7, "?"), (session, "3", 7, one)):
            with self.assertRaises(ValueError):
                v.file_data(*args)
        # one that is too large is dropped
        self.assertEqual(taken(), [piece(2, 0)])
        dropped = lambda data, target=7: {"type": "viewer-files", "target": target, "data": data, "drop": True, "task": f"files {data} dropped"}
        with patch.object(http_viewer, "MAX_CHOICE_BYTES", 5):
            with self.assertRaisesRegex(ValueError, "too large"):
                v.file_data(session, 2, 7, one)
        self.assertEqual((taken(), v.choices), ([dropped(2)], {}))
        for choice in range(http_viewer.MAX_CHOICES):
            v.file_data(session, choice, 7, one)
        with self.assertRaisesRegex(ValueError, "too many"):
            v.file_data(session, 99, 7, one)
        # what the session did not complete ends with it
        session = v.attach([800, 600])["session"]
        self.assertEqual(v.choices, {})
        events = taken() + taken()
        self.assertEqual(events, [piece(n, 0) for n in range(3, 7)] + [dropped(n) for n in range(3, 7)])
        v.publish([["c", 0, []]], session)
        self.assertEqual(v.file_pieces, {})
        # a frame runtime's go to it
        v.add_frame(2)
        target = 2 * http_viewer.REMOTE_BASE + 5
        v.file_data(session, 1, target, one)
        v.input(session, v.seq, [event(1, meta("a", 3), target=target)])
        self.assertEqual(taken(), [])
        self.assertEqual([e["type"] for e in v.wait_frame(2, {"now": 0, "busy": True})["ok"]["events"]], ["viewer-file-data", "viewer-files"])
        self.assertEqual(list(v.file_pieces), [(2, 7, 0)])
        v.remove_frame(2)
        self.assertEqual(v.file_pieces, {})
        # a choice made as a navigation starts waits for its outcome
        v.navigation_started("https://example.test/next")
        v.file_data(session, 1, 7, one)
        v.input(session, v.seq, [{"type": "click"}, event(1, meta("a", 3))])
        self.assertEqual([e["type"] for e in v.events], ["viewer-file-data", "viewer-files"])

    def test_press_in_another_runtime(self):
        """(task 0b2cd) the focus events of a press that is in another runtime wait until that one has
        handled it, and say whether its page cancelled it"""
        v = Viewer("demo", "https://example.test/", [800, 600])
        session = v.attach([800, 600])["session"]
        v.wait({"now": 0, "busy": True})
        v.publish([["c", 0, []]], session)
        inner = 2 * http_viewer.REMOTE_BASE + 5
        tasks = iter(range(1, 100))
        def give(*events):
            v.input(session, v.seq, [{"type": kind, "target": target, "task": next(tasks), "fields": {"key": key}} for kind, target, key in
                                     (e if len(e) == 3 else (*e, None) for e in events)])
        taken = lambda reply: [(e["type"], e["task"], *(f"{k}={e[k]}" for k in ("answers", "refusedPress") if k in e)) for e in reply["ok"]["events"]]
        page = lambda: taken(v.wait({"now": 0, "busy": True}))
        frame = lambda: taken(v.wait_frame(2, {"now": 0, "busy": True}))
        # with no frame runtime nothing waits
        give(("mousedown", 7), ("blur", 8))
        self.assertEqual(page(), [("mousedown", 1), ("blur", 2)])
        v.add_frame(2)
        give(("pointerdown", inner), ("mousedown", inner), ("change", 7), ("blur", 7), ("focus", inner), ("mouseup", inner), ("pointermove", 7))
        self.assertEqual(page(), [])
        self.assertEqual(frame(), [("pointerdown", 3), ("mousedown", 4, "answers=True"), ("focus", 7), ("mouseup", 8)])
        started = time.monotonic()
        v.wait({"now": 0, "until": None})
        self.assertGreater(time.monotonic() - started, 0.05, "a wait with only held events does not return at once")
        # (another runtime cannot answer for it, nor another task)
        v.press_handled(1, 4, True)
        v.press_handled(2, 3, True)
        self.assertEqual(page(), [])
        v.press_handled(2, 4, True)
        self.assertEqual(page(), [("change", 5, "refusedPress=4"), ("blur", 6, "refusedPress=4"), ("pointermove", 9)])
        # a press in the page, whose answer comes before the event; one the page does not cancel
        give(("mousedown", 7))
        self.assertEqual(page(), [("mousedown", 10, "answers=True")])
        v.press_handled(1, 10, False)
        give(("blur", inner), ("focusout", inner))
        self.assertEqual(frame(), [("blur", 11, "refusedPress=0"), ("focusout", 12, "refusedPress=0")])
        # Tab, but no other key; a focus move after other input is not the press's
        give(("keydown", 7, "a"), ("blur", inner), ("keydown", 7, "Tab"), ("keyup", 7), ("blur", inner))
        self.assertEqual((frame(), page()), ([("blur", 14), ("blur", 17)], [("keydown", 13), ("keydown", 15, "answers=True"), ("keyup", 16)]))
        # a runtime that does not answer holds them for a while only, and one that ends no longer
        give(("mousedown", inner), ("blur", 7))
        self.assertEqual(page(), [])
        time.sleep(http_viewer.PRESS_ANSWER + 0.1)
        self.assertEqual(page(), [("blur", 19, "refusedPress=0")])
        give(("mousedown", inner), ("blur", 7))
        self.assertEqual(page(), [])
        v.remove_frame(2)
        self.assertEqual(page(), [("blur", 21, "refusedPress=0")])

    def test_input_backpressure_preserves_order_and_resumes(self):
        v = Viewer("demo", "https://example.test/", [800, 600])
        session = v.attach([800, 600])["session"]
        v.wait({"now": 0, "busy": True})
        v.publish([["c", 0, []]], session)
        events = [{"type": "click", "task": i} for i in range(1024)]
        self.assertTrue(v.input(session, 1, events[:256])["ready"])
        self.assertTrue(v.input(session, 1, events[256:511])["ready"])
        result = v.input(session, 1, events[511:767])
        self.assertFalse(result["ready"])
        self.assertTrue(result["inputPending"])
        # Worst case: crossing the threshold, then another full batch captured
        # before the pause response arrived. Both fit without dropping input.
        self.assertFalse(v.input(session, 1, events[767:1023])["ready"])
        self.assertFalse(v.input(session, 1, [])["ready"])
        self.assertEqual(len(v.events), 1023)
        v.input(session, 1, events[1023:])  # direct clients still obey the hard cap
        with self.assertRaisesRegex(ValueError, "input queue full"):
            v.input(session, 1, [{"type": "click"}])
        self.assertEqual(v.wait({"now": 0, "busy": True})["ok"]["events"], events)
        self.assertEqual(v.input(session, 1, []), {"ready": True, "inputPending": False})
        self.assertEqual(v.session, session)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_question(self):
        """The question whether to send a form again (3c586): the bar with its buttons, what each answers,
        a new question in place of an old one, and none after a navigation starts."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        v = Viewer("demo", "https://example.test/", [800, 600])
        service = Service("127.0.0.1:0", v).start()
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], headless=True)
        answers = []
        def ask(url):
            v.navigation_notice(f"Not navigated to {url}: why", url)
            v.ask_to_send_form(None, url, lambda: answers.append(url) or {"type": "viewer-resend"})
        def shown(url, notice=False):
            end = time.monotonic() + 10
            while True:
                now = browser.execute_script("""const bar = document.getElementById("question");
                    return [bar.getBoundingClientRect().height > 0, document.getElementById("question-text").textContent,
                        document.getElementById("status").textContent, document.activeElement.localName];""")
                if now[0] == (url is not None) and (url is None or url in now[1]) and ("why" in now[2]) == notice:
                    self.assertEqual(now[3], "body")
                    return
                self.assertLess(time.monotonic(), end, now)
                time.sleep(0.03)
        try:
            browser.start_session()
            ask("https://example.test/<b>first")     # (nobody is attached yet: the question waits)
            browser.navigate(page_url(service.url))
            shown("https://example.test/<b>first")
            v.wait({"now": 0, "busy": True})
            v.publish([["c", 0, [{"i": 1, "n": "html", "a": [], "c": []}]]], v.session)
            shown("<b>first", True)
            size = 'return document.getElementById("page").getBoundingClientRect().height'
            high = browser.execute_script(size)
            ask("https://example.test/second")
            shown("/second", True)
            browser.find_element("id", "cancel-question").click()
            shown(None)
            self.assertEqual((answers, v.question), ([], None))
            self.assertEqual(browser.execute_script(size), high)     # (the page keeps its size)
            ask("https://example.test/third")
            shown("/third", True)
            browser.find_element("id", "send-again").click()
            shown(None)
            self.assertEqual(answers, ["https://example.test/third"])
            self.assertEqual([e for e in v.wait({"now": 0, "busy": True})["ok"]["events"] if e["type"] == "viewer-resend"], [{"type": "viewer-resend"}])
            ask("https://example.test/fourth")
            shown("/fourth", True)
            v.navigation_started("https://example.test/next")
            end = time.monotonic() + 10
            while browser.execute_script('return !document.getElementById("question").hidden'):
                self.assertLess(time.monotonic(), end)
                time.sleep(0.03)
        finally:
            firefox_exit.close(browser)
            service.close()

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_input_backpressure(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        v = Viewer("demo", "https://example.test/", [800, 600])
        service = Service("127.0.0.1:0", v).start()
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        def until(check):
            end = time.monotonic() + 10
            while time.monotonic() < end:
                if check(): return
                time.sleep(0.03)
            self.fail("browser did not reach expected input state")
        def status():
            return browser.execute_script('return document.getElementById("status").textContent')
        def value():
            return browser.execute_script('return document.getElementById("field").value')
        try:
            browser.start_session()
            browser.set_context("content")
            browser.navigate(page_url(service.url))
            until(lambda: v.session is not None)
            session = v.session
            v.wait({"now": 0, "busy": True})
            field = {"i": 4, "n": "input", "a": [["id", "field"]], "c": []}
            html = {"i": 1, "n": "html", "a": [], "c": [
                {"i": 2, "n": "head", "a": [], "c": []},
                {"i": 3, "n": "body", "a": [], "c": [field]}]}
            v.publish([["c", 0, [html]]], session)
            until(lambda: status().startswith("Connected"))
            # No runtime waits drain input during these native edits.
            while len(v.events) < 511:
                v.input(session, 1, [{"type": "test-padding"}] * min(256, 511 - len(v.events)))
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "field").send_keys("a")
            browser.switch_to_frame()
            until(lambda: status() == "Processing input…")
            self.assertEqual(browser.execute_script('return document.getElementById("page").style.pointerEvents'), "none")
            browser.switch_to_frame(browser.find_element("id", "page"))
            field = browser.find_element("id", "field")
            before = value()
            field.send_keys("blocked")
            self.assertEqual(value(), before, "native typing escaped the input pause")
            browser.switch_to_frame()
            accepted = list(v.events)
            self.assertLessEqual(len(accepted), 1024)
            self.assertEqual(v.wait({"now": 0, "busy": True})["ok"]["events"], accepted)
            until(lambda: status().startswith("Connected"))
            self.assertEqual(v.session, session)
            self.assertEqual(v.stats["attachments"], 1)
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "field").send_keys("z")
            until(lambda: any(e.get("value", [None])[0] == before + "z" for e in v.events))
        finally:
            firefox_exit.close(browser)
            service.close()

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_waits_for_first_runtime(self):
        """A viewer tab opened while the service has no runtime yet (the launcher prints its URL before
        the first page is registered) waits and attaches once one comes, without a reload (B431)."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        service = Service("127.0.0.1:0", Viewer.idle()).start()
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        def status():
            return browser.execute_script('return document.getElementById("status").textContent')
        def until(check, what):
            end = time.monotonic() + 10
            while time.monotonic() < end:
                if check(): return
                time.sleep(0.05)
            self.fail(f"{what}; status {status()!r}")
        try:
            browser.start_session()
            browser.set_context("content")
            browser.navigate(page_url(service.url))
            until(lambda: status() == "Waiting for the page to start…", "the viewer did not wait for a runtime")
            time.sleep(0.6)  # a few rounds of asking, none of them an attach
            v = Viewer("demo", "https://example.test/", [800, 600])
            service.set_viewer(v)
            until(lambda: v.session is not None, "the viewer did not attach to the runtime that came")
            self.assertEqual(v.stats["attachments"], 1)
            v.wait({"now": 0, "busy": True})
            html = {"i": 1, "n": "html", "a": [], "c": [{"i": 2, "n": "head", "a": [], "c": []}, {"i": 3, "n": "body", "a": [], "c": []}]}
            v.publish([["c", 0, [html]]], v.session)
            until(lambda: status().startswith("Connected"), "the viewer did not connect")
        finally:
            firefox_exit.close(browser)
            service.close()

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_keydown_sent_at_once(self):
        """A keydown on an idle page reaches the service as soon as its task ends, not at the 30 ms
        input timer (task 61692): the median wait, over 20 keys, is well under the timer's 15"""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        v = Viewer("demo", "https://example.test/", [800, 600])
        service = Service("127.0.0.1:0", v).start()
        waits = []
        input0 = v.input
        def input(session, ack, events, *args):
            now = time.time() * 1000
            waits.extend(now - e["at"] for e in events if e.get("type") == "keydown")
            return input0(session, ack, events, *args)
        v.input = input
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        def until(check):
            end = time.monotonic() + 10
            while time.monotonic() < end:
                if check(): return
                time.sleep(0.03)
            self.fail("browser did not reach expected input state")
        try:
            browser.start_session()
            browser.set_context("content")
            browser.navigate(page_url(service.url))
            until(lambda: v.session is not None)
            session = v.session
            v.wait({"now": 0, "busy": True})
            html = {"i": 1, "n": "html", "a": [], "c": [
                {"i": 2, "n": "head", "a": [], "c": []},
                {"i": 3, "n": "body", "a": [], "c": [{"i": 4, "n": "input", "a": [["id", "field"]], "c": []}]}]}
            v.publish([["c", 0, [html]]], session)
            until(lambda: browser.execute_script('return document.getElementById("status").textContent').startswith("Connected"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            field = browser.find_element("id", "field")
            field.click()
            for _ in range(20):
                field.send_keys("a")
                time.sleep(0.037)  # (not a multiple of the timer's period)
            until(lambda: len(waits) >= 20)
            v.wait({"now": 0, "busy": True})
            self.assertLess(statistics.median(waits), 8, sorted(waits))
        finally:
            firefox_exit.close(browser)
            service.close()

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_canvas2d_places(self):
        """B685: 2d canvases of the page, of its frames and of shadow trees, judged from what is on the
        screen: their pictures without the fallback text, live, after a move and in a new viewer"""
        from marionette_driver.marionette import Marionette
        from test_viewer_webkit import FIND, Nodes
        import firefox_exit
        RED, GREEN, BLUE, WHITE = "255,0,0", "0,255,0", "0,0,255", "255,255,255"
        nodes = Nodes()
        # (the text would be black over the whole canvas and beyond it)
        text = lambda: nodes.text("\u2588" * 60)
        canvas = lambda name, *children: nodes.el("canvas", [("id", name), ("width", "80"), ("height", "40")], children or [text(), nodes.el("b", (), [text()])])
        def host(name, *children):
            root = nodes.id()
            nodes.ids[name + "-root"] = root
            return nodes.el("div", [("id", name)], r={"i": root, "c": list(children), "adopted": [{"text": "i { color: red }", "media": "", "disabled": False}]})
        line = nodes.el("div", [("id", "line")], [canvas("top"), canvas("plain"), nodes.el("span", [("id", "box"), ("style", "display:inline-block;width:9px;height:40px")])])
        html = nodes.document(line, host("host", canvas("in-shadow")),
                              nodes.frame("standards", canvas("in-standards"), host("inner-host", canvas("in-frame-shadow")), nodes.frame("nested", canvas("in-nested"))),
                              nodes.frame("quirks", canvas("in-quirks"), quirks=True))
        ids = nodes.ids
        # where each canvas is: the frames down to it, and its shadow host there
        places = {"top": ([], None), "in-shadow": ([], "host"), "in-standards": (["standards"], None), "in-frame-shadow": (["standards"], "inner-host"),
                  "in-nested": (["standards", "nested"], None), "in-quirks": (["quirks"], None)}
        fill = lambda left, right, width=80: [["$r", width, 40, None], ["=", "fillStyle", left], ["fillRect", 0, 0, width / 2, 40],
                                              ["=", "fillStyle", right], ["fillRect", width / 2, 0, width / 2, 40]]
        v = Viewer("demo", "https://example.test/", [800, 600])
        service = Service("127.0.0.1:0", v).start()
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        def until(check, what):
            end = time.monotonic() + 10
            while not check():
                if time.monotonic() > end: self.fail(what())
                time.sleep(0.03)
        def status():
            return browser.execute_script('return document.getElementById("status").textContent')
        def look(want):
            """The size of each canvas, and the colors on the screen in its left and right half"""
            script = FIND + """const el2 = (arguments[2] ? doc?.getElementById(arguments[2])?.shadowRoot : doc)?.getElementById(arguments[1]);
                if (!el2) return null;
                const r = el2.getBoundingClientRect();
                return [r.width, r.height, x + r.x, y + r.y];"""
            found = {name: browser.execute_script(script, script_args=[where[0], name, where[1]]) for name, (where, *_) in want.items()}
            points = {name: [[x + w * a, y + h * b] for a in (0.25, 0.75) for b in (0.2, 0.5, 0.8)] for name, (w, h, x, y) in ((n, f) for n, f in found.items() if f)}
            colors = browser.execute_async_script("""const [b64, points, done] = arguments;
                createImageBitmap(new Blob([Uint8Array.from(atob(b64), c => c.charCodeAt(0))], {type: "image/png"})).then(i => {
                  const c = document.createElement("canvas"); c.width = i.width; c.height = i.height;
                  const g = c.getContext("2d"), k = i.width / innerWidth; g.drawImage(i, 0, 0);
                  const color = ([x, y]) => Array.from(g.getImageData(Math.floor(x * k), Math.floor(y * k), 1, 1).data.slice(0, 3)).join(",");
                  done(Object.fromEntries(Object.entries(points).map(([name, at]) => [name, at.map(color)])));
                }, e => done({error: String(e)}));""", script_args=[browser.screenshot(full=False), points])
            return {name: f and [*f[:2], sorted(set(colors[name][:3])), sorted(set(colors[name][3:]))] for name, f in found.items()}
        def shows(what, want):
            """Wait until all canvases of `want` show their colors: {name: (place, left, right, width)}"""
            sizes = {name: [width, 40, [left], [right]] for name, (_, left, right, width) in want.items()}
            seen = {}
            def check():
                seen.update(look(want))
                return seen == sizes
            until(check, lambda: f"{what}: wrong {({n: seen[n] for n in seen if seen[n] != sizes[n]})}, wanted {sizes}; the viewer: {status()}")
        everywhere = lambda left, right: {name: (where, left, right, 80) for name, where in places.items()}
        page, shadow = ([], None), ([], "host")
        try:
            browser.start_session()
            browser.set_context("content")
            session = None
            for turn in range(2):
                browser.navigate(page_url(service.url))
                until(lambda: v.session not in (None, session), lambda: "the viewer did not attach")
                session = v.session
                v.wait({"now": 0, "busy": True})
                v.publish([["c", 0, [html]], ["c2d", [[ids[name], fill("#f00", "#0f0")] for name in places]]], session)
                until(lambda: status().startswith("Connected"), status)
                shows("as published", {**everywhere(RED, GREEN), "plain": (page, WHITE, WHITE, 80)})
                # as high on the line as a box without text
                tops = browser.execute_script(FIND + 'return ["top", "plain", "box"].map(id => doc.getElementById(id).getBoundingClientRect().top)', script_args=[[]])
                self.assertEqual(len(set(tops)), 1, tops)
                # drawn on top of what is there
                v.publish([["c2d", [[ids[name], [["=", "fillStyle", "#00f"], ["fillRect", 40, 0, 40, 40]]] for name in places]]])
                shows("drawn live", everywhere(RED, BLUE))
                # new sheets of the page in the shadow root, and another size there
                v.publish([["adopted-root", ids["host-root"], [{"text": "i { color: blue }", "media": "", "disabled": False}]],
                           ["a", ids["in-shadow"], [["id", "in-shadow"], ["width", "160"], ["height", "40"]]],
                           ["c2d", [[ids["in-shadow"], fill("#0f0", "#f00", 160)]]]])
                shows("resized", {"in-shadow": (shadow, GREEN, RED, 160)})
                # a canvas moves into the shadow tree and the one there out of it
                v.publish([["c", ids["line"], [ids["in-shadow"], ids["plain"], ids["box"]]], ["c", ids["host-root"], [ids["top"]]]])
                shows("moved", {"top": (shadow, RED, BLUE, 80), "in-shadow": (page, GREEN, RED, 160)})
                v.publish([["c2d", [[ids["top"], fill("#0f0", "#00f")], [ids["in-shadow"], fill("#00f", "#0f0", 160)]]]])
                shows("drawn after the move", {"top": (shadow, GREEN, BLUE, 80), "in-shadow": (page, BLUE, GREEN, 160)})
                self.assertTrue(status().startswith("Connected"), status())
        finally:
            firefox_exit.close(browser)
            service.close()

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_local_input_burst_and_navigation(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        v = Viewer("demo", "https://example.test/", [800, 600])
        service = Service("127.0.0.1:0", v).start()
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        def until(check):
            end = time.monotonic() + 10
            while time.monotonic() < end:
                if check(): return
                time.sleep(0.03)
            self.fail(f"browser did not recover from local input burst; status: {status()}, queued: {len(v.events)}")
        def status():
            return browser.execute_script('return document.getElementById("status").textContent')
        try:
            browser.start_session()
            browser.set_context("content")
            browser.navigate(page_url(service.url))
            until(lambda: v.session is not None)
            session = v.session
            v.wait({"now": 0, "busy": True})
            target = {"i": 200, "n": "input", "a": [["id", "field"]], "c": []}
            for i in range(160, 3, -1):
                target = {"i": i, "n": "div", "a": [["style", "width:200px;height:100px"]], "c": [target]}
            html = {"i": 1, "n": "html", "a": [], "c": [
                {"i": 2, "n": "head", "a": [], "c": []},
                {"i": 3, "n": "body", "a": [], "c": [target]}]}
            v.publish([["c", 0, [html]]], session)
            until(lambda: status().startswith("Connected"))
            # Hold one successful response while the next local batch fills.
            # The old response must not resume capture before that batch drains.
            # The service holds the answer, so this works on either transport; the
            # page records its state when it sends the next input call.
            held, release, original = threading.Event(), threading.Event(), v.input
            def holding(*args, **kw):
                result = original(*args, **kw)
                if not held.is_set():
                    held.set()
                    release.wait(10)
                return result
            v.input = holding
            browser.execute_script("""
                const w = window.wrappedJSObject, fetch = w.fetch, send = w.WebSocket.prototype.send;
                w.__released = false; w.__nextInput = null;
                const record = body => {
                    if (w.__released && !w.__nextInput)
                        w.__nextInput = {pointer: document.getElementById("page").style.pointerEvents,
                            status: document.getElementById("status").textContent, count: body.events.length};
                };
                w.fetch = function(path, options) {
                    if (path === "/api/input") record(JSON.parse(options.body));
                    return fetch(path, options);
                };
                w.WebSocket.prototype.send = function(data) {
                    const call = JSON.parse(data);
                    if (call.op === "input") record(call.body);
                    return send.call(this, data);
                };
            """)
            self.assertTrue(held.wait(5), "no input call was held; status: " + status())
            # Native pointer entry crosses 157 nested elements synchronously,
            # producing pointerenter and mouseenter before the send timer runs.
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "field").click()
            browser.switch_to_frame()
            self.assertEqual(status(), "Processing input…")
            self.assertEqual(browser.execute_script('return document.getElementById("page").style.pointerEvents'), "none")
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "field").send_keys("blocked")
            self.assertEqual(browser.execute_script('return document.getElementById("field").value'), "")
            browser.switch_to_frame()
            browser.execute_script('window.wrappedJSObject.__released = true;')
            release.set()
            until(lambda: browser.execute_script('return !!window.wrappedJSObject.__nextInput'))
            observed = browser.execute_script('return window.wrappedJSObject.__nextInput')
            self.assertEqual(observed, {"pointer": "none", "status": "Processing input…", "count": 256})
            self.assertNotIn("queue full", status().lower())
            self.assertEqual(v.session, session)
            # Drain as a runtime would.
            def draining(into):
                stop = threading.Event()
                def drain():
                    while not stop.is_set():
                        into.extend(v.wait({"now": 0, "busy": False})["ok"]["events"])
                thread = threading.Thread(target=drain, daemon=True)
                thread.start()
                def end():
                    stop.set()
                    thread.join()
                return end
            accepted = []
            stop = draining(accepted)
            until(lambda: status().startswith("Connected"))
            # With the pointer still resting over the nested content, a resume
            # must not restate its enter burst (task 52da0): once the click's
            # records are in, nothing more arrives.
            seen = [len(accepted), time.monotonic()]
            def quiet():
                if len(accepted) != seen[0]:
                    seen[:] = [len(accepted), time.monotonic()]
                return time.monotonic() - seen[1] > 1 and not v.events
            until(quiet)
            settled = len(accepted)
            time.sleep(2)
            stop()
            with v.lock:
                accepted.extend(v.events)
                self.assertEqual(len(accepted), v.stats["events"])
            extra = accepted[settled:]
            self.assertFalse(extra, "input after resume: " + repr(collections.Counter(e["type"] for e in extra)))
            # The pointer entered each nested node once; without the fix each
            # resume repeated the whole path (about 30 times before it settled).
            enters = collections.Counter((e["type"], e["target"]) for e in accepted if e["type"].endswith("enter"))
            self.assertEqual(max(enters.values()), 1, "repeated enter: " + repr(enters.most_common(2)))
            self.assertTrue(status().startswith("Connected"), status())
            tasks = [e["task"] for e in accepted]
            self.assertGreaterEqual(len(tasks), 256)
            self.assertEqual(tasks, sorted(set(tasks)))
            self.assertEqual(v.stats["attachments"], 1)
            v.navigation_started("https://example.test/all")
            v.navigation_committed("https://example.test/all", 42)
            until(lambda: v.session is not None and v.session != session)
            replacement = v.session
            v.wait({"now": 0, "busy": True})
            later = []
            stop = draining(later)
            v.publish([["c", 0, [html]]], replacement)
            # One read: the new document's own enter burst can still pause input once.
            until(lambda: (lambda s: s.startswith("Connected") and "/all" in s)(status()))
            # Keys typed while that burst pauses input are dropped, so type again while connected
            typed = []
            def type_z():
                if any(e.get("value", [None])[0] == "z" for e in later):
                    return True
                if (not typed or time.monotonic() - typed[-1] > 1) and status().startswith("Connected"):
                    typed.append(time.monotonic())
                    browser.switch_to_frame(browser.find_element("id", "page"))
                    browser.find_element("id", "field").send_keys("z")
                    browser.switch_to_frame()
                return False
            until(type_z)
            stop()
            self.assertEqual(v.stats["attachments"], 2)
        finally:
            firefox_exit.close(browser)
            service.close()

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_websocket_loss_and_fallback(self):
        """The socket's loss ends the session in the page and Connect opens a new one; a socket that
        cannot open falls back to long polling, unless ?transport=ws (DESIGN "WebSocket transport")"""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        v = Viewer("demo", "https://example.test/", [800, 600])
        service = Service("127.0.0.1:0", v).start()
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        def until(check, what):
            end = time.monotonic() + 10
            while time.monotonic() < end:
                if check(): return
                time.sleep(0.03)
            self.fail(what + "; status: " + status())
        def status():
            return browser.execute_script('return document.getElementById("status").textContent')
        html = {"i": 1, "n": "html", "a": [], "c": [
            {"i": 2, "n": "head", "a": [], "c": []},
            {"i": 3, "n": "body", "a": [], "c": [{"i": 4, "n": "input", "a": [["id", "field"]], "c": []}]}]}
        def connected(old):
            until(lambda: v.session is not None and v.session != old, "no new attachment")
            session = v.session
            v.wait({"now": 0, "busy": True})
            v.publish([["c", 0, [html]]], session)
            until(lambda: status().startswith("Connected"), "not connected")
            return session
        def typed(text):
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "field").send_keys(text)
            browser.switch_to_frame()
            until(lambda: any(e.get("value", [None])[0] == text for e in v.wait({"now": 0, "busy": True})["ok"]["events"]), "typing not delivered")
            browser.execute_script('document.getElementById("page").contentDocument.getElementById("field").value = ""')
        try:
            browser.start_session()
            browser.set_context("content")
            browser.navigate(service.url)
            first = connected(None)
            self.assertEqual(v.stats["ws_connections"], 1)
            http_calls = v.stats["http_api_calls"]  # the runtime list only
            typed("a")
            service.drop_sockets()
            until(lambda: status() == "Viewer connection lost. Click Connect to reattach.", "loss not shown")
            self.assertEqual(v.session, first)  # the service still holds it for the lease
            browser.find_element("id", "attach").click()
            connected(first)
            self.assertEqual(v.stats["ws_connections"], 2)
            self.assertEqual(v.stats["http_api_calls"], http_calls)
            typed("b")
            # the socket refused: auto falls back to long polling, ws does not
            service.websocket_refused = True
            before = v.session
            browser.navigate(service.url)
            polled = connected(before)
            self.assertEqual(v.stats["ws_connections"], 2)
            calls = v.stats["http_api_calls"]
            typed("c")
            self.assertGreater(v.stats["http_api_calls"], calls)
            attachments = v.stats["attachments"]
            browser.navigate(service.url + "&transport=ws")
            until(lambda: status() == "WebSocket unavailable. Click Connect to reattach.", "ws mode fell back")
            self.assertEqual(v.stats["attachments"], attachments)
        finally:
            firefox_exit.close(browser)
            service.close()

    def test_parent_framing_policy(self):
        viewer = Viewer.idle()
        address = "127.0.0.1:0"
        parent = "https://host.example:8443"
        for setting in ("", parent):
            with patch.dict(os.environ, {"VIEWER_PARENT_ORIGIN": setting}):
                service = Service(address, viewer).start()
            try:
                for path in ("/", "/frame?mode=quirks", "/viewer.js"):
                    with urlopen(service.origin + path) as response:
                        policy = response.headers["Content-Security-Policy"]
                    expected = "frame-ancestors 'self'"
                    if setting and path != "/viewer.js":
                        expected += " " + parent
                    self.assertIn(expected, policy.split("; "))
                with contextlib.closing(Socket(service, origin=parent)) as client:
                    self.assertEqual(client.status, 403)
            finally:
                service.close()
        for invalid in ("*", "https://*.example", parent + "/path", parent + "; script-src *"):
            with patch.dict(os.environ, {"VIEWER_PARENT_ORIGIN": invalid}):
                with self.assertRaisesRegex(ValueError, "exact HTTP"):
                    Service(address, viewer)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_copy_sandbox(self):
        """Firefox runs the viewer's listeners in a frame without allow-scripts, so the copy's sandbox
        stays as it is and the copy is loaded once (WebKit: test_viewer_webkit.py)"""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        viewer = Viewer("demo", "https://example.test/", [800, 600])
        service = Service("127.0.0.1:0", viewer).start()
        loads, headers = [], service.response_headers
        service.response_headers = lambda path, *args: loads.append(path) or headers(path, *args)
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        try:
            browser.start_session()
            browser.navigate(service.url)
            end = time.monotonic() + 10
            while not viewer.session and time.monotonic() < end:
                time.sleep(0.03)
            self.assertTrue(viewer.session, "no attachment")
            self.assertEqual(browser.execute_script("return [...document.querySelectorAll('iframe')].map(f => [f.id, f.getAttribute('sandbox')])"),
                             [["page", "allow-same-origin"]])
            self.assertEqual(loads.count("/frame"), 1)
        finally:
            firefox_exit.close(browser)
            service.close()

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_parent_relay(self):
        """A cross-origin parent relays a tokenless iframe's API over its backend connection."""
        try:
            from websockets.exceptions import ConnectionClosed
            from websockets.sync.client import connect
            from websockets.sync.server import serve
        except ImportError:
            self.skipTest("install the viewer MCP requirements for the parent backend fixture")
        from marionette_driver.marionette import Marionette
        import firefox_exit

        viewer = Viewer("demo", "https://example.test/", [800, 600])
        html = {"i": 1, "n": "html", "a": [], "c": [
            {"i": 2, "n": "head", "a": [], "c": []},
            {"i": 3, "n": "body", "a": [], "c": [{"i": 4, "n": "input", "a": [["id", "field"]], "c": []}]}]}

        def parent_script(viewer_url, socket_url):
            return f"""
const frame = document.createElement("iframe");
frame.id = "viewer";
frame.width = "800";
frame.height = "600";
const viewerOrigin = {json.dumps(service.origin)};
let active;
window.addEventListener("message", event => {{
  if (event.source !== frame.contentWindow || event.origin !== viewerOrigin ||
      event.data?.type !== "tabbraid-viewer:connect" || event.data.version !== 1 ||
      event.ports.length !== 1) return;
  active?.close();
  const port = event.ports[0], socket = active = new WebSocket({json.dumps(socket_url)});
  socket.onopen = () => port.postMessage({{type: "ready"}});
  socket.onmessage = event => port.postMessage(event.data);
  socket.onclose = () => port.postMessage({{type: "closed"}});
  port.onmessage = event => socket.send(event.data);
}});
frame.src = {json.dumps(viewer_url)};
document.body.append(frame);
"""

        def parent_page(peer, request):
            if request.path == "/relay" and request.headers.get("Origin") == parent:
                return None
            if request.path != "/":
                return peer.respond(HTTPStatus.FORBIDDEN, "Unexpected request")
            query = urlencode({"transport": "parent", "parentOrigin": parent})
            script = parent_script(service.origin + "/?" + query, "ws" + parent[4:] + "/relay")
            response = peer.respond(HTTPStatus.OK, f"<!doctype html><body><script>{script}</script>")
            response.headers["Content-Type"] = "text/html; charset=utf-8"
            return response

        def relay(peer):
            upstream_url = "ws" + service.origin[4:] + "/api/ws?" + urlencode({"token": service.token})
            with connect(upstream_url, origin=service.origin, compression=None, proxy=None, close_timeout=1) as upstream:
                def replies():
                    try:
                        for reply in upstream:
                            peer.send(reply)
                    except ConnectionClosed:
                        pass
                    finally:
                        peer.close()

                reader = threading.Thread(target=replies, daemon=True)
                reader.start()
                try:
                    for request in peer:
                        upstream.send(request)
                except ConnectionClosed:
                    pass
                finally:
                    upstream.close()
                    reader.join(timeout=2)

        def until(check, what):
            end = time.monotonic() + 10
            while time.monotonic() < end:
                if check():
                    return
                time.sleep(0.03)
            self.fail(what)

        def status():
            return browser.execute_script('return document.getElementById("status").textContent')

        def connected(old):
            until(lambda: viewer.session and viewer.session != old, "no new attachment")
            session = viewer.session
            viewer.wait({"now": 0, "busy": True})
            viewer.publish([["mode", 2], ["c", 0, [html]]], session)
            until(lambda: status().startswith("Connected"), "not connected")
            return session

        def type_and_check(text):
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.assertEqual(browser.execute_script("return document.compatMode"), "BackCompat")
            browser.find_element("id", "field").send_keys(text)
            browser.switch_to_parent_frame()
            until(lambda: any(e.get("value", [None])[0] == text
                              for e in viewer.wait({"now": 0, "busy": True})["ok"]["events"]), "typing not relayed")

        with serve(relay, "127.0.0.1", 0, process_request=parent_page, close_timeout=1) as backend:
            parent = f"http://127.0.0.1:{backend.socket.getsockname()[1]}"
            with patch.dict(os.environ, {"VIEWER_PARENT_ORIGIN": parent}):
                service = Service("127.0.0.1:0", viewer).start()
            worker = threading.Thread(target=backend.serve_forever, daemon=True)
            worker.start()
            browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
                "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
            try:
                browser.start_session()
                browser.set_context("content")
                browser.navigate(parent)
                browser.switch_to_frame(browser.find_element("id", "viewer"))
                first = connected(None)
                type_and_check("a")
                service.drop_sockets()
                until(lambda: status() == "Viewer connection lost. Click Connect to reattach.", "loss not shown")
                browser.find_element("id", "attach").click()
                connected(first)
                type_and_check("b")
                browser.find_element("id", "detach").click()
                until(lambda: viewer.session is None, "detach not relayed")
                self.assertEqual(viewer.stats["http_api_calls"], 0)
                self.assertEqual(viewer.stats["ws_connections"], 2)
                browser.switch_to_frame()
                browser.navigate(service.origin + "/?transport=parent")
                until(lambda: status().startswith("Parent transport requires an iframe"), "unembedded mode fell back")
                self.assertEqual(viewer.stats["ws_connections"], 2)
                # The same host adapter can open the service socket directly on the viewer origin.
                same_origin = "ws" + service.origin[4:] + "/api/ws?" + urlencode({"token": service.token})
                browser.execute_script(parent_script(service.origin + "/?transport=parent", same_origin))
                browser.switch_to_frame(browser.find_element("id", "viewer"))
                connected(None)
                type_and_check("c")
                self.assertEqual(viewer.stats["ws_connections"], 3)
                self.assertEqual(viewer.stats["http_api_calls"], 0)
            finally:
                firefox_exit.close(browser)
                service.close()

    def test_navigation_state_and_commit(self):
        viewer = Viewer("demo", "https://a.test/", [800, 600])
        session = viewer.attach([800, 600])["session"]
        viewer.wait({"now": 0, "until": 0})
        viewer.publish([["c", 0, []]], session)
        viewer.input(session, 1, [])
        click = {"type": "click", "target": 1}
        viewer.input(session, 1, [click])
        viewer.media_resource({"url": "https://a.test/v.mp4"}, {"site": "https://a.test", "top": "https://a.test", "doc": None})
        # loading: polls say so, input is dropped
        viewer.navigation_started("https://b.test/")
        self.assertEqual(viewer.poll(session, 1, timeout=0)["navigation"], {"state": "loading", "url": "https://b.test/"})
        self.assertEqual(viewer.input(session, 1, [click]), {"ready": False})
        self.assertEqual(viewer.stats["navigation_input_dropped"], 1)
        # (a toolbar Back is kept, for the document to run if the load fails: task 1a148)
        back = {"type": "viewer-history", "delta": -1, "task": 7}
        queued = len(viewer.events)
        self.assertEqual(viewer.input(session, 1, [click, back]), {"ready": False})
        self.assertEqual(viewer.stats["navigation_input_dropped"], 2)
        self.assertEqual(list(viewer.events)[queued:], [back])
        # a failure: the document stays, the notice says why
        viewer.navigation_failed("https://b.test/", "refused")
        reply = viewer.poll(session, 1, timeout=0)
        self.assertNotIn("navigation", reply)
        self.assertIn("refused", reply["notice"]["text"])
        # a commit: the session ends with its own reason; the old document's input and media go
        viewer.navigation_started("https://b.test/")
        viewer.navigation_committed("https://b.test/", 42)
        for call in (lambda: viewer.poll(session, 1, timeout=0), lambda: viewer.input(session, 1, [])):
            with self.assertRaisesRegex(ValueError, "^Document replaced by a navigation"):
                call()
        self.assertEqual((viewer.events, viewer.resources, viewer.page_url, viewer.runtime_pid), ([], {}, "https://b.test/", 42))
        # the new page does not hibernate while its viewer comes back, and gets a snapshot then
        self.assertFalse(viewer.wait({"now": 0, "until": 0})["ok"]["hidden"])
        again = viewer.attach([800, 600])
        self.assertEqual((again["url"], again["pid"]), ("https://b.test/", 42))
        self.assertEqual(viewer.wait({"now": 0, "until": 0})["ok"]["snapshot"], again["session"])
        self.assertEqual(viewer.stats["navigations"], 1)

    def test_snapshot_precedes_updates(self):
        v = Viewer("demo", "http://example.test/", [800, 600])
        session = v.attach([800, 600])["session"]
        v.publish([["d", 1, "too early"]])
        self.assertFalse(v.journal)
        v.publish([["c", 0, []]], session)
        v.publish([["d", 1, "after snapshot"]])
        batches = v.poll(session, 0)["batches"]
        self.assertEqual([b["snapshot"] for b in batches], [True, False])
        self.assertEqual([b["seq"] for b in batches], [1, 2])
        v.input(session, 2, [])
        self.assertFalse(v.journal)
        v.attach([800, 600])
        v.detach(v.session)  # detach before the runtime processes the snapshot request
        self.assertFalse(v.snapshot_needed)

    def test_bounded_journal_resynchronizes(self):
        v = Viewer("demo", "http://example.test/", [800, 600], max_batches=2)
        session = v.attach([800, 600])["session"]
        v.wait({"now": 0, "busy": True})
        v.publish([["c", 0, []]], session)
        v.publish([["d", 1, "one"]])
        v.publish([["d", 1, "two"]])
        # (the snapshot is not counted: two updates fit)
        self.assertEqual((len(v.journal), v.stats["resyncs"]), (3, 0))
        v.publish([["d", 1, "three"]])
        self.assertEqual(len(v.journal), 0)
        self.assertEqual(v.wait({"now": 0, "busy": True})["ok"]["snapshot"], session)
        v.publish([["d", 1, "must wait for snapshot"]])
        self.assertEqual(len(v.journal), 0)
        v.publish([["c", 0, []]], session)
        self.assertTrue(v.poll(session, 0)["batches"][0]["snapshot"])

    def test_frame_snapshots_do_not_fill_the_journal(self):
        # B368 (task d8d08): after a resynchronization each frame runtime sends its document again
        # (Yahoo has ~100 ad frames). Those snapshots, like the page's, are outside the update budget:
        # counted, they filled the 128 batches before the viewer acknowledged them, and the next small
        # update resynchronized the whole copy again, which asked every frame for its document again.
        v = Viewer("demo", "http://example.test/", [800, 600], max_batches=2)
        session = v.attach([800, 600])["session"]
        v.wait({"now": 0, "busy": True})
        v.publish([["c", 0, []]], session)
        for fid in range(5):
            v.add_frame(fid)
            self.assertEqual(v.wait_frame(fid, {"now": 0, "busy": True})["ok"]["snapshot"], session)
            v.publish([["rf", fid, {}]], session, frame=fid)
        self.assertEqual((len(v.journal), v.journal_updates), (6, 0))
        v.publish([["d", 1, "one"]])
        v.publish([["d", 1, "two"]], frame=3)
        self.assertEqual((v.stats["resyncs"], len(v.journal), v.journal_updates), (0, 8, 2))
        # the updates are still bounded, and acknowledging them frees the budget
        v.publish([["d", 1, "three"]], frame=4)
        self.assertEqual((v.stats["resyncs"], v.stats["last_overflow"]["updates"], v.stats["last_overflow"]["batches"]), (1, 2, 8))

    def test_journal_updates_acknowledged(self):
        v = Viewer("demo", "http://example.test/", [800, 600], max_batches=2)
        session = v.attach([800, 600])["session"]
        v.wait({"now": 0, "busy": True})
        v.publish([["c", 0, []]], session)
        v.publish([["d", 1, "one"]])
        v.publish([["d", 1, "two"]])
        seq = v.poll(session, 0)["batches"][-1]["seq"]
        v.input(session, seq, [])
        self.assertEqual((len(v.journal), v.journal_updates, v.journal_bytes), (0, 0, 0))
        v.publish([["d", 1, "three"]])
        v.publish([["d", 1, "four"]])
        self.assertEqual(v.stats["resyncs"], 0)

    def test_polled_updates_leave_the_journal(self):
        # B368 (task d8d08): a viewer restoring a snapshot's offset acknowledges nothing (its readiness
        # waits on it), but it polls only after applying what it got: the updates it polled are
        # delivered and no longer fill the journal. Updates it has not polled still do.
        v = Viewer("demo", "http://example.test/", [800, 600], max_batches=2)
        session = v.attach([800, 600])["session"]
        v.wait({"now": 0, "busy": True})
        v.publish([["c", 0, []]], session)
        after = 0
        for i in range(5):
            v.publish([["d", 1, str(i)]])
            after = v.poll(session, after)["batches"][-1]["seq"]
        v.poll(session, after, timeout=0)
        self.assertEqual((v.stats["resyncs"], len(v.journal), v.journal_updates), (0, 0, 0))
        self.assertTrue(v.input(session, 0, [])["ready"] is False)
        for i in range(3):
            v.publish([["d", 1, "unpolled"]])
        self.assertEqual(v.stats["resyncs"], 1)

    def test_updates_do_not_wake_frame_waits(self):
        # B368 (task d8d08): each update woke every frame runtime's wait (~100 threads on Yahoo), which
        # took the lock and the GIL from the page's. Updates wake the viewer's poll; a frame's wait
        # wakes for what is its own (input for its nodes) and for a snapshot asking for its document.
        v = Viewer("demo", "http://example.test/", [800, 600])
        session = v.attach([800, 600])["session"]
        v.wait({"now": 0, "busy": True})
        v.publish([["c", 0, []]], session)
        v.add_frame(1); v.add_frame(2)
        wakes = {1: 0, 2: 0}
        for fid in wakes:
            cond = v.frames[fid]["cond"]
            def counted(fid=fid, original=cond.notify_all):
                wakes[fid] += 1
                original()
            cond.notify_all = counted
        v.publish([["d", 1, "page"]])
        v.publish([["d", 1, "frame"]], frame=1)
        self.assertEqual(wakes, {1: 0, 2: 0})
        v.publish([["c", 0, []]], session)
        self.assertEqual(wakes, {1: 1, 2: 1})

    def test_input_in_flight_through_a_resync(self):
        # Input the viewer captured while its copy was ready reaches the service after the journal
        # overflowed and before the viewer applied the new snapshot (task d71f3): it is taken, and the
        # reply pauses capture, instead of a refusal that disconnected the viewer
        v = Viewer("demo", "http://example.test/", [800, 600], max_batches=2)
        session = v.attach([800, 600])["session"]
        v.wait({"now": 0, "busy": True})
        v.publish([["c", 0, []]], session)
        seq = v.poll(session, 0)["batches"][0]["seq"]
        self.assertTrue(v.input(session, seq, [])["ready"])
        v.publish([["d", 1, "one"]])
        v.publish([["d", 1, "two"]])
        v.publish([["d", 1, "overflow"]])
        self.assertEqual((v.stats["resyncs"], v.stats["last_overflow"]["batches"]), (1, 2))
        wheel = {"type": "wheel", "iface": "WheelEvent", "target": 0, "task": 1}
        self.assertFalse(v.input(session, seq, [wheel])["ready"])
        self.assertEqual((v.session, v.stats["resync_input"]), (session, 1))
        state = v.wait({"now": 0, "busy": True})["ok"]
        self.assertEqual((state["snapshot"], state["events"]), (session, [wheel]))
        v.publish([["c", 0, []]], session)
        seq = v.poll(session, seq)["batches"][-1]["seq"]
        self.assertTrue(v.input(session, seq, [wheel])["ready"])
        # a new viewport still needs its snapshot first: input captured in the old geometry is refused
        v.input(session, seq, [], [900, 700])
        with self.assertRaises(ValueError):
            v.input(session, seq, [wheel])

    @unittest.skipUnless(shutil.which("node"), "needs node to run the viewer's media.js")
    def test_media_live_appends_beside_replay(self):
        # B220 (task f378d): a new viewer's replay of retained sources (here 12 MiB of appends still
        # queued) does not use up the live page's 8 MiB of queued bytes: the page's own append to
        # the source it plays is taken, not refused as "media transport queue full"
        script = (HERE / "http-viewer" / "media.js").read_text() + """
// a window with MediaSources that open at once and SourceBuffers that keep their appends pending
class Target { constructor() { this.l = {}; } addEventListener(t, f) { (this.l[t] = this.l[t] || []).push(f); } removeEventListener() {}
  fire(t) { for (const f of this.l[t] || []) f({type: t}); } }
const appended = [];
class SourceBuffer extends Target { get buffered() { return {length: 0}; } appendBuffer(b) { appended.push(b.length); } }
class MediaSource extends Target { constructor() { super(); this.readyState = "open"; setTimeout(() => this.fire("sourceopen"), 0); }
  addSourceBuffer() { return new SourceBuffer(); } }
const W = Object.assign(new Target(), {MediaSource, Uint8Array, atob, setTimeout, clearTimeout, navigator: {},
  URL: {createObjectURL: () => "blob:x", revokeObjectURL() {}}});
const video = id => Object.assign(new Target(), {id, nodeType: 1, localName: "video", getAttribute: () => null});
const nodes = new Map([[1, video(1)], [2, video(2)]]), sent = [];
const media = createMrtMedia(W, () => nodes, () => new Map(), m => sent.push(m), true);
const b64 = n => Buffer.alloc(n).toString("base64");
// a retained source replayed to the new viewer: 12 MiB of appends, the first one in its SourceBuffer
media.apply({o: "attach", ms: 10, el: 1, replay: true});
media.apply({o: "addsb", ms: 10, sb: 11, type: "video/mp4", replay: true});
for (let n = 1; n <= 3; n++) media.apply({o: "append", ms: 10, sb: 11, n, b64: b64(4 * 1024 * 1024 - 1), replay: true});
// the page's own source, live
media.apply({o: "attach", ms: 20, el: 2});
media.apply({o: "addsb", ms: 20, sb: 21, type: "video/mp4"});
media.apply({o: "append", ms: 20, sb: 21, n: 1, b64: b64(1024 * 1024)});
setTimeout(() => setTimeout(() => {
  console.log(JSON.stringify({appended, reports: sent.filter(m => m.k === "sb" || m.k === "loss")}));
  process.exit(0);
}, 0), 0);
"""
        result = subprocess.run(["node", "-e", script], capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        out = json.loads(result.stdout)
        self.assertEqual(out["reports"], [])
        # the replay's first append and the live one reached their SourceBuffers
        self.assertEqual(out["appended"], [4 * 1024 * 1024 - 1, 1024 * 1024])

    def test_largest_media_update_fits_the_journal(self):
        # One flush may carry appendBuffer's 8 MiB of pending segment bytes, 10.7 MiB as base64: the
        # default journal holds it after an unacknowledged update instead of resynchronizing (d71f3)
        v = Viewer("demo", "http://example.test/", [800, 600])
        session = v.attach([800, 600])["session"]
        v.wait({"now": 0, "busy": True})
        v.publish([["c", 0, []]], session)
        v.publish([["d", 1, "x" * 100000]])
        v.publish([["m", {"o": "append", "b64": "A" * (8 * 1024 * 1024 * 4 // 3)}]])
        self.assertEqual((v.stats["resyncs"], len(v.journal)), (0, 3))
        self.assertGreater(v.stats["update_peak_bytes"], 10 * 1024 * 1024)

    def test_large_snapshot_does_not_fill_the_journal(self):
        # A snapshot carrying a big media replay may exceed the journal budget (task 3450e): the
        # updates after it, sent before the viewer acknowledges it, are still the journal's to bound
        v = Viewer("demo", "http://example.test/", [800, 600], max_bytes=1024 * 1024)
        session = v.attach([800, 600])["session"]
        v.wait({"now": 0, "busy": True})
        epoch = v.media_epoch
        v.publish([["c", 0, []], ["m", {"o": "append", "b64": "A" * (2 * 1024 * 1024)}]], session)
        v.publish([["d", 1, "after the snapshot"]])
        self.assertEqual((v.stats["resyncs"], v.media_epoch, len(v.journal)), (0, epoch, 2))
        v.publish([["d", 1, "x" * (1024 * 1024)]])
        self.assertEqual((v.stats["resyncs"], len(v.journal)), (1, 0))
        # an event the viewer sent under the old epoch before its poll told it of the new one is
        # dropped; the session goes on
        self.assertEqual(v.media_input(session, epoch, [{"k": "play", "p": 1, "ok": True}]), {"stale": True})
        self.assertEqual(v.session, session)
        self.assertEqual(v.wait({"now": 0, "busy": True})["ok"]["media"], [])

    def test_started_page_visible_until_first_viewer(self):
        # (task 9a0d7, GAPS B216) the started page stays visible while its first viewer comes, up to
        # first_attach; once one has attached and gone, the lease rule hides it again
        v = Viewer("demo", "http://example.test/", [800, 600], lease=0.01, first_attach=0.05)
        self.assertFalse(v.wait({"now": 0, "until": 0})["ok"]["hidden"])
        time.sleep(0.06)
        self.assertTrue(v.wait({"now": 0, "until": 0})["ok"]["hidden"])
        v = Viewer("demo", "http://example.test/", [800, 600], lease=0.01, first_attach=5)
        self.assertFalse(v.wait({"now": 0, "until": 0})["ok"]["hidden"])
        v.detach(v.attach([800, 600])["session"])
        self.assertTrue(v.wait({"now": 0, "until": 0})["ok"]["hidden"])

    def test_page_tools_keep_page_visible(self):
        """Task d71c6: with tools_keep_visible, a page with no viewer is visible while a page tool
        runs and for a lease after it, its frames with it; an attached viewer's tab still decides"""
        def hidden(v):
            page = v.wait({"now": 0, "until": 0})["ok"]["hidden"]
            self.assertEqual(v.wait_frame("f1", {"now": 0, "until": 0})["ok"]["hidden"], page)
            return page

        def viewer(**kw):
            v = Viewer("demo", "http://example.test/", [800, 600], lease=0.3, first_attach=0, **kw)
            v.add_frame("f1")
            return v
        v = viewer()
        with v.tool_use():
            self.assertTrue(hidden(v), "without the option, use does not count")
        self.assertTrue(hidden(v))
        v = viewer(tools_keep_visible=True)
        self.assertTrue(hidden(v), "not used yet")
        with v.tool_use():
            with v.tool_use():
                pass
            time.sleep(0.4)
            self.assertFalse(hidden(v), "a call longer than the lease")
        self.assertFalse(hidden(v), "within a lease of the last call")
        time.sleep(0.4)
        self.assertTrue(hidden(v), "idle for a lease")
        with self.assertRaises(ValueError), v.tool_use():
            raise ValueError()
        self.assertEqual(v.tools_running, 0)
        # a viewer whose tab is hidden: the page is, in use or not, until that viewer goes
        session = v.attach([800, 600])["session"]
        v.input(session, 0, [], visible=False)
        with v.tool_use():
            self.assertTrue(hidden(v))
            v.detach(session)
            self.assertFalse(hidden(v))
        time.sleep(0.4)
        self.assertTrue(hidden(v))

    def test_media_types_kept_for_the_next_document(self):
        # (task 9a0d7, GAPS B216) a viewer browser's capability answer is kept in the profile's file;
        # a later document asking before any viewer has attached gets it at once, an unknown type waits
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "store", "media-types.json")
            v = Viewer("demo", "http://example.test/", [800, 600], media_cache=path)
            session = v.attach([800, 600])["session"]
            answer = {}
            asker = threading.Thread(target=lambda: answer.update(v.media_type({"type": 'video/mp4; codecs="avc1.64001F"'})))
            asker.start()
            for _ in range(100):
                query = v.poll(session, 0, timeout=0.05).get("mediaType")
                if query:
                    break
            v.media_type_reply(session, query["id"], [True, "probably"])
            asker.join(5)
            self.assertEqual(answer["ok"][:2], [True, "probably"])
            w = Viewer("demo", "http://example.test/", [800, 600], media_cache=path)
            self.assertEqual(w.media_type({"type": 'video/mp4; codecs="avc1.64001F"'})["ok"], [True, "probably", 0, True])
            self.assertEqual(w.stats["media_cache_answers"], 1)
            waited = threading.Thread(target=lambda: answer.update(late=w.media_type({"type": "video/x-unknown"})))
            waited.start()
            waited.join(0.3)
            self.assertTrue(waited.is_alive())  # not kept: it waits for the first viewer, as before
            w.stop()
            waited.join(5)

    def test_lease_and_access_policy(self):
        v = Viewer("demo", "http://example.test/", [800, 600], lease=0.01)
        session = v.attach([800, 600])["session"]
        time.sleep(0.02)
        with self.assertRaises(ValueError):
            v.poll(session, 0)
        self.assertIsNone(v.session)
        with self.assertRaises(ValueError):
            Service("0.0.0.0:0", v)
        service = Service("127.0.0.1:0", v).start()
        try:
            with self.assertRaises(HTTPError) as error:
                urlopen(service.origin + "/api/runtimes")
            self.assertEqual(error.exception.code, 403)
            error.exception.close()
            request = Request(service.origin + "/api/runtimes", headers={"X-Viewer-Token": service.token, "Origin": "http://elsewhere.test"})
            with self.assertRaises(HTTPError) as error:
                urlopen(request)
            self.assertEqual(error.exception.code, 403)
            error.exception.close()
        finally:
            service.close()


    def test_webgl_dummy_replay_and_replacement(self):
        v = Viewer("demo", "http://example.test/", [800, 600])
        create = {"cmds": [[1, 0, "$create", ["webgl", {}, 16, 16, 9], 0]], "sync": True}
        self.assertEqual(v.webgl(create)["ok"]["result"]["exts"], ["WEBGL_lose_context"])
        read = {"cmds": [[1, 0, "readPixels", [0, 0, 1, 1, 6408, 5121, {"$out": "Uint8Array", "n": 4}], 0]], "sync": True}
        self.assertEqual(v.webgl(read)["ok"]["outs"], ["AAAAAA=="])
        session = v.attach([800, 600])["session"]
        for expected in (create, read):
            job = v.poll(session, 0)["webgl"]
            self.assertEqual(job["request"]["cmds"], expected["cmds"])
            v.webgl_reply(session, job["id"], {"result": {} if expected is create else None, "outs": [], "throws": [], "lost": [], "lastThrew": None})
            with self.assertRaises(ValueError):
                v.webgl_reply(session, job["id"], {})
        self.assertNotIn("webgl", v.poll(session, 0, timeout=0))
        result = []
        thread = threading.Thread(target=lambda: result.append(v.webgl(read, timeout=1)))
        thread.start()
        job = v.poll(session, 0)["webgl"]
        v.webgl_reply(session, job["id"], {"result": None, "outs": ["/wAA/w=="], "throws": [], "lost": [], "lastThrew": None})
        thread.join(2)
        self.assertFalse(thread.is_alive())
        self.assertEqual(result[0]["ok"]["outs"], ["/wAA/w=="])
        other = v.attach([800, 600])["session"]
        with self.assertRaises(ValueError):
            v.webgl_reply(session, job["id"], {})
        self.assertEqual(v.poll(other, 0)["webgl"]["request"]["cmds"], create["cmds"])
        v.detach(other)
        self.assertEqual(v.webgl(read)["ok"]["outs"], ["AAAAAA=="])
        self.assertFalse(v.gl_lost)

    def test_webgl_timeout_stop_overflow_and_drop(self):
        create = {"cmds": [[1, 0, "$create", ["webgl", {}, 4, 4], 0]], "sync": True}
        v = Viewer("demo", "http://example.test/", [800, 600])
        session = v.attach([800, 600])["session"]
        result = v.webgl(create, timeout=0.02)
        self.assertIsNotNone(result["ok"]["result"])
        self.assertIsNone(v.session)
        self.assertEqual(v.stats["webgl_timeouts"], 1)
        with self.assertRaises(ValueError):
            v.webgl_reply(session, 1, {})
        self.assertEqual(len(v.gl_history), 1)
        v.webgl({"cmds": [[1, 0, "$drop", [], 0]], "sync": False})
        self.assertFalse(v.gl_history)
        self.assertFalse(v.gl_dummy.contexts)
        v = Viewer("demo", "http://example.test/", [800, 600], gl_max_batches=1)
        v.webgl(create)
        reply = v.webgl({"cmds": [[1, 0, "clear", [16384], 0]], "sync": False})["ok"]
        self.assertEqual(reply["lost"], [1])
        self.assertFalse(v.gl_history)
        v.stop()
        self.assertIsNotNone(v.webgl(create)["ok"]["result"])
        # an overflow's loss is told once: the context the page makes again is not lost by the next reply
        v = Viewer("demo", "http://example.test/", [800, 600], gl_max_batches=2)
        v.webgl(create)
        v.webgl(create)
        self.assertEqual(v.webgl(create)["ok"]["lost"], [1])
        self.assertEqual(v.webgl(create)["ok"]["viewer"]["lost"], [])
        self.assertEqual(v.wait({"now": 0, "busy": True})["ok"]["webgl"]["lost"], [])


    def test_webgl_pending_cancel_and_native_loss(self):
        create = {"cmds": [[1, 0, "$create", ["webgl", {}, 4, 4], 0]], "sync": True}
        for mode in ("replace", "stop", "expire"):
            v = Viewer("demo", "http://example.test/", [800, 600], lease=0.03 if mode == "expire" else 5)
            session = v.attach([800, 600])["session"]
            results = []
            thread = threading.Thread(target=lambda: results.append(v.webgl(create, timeout=1)))
            thread.start()
            job = v.poll(session, 0)["webgl"]
            if mode == "replace":
                v.attach([800, 600])
            elif mode == "stop":
                v.stop()
            thread.join(2)
            self.assertFalse(thread.is_alive(), mode)
            self.assertIsNotNone(results[0]["ok"]["result"], mode)
            self.assertEqual(len(v.gl_history), 1)
            if mode != "stop":
                with self.assertRaises(ValueError):
                    v.webgl_reply(session, job["id"], {})
        v = Viewer("demo", "http://example.test/", [800, 600])
        session = v.attach([800, 600])["session"]
        v.webgl_lost(session, [1])
        self.assertEqual(v.wait({"now": 0, "busy": True})["ok"]["webgl"]["lost"], [1])
        self.assertEqual(v.wait({"now": 0, "busy": True})["ok"]["webgl"]["lost"], [])


    def test_webgl_direct_record(self):
        """Task f6d0a: batches the API process answered over the direct channel are journaled without
        waiting for a viewer, drawn by an attached viewer as live jobs (its loss answer ignored, as
        with a native answer on the launcher's route), replayed to a new viewer, and an overflow or
        a cleared journal keeps the replay cursor right."""
        ok = {"result": None, "outs": [], "throws": [], "lost": [], "lastThrew": None}
        create = {"cmds": [[1, 0, "$create", ["webgl", {}, 4, 4, 9], 0]], "sync": True}
        clear = {"cmds": [[1, 0, "clear", [16384], 0]], "sync": False}
        v = Viewer("demo", "http://example.test/", [800, 600])
        v.webgl_record(create)                      # detached: journaled, nothing waits
        self.assertEqual((len(v.gl_history), v.stats["webgl_direct"], v.stats["webgl_dummy"]), (1, 1, 0))
        session = v.attach([800, 600])["session"]
        v.webgl_record(clear)                       # while attached: a live batch after the replay
        job = v.poll(session, 0)["webgl"]
        self.assertEqual(job["request"]["cmds"], create["cmds"])
        v.webgl_reply(session, job["id"], dict(ok, result={}))
        job = v.poll(session, 0)["webgl"]
        self.assertEqual(job["request"]["cmds"], clear["cmds"])
        v.webgl_reply(session, job["id"], dict(ok, lost=[1]))
        self.assertEqual((v.gl_cursor, v.stats["webgl_replays"], v.stats["webgl_jobs"]), (2, 1, 1))
        self.assertEqual(v.wait({"now": 0, "busy": True})["ok"]["webgl"]["lost"], [])
        self.assertNotIn("webgl", v.poll(session, 0, timeout=0))
        # a new viewer gets both again, as replays
        other = v.attach([800, 600])["session"]
        for expected in (create, clear):
            job = v.poll(other, 0)["webgl"]
            self.assertEqual(job["request"]["cmds"], expected["cmds"])
            v.webgl_reply(other, job["id"], dict(ok, result={} if expected is create else None))
        # the launcher's route waits behind the queued direct batches, then goes on in order
        v.webgl_record(clear)
        results = []
        thread = threading.Thread(target=lambda: results.append(v.webgl(clear, timeout=1, native=lambda r: {"ok": dict(ok)})))
        thread.start()
        first = v.poll(other, 0)["webgl"]
        v.webgl_reply(other, first["id"], ok)
        second = v.poll(other, 0)["webgl"]
        v.webgl_reply(other, second["id"], ok)
        thread.join(2)
        self.assertFalse(thread.is_alive())
        self.assertEqual((len(v.gl_history), v.gl_cursor), (4, 4))
        # a drop of the last context empties the journal under a batch the viewer is running
        v.webgl_record(clear)
        running = v.poll(other, 0)["webgl"]
        v.webgl_record({"cmds": [[1, 0, "$drop", [], 0]], "sync": False})
        self.assertEqual((v.gl_history, v.gl_cursor), ([], 0))
        v.webgl_reply(other, running["id"], ok)
        v.webgl_record(create)
        self.assertEqual(v.poll(other, 0)["webgl"]["request"]["cmds"], create["cmds"])
        # overflow: the journal empties and the runtime hears of the loss in its next wait
        v = Viewer("demo", "http://example.test/", [800, 600], gl_max_batches=1)
        v.webgl_record(create)
        v.webgl_record(clear)
        self.assertEqual((v.gl_history, v.stats["webgl_overflows"]), ([], 1))
        self.assertEqual(v.wait({"now": 0, "busy": True})["ok"]["webgl"]["lost"], [1])
        v.webgl_record({"cmds": "bad"})
        self.assertEqual(v.stats["webgl_direct"], 2)


    def test_media_query_before_first_attachment_waits_for_viewer(self):
        # a page opened at its URL checks its codecs before any viewer attaches (YouTube, task 6416e)
        v = Viewer("demo", "http://example.test/", [800, 600])
        results = []
        thread = threading.Thread(target=lambda: results.append(v.media_type({"type":"video/mp4"})))
        thread.start(); thread.join(.2)
        self.assertTrue(thread.is_alive()); self.assertEqual(v.stats["media_attach_waits"], 1)
        session = v.attach([800, 600])["session"]
        query = v.poll(session, 0)["mediaType"]
        v.media_type_reply(session, query["id"], [True, "probably"])
        thread.join(1); self.assertFalse(thread.is_alive())
        self.assertEqual(results[0]["ok"][1:], ["probably", v.media_epoch, True])
        # a new document waits for the viewer's next attachment too
        v.navigation_committed("http://example.test/next", 2)
        thread = threading.Thread(target=lambda: results.append(v.media_type({"type":"audio/mp4"})))
        thread.start(); thread.join(.2); self.assertTrue(thread.is_alive())
        session = v.attach([800, 600])["session"]
        v.media_type_reply(session, v.poll(session, 0)["mediaType"]["id"], [False, "maybe"])
        thread.join(1); self.assertFalse(thread.is_alive())
        self.assertEqual(results[1]["ok"][:2], [False, "maybe"])
        # stopping the service ends a wait with no viewer
        v.navigation_committed("http://example.test/last", 3)
        thread = threading.Thread(target=lambda: results.append(v.media_type({"type":"audio/mp4"})))
        thread.start(); v.stop(); thread.join(2); self.assertFalse(thread.is_alive())
        self.assertEqual(results[2]["ok"][:2], [False, ""])

    def test_media_query_wait_is_bounded_without_a_viewer(self):
        # GAPS B432: in a page driven only over MCP no viewer ends the wait
        class Commands:
            need = None

            def page_needed(self):
                return self.need

            def document_replaced(self, *args):
                pass
        ask = lambda v, kind="video/mp4": v.media_type({"type": kind})["ok"]

        def timed(v):
            began = time.monotonic()
            self.assertEqual(ask(v), [False, "", v.media_epoch, False])  # (False: the runtime does not keep it)
            return time.monotonic() - began
        # no command: for first_attach; the next query and document do not wait
        v = Viewer("demo", "http://example.test/", [800, 600], first_attach=0.5)
        self.assertGreater(timed(v), 0.3)
        self.assertLess(timed(v), 0.1)
        v.navigation_committed("http://example.test/next", 2)
        self.assertLess(timed(v), 0.1)
        self.assertEqual(v.stats["media_attach_waits"], 1)
        # a viewer that attaches after all answers, and the document after it waits again
        session = v.attach([800, 600])["session"]
        results = []
        thread = threading.Thread(target=lambda: results.append(ask(v)))
        thread.start()
        v.media_type_reply(session, v.poll(session, 0)["mediaType"]["id"], [True, "probably"])
        thread.join(1)
        self.assertEqual(results[0][:2], [True, "probably"])
        v.navigation_committed("http://example.test/last", 3)
        self.assertGreater(timed(v), 0.3)
        # a command waits for the page: a lease from then on
        v = Viewer("demo", "http://example.test/", [800, 600], lease=0.5)
        v.observer = Commands()
        v.observer.need = "waiting"
        took = timed(v)
        self.assertGreater(took, 0.4)
        self.assertLess(took, 3)
        # a command's own turn asks: no wait, and a later query still waits for the viewer
        v = Viewer("demo", "http://example.test/", [800, 600])
        v.observer = Commands()
        v.observer.need = "now"
        self.assertLess(timed(v), 0.1)
        self.assertTrue(v.viewer_expected)
        # a viewer that attaches while a command waits is asked
        v = Viewer("demo", "http://example.test/", [800, 600], lease=5)
        v.observer = Commands()
        v.observer.need = "waiting"
        thread = threading.Thread(target=lambda: results.append(ask(v)))
        thread.start()
        thread.join(0.3)
        self.assertTrue(thread.is_alive())
        session = v.attach([800, 600])["session"]
        v.media_type_reply(session, v.poll(session, 0)["mediaType"]["id"], [True, "maybe"])
        thread.join(1)
        self.assertEqual(results[1][:2], [True, "maybe"])

    def test_media_capabilities_and_event_epochs(self):
        v = Viewer("demo", "http://example.test/", [800, 600])
        session = v.attach([800, 600])["session"]
        results = []
        thread = threading.Thread(target=lambda: results.append(v.media_type({"type":"video/mp4"})))
        thread.start()
        query = v.poll(session, 0)["mediaType"]  # no DOM/snapshot ack required
        v.media_type_reply(session, query["id"], [True, "probably"])
        thread.join(1); self.assertFalse(thread.is_alive())
        self.assertEqual(results[0]["ok"][:2], [True, "probably"])
        epoch = v.media_epoch
        event = {"k":"sb", "sb":1, "n":1, "buffered":[[0,4]], "dur":4, "error":None}
        v.media_input(session, epoch, [event])
        state = v.wait({"now":0,"busy":True})["ok"]
        self.assertEqual(state["media"], [event]); self.assertEqual(state["mediaBackend"], {"epoch":epoch,"attached":True})
        self.assertEqual(v.wait({"now":0,"busy":True})["ok"]["media"], [])
        v.detach(session)
        with self.assertRaises(ValueError): v.media_input(session, epoch, [event])
        self.assertEqual(v.media_type({"type":"video/mp4"})["ok"][:2], [False, ""])

    def test_media_timeout_replacement_and_bounded_events(self):
        v = Viewer("demo", "http://example.test/", [800, 600])
        session = v.attach([800, 600])["session"]
        self.assertEqual(v.media_type({"type":"video/mp4"}, timeout=.01)["ok"][:2], [False, ""])
        self.assertIsNone(v.session)
        with self.assertRaises(ValueError): v.media_type_reply(session, 1, [True,"probably"])
        session = v.attach([800, 600])["session"]
        results = []
        thread = threading.Thread(target=lambda: results.append(v.media_type({"type":"audio/mp4"})))
        thread.start(); query = v.poll(session, 0)["mediaType"]
        other = v.attach([800, 600])["session"]
        thread.join(1); self.assertFalse(thread.is_alive())
        self.assertEqual(results[0]["ok"][:2], [False, ""])
        with self.assertRaises(ValueError): v.media_type_reply(session, query["id"], [True,"probably"])
        epoch = v.media_epoch
        for _ in range(4): v.media_input(other, epoch, [{"k":"play","p":1,"ok":True}]*256)
        with self.assertRaises(ValueError): v.media_input(other, epoch, [{"k":"play","p":2,"ok":True}])
        self.assertGreater(v.media_epoch, epoch); self.assertEqual(v.media_events, [])
        self.assertEqual(v.media_input(other, epoch, []), {"stale": True})
        self.assertTrue(v.snapshot_needed)

    def test_media_journal_overflow_resets_backend(self):
        v = Viewer("demo", "http://example.test/", [800, 600], max_batches=1)
        session = v.attach([800, 600])["session"]
        v.publish([["c",0,[]]],session)
        v.publish([["d",1,"fills the one update"]])
        epoch = v.media_epoch
        v.publish([["m",{"o":"append","b64":"AAAA"}]])
        self.assertGreater(v.media_epoch,epoch)
        self.assertFalse(v.journal); self.assertTrue(v.snapshot_needed)


class MediaResources(unittest.TestCase):
    """GAPS B172: /media/<handle> against a stand-in for the API process's `media` op."""
    DATA = bytes(range(256)) * 200

    def setUp(self):
        import http_viewer
        self.module = http_viewer
        self.saved = {k: getattr(http_viewer, k) for k in ("MEDIA_CHUNK", "MAX_RESOURCES", "MAX_RESOURCE_ONE")}
        http_viewer.MEDIA_CHUNK = 4096
        self.viewer = Viewer("demo", "http://example.test/", [800, 600])
        self.service = Service("127.0.0.1:0", self.viewer).start()
        self.calls = []
        self.on_call = None
        self.viewer.media_fetch = self.fetch

    def tearDown(self):
        self.service.close()
        for k, v in self.saved.items():
            setattr(self.module, k, v)

    def fetch(self, entry, rng):
        self.calls.append((entry["url"], rng, entry.get("site"), entry.get("origin")))
        if self.on_call:
            self.on_call(len(self.calls))
        if entry["url"].endswith("/cors"):
            return {"err": "TypeError: NetworkError when attempting to fetch resource. (CORS)"}
        if entry["url"].endswith("/missing"):
            return {"ok": {"status": 404, "headers": [], "bodyBase64": ""}}
        data, total = self.DATA, len(self.DATA)
        if entry["url"].endswith("/plain"):
            return {"ok": {"status": 200, "headers": [["content-type", "video/mp4"]], "bodyBase64": base64.b64encode(data).decode()}}
        a, b = rng[len("bytes="):].split("-")
        if not a:
            a, b = total - int(b), total - 1
        a, b = int(a), min(int(b), total - 1)
        if a >= total:
            return {"ok": {"status": 416, "headers": [["content-range", f"bytes */{total}"]], "bodyBase64": ""}}
        return {"ok": {"status": 206, "headers": [["content-type", "video/mp4"], ["content-range", f"bytes {a}-{b}/{total}"]],
                       "bodyBase64": base64.b64encode(data[a:b + 1]).decode()}}

    def register(self, url, **extra):
        r = self.viewer.media_resource(dict({"url": url, "kind": "video", "origin": "https://site.test"}, **extra),
                                       {"site": "https://site.test", "top": "https://site.test", "doc": None})
        self.assertIn("ok", r, r)
        self.assertTrue(r["ok"]["url"].startswith(self.service.origin + "/media/"))
        return r["ok"]

    def get(self, url, rng=None):
        req = Request(url, headers={"Range": rng} if rng else {})
        try:
            with urlopen(req, timeout=10) as response:
                return response.status, dict(response.headers), response.read()
        except HTTPError as e:
            with e:
                return e.code, dict(e.headers), e.read()

    def test_ranges_stream_in_chunks_through_the_api_process(self):
        res = self.register("https://site.test/v.mp4")
        self.assertEqual(self.get(res["url"], "bytes=0-")[0], 409)  # no viewer attached
        self.assertEqual(self.calls, [])
        self.viewer.attach([800, 600])
        status, headers, body = self.get(res["url"], "bytes=100-")
        self.assertEqual((status, headers["Content-Range"], headers["Accept-Ranges"]), (206, "bytes 100-51199/51200", "bytes"))
        self.assertEqual(body, self.DATA[100:])
        self.assertEqual(len(self.calls), 13)  # 51100 bytes in 4096-byte API requests
        self.assertEqual(self.calls[0][1:], ("bytes=100-4195", "https://site.test", "https://site.test"))
        self.assertEqual(self.calls[1][1], "bytes=4196-8291")
        status, headers, body = self.get(res["url"], "bytes=10-19")
        self.assertEqual((status, headers["Content-Range"], body), (206, "bytes 10-19/51200", self.DATA[10:20]))
        self.assertEqual(self.get(res["url"], "bytes=-10")[2], self.DATA[-10:])
        status, headers, body = self.get(res["url"])
        self.assertEqual((status, "Content-Range" in headers, body), (200, False, self.DATA))
        status, headers, _ = self.get(res["url"], "bytes=60000-")
        self.assertEqual((status, headers["Content-Range"]), (416, "bytes */51200"))
        self.assertEqual(self.get(self.service.origin + "/media/nosuchhandle", "bytes=0-")[0], 404)
        self.assertEqual(self.get(self.register("https://other.test/cors", crossOrigin="anonymous")["url"], "bytes=0-")[0], 502)
        self.assertEqual(self.get(self.register("https://site.test/missing")["url"], "bytes=0-")[0], 404)
        self.viewer.media_resource({"release": [res["handle"]]}, {})
        self.assertEqual(self.get(res["url"], "bytes=0-")[0], 404)
        self.assertGreater(self.viewer.stats["media_resource_chunks"], 13)

    def test_blobs_and_servers_that_ignore_range_are_held(self):
        self.viewer.attach([800, 600])
        blob = self.register("blob:https://site.test/1", b64=base64.b64encode(b"0123456789").decode(), type="video/webm")
        status, headers, body = self.get(blob["url"], "bytes=5-")
        self.assertEqual((status, headers["Content-Type"], headers["Content-Range"], body), (206, "video/webm", "bytes 5-9/10", b"56789"))
        self.assertEqual(self.calls, [])
        self.assertEqual(self.viewer.resource_bytes, 10)
        plain = self.register("https://site.test/plain")
        self.assertEqual(self.get(plain["url"], "bytes=10-19")[2], self.DATA[10:20])
        self.assertEqual(self.get(plain["url"], "bytes=20-29")[2], self.DATA[20:30])
        self.assertEqual(len(self.calls), 1)  # the whole answer is kept
        self.assertEqual(self.viewer.resource_bytes, 10 + len(self.DATA))
        self.viewer.media_resource({"release": [blob["handle"], plain["handle"]]}, {})
        self.assertEqual(self.viewer.resource_bytes, 0)

    def test_detach_cancels_a_stream_and_bounds(self):
        res = self.register("https://site.test/v.mp4")
        session = self.viewer.attach([800, 600])["session"]
        self.on_call = lambda n: n == 3 and self.viewer.detach(session)
        try:
            status, _, body = self.get(res["url"], "bytes=0-")
        except Exception:
            body = b""  # the connection closed short of its Content-Length
        self.assertLess(len(body), len(self.DATA))
        self.assertEqual(len(self.calls), 3)  # nothing fetched once the viewer went
        self.assertEqual(self.viewer.stats["media_resource_cancels"], 1)
        self.on_call = None
        self.module.MAX_RESOURCE_ONE = 4
        self.assertIn("err", self.viewer.media_resource({"url": "blob:x", "b64": base64.b64encode(b"12345").decode()}, {}))
        self.module.MAX_RESOURCES = len(self.viewer.resources) + 1
        self.register("https://site.test/a")
        self.assertIn("err", self.viewer.media_resource({"url": "https://site.test/b"}, {}))
        self.assertIn("err", self.viewer.media_resource({"url": "javascript:alert(1)"}, {}))
        self.viewer.attach([800, 600])
        self.viewer.streams = threading.BoundedSemaphore(1)
        self.viewer.streams.acquire()
        self.assertEqual(self.get(res["url"], "bytes=0-")[0], 503)


class WindowOpenFailure(unittest.TestCase):
    def test_open_out_of_descriptors(self):
        """B365: a window.open whose process cannot be made (EMFILE) gets an error, as a blocked
        popup does, keeps no descriptor and no window record, and raises nothing in the driver."""
        import errno, types
        from unittest import mock
        import viewer_windows
        out = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, out, True)
        windows = viewer_windows.Windows(out, "/nonexistent.py", "demo", os.path.join(out, "store"), lambda *a: None, lambda: None, lambda: ["http://localhost:1", None], lambda place: None)
        rt = types.SimpleNamespace(origin="http://localhost:1", doc=None)
        emfile = OSError(errno.EMFILE, "Too many open files")
        with mock.patch.dict(os.environ, VIEWER_HTTP="127.0.0.1:0"), mock.patch.object(viewer_windows.subprocess, "Popen", side_effect=emfile):
            before = len(os.listdir("/proc/self/fd"))
            reply = windows.open(rt, {"url": "http://localhost:1/x", "user": True}, "http://localhost")
            self.assertEqual(len(os.listdir("/proc/self/fd")), before)
        self.assertIn("Too many open files", reply.get("err", ""))
        self.assertEqual(windows.children, {})


class FrameAdRules(unittest.TestCase):
    """Task ded77: the ad pilot's rule file (bench/frame_ad_rules.py) and its launch checks."""

    def test_parse(self):
        import frame_ad_rules
        rules = frame_ad_rules.parse(json.dumps({"rules": [{"id": "a", "host": "ads.example"},
                                                           {"id": "b", "host": "127.0.0.1", "path": "/ads/"}]}))
        self.assertEqual(rules, [{"id": "a", "host": "ads.example", "path": None}, {"id": "b", "host": "127.0.0.1", "path": "/ads/"}])
        bad = [None, [], {"rules": []}, {"rules": [{}]}, {"rules": [{"id": "a"}]}, {"rules": [], "x": 1},
               {"rules": [{"id": "a", "host": "Ads.example"}]}, {"rules": [{"id": "a", "host": "*.ads.example"}]},
               {"rules": [{"id": "a", "host": "https://ads.example"}]}, {"rules": [{"id": "a", "host": "ads.example:443"}]},
               {"rules": [{"id": "a", "host": "ads.example."}]}, {"rules": [{"id": "a", "host": "ads.example", "path": "ads"}]},
               {"rules": [{"id": "a", "host": "ads.example", "path": "/a?b"}]}, {"rules": [{"id": "a", "host": "ads.example", "x": 1}]},
               {"rules": [{"id": "a", "host": "x.example"}, {"id": "a", "host": "y.example"}]}, {"rules": [{"id": "", "host": "x.example"}]}]
        for data in bad:
            with self.assertRaises(ValueError, msg=data):
                frame_ad_rules.parse(json.dumps(data))
        with self.assertRaises(ValueError):
            frame_ad_rules.parse("{")

    def test_launch_refuses_a_bad_file(self):
        with tempfile.TemporaryDirectory(prefix="mrt-ad-rules-") as tmp:
            path = Path(tmp) / "rules.json"
            path.write_text(json.dumps({"rules": [{"id": "a", "host": "*.ads.example"}]}))
            view = subprocess.run([sys.executable, str(HERE.parent / "tools/view.py"), "--frame-ad-rules", str(path), "https://example.com/"],
                                  capture_output=True, text=True, timeout=30, env=dict(os.environ, XDG_DATA_HOME=tmp, XDG_CACHE_HOME=tmp))
            self.assertEqual(view.returncode, 1, view.stdout + view.stderr)
            self.assertIn("Invalid --frame-ad-rules", view.stderr)
            # the driver: only with the standalone viewer, and the file must be good
            env = {k: v for k, v in os.environ.items() if k not in ("VIEWER_HTTP",)}
            driver = subprocess.run([sys.executable, "-S", str(HERE / "mini_realsites.py")], capture_output=True, text=True, timeout=30,
                                    env=dict(env, VIEWER_FRAME_AD_RULES=str(path), NO_FIREFOX="1", ONLY="none"))
            self.assertNotEqual(driver.returncode, 0)
            self.assertIn("VIEWER_FRAME_AD_RULES needs VIEWER_HTTP", driver.stderr)


class Runtime(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="mrt-http-viewer-")
        self.root = Path(self.tmp.name)
        self.proc = None

        runtime = self
        self.css_requested = threading.Event()
        self.css_release = threading.Event()

        self.media_requests = []
        # (task 2b7f7) media-held.mp4's requests, each held until media_release
        self.media_held = []
        self.media_release = threading.Event()
        # (task a5bfb) media-long.mp4: 6.5 MiB, read by the viewer in 1 MiB chunks
        self.media_long = bytes(range(256)) * (26 * 1024)
        # (task f2ecb) what page-transition.html logged, or navigation-api.html, for the tests that open them
        self.transitions = page_transition.Log("navigation-api" if "navigation_api" in self._testMethodName else "page-transition")
        # the navigation test's document requests, as its server saw them
        self.nav_requests = []
        self.release_held = threading.Event()
        self.slow_requested = threading.Event()
        self.slow_cookies = []
        # (B218) the runtime's requests for slow-image.gif wait for image_release
        self.image_requested = threading.Event()
        self.image_release = threading.Event()
        # (B222) and its beacon to /slow-beacon waits for beacon_release
        self.beacon_requested = threading.Event()
        self.beacon_release = threading.Event()
        # (B222) who asked for detached-image.gif, in order: "runtime" or "viewer"
        self.detached_requests = []
        # (B229) corp-image.png's requests: who asked ("runtime" for the runtime's and the API
        # process's, "viewer"), the query and the headers that matter
        self.corp_requests = []
        # (B410) refused-style.css's requests: the query, who asked ("runtime" or "viewer") and its Sec-Fetch-Site
        self.style_requests = []
        # (task c6e96) the <base href> fixture's requests: (who asked, "runtime" or "viewer", path)
        self.base_requests = []
        # (B201) the cross-origin frame fixtures' document requests: path, host and the headers that matter
        self.xsite_requests = []
        # (task 6ba8a) the proxy-resources fixture's resource requests, on either server: path, host,
        # who asked ("runtime" for the runtime's and the API process's, "viewer") and the headers that matter
        self.proxy_requests = []
        # (task ded77) frame-ads.html's frame documents, as (host, path) in the order they came
        self.ad_requests = []
        # (task 8b043) direct-ws.html's connections by tag: when the request came, when its 101 went,
        # how it ended ("close CODE" from the client, "server close", "eof"), the Cookie it sent; and
        # /ws/probe's request times (monotonic seconds)
        self.ws_log = {}
        self.ws_probes = {}

        class Quiet(http.server.SimpleHTTPRequestHandler):
            def navigation(self, body=b""):
                """The navigation fixtures (test_navigation*): their documents, each request recorded"""
                url = urlsplit(self.path)
                query = parse_qs(url.query)
                runtime.nav_requests.append({"method": self.command, "path": self.path, "host": self.headers.get("Host"), "body": body.decode(),
                                             **{k: self.headers.get(k) for k in ("Cookie", "Referer", "Origin", "Content-Type", "Sec-Fetch-Dest",
                                                                                  "Sec-Fetch-Mode", "Sec-Fetch-Site", "Sec-Fetch-User", "Upgrade-Insecure-Requests", "Accept")}})
                def send(code, data=b"", kind="text/html; charset=utf-8", extra=()):
                    self.send_response(code)
                    for k, v in extra:
                        self.send_header(k, v)
                    if code not in (204, 205):
                        self.send_header("Content-Type", kind)
                    self.send_header("Content-Length", str(len(data)))
                    self.end_headers()
                    self.wfile.write(data)
                if url.path == "/nav-start":
                    send(200, (HERE / "http-viewer" / "nav-start.html").read_bytes(),
                         extra=[("Set-Cookie", "strict=1; SameSite=Strict; Path=/"), ("Set-Cookie", "lax=1; SameSite=Lax; Path=/")])
                elif url.path == "/nav-form-echo":
                    # (task 13437) form-target.html's frames: the request, told to the page
                    send(200, f"<!doctype html><p>{self.command}</p><script>parent.postMessage({json.dumps(f'{self.command} {url.query} [{body.decode()}]')}, '*')</script>".encode())
                elif url.path == "/nav-post-start":
                    send(200, b"""<!doctype html><button id="go">Continue</button><script>
                    document.querySelector("#go").onclick = () => {
                      const form = document.createElement("form");
                      form.method = "post";
                      form.action = "/nav-post-first";
                      const input = document.createElement("input");
                      input.type = "hidden";
                      input.name = "sample";
                      input.value = "a+b/c=";
                      form.append(input);
                      document.body.append(form);
                      form.submit();
                    };
                    </script>""")
                elif url.path == "/nav-post-first":
                    send(307, extra=[("Location", "/nav-post-second"),
                                     ("Set-Cookie", "stage=first; HttpOnly; Path=/")])
                elif url.path == "/nav-post-second":
                    send(301, extra=[("Location", "/nav-echo?step=done"),
                                     ("Set-Cookie", "stage=second; HttpOnly; Path=/")])
                elif url.path == "/nav-session-start":
                    other = f"http://localhost:{runtime.server2.server_port}"
                    send(200, ("""<!doctype html><button id="go">Continue</button><script>
                    document.querySelector("#go").onclick = async () => {
                      const target = "%s";
                      const response = await fetch(target + "/nav-session-create",
                        {method: "POST", credentials: "include"});
                      if (response.ok) location.href = target + "/nav-session-next#/?" +
                        new URLSearchParams({state: "a+b/c="});
                    };
                    </script>""" % other).encode())
                elif url.path == "/nav-session-create":
                    send(200, extra=[("Access-Control-Allow-Origin", f"http://localhost:{runtime.server.server_port}"),
                                     ("Access-Control-Allow-Credentials", "true"),
                                     ("Set-Cookie", "sid=fresh; Path=/; HttpOnly; SameSite=Strict")])
                elif url.path == "/nav-session-next":
                    send(200, b"""<!doctype html><p id="state">waiting</p><script>
                    fetch("/nav-session-check", {method: "POST", body: location.hash}).then(() => {
                      document.querySelector("#state").textContent = "done";
                    });
                    </script>""")
                elif url.path == "/nav-session-check":
                    send(200)
                elif url.path == "/nav-slow-login":
                    # (task b9351) a login request that answers after the 5 s of transient user
                    # activation its click gave, as Schwab's login POST did in the viewer
                    time.sleep(5.5)
                    send(200, b"ok", "text/plain")
                elif url.path == "/nav-echo":
                    page = (HERE / "http-viewer" / "nav-echo.html").read_text().replace("@PORT@", str(runtime.server.server_port))
                    page = page.replace("@ENCTYPE@", query.get("enctype", ["application/x-www-form-urlencoded"])[0])
                    send(200, page.replace("@REQUIRED@", "required" if query.get("required") else "").encode())
                elif url.path == "/nav-startup":
                    step = query.get("step", ["one"])[0]
                    target = {"one": "/nav-startup?step=two", "two": "/nav-echo?step=startup-final", "bad": "/nav-json"}[step]
                    send(200, ("<!doctype html><meta charset=utf-8><p id=state>startup-" + step +
                        "</p><button id=increment>Count</button><output id=count>0</output><script>" +
                        "sessionStorage.setItem('k', (sessionStorage.getItem('k') || '') + '+' + " + json.dumps(step) + ");" +
                        "location.replace(" + json.dumps(target) + ");" +
                        "let count=0;document.getElementById('increment').onclick=()=>{document.getElementById('count').textContent=String(++count)};" +
                        "</script>").encode())
                elif url.path == "/nav-early":
                    # (GAPS B444) location.href set with no user activation by an inline script
                    # while the document parses, by its load handler, or in a task after its load;
                    # a GET form submitted by an inline script while the document parses (the
                    # scripts of the Firefox side, tools/location-before-load-e08bf.py)
                    at = query.get("at", ["parse"])[0]
                    go = "location.href = '/nav-echo?step=early-" + at + "';"
                    run = {"parse": go, "load": "onload = () => { " + go + " };",
                           "late": "onload = () => setTimeout(() => { " + go + " }, 0);",
                           "form": "document.getElementById('f').submit();"}[at]
                    form = "<form id=f action=/nav-echo><input type=hidden name=step value=early-form></form>" if at == "form" else ""
                    send(200, ("<!doctype html><p id=state>early</p>" + form + "<script>" + run + "</script>").encode())
                elif url.path == "/nav-empty":
                    # Opened from the load event, once the parser is done: a document.open() from
                    # the inline script itself is a no-op (an active parser running a script,
                    # Document::Open step 5), so it would leave the page as parsed. The listener
                    # is `once`: document.close fires load again, and the runtime does not yet erase
                    # the window's listeners at document.open as Firefox does (steps 9 and 10, GAPS
                    # B342), so it would open the recovered document again.
                    script = "addEventListener('load',()=>{document.open();"
                    if query.get("recover"):
                        document = ('<!doctype html><button id="recovered">Recovered</button><output id="count">0</output>'
                                    '<script>let n=0;document.getElementById("recovered").onclick=()=>'
                                    '{document.getElementById("count").textContent=String(++n)};</script>')
                        script += "setTimeout(()=>{document.write(" + json.dumps(document).replace("</script>", "<\\/script>") + ");document.close();},2500);"
                    script += "},{once:true});"
                    send(200, ("<!doctype html><script>" + script + "</script>").encode())
                elif url.path == "/nav-encoded":
                    # (task dd4fa) a page in windows-1252, whose URLs have a character in their query
                    send(200, """<!doctype html><title>Encoded</title><p id="state">encoded</p>
                    <link id="sheet" rel="stylesheet" href="/nav-encoded-res?sheet=\u00e9"><img id="img" src="/nav-encoded-res?img=\u00e9">
                    <img id="set" srcset="/nav-encoded-res?one=\u00e9 1x, /nav-encoded-res?two=%E9 2x">
                    <a id="link" href="/nav-win-child?step=link&q=\u00e9">Link</a> <button id="open">Open</button>
                    <script>document.getElementById("open").onclick = () => { window.open("/nav-win-child?step=open&q=\u00e9", "_blank"); };</script>
                    """.encode("cp1252"), "text/html; charset=windows-1252")
                elif url.path == "/nav-encoded-res":
                    send(200, b"", "text/css")
                elif url.path in ("/nav-win-start", "/nav-win-child", "/nav-win-frame", "/nav-win-far", "/nav-win-navigate", "/nav-win-initiator", "/nav-win-disown", "/nav-win-opener", "/nav-win-chain", "/nav-win-history", "/nav-win-named", "/nav-win-noopener", "/nav-win-name", "/nav-win-post", "/nav-redirect-referer"):
                    if query.get("step") == ["hold"]:
                        # (an image that keeps its document loading, until the test ends)
                        runtime.release_held.wait()
                        self.close_connection = True
                        return True
                    extra = [("Set-Cookie", f"set-{query['call'][0]}-{kind}=1; Path=/{more}")
                             for kind, more in (("strict", "; SameSite=Strict"), ("lax", "; SameSite=Lax"), ("unset", ""))
                             ] if url.path == "/nav-win-initiator" and query.get("step") == ["moved"] else ()
                    if url.path == "/nav-win-post" and query.get("kind") == ["port"]:
                        extra = [("Referrer-Policy", "no-referrer")]
                    if url.path == "/nav-win-initiator" and query.get("step") == ["again"]:
                        extra = [("Cache-Control", "no-store")]    # (so that Back asks the server)
                    send(200, (HERE / "http-viewer" / (url.path[1:] + ".html")).read_bytes(), extra=extra)
                elif url.path == "/nav-frame-jar":
                    extra = [("Set-Cookie", f"set-{query['call'][0]}-{kind}=1; Path=/{more}")
                             for kind, more in (("strict", "; SameSite=Strict"), ("lax", "; SameSite=Lax"), ("unset", ""))
                             ] if query.get("step") == ["doc"] else ()
                    send(200, (HERE / "http-viewer" / "nav-frame-jar.html").read_bytes(), extra=extra)
                elif url.path == "/nav-frame-home":
                    # (no-store: so that Back asks the server)
                    send(200, (HERE / "http-viewer" / "nav-frame-home.html").read_bytes(), extra=[("Cache-Control", "no-store")])
                elif url.path == "/nav-big":
                    # (task b8ab4) a 4 MiB document, mostly one comment: its bytes, not its parse, cost
                    send(200, b"<!doctype html><meta charset=utf-8><!--" + b"x" * (4 << 20) +
                         b"--><p id=state>big</p><a id=again href=/nav-big>Again</a>")
                elif url.path == "/nav-redirect":
                    send(302, extra=[("Location", query["to"][0])] + [("Referrer-Policy", p) for p in query.get("policy", ())])
                elif url.path == "/nav-nocontent":
                    send(204)
                elif url.path == "/nav-json":
                    send(200, b"{}", "application/json")
                elif url.path == "/nav-env":
                    # (task 3ff29) a document with CSP Trusted Types directives, a worker, a frame of
                    # another site (a frame runtime) and a link to a cross-origin isolated document
                    send(200, ("<!doctype html><meta charset=utf-8>"
                               "<meta http-equiv=Content-Security-Policy content=\"trusted-types one two\">"
                               "<p id=state>env-page</p><a id=next href=/nav-env-isolated>Isolated</a>"
                               f"<iframe id=frame src=http://127.0.0.1:{runtime.server.server_port}/nav-env-frame width=320 height=160></iframe>"
                               "<script>const w = new Worker(URL.createObjectURL(new Blob(['postMessage([navigator.userAgent, isSecureContext])'])));"
                               "const seen = Promise.all([new Promise(r => { w.onmessage = e => r(e.data[1]); }),"
                               " new Promise(r => document.getElementById('frame').addEventListener('load', r))]);"
                               "seen.then(([secure]) => { document.getElementById('state').textContent = 'env-page ' + secure; });"
                               "</script>").encode())
                elif url.path == "/nav-env-frame":
                    send(200, b"<!doctype html><meta charset=utf-8><p id=frame-state>frame</p>")
                elif url.path == "/nav-env-isolated":
                    send(200, b"<!doctype html><meta charset=utf-8><p id=state>isolated</p>",
                         extra=[("Cross-Origin-Opener-Policy", "same-origin"), ("Cross-Origin-Embedder-Policy", "require-corp")])
                else:
                    return False
                return True

            def page_transition(self, body=b""):
                """Whether the request was for the page of self.transitions, which this then answered"""
                if (answer := runtime.transitions.answer(self.path, body)) is None:
                    return False
                status, headers, data = answer
                self.send_response(status)
                for k, v in {**headers, "Content-Length": str(len(data))}.items():
                    self.send_header(k, v)
                self.end_headers()
                self.wfile.write(data)
                return True

            def do_POST(self):
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
                if self.path == "/slow-beacon":
                    runtime.beacon_requested.set()
                    runtime.beacon_release.wait(10)
                    self.send_response(204); self.end_headers()
                    return
                if not self.navigation(body) and not self.page_transition(body):
                    self.send_response(405); self.send_header("Content-Length", "0"); self.end_headers()

            def websocket(self):
                """(task 8b043) direct-ws.html's server: /ws/echo?tag=T[&held=MS] (a WebSocket that
                echoes, closes 4001 on "bye" and sets ws_T=1; held: its 101 that much later),
                /ws/refuse (404), /ws/log (runtime.ws_log as JSON), /ws/probe?n=N (its time recorded)"""
                url = urlsplit(self.path)
                query = {k: v[0] for k, v in parse_qs(url.query).items()}
                def reply(data, kind="application/json"):
                    self.send_response(200); self.send_header("Content-Type", kind)
                    self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)
                if url.path == "/ws/log":
                    return reply(json.dumps(runtime.ws_log).encode())
                if url.path == "/ws/probe":
                    runtime.ws_probes[query.get("n")] = time.monotonic()
                    return reply(b"ok", "text/plain")
                if url.path != "/ws/echo" or self.headers.get("Upgrade", "").lower() != "websocket":
                    self.send_response(404); self.send_header("Content-Length", "0"); self.end_headers()
                    return
                tag = query.get("tag", "")
                record = runtime.ws_log[tag] = {"came": time.monotonic(), "cookie": self.headers.get("Cookie")}
                time.sleep(int(query.get("held", 0)) / 1000)
                key = self.headers.get("Sec-WebSocket-Key", "")
                accept = base64.b64encode(hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest()).decode()
                self.send_response(101); self.send_header("Upgrade", "websocket"); self.send_header("Connection", "Upgrade")
                self.send_header("Sec-WebSocket-Accept", accept); self.send_header("Set-Cookie", f"ws_{tag}=1; Path=/")
                if "chat" in self.headers.get("Sec-WebSocket-Protocol", ""):
                    self.send_header("Sec-WebSocket-Protocol", "chat")
                self.end_headers(); self.wfile.flush()
                record["opened"] = time.monotonic()
                self.close_connection = True
                conn = self.connection
                conn.settimeout(30)
                def read(n):
                    data = b""
                    while len(data) < n:
                        chunk = conn.recv(n - len(data))
                        if not chunk:
                            raise EOFError
                        data += chunk
                    return data
                def send(opcode, payload):
                    head = bytes([0x80 | opcode, len(payload)]) if len(payload) < 126 else bytes([0x80 | opcode, 126]) + len(payload).to_bytes(2, "big")
                    conn.sendall(head + payload)
                try:
                    while True:
                        b0, b1 = read(2)
                        n = b1 & 0x7f
                        n = int.from_bytes(read(2), "big") if n == 126 else int.from_bytes(read(8), "big") if n == 127 else n
                        mask = read(4) if b1 & 0x80 else b"\0\0\0\0"
                        data = bytes(c ^ mask[i % 4] for i, c in enumerate(read(n)))
                        opcode = b0 & 0x0f
                        if opcode == 0x8:
                            record["end"] = "close " + str(int.from_bytes(data[:2], "big") if len(data) >= 2 else 1005)
                            send(0x8, data[:2])
                            return
                        if opcode == 0x1 and data == b"bye":
                            record["end"] = "server close"
                            send(0x8, (4001).to_bytes(2, "big") + b"server bye")
                            read(2)
                            return
                        if opcode in (0x1, 0x2):
                            send(opcode, data)
                        elif opcode == 0x9:
                            send(0xA, data)
                except (EOFError, OSError):
                    record.setdefault("end", "eof")

            def proxy_resource(self):
                """(task 6ba8a) proxy-resources.html and its resources on both servers, each recorded"""
                path = self.path.split("?")[0]
                if path == "/proxy-resources.html":
                    data = (HERE / "http-viewer" / "proxy-resources.html").read_text()
                    data = data.replace("@PORT2@", str(runtime.server2.server_port if runtime.server2 else 0))
                    data = data.replace("@LINKPORT@", str(runtime.link_port)).encode()
                    self.send_response(200); self.send_header("Content-Type", "text/html; charset=utf-8")
                    self.send_header("Set-Cookie", "proxyauth=page; Path=/; SameSite=Lax")
                    self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)
                    return
                runtime.proxy_requests.append(dict({k: self.headers.get(k) for k in ("Cookie", "Referer", "Origin", "Accept", "Sec-Fetch-Dest", "Sec-Fetch-Mode", "Sec-Fetch-Site")},
                                                   path=self.path, host=self.headers.get("Host"),
                                                   by="runtime" if "MiniRuntime/" in self.headers.get("User-Agent", "") else "viewer"))
                name = path[len("/proxy-res/"):]
                extra = []
                if name == "main.css":
                    data, kind = (b'@import "imported2.css";\n@font-face { font-family: ProxyFont; src: url(font.ttf) format("truetype"); }\n'
                                  b'#box { background: url(img.png?main) no-repeat; width: 60px; height: 40px; }\n'), "text/css"
                elif name == "imported.css":
                    data, kind = b"#imported { width: 123px; height: 4px; background: url(img.png?imported); }\n", "text/css"
                elif name == "imported2.css":
                    data, kind = b"#imported2 { width: 77px; height: 4px; }\n", "text/css"
                elif name == "img.png":
                    data, kind = (HERE / "http-viewer" / "corp-image.png").read_bytes(), "image/png"
                elif name == "font.ttf":
                    # (a font of another origin needs CORS, as in Firefox)
                    data, kind = Path("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf").read_bytes(), "font/ttf"
                    extra.append(("Access-Control-Allow-Origin", "*"))
                elif name == "child.html":
                    # a frame of the page's origin: a relative image and one of the other origin
                    port2 = runtime.server2.server_port if runtime.server2 else 0
                    data = (f'<!doctype html><img id="framerel" src="img.png?framerel">'
                            f'<img id="frameimg" src="http://127.0.0.1:{port2}/proxy-res/img.png?frame">'
                            f'<a id="framelnk" href="http://b437-frame.test:{runtime.link_port}/frame">Frame link</a>').encode()
                    kind = "text/html; charset=utf-8"
                elif name == "xframe.html":
                    # (GAPS B439) a frame of another site that writes two child frames: one with
                    # document.write into about:blank, one with srcdoc; each with a link to a host by
                    # a scheme-relative URL, a "#" link, a relative stylesheet and a relative image
                    def inner(n):
                        return (f'<!doctype html><link rel="stylesheet" href="xstyle.css?{n}"><div id="{n}box"></div>'
                                f'<a id="{n}lnk" href="//b439-{n}.test:{runtime.link_port}/x">Written link</a> <a id="{n}hash" href="#">Top</a>'
                                f'<img id="{n}img" src="img.png?{n}">')
                    data = ('<!doctype html><p id="xf">Other site</p><script>'
                            'const w = document.createElement("iframe"); w.id = "written"; w.width = 280; w.height = 80; document.body.append(w);'
                            f'w.contentDocument.open(); w.contentDocument.write({json.dumps(inner("write"))}); w.contentDocument.close();'
                            'const s = document.createElement("iframe"); s.id = "sdoc"; s.width = 280; s.height = 80;'
                            f's.srcdoc = {json.dumps(inner("srcdoc"))}; document.body.append(s);'
                            'console.log("XFRAME_READY " + w.contentDocument.baseURI + " " + w.contentDocument.getElementById("writeimg").src);</script>').encode()
                    kind = "text/html; charset=utf-8"
                elif name == "xstyle.css":
                    data, kind = b"div[id$=box] { width: 91px; height: 40px; background: url(img.png?xcss) no-repeat; }\n", "text/css"
                elif name == "v.mp4":
                    data, kind = (HERE / "bridge-cases" / "media-plain.mp4").read_bytes(), "video/mp4"
                else:
                    self.send_response(404); self.send_header("Content-Length", "0"); self.end_headers()
                    return
                self.send_response(200); self.send_header("Content-Type", kind); self.send_header("Cache-Control", "no-store")
                for k, v in extra:
                    self.send_header(k, v)
                self.send_header("Content-Length", str(len(data))); self.end_headers()
                try: self.wfile.write(data)
                except (BrokenPipeError, ConnectionResetError): pass

            def end_headers(self):
                # (task 6ab882f4) language.html's documents: the language their URL asks for
                language = parse_qs(urlsplit(self.path).query).get("language") if "_language" in runtime._testMethodName else None
                if language:
                    self.send_header("Content-Language", language[0])
                super().end_headers()

            def do_GET(self):
                if "base_href" in runtime._testMethodName or runtime._testMethodName == "test_script_integrity":
                    # (task c6e96) every request, with who asked
                    viewer = self.headers.get("Referer", "").startswith("http://127.0.0.1:")
                    runtime.base_requests.append(("viewer" if viewer else "runtime", self.path))
                if self.path.startswith(("/proxy-res/", "/proxy-resources.html")):
                    return self.proxy_resource()
                if self.path.startswith("/module-credentials/"):
                    # (task 913bb8e1) a module: who asked for it with the cookie, for what, and a body from its query; those
                    # under refused/ do not allow credentials
                    url = urlsplit(self.path)
                    runtime.module_requests.append((url.path.split("/", 2)[2], "module=1" in self.headers.get("Cookie", ""), self.headers.get("Sec-Fetch-Dest")))
                    data = unquote(url.query).encode()
                    self.send_response(200); self.send_header("Content-Type", "text/javascript")
                    self.send_header("Access-Control-Allow-Origin", self.headers.get("Origin", "*"))
                    if "/refused/" not in url.path:
                        self.send_header("Access-Control-Allow-Credentials", "true")
                    self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)
                    return
                if self.path.startswith("/nav-") and self.navigation():
                    return
                if self.page_transition():
                    return
                if self.path.startswith("/ws/"):
                    return self.websocket()
                if self.path.startswith(("/ads/", "/widget.html", "/frame-ads")):
                    # (task ded77) the ad pilot's fixtures: every frame document request is recorded
                    runtime.ad_requests.append((self.headers.get("Host"), self.path))
                    name = self.path[1:].split("?")[0] if self.path.startswith("/frame-ads") else "frame-ads-ad.html"
                    data = (HERE / "http-viewer" / name).read_text().replace("@PORT@", str(runtime.server.server_port))
                    data = data.replace("@PORT2@", str(runtime.server2.server_port if runtime.server2 else 0)).encode()
                    self.send_response(200); self.send_header("Content-Type", "text/html; charset=utf-8")
                    self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)
                    return
                if self.path in ("/xsite.html", "/xsite-child.html", "/xsite-child.html?next", "/xsite-same.html", "/xsite-media.html",
                                 "/xsite-media-child.html", "/frame-registry-media.html",
                                 "/xsite-relative-image.html", "/xsite-relative-image-embed.html"):
                    # (B201) the page names both servers' ports; the cross-site child sets a cookie
                    runtime.xsite_requests.append(dict({k: self.headers.get(k) for k in ("Cookie", "Referer", "Sec-Fetch-Dest", "Sec-Fetch-Mode", "Sec-Fetch-Site")},
                                                       path=self.path, host=self.headers.get("Host")))
                    name = self.path[1:].split("?")[0]
                    data = (HERE / "http-viewer" / name).read_text().replace("@PORT@", str(runtime.server.server_port))
                    data = data.replace("@PORT2@", str(runtime.server2.server_port if runtime.server2 else 0)).encode()
                    self.send_response(200); self.send_header("Content-Type", "text/html; charset=utf-8")
                    if name == "xsite-child.html":
                        self.send_header("Set-Cookie", "framed=1; Path=/; SameSite=None")
                    self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)
                    return
                media_file = self.path.rsplit("/", 1)[-1]
                if media_file == "media-held.mp4":
                    # (task 2b7f7) held for a while (less than the media job's 5 s deadline), then
                    # served as media-auth.mp4 is
                    runtime.media_held.append(dict({k: self.headers.get(k) for k in ("Cookie", "Range", "Sec-Fetch-Dest")}, at=time.monotonic()))
                    runtime.media_release.wait(4)
                    media_file = "media-auth.mp4"
                if media_file in ("media-auth.mp4", "media-cors.mp4", "media-long.mp4"):
                    # needs the cookie the page set (in the API process's jar), or (the cross-origin
                    # one) allows CORS; both serve ranges
                    cors = media_file == "media-cors.mp4"
                    runtime.media_requests.append(dict({k: self.headers.get(k) for k in ("Cookie", "Range", "Sec-Fetch-Dest", "Sec-Fetch-Mode", "Referer", "Accept", "Origin")}, path=media_file))
                    if not cors and "mediaauth=page-secret" not in (self.headers.get("Cookie") or ""):
                        self.send_response(403); self.send_header("Content-Length", "0"); self.end_headers()
                        return
                    data = runtime.media_long if media_file == "media-long.mp4" else (HERE / "bridge-cases" / "media-plain.mp4").read_bytes()
                    rng = self.headers.get("Range", "")
                    start, _, end = rng[len("bytes="):].partition("-") if rng.startswith("bytes=") else ("", "", "")
                    if not start:
                        self.send_response(200); self.send_header("Content-Type", "video/mp4")
                        self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)
                        return
                    start, end = int(start), min(int(end) if end else len(data) - 1, len(data) - 1)
                    self.send_response(206); self.send_header("Content-Type", "video/mp4"); self.send_header("Accept-Ranges", "bytes")
                    if cors:
                        self.send_header("Access-Control-Allow-Origin", "*")
                    self.send_header("Content-Range", f"bytes {start}-{end}/{len(data)}")
                    self.send_header("Content-Length", str(end + 1 - start)); self.end_headers(); self.wfile.write(data[start:end + 1])
                    return
                if media_file in ("media-plain.mp4", "media-v.mp4", "media-a.mp4", "media-tone.webm"):
                    data = (HERE / "bridge-cases" / media_file).read_bytes()
                    self.send_response(200); self.send_header("Content-Type", "audio/webm" if media_file.endswith(".webm") else "video/mp4")
                    self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)
                    return
                if self.path.startswith("/slow?"):
                    runtime.slow_requested.set()
                    runtime.slow_cookies.append(self.headers.get("Cookie", ""))
                    self.send_response(200)
                    self.send_header("Content-Type", "text/plain")
                    self.send_header("Set-Cookie", "slowreply=yes; Path=/")
                    self.send_header("Content-Length", "3"); self.end_headers()
                    time.sleep(6.2)  # Headers alone are not whole-body completion.
                    try: self.wfile.write(bytes([255, 0, 65]))
                    except (BrokenPipeError, ConnectionResetError): pass
                    return
                if self.path.startswith(("/slow-image.gif?", "/fetch-pilot-image.gif?")):
                    # A 3x2 GIF. Hold the runtime's slow and replaced image requests.
                    held = self.path.startswith("/slow-image.gif?") or self.path.endswith("?cancel")
                    if held and "MiniRuntime/" in self.headers.get("User-Agent", ""):
                        runtime.image_requested.set()
                        runtime.image_release.wait(10)
                    gif = base64.b64decode("R0lGODlhAwACAIAAAP///wAAACH5BAEAAAAALAAAAAADAAIAAAICjF8AOw==")
                    self.send_response(200); self.send_header("Content-Type", "image/gif")
                    self.send_header("Content-Length", str(len(gif))); self.end_headers()
                    try: self.wfile.write(gif)
                    except (BrokenPipeError, ConnectionResetError): pass
                    return
                if self.path in ("/image-corp.html", "/image-corp-quirks.html", "/canvas-images.html"):
                    # (B229) the page's cookie, for corp-image.png?cookie, from its server
                    data = (HERE / "http-viewer" / self.path[1:]).read_bytes()
                    self.send_response(200); self.send_header("Content-Type", "text/html; charset=utf-8")
                    self.send_header("Set-Cookie", "imgauth=page; Path=/; SameSite=Lax")
                    self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)
                    return
                if self.path.startswith("/refused-style.css?"):
                    # (B410) a stylesheet its server refuses to a request from another origin, as
                    # Discord does, but for ?plain; its images are relative to it
                    query = self.path.partition("?")[2]
                    by = "runtime" if "MiniRuntime/" in self.headers.get("User-Agent", "") else "viewer"
                    runtime.style_requests.append({"query": query, "by": by, "site": self.headers.get("Sec-Fetch-Site")})
                    if query != "plain" and by == "viewer" and self.headers.get("Sec-Fetch-Site") != "same-origin":
                        data = b"<!doctype html><p>Forbidden"
                        self.send_response(403); self.send_header("Content-Type", "text/html")
                    else:
                        # (B412) and a subgrid, which the runtime does not parse but the copy's
                        # Firefox does, and the other ways CSS writes a URL
                        data = (b"#email { width: 414px; }\n#box { background: url(corp-image.png?plain) no-repeat; height: 40px; }\n"
                                b"#grid { display: grid; grid-template-columns: [a] 72px [b] 30px [c] 1fr; }\n"
                                b"#sub { grid-column: a / c; display: grid; grid-template-columns: subgrid; }\n#cell2 { grid-column: 2; }\n"
                                b"/* url(comment.png) */\n#quoted { background-image: url( 'corp-image.png?plain' ), "
                                b"image-set(\"corp-image.png?set\" 1x); --note: \"url(not-a-url)\"; }\n"
                                if query != "plain" else b"#box { color: rgb(0, 128, 0); }\n")
                        self.send_response(200); self.send_header("Content-Type", "text/css")
                    self.send_header("Cache-Control", "no-store")
                    self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)
                    return
                if self.path.startswith("/corp-image.png?"):
                    # (B229) a 60x40 PNG only the page's origin may have (CORP same-origin), but for
                    # ?plain; ?cookie also needs the page's cookie
                    query = self.path.partition("?")[2]
                    runtime.corp_requests.append(dict({k: self.headers.get(k) for k in ("Cookie", "Sec-Fetch-Dest", "Sec-Fetch-Mode", "Accept", "Referer", "Range")},
                                                      query=query, host=self.headers.get("Host"),
                                                      by="runtime" if "MiniRuntime/" in self.headers.get("User-Agent", "") else "viewer"))
                    if query == "cookie" and "imgauth=page" not in (self.headers.get("Cookie") or ""):
                        self.send_response(403); self.send_header("Content-Length", "0"); self.end_headers()
                        return
                    data = (HERE / "http-viewer" / "corp-image.png").read_bytes()
                    self.send_response(200); self.send_header("Content-Type", "image/png"); self.send_header("Cache-Control", "no-store")
                    if not query.startswith("plain"):
                        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
                    self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data)
                    return
                if self.path == "/detached-image.gif":
                    runtime.detached_requests.append("runtime" if "MiniRuntime/" in self.headers.get("User-Agent", "") else "viewer")
                    gif = base64.b64decode("R0lGODlhAwACAIAAAP///wAAACH5BAEAAAAALAAAAAADAAIAAAICjF8AOw==")
                    self.send_response(200); self.send_header("Content-Type", "image/gif"); self.send_header("Cache-Control", "max-age=60")
                    self.send_header("Content-Length", str(len(gif))); self.end_headers()
                    try: self.wfile.write(gif)
                    except (BrokenPipeError, ConnectionResetError): pass
                    return
                if self.path.startswith("/searched?"):
                    # (task 464ad: the search page loads slowly, as Google's results do, so the viewer
                    # shows the old page and its box while the navigation is loading)
                    time.sleep(1.5)
                    body = b"<!doctype html><title>searched</title><p id=searched>searched</p>"
                    self.send_response(200); self.send_header("Content-Type", "text/html"); self.send_header("Content-Length", str(len(body)))
                    self.end_headers(); self.wfile.write(body); return
                if self.path == "/cookie-pilot-set":
                    # (task ba430) cookies from a response: one the page may read, one HttpOnly
                    self.send_response(200); self.send_header("Content-Type", "text/plain")
                    self.send_header("Set-Cookie", "fromfetch=1; Path=/")
                    self.send_header("Set-Cookie", "httponly=1; Path=/; HttpOnly")
                    self.send_header("Content-Length", "2"); self.end_headers(); self.wfile.write(b"ok")
                    return
                if self.path == "/cookie-pilot-ws":
                    # (task ba430) a WebSocket whose handshake sets a cookie; held until the client closes
                    key = self.headers.get("Sec-WebSocket-Key", "")
                    accept = base64.b64encode(hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest()).decode()
                    self.send_response(101); self.send_header("Upgrade", "websocket"); self.send_header("Connection", "Upgrade")
                    self.send_header("Sec-WebSocket-Accept", accept); self.send_header("Set-Cookie", "fromws=1; Path=/")
                    self.end_headers(); self.wfile.flush()
                    self.connection.settimeout(10)
                    try:
                        while self.connection.recv(4096):
                            pass
                    except OSError:
                        pass
                    self.close_connection = True
                    return
                if self.path == "/fetch-pilot-echo":
                    data = ("ok " + (self.headers.get("Cookie") or "")).encode()
                    self.send_response(200); self.send_header("Content-Type", "text/plain")
                    self.send_header("Content-Length", str(len(data))); self.end_headers()
                    self.wfile.write(data)
                    return
                if self.path == "/fast-reply":
                    self.send_response(200); self.send_header("Content-Length", "4"); self.end_headers()
                    self.wfile.write(b"fast"); return
                if self.path == "/broken-response":
                    self.send_response(200); self.send_header("Content-Length", "20"); self.end_headers()
                    self.wfile.write(b"short"); self.close_connection = True
                    return
                # Hold only the viewer browser's CSS, not the runtime's Firefox-compatible UA.
                ua = self.headers.get("User-Agent", "")
                if self.path == "/scroll-restore.css" and "Firefox" in ua and "MiniRuntime/" not in ua:
                    runtime.css_requested.set()
                    runtime.css_release.wait(8)
                    self.send_response(200)
                    self.send_header("Content-Type", "text/css")
                    self.send_header("Cache-Control", "no-store")
                    self.end_headers()
                    self.wfile.write((HERE / "http-viewer" / "scroll-restore.css").read_bytes())
                    return
                super().do_GET()

            def log_message(self, *args):
                pass

        media_case = self._testMethodName == "test_media_types_before_attachment"
        base_case = self._testMethodName in ("test_base_href_loads", "test_browser_base_href")
        source = HERE / ("bridge-cases" if media_case or base_case else "http-viewer")
        page = "media-types.html" if media_case else ("webgl-demo.html" if self._testMethodName == "test_browser_webgl" else "demo.html")
        if base_case:
            page = "base-href-loads.html"
        if self._testMethodName == "test_script_integrity":
            page = "script-integrity.html"
        if self._testMethodName == "test_blob_loads":
            page = "blob-loads.html"
        if self._testMethodName == "test_browser_color_scheme_meta":
            source, page = HERE / "bridge-cases", "color-scheme-meta-child.html"
        if self._testMethodName == "test_user_activation_sites":
            page = "activation-sites.html"
        if self._testMethodName == "test_browser_canvas2d":
            page = "canvas2d-demo.html"
        if self._testMethodName == "test_browser_editable":
            page = "editable.html"
        if self._testMethodName == "test_browser_target_ranges":
            page = "target-ranges.html"
        if self._testMethodName == "test_browser_canceled_keys":
            page = "canceled-keys.html"
        if self._testMethodName == "test_browser_shadow_adopted":
            page = "shadow-adopted.html"
        if self._testMethodName == "test_browser_template_namespaces":
            page = "template-namespaces.html"
        if self._testMethodName == "test_browser_xlink_image":
            page = "xlink-image.html"
        if self._testMethodName == "test_browser_slow_fetch":
            page = "slow-fetch.html"
        if self._testMethodName in ("test_browser_slow_image", "test_browser_detached_image"):
            page = "slow-image.html"
        if self._testMethodName == "test_browser_svg_search":
            source, page = HERE / "bridge-cases", "svg-element.html"
        if self._testMethodName == "test_browser_rule_style":
            source, page = HERE / "bridge-cases", "rule-style.html"
        if self._testMethodName == "test_browser_document_input":
            source, page = HERE / "bridge-cases", "document-input.html"
        if self._testMethodName in ("test_browser_delayed_scroll", "test_input_before_reconnect_snapshot"):
            page = "scroll-restore.html"
        if self._testMethodName in ("test_media_replay_quota", "test_media_replay_unlimited", "test_media_replay_quota_with_zero"):
            page = "media-replay-quota.html"
            if self._testMethodName == "test_media_replay_unlimited":
                page += "?unlimited=1"
        if self._testMethodName == "test_media_events_before_load_dropped":
            page = "media-stale-events.html"
        if self._testMethodName == "test_media_out_of_copy_bytes":
            page = "media-out-of-copy.html"
        if self._testMethodName in ("test_media_detached_twin", "test_browser_media_detached_probe"):
            page = "media-detached-probe.html"
        if self._testMethodName == "test_media_replay_after_queued_input":
            page = "media-reattach-input.html"
        if self._testMethodName == "test_media_play_before_viewer_and_large_appends":
            page = "media-before-viewer.html"
        if self._testMethodName == "test_browser_media":
            page = "media-demo.html"
        if self._testMethodName == "test_browser_media_two_buffers":
            page = "media-two-buffers.html"
        if self._testMethodName in ("test_browser_media_src_attribute", "test_media_src_attribute"):
            page = "media-src-attribute.html"
        if self._testMethodName == "test_browser_media_large_replay":
            page = "media-large-replay.html"
        if self._testMethodName == "test_browser_media_audible_resume":
            page = "media-audible-resume.html"
        if self._testMethodName == "test_browser_media_audible_page_play":
            page = "media-audible-resume.html?visibility=0"
        if self._testMethodName == "test_browser_media_audible_page_play_later":
            page = "media-audible-resume.html?visibility=3000"
        if self._testMethodName == "test_browser_media_audible_autoplay_refused":
            page = "media-audible-resume.html?autoplay"
        if self._testMethodName == "test_browser_media_muted_autoplay_before_viewer":
            page = "media-audible-resume.html?autoplay=muted"
        if self._testMethodName == "test_browser_element_scroll":
            page = "element-scroll.html"
        if self._testMethodName == "test_browser_page_focus":
            page = "page-focus.html"
        if self._testMethodName == "test_browser_dialogs":
            page = "dialogs.html"
        if self._testMethodName == "test_browser_focus_fixup":
            page = "focus-fixup.html"
        if self._testMethodName == "test_browser_label_focus":
            page = "label-focus.html"
        if self._testMethodName == "test_browser_label_focus_closed":
            page = "label-focus.html?closed"
        if self._testMethodName == "test_browser_choose_files":
            page = "choose-files.html"
        if self._testMethodName == "test_browser_clipboard":
            page = "clipboard.html"
        if self._testMethodName == "test_browser_box_clicks":
            page = "box-clicks.html"
        if self._testMethodName == "test_browser_details_clicks":
            page = "details-clicks.html"
        if self._testMethodName == "test_browser_canceled_press":
            page = "canceled-press.html"
        if self._testMethodName == "test_browser_canceled_press_frame":
            page = "canceled-press-frame.html"
        if self._testMethodName == "test_browser_canceled_focus_keys":
            page = "canceled-focus-keys.html"
        if self._testMethodName == "test_browser_closed_shadow":
            page = "closed-shadow.html"
        if self._testMethodName == "test_browser_style_text":
            page = "style-text.html"
        if self._testMethodName == "test_browser_custom_states":
            page = "custom-states.html"
        if self._testMethodName == "test_browser_custom_validity":
            page = "custom-validity.html"
        if self._testMethodName == "test_browser_popovers":
            page = "popovers.html"
        if self._testMethodName == "test_browser_controls_restored":
            page = "controls-restore.html"
        if self._testMethodName == "test_browser_canceled_scroll":
            page = "canceled-scroll.html"
        if self._testMethodName in ("test_browser_scroll_anchoring", "test_browser_scroll_anchoring_in_flight", "test_browser_scroll_anchoring_clamp",
                                    "test_scroll_anchoring_event_before_trim", "test_scroll_anchoring_element_event_before_trim"):
            page = "scroll-anchoring.html"
        if self._testMethodName == "test_browser_canceled_scroll_own":
            page = "canceled-scroll.html?own=1"
        if self._testMethodName.startswith(("test_navigation", "test_browser_navigation")):
            page = "nav-start"
        if self._testMethodName == "test_navigation_post_redirect_chain":
            page = "nav-post-start"
        if self._testMethodName in self.TRANSITION_CASES:
            page = self.transitions.path[1:] + "?cases=" + ",".join(self.TRANSITION_CASES[self._testMethodName])
        if self._testMethodName in ("test_windows", "test_windows_denied", "test_browser_windows"):
            page = "nav-win-start"
        if self._testMethodName == "test_windows_of_far_frames":
            page = "nav-win-far?step=page"
        if self._testMethodName == "test_windows_opener":
            page = "nav-win-opener?step=page"
        if self._testMethodName == "test_windows_opener_chain":
            # (the other port of the page's host; the test serves it)
            self.second = http.server.ThreadingHTTPServer(("127.0.0.1", 0), None)
            self.addCleanup(self.second.server_close)
            page = f"nav-win-chain?step=A&port2={self.second.server_port}"
        if self._testMethodName == "test_windows_noopener_names":
            page = "nav-win-noopener?step=page"
        if self._testMethodName in ("test_windows_navigate_frames", "test_windows_navigated_requests", "test_windows_navigate_disowned", "test_windows_navigated_history", "test_windows_named_activation", "test_windows_named_post", "test_windows_name", "test_windows_name_opener", "test_redirect_referer", "test_frame_home"):
            # (the other port of the page's host; the test serves it)
            self.second = http.server.ThreadingHTTPServer(("127.0.0.1", 0), None)
            self.addCleanup(self.second.server_close)
            page = f"nav-win-navigate?step=page&port2={self.second.server_port}"
            if self._testMethodName == "test_windows_navigated_requests":
                page = f"nav-win-initiator?step=page&port2={self.second.server_port}"
            if self._testMethodName == "test_frame_home":
                page = f"nav-frame-home?step=page&port2={self.second.server_port}"
            if self._testMethodName == "test_redirect_referer":
                page = f"nav-redirect-referer?step=page&port2={self.second.server_port}"
            if self._testMethodName == "test_windows_navigate_disowned":
                page = f"nav-win-disown?step=page&port2={self.second.server_port}"
            if self._testMethodName.startswith("test_windows_name") and not self._testMethodName.startswith("test_windows_named_"):
                page = f"nav-win-name?step=page&port2={self.second.server_port}"
            if self._testMethodName == "test_windows_navigated_history":
                page = f"nav-win-history?step=page&port2={self.second.server_port}"
            if self._testMethodName == "test_windows_named_activation":
                page = f"nav-win-named?step=page&port2={self.second.server_port}"
            if self._testMethodName == "test_windows_named_post":
                page = f"nav-win-post?step=page&port2={self.second.server_port}"
        if self._testMethodName == "test_frame_redirect_jar":
            page = "nav-frame-jar?step=page"
        if self._testMethodName == "test_encoded_urls":
            page = "nav-encoded"
        if self._testMethodName == "test_first_document_failures":
            page = "nav-start"
        if self._testMethodName == "test_first_document_large":
            page = "nav-big"
        if self._testMethodName == "test_browser_images_journey":
            page = "images-journey.html"
        if self._testMethodName in ("test_frames", "test_browser_frames"):
            page = "frames.html"
        if self._testMethodName == "test_frame_churn_releases_descriptors":
            page = "frame-churn.html"
        if self._testMethodName == "test_direct_fetch_frame_load":
            page = "direct-fetch.html"
            (self.root / "ipc").mkdir()
        if self._testMethodName == "test_direct_cookie":
            page = "direct-cookie.html"
        if self._testMethodName == "test_direct_crypto":
            page = "direct-crypto.html"
        if self._testMethodName == "test_direct_ws":
            page = "direct-ws.html"
        if self._testMethodName == "test_direct_storage":
            page = "direct-storage.html"
        if self._testMethodName == "test_direct_idb":
            page = "direct-idb.html"
        if self._testMethodName == "test_direct_permissions":
            page = "direct-permissions.html"
        if self._testMethodName == "test_direct_webgl_values":
            page = "webgl-direct.html?overflow=1"
        if self._testMethodName == "test_browser_webgl_attached_timing":
            page = "webgl-anim.html"
        if self._testMethodName.startswith("test_direct_env"):
            page = "nav-env"
        if self._testMethodName == "test_frame_login_initialization":
            source = self.root
            page = "login.html"
            (source / page).write_text("""<!doctype html><p id=state>waiting</p>
<script>onmessage = e => document.getElementById("state").textContent = e.data;</script>
<iframe src="/login-widget.html"></iframe>""")
            (source / "login-widget.html").write_text("""<!doctype html><body><script>
onerror = message => parent.postMessage("error " + message, "*");
customElements.define("login-widget", class extends HTMLElement {
  connectedCallback() { this.appendChild(document.createElement("input")); }
  disconnectedCallback() { parent.postMessage("removed:" + this.children.length, "*"); }
});
const blank = document.body.appendChild(document.createElement("iframe"));
if (blank.contentWindow.origin !== origin) throw Error("wrong inherited origin");
blank.remove();
const script = document.createElementNS("http://www.w3.org/2000/svg", "script");
if (!(script instanceof SVGScriptElement) || document.currentScript instanceof SVGScriptElement)
  throw Error("wrong script interface");
const request = indexedDB.open("widget");
request.onupgradeneeded = () => request.result.createObjectStore("keys");
request.onsuccess = async () => {
  const pair = await crypto.subtle.generateKey({name:"ECDSA", namedCurve:"P-256"}, false, ["sign","verify"]);
  const tx = request.result.transaction("keys", "readwrite");
  tx.objectStore("keys").put(pair, "pair");
  tx.oncomplete = () => {
    const widget = document.createElement("login-widget");
    document.body.appendChild(widget);
    widget.remove();
  };
};
</script>""")
        if self._testMethodName == "test_frame_document_referrer":
            source = self.root
            page = "refs.html?source#fragment"
        if self._testMethodName == "test_user_activation_frames":
            source, page = self.root, "activation.html"
            (source / "activation-far.html").write_text("""<!doctype html><p id=far-out></p>
<iframe id=deep srcdoc="<button id=in-deep onclick='parent.tell()'>deep</button>"></iframe><script>
const of = w => (w.navigator.userActivation.isActive ? "A" : "-") + (w.navigator.userActivation.hasBeenActive ? "H" : "-");
function tell() { document.getElementById("far-out").textContent = of(window) + " " + of(deep.contentWindow); }
</script>""")
            (source / "activation.html").write_text("""<!doctype html><button id=use>use</button><input id=date type=date><p id=out></p>
<iframe id=same srcdoc="<button id=in-same onclick='parent.tell(1)'>same</button><iframe srcdoc=inner></iframe>"></iframe>
<iframe id=other src="data:text/html,<button id=in-other onclick='parent.postMessage(1, `*`)'>other</button><script>onmessage = e => { const a = navigator.userActivation; e.ports[0].postMessage([a.isActive, a.hasBeenActive]); }</script>"></iframe><script>
const states = [], short = ([active, been]) => (active ? "A" : "-") + (been ? "H" : "-");
const of = w => short([w.navigator.userActivation.isActive, w.navigator.userActivation.hasBeenActive]);
function tell() {
  const c = new MessageChannel();
  c.port1.onmessage = e => { states.push([of(window), of(same.contentWindow), of(same.contentWindow[0]), short(e.data)].join(" ")); out.textContent = states.join(); };
  other.contentWindow.postMessage("", "*", [c.port2]);
}
onmessage = tell;
onkeydown = tell;
document.body.append(Object.assign(document.createElement("iframe"), { id: "far", src: `http://127.0.0.1:${location.port}/activation-far.html` }));
use.onclick = () => { date.showPicker(); tell(); };
</script>""")
        if self._testMethodName.startswith("test_frame_flood_"):
            page = "frame-flood.html"
        # (B201) a second server: another origin of the page's site (localhost on its own port)
        self.server2 = None
        self.module_requests = []
        self.link_listener, self.link_port, self.link_accepts = None, 0, []
        if self._testMethodName.startswith("test_frame_top_navigation"):
            # (GAPS B443, tasks ae8ce and 058f4) a frame of another origin sets its top's location: a
            # same-site one (localhost on a second port, a window of the page's runtime) with href, a
            # cross-site one (127.0.0.1, a runtime of its own) with replace(). At its load it tries
            # a javascript: URL, which must not run in the top, and a navigation without user
            # activation, which Firefox 164 allows only when the top, the frame and the destination
            # are of one site (framebusting intervention, bug 2095354); its button's click navigates.
            # The unactivated try runs 500 ms after the frame's load, once the top has loaded (as
            # Schwab's redirect, after a login request); `atload` (tests *_at_load, GAPS B444) runs
            # it in the frame's load handler, while the top has not completely loaded: a replace.
            # `back` is the destination's origin (the top's by default; `xsite`: 127.0.0.1 on the
            # top's port); `report`, a URL the frame beacons its state to
            # (tools/frame-top-navigation-058f4.py). `late` (tests *_late, task b9351): no unactivated
            # try; the click POSTs a login request that answers 5.5 s later, then navigates, after
            # the click's activation has run out (Schwab's sign-in in a slow viewer).
            source = self.root
            (source / "frame-top.html").write_text("""<!doctype html><p id=state>top</p><iframe id=f></iframe><script>
const q = new URLSearchParams(location.search);
const child = q.get("p2") ? `http://localhost:${q.get("p2")}` : `http://127.0.0.1:${location.port}`;
const report = q.get("report") ? `&report=${encodeURIComponent(q.get("report"))}` : "";
const back = q.get("back") === "xsite" ? `http://127.0.0.1:${location.port}` : location.origin;
const late = q.get("late") ? "&late=1" : "", atload = q.get("atload") ? "&atload=1" : "";
f.src = `${child}/frame-top-child.html?mode=${q.get("mode")}&back=${encodeURIComponent(back)}${report}${late}${atload}`;
</script>""")
            (source / "frame-top-child.html").write_text("""<!doctype html><p id=s>idle</p><button id=go>Log in</button><script>
const q = new URLSearchParams(location.search), mode = q.get("mode"), s = document.getElementById("s");
const to = q.get("back") + "/nav-echo?step=frametop-" + mode;
const navigate = () => { if (mode === "replace") window.top.location.replace(to); else window.top.location.href = to; };
const unactivated = () => {
  window.top.location.href = "javascript:'<pre id=info>{\\"href\\":\\"javascript ran\\"}</pre>'";
  try { navigate(); s.textContent = "unactivated navigated"; } catch (e) { s.textContent = "unactivated " + e.name; }
  if (q.get("report")) navigator.sendBeacon(q.get("report"), s.textContent);
};
if (!q.get("late")) onload = q.get("atload") ? unactivated : () => setTimeout(unactivated, 500);
document.getElementById("go").onclick = q.get("late") ? async () => {
  s.textContent = "spinning";
  await fetch("/nav-slow-login", {method: "POST", body: "id"});
  try { navigate(); s.textContent = "late navigated"; } catch (e) { s.textContent = "late " + e.name; }
} : () => { s.textContent = "spinning"; navigate(); };
</script>""")
            if "same_site" in self._testMethodName:
                self.server2 = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(source)))
                threading.Thread(target=self.server2.serve_forever, daemon=True).start()
                page = f"frame-top.html?mode=href&p2={self.server2.server_port}"
                if "to_cross_site" in self._testMethodName:
                    page += "&back=xsite"
                if self._testMethodName.endswith("_late"):
                    page += "&late=1"
                if self._testMethodName.endswith("_at_load"):
                    page += "&atload=1"
            else:
                page = "frame-top.html?mode=replace"
        if self._testMethodName == "test_browser_cross_origin_media":
            page = "xsite-media.html"
        if self._testMethodName in ("test_cross_origin_frames", "test_browser_cross_origin_frames", "test_navigation_session_handoff"):
            page = "nav-session-start" if self._testMethodName == "test_navigation_session_handoff" else "xsite.html"
            self.server2 = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(source)))
            threading.Thread(target=self.server2.serve_forever, daemon=True).start()
        if self._testMethodName == "test_frame_form_submission":
            page = "frame-form.html"
        if self._testMethodName == "test_form_target_frame":
            page = "form-target.html"
        # (task 6ba8a) the proxy-resources fixture: its resources also on a second origin
        proxy_case = "proxy_resources" in self._testMethodName
        if proxy_case:
            page = "nav-encoded" if self._testMethodName.endswith("_encoded_urls") else "proxy-resources.html"
            self.server2 = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(source)))
            threading.Thread(target=self.server2.serve_forever, daemon=True).start()
            # (GAPS B437) the fixture's link targets: a listener that counts each connection, the
            # viewer browser's speculative ones included (they send no request)
            self.link_listener = socket.socket()
            self.link_listener.bind(("127.0.0.1", 0)); self.link_listener.listen(16)
            self.link_port, self.link_accepts = self.link_listener.getsockname()[1], []
            def count_links(listener=self.link_listener, accepts=self.link_accepts):
                while True:
                    try: conn, peer = listener.accept()
                    except OSError: return
                    accepts.append(peer); conn.close()
            threading.Thread(target=count_links, daemon=True).start()
        if self._testMethodName == "test_browser_nested_relative_image":
            page = "xsite-relative-image.html"
        if self._testMethodName == "test_browser_same_site_frame_registry_media":
            # (task 10818) a same-site frame of another origin: bench/ on a second localhost port
            page = "frame-registry-media.html"
            self.server2 = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(HERE)))
            threading.Thread(target=self.server2.serve_forever, daemon=True).start()
        # (task ded77) the ad frame pilot: a same-site /ads/ frame on a second localhost port
        ad_policy = "frame_ad_policy" in self._testMethodName
        if ad_policy:
            page = "frame-ads-script.html" if "_script" in self._testMethodName else \
                "frame-ads-compat.html" if "_compat" in self._testMethodName else \
                "frame-ads-handshake.html" if "_handshake" in self._testMethodName else \
                "frame-ads-expanded.html" if "_expanded" in self._testMethodName else "frame-ads.html"
            self.server2 = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(source)))
            threading.Thread(target=self.server2.serve_forever, daemon=True).start()
        if self._testMethodName == "test_module_credentials":
            self.server2 = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(source)))
            threading.Thread(target=self.server2.serve_forever, daemon=True).start()
            page = f"module-credentials.html?far={self.server2.server_port}"
        if self._testMethodName == "test_module_load_failures":
            # (task 0ace144c) the bridge case's page and its server; its log goes into the document
            peer = ws_echo.Server(("127.0.0.1", 0), ws_echo.Handler)
            self.addCleanup(peer.server_close)
            self.addCleanup(peer.shutdown)
            threading.Thread(target=peer.serve_forever, daemon=True).start()
            text = (HERE / "bridge-cases" / "module-load-failures.html.in").read_text().replace("@WS_PORT@", str(peer.server_address[1]))
            source, page = self.root, "module-load-failures.html"
            (source / page).write_text(text.replace("window.__log = log;", "state.textContent = log.join('\\n');").replace("<body>", "<body><p id=state></p>"))
        if self._testMethodName in ("test_modes", "test_browser_modes"):
            page = "modes-quirks.html"
        if self._testMethodName in ("test_modes_standards", "test_browser_modes_standards"):
            page = "modes-standards.html"
        if self._testMethodName in ("test_language", "test_browser_language"):
            self.server2 = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(source)))
            threading.Thread(target=self.server2.serve_forever, daemon=True).start()
            page = f"language.html?language=fr&far={self.server2.server_port}"
        if self._testMethodName in ("test_highlights", "test_browser_highlights"):
            self.server2 = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(source)))
            threading.Thread(target=self.server2.serve_forever, daemon=True).start()
            page = f"highlights.html?far={self.server2.server_port}"
        if self._testMethodName in ("test_image_resources", "test_browser_image_resources"):
            page = "image-corp.html"
        if "canvas_image_resources" in self._testMethodName:
            page = "canvas-images.html"
        if self._testMethodName in ("test_style_resources", "test_browser_style_resources"):
            page = "style-refused.html"
        if self._testMethodName == "test_browser_image_resources_quirks":
            page = "image-corp-quirks.html"
        if self._testMethodName in ("test_fragment_scroll", "test_browser_fragment_scroll"):
            page = "fragment-scroll.html#initial"
        if self._testMethodName == "test_browser_transition_completion":
            page = "transition-completion.html"
        resources = self._testMethodName in ("test_media_resources", "test_browser_media_resources", "test_direct_media_fallback")
        if resources:
            page = "media-origin.html"
        if self._testMethodName == "test_direct_media_held":
            page = "media-held.html"
        if self._testMethodName == "test_direct_media_long":
            page = "media-long.html"
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(source)))
        if self._testMethodName == "test_frame_redirect_jar":
            # (the page's third and fourth site)
            for host in ("127.0.0.2", "127.0.0.3"):
                far = http.server.ThreadingHTTPServer((host, self.server.server_port), self.server.RequestHandlerClass)
                self.addCleanup(far.server_close)
                self.addCleanup(far.shutdown)
                threading.Thread(target=far.serve_forever, daemon=True).start()
        if self._testMethodName == "test_frame_document_referrer":
            cross = f"http://127.0.0.1:{self.server.server_port}"
            (source / "refs.html").write_text(f"""<!doctype html><p id=state>waiting</p>
<script>
const refs = {{}};
onmessage = e => {{
  refs[e.data[0]] = e.data[1];
  if (Object.keys(refs).length === 3) document.getElementById("state").textContent = JSON.stringify(refs);
}};
</script>
<iframe src="/child.html?same"></iframe>
<iframe src="{cross}/child.html?cross"></iframe>
<iframe referrerpolicy="no-referrer" src="{cross}/child.html?hidden"></iframe>""")
            (source / "child.html").write_text(
                '<script>parent.postMessage([location.search.slice(1), document.referrer], "*")</script>')
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(("MRT_", "API_", "REALSITE", "REPLAY", "BRIDGE_", "MINI_"))
               and k not in ("VIEWER_HTTP", "VIEWER_MEDIA_REPLAY_UNLIMITED", "VIEWER_PROXY_RESOURCES", "VIEWER_FRAME_AD_RULES", "VIEWER_FRAME_AD_EXPANDED", "VIEWER_FRAME_POLICY_SCRIPT", "NO_FIREFOX", "INTERACTIVE", "INTERACTIVE_S", "RENDER", "HEAP_SCAN", "DISPLAY", "WAYLAND_DISPLAY")}
        # Acceptance can select SDK-built/relocated binaries while all page/profile state stays isolated.
        for key in ("REALSITE_BIN", "API_BIN"):
            if os.environ.get(key):
                env[key] = os.environ[key]
        env.update(VIEWER_HTTP="127.0.0.1:0", FIREFOX_BIN="/nonexistent/firefox", ONLY="demo",
                   EXTRA_SITES=json.dumps({"demo": f"http://localhost:{self.server.server_port}/{page}"}),
                   REALSITES_PROFILE=str(self.root / "empty-profile"), MINI_OUT=str(self.root / "result.json"),
                   MINI_DIR=str(self.root / "logs"), REALSITE_ARGS="--console")
        if proxy_case and not self._testMethodName.endswith("_default"):
            env["VIEWER_PROXY_RESOURCES"] = "1"
        if self._testMethodName == "test_direct_fetch_frame_load":
            env.update(MRT_FETCH_TRACE="1", MRT_LOOP_TRACE="1", TMPDIR=str(self.root / "ipc"))
            if "MRT_DIRECT_FETCH" in os.environ:
                env["MRT_DIRECT_FETCH"] = os.environ["MRT_DIRECT_FETCH"]
        # (task ba430) direct document.cookie, the default: MRT_DIRECT_COOKIE=0 passed to every test
        # runs the suite on the driver's route; the cookie test keeps its store for a restart
        if "MRT_DIRECT_COOKIE" in os.environ:
            env["MRT_DIRECT_COOKIE"] = os.environ["MRT_DIRECT_COOKIE"]
        if self._testMethodName == "test_direct_cookie":
            env.update(MRT_FETCH_TRACE="1", MRT_VIEWER_STORE=str(self.root / "store"))
            if "MRT_DIRECT_FETCH" in os.environ:
                env["MRT_DIRECT_FETCH"] = os.environ["MRT_DIRECT_FETCH"]
        # (task 4ea38) direct Web Crypto, likewise: MRT_DIRECT_CRYPTO=0 runs the suite on the driver's route
        if "MRT_DIRECT_CRYPTO" in os.environ:
            env["MRT_DIRECT_CRYPTO"] = os.environ["MRT_DIRECT_CRYPTO"]
        if self._testMethodName == "test_direct_crypto":
            env["MRT_FETCH_TRACE"] = "1"
            if "MRT_DIRECT_FETCH" in os.environ:
                env["MRT_DIRECT_FETCH"] = os.environ["MRT_DIRECT_FETCH"]
        # (task 8b043) direct WebSocket calls, likewise: MRT_DIRECT_WS=0 runs the suite on the driver's route
        if "MRT_DIRECT_WS" in os.environ:
            env["MRT_DIRECT_WS"] = os.environ["MRT_DIRECT_WS"]
        if self._testMethodName == "test_direct_ws":
            env["MRT_FETCH_TRACE"] = "1"
            if "MRT_DIRECT_FETCH" in os.environ:
                env["MRT_DIRECT_FETCH"] = os.environ["MRT_DIRECT_FETCH"]
        # (task fe183) direct localStorage, likewise: MRT_DIRECT_STORAGE=0 runs the suite on the
        # driver's route; the storage test keeps its store for a restart
        if "MRT_DIRECT_STORAGE" in os.environ:
            env["MRT_DIRECT_STORAGE"] = os.environ["MRT_DIRECT_STORAGE"]
        if self._testMethodName == "test_direct_storage":
            env.update(MRT_FETCH_TRACE="1", MRT_VIEWER_STORE=str(self.root / "store"))
            if "MRT_DIRECT_FETCH" in os.environ:
                env["MRT_DIRECT_FETCH"] = os.environ["MRT_DIRECT_FETCH"]
        # (task 9a797) direct IndexedDB, likewise: MRT_DIRECT_IDB=0 runs the suite on the driver's
        # route; the IndexedDB test keeps its store for a restart
        if "MRT_DIRECT_IDB" in os.environ:
            env["MRT_DIRECT_IDB"] = os.environ["MRT_DIRECT_IDB"]
        if self._testMethodName == "test_direct_idb":
            env.update(MRT_FETCH_TRACE="1", MRT_VIEWER_STORE=str(self.root / "store"))
            if "MRT_DIRECT_FETCH" in os.environ:
                env["MRT_DIRECT_FETCH"] = os.environ["MRT_DIRECT_FETCH"]
        # (task 6a3e0) direct permissions, likewise: MRT_DIRECT_PERMISSIONS=0 runs the suite on the
        # driver's route; the permissions test saves decisions in the profile and keeps its store
        if "MRT_DIRECT_PERMISSIONS" in os.environ:
            env["MRT_DIRECT_PERMISSIONS"] = os.environ["MRT_DIRECT_PERMISSIONS"]
        if self._testMethodName == "test_direct_permissions":
            env.update(MRT_FETCH_TRACE="1", MRT_VIEWER_STORE=str(self.root / "store"))
            if "MRT_DIRECT_FETCH" in os.environ:
                env["MRT_DIRECT_FETCH"] = os.environ["MRT_DIRECT_FETCH"]
            self.write_permission_profile(self.server.server_port)
        # (task f6d0a) the direct WebGL pilot, for the WebGL tests
        if "webgl" in self._testMethodName:
            env["MRT_FETCH_TRACE"] = "1"
            if "MRT_DIRECT_WEBGL" in os.environ:
                env["MRT_DIRECT_WEBGL"] = os.environ["MRT_DIRECT_WEBGL"]
        if self._testMethodName == "test_browser_webgl_attached_timing":
            env["MRT_LOOP_TRACE"] = "1"
        if self._testMethodName == "test_direct_webgl_values":
            env["VIEWER_GL_MAX_BATCHES"] = "150"
        # (task 3ff29) direct environment replies, the default since task 32cdd: MRT_DIRECT_ENV=0
        # passed to every test runs the suite on the driver's route; the explicit profile is a
        # comparison recording of a made-up browser
        if "MRT_DIRECT_ENV" in os.environ:
            env["MRT_DIRECT_ENV"] = os.environ["MRT_DIRECT_ENV"]
        # (task 2b7f7) direct media loads, the default since task a5bfb: MRT_DIRECT_MEDIA=0 passed to
        # every test runs the suite on the pipe route; the media tests trace each load
        if "MRT_DIRECT_MEDIA" in os.environ:
            env["MRT_DIRECT_MEDIA"] = os.environ["MRT_DIRECT_MEDIA"]
        if "media" in self._testMethodName or "image_resources" in self._testMethodName:
            env["MRT_MEDIA_TRACE"] = "1"
        if self._testMethodName == "test_direct_media_fallback":
            env.update(MRT_DIRECT_MEDIA="1", MRT_TEST_MEDIA_GRANT_REFUSED="1")
        if self._testMethodName.startswith("test_direct_env"):
            env["MRT_ENV_TRACE"] = "1"
        if self._testMethodName == "test_direct_env_explicit_profile":
            entry = {"navigator": {"userAgent": "explicit-profile", "platform": "Test", "languages": ["fr"]}, "screen": {"width": 1000, "height": 700},
                     "innerWidth": 1, "innerHeight": 1, "names": {"HTMLElement": ["ontouchstart"]}}
            (self.root / "env.json").write_text(json.dumps({"viewport": [1000, 700], "entries": {
                "secure=1,isolated=0": entry, "secure=1,isolated=1": dict(entry, navigator={"userAgent": "explicit-isolated", "languages": ["fr"]})}}))
            env["API_ENV"] = str(self.root / "env.json")
        # (task b8ab4) held documents, the default since task 4df38: MRT_DIRECT_DOCUMENT=0 passed to
        # every test runs the suite on the file route
        if "MRT_DIRECT_DOCUMENT" in os.environ:
            env["MRT_DIRECT_DOCUMENT"] = os.environ["MRT_DIRECT_DOCUMENT"]
        if self._testMethodName == "test_navigation_held_document_refused":
            env.update(MRT_DIRECT_DOCUMENT="1", MRT_TEST_HELD_DOCUMENT_REFUSED="step=same")
        # (task dd9cd) the *_equiv tests: the pilot's policy written as a script; the rules alone are
        # replaced by test-rules.js alone, the expansion by the rules plus test-expanded.js
        equiv = ad_policy and self._testMethodName.endswith("_equiv")
        rules_alone_equiv = equiv and "_expanded" not in self._testMethodName
        if ad_policy and not self._testMethodName.endswith(("_off", "_script_only")) and not rules_alone_equiv:
            # (task ded77) the launch's reviewed rules: 127.0.0.1's /ads/ (another site than the
            # page's) and localhost's /ads/ (the page's site: never held)
            (self.root / "ad-rules.json").write_text(json.dumps({"rules": [
                {"id": "test-ads", "host": "127.0.0.1", "path": "/ads/"}, {"id": "local-ads", "host": "localhost", "path": "/ads/"}]}))
            env["VIEWER_FRAME_AD_RULES"] = str(self.root / "ad-rules.json")
            if "_expanded" in self._testMethodName and not equiv:
                env["VIEWER_FRAME_AD_EXPANDED"] = "1"
        if equiv:
            name = "test-rules.js" if rules_alone_equiv else "test-expanded.js"
            env["VIEWER_FRAME_POLICY_SCRIPT"] = str(HERE / "frame-policy" / name)
        if ad_policy and "_script" in self._testMethodName:
            # (task 85de4) the scripted frame policy: the fixture's, or one that does not compile
            script = HERE / "http-viewer" / "frame-ads-script.js"
            if self._testMethodName.endswith("_broken"):
                script = self.root / "broken.js"
                script.write_text("function decide(f) {\n")
            # (task dd9cd) the bounds: a decide that always runs over its budget, a top level that
            # runs over its own, and a script that defines no decide
            bounds = {"_overrun": "function decide(f) { for (;;) {} }\n",
                      "_setup_loop": "for (;;) {}\nfunction decide(f) { return 'load'; }\n",
                      "_nodecide": "var decided = 'no';\n"}
            for suffix, text in bounds.items():
                if self._testMethodName.endswith(suffix):
                    script = self.root / "bounds.js"
                    script.write_text(text)
            env["VIEWER_FRAME_POLICY_SCRIPT"] = str(script)
        if self._testMethodName == "test_media_replay_unlimited":
            env["VIEWER_MEDIA_REPLAY_UNLIMITED"] = "1"
        elif self._testMethodName == "test_media_replay_quota_with_zero":
            env["VIEWER_MEDIA_REPLAY_UNLIMITED"] = "0"
        if resources:
            env["VIEWER_MEDIA_CHUNK"] = "8192"  # the 41 KB file in several API-process ranges
        self.stderr = open(self.root / "driver.log", "w")
        # (the ASGI frontend's packages are in this interpreter's site packages)
        asgi = os.environ.get("VIEWER_FRONTEND") == "asgi"
        command = [sys.executable] + ([] if asgi else ["-S"]) + [str(HERE / "mini_realsites.py")]
        nofile = {"test_frame_churn_releases_descriptors": 96, "test_frame_flood_raises_descriptor_limit": 64,
                  "test_frame_flood_at_descriptor_limit": 64}.get(self._testMethodName)
        if nofile:
            # Limit only this isolated driver and its children, not the test runner/server.
            command = [sys.executable, "-S", "-c",
                       "import os,resource,runpy,sys; sys.path.insert(0,os.path.dirname(sys.argv[1])); "
                       f"resource.setrlimit(resource.RLIMIT_NOFILE,({nofile},resource.getrlimit(resource.RLIMIT_NOFILE)[1])); "
                       "runpy.run_path(sys.argv[1],run_name='__main__')", str(HERE / "mini_realsites.py")]
            if self._testMethodName != "test_frame_flood_raises_descriptor_limit":
                # (keep the low limit: the driver would raise it as Firefox does, B365)
                env["MRT_NOFILE_RAISE"] = "0"
        if self._testMethodName == "test_first_document_failures":
            # (the test runs the driver itself, to its end: there is no viewer to wait for)
            self.driver = (command, env)
            return
        self.launch = (command, env)
        self.start_driver()

    def start_driver(self):
        """Start the driver of setUp's command and environment, and wait for its VIEWER_URL."""
        command, env = self.launch
        self.started = time.perf_counter()
        self.proc = subprocess.Popen(command, env=env,
                                     stdout=subprocess.PIPE, stderr=self.stderr, text=True)
        selector = selectors.DefaultSelector()
        selector.register(self.proc.stdout, selectors.EVENT_READ)
        try:
            self.assertTrue(selector.select(15), "service did not start")
            line = self.proc.stdout.readline()
            self.assertTrue(line.startswith("VIEWER_URL "), line + (self.root / "driver.log").read_text())
            self.viewer_url = page_url(line.split()[1])
        finally:
            selector.close()
        parsed = urlsplit(self.viewer_url)
        self.origin = f"{parsed.scheme}://{parsed.netloc}"
        self.token = parse_qs(parsed.query)["token"][0]

    def call(self, path, body=None):
        req = Request(self.origin + "/api/" + path,
                      data=None if body is None else json.dumps(body).encode(),
                      headers={"X-Viewer-Token": self.token, "Content-Type": "application/json"})
        with urlopen(req, timeout=10) as response:
            return json.load(response)

    def tearDown(self):
        self.css_release.set()
        self.media_release.set()
        if self.proc:
            if self.proc.poll() is None:
                try:
                    self.call("stop", {})
                    self.proc.wait(timeout=10)
                except Exception:
                    self.proc.terminate()
                    try:
                        self.proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        self.proc.kill()
                        self.proc.wait()
            self.proc.stdout.close()
        self.server.shutdown()
        self.server.server_close()
        if self.server2:
            self.server2.shutdown()
            self.server2.server_close()
        if self.link_listener:
            with contextlib.suppress(OSError):
                self.link_listener.shutdown(socket.SHUT_RDWR)
            self.link_listener.close()
        self.thread.join()
        self.tmp.cleanup()

    def snapshot(self, viewport=(800, 600)):
        session = self.call("attach", {"runtime": "demo", "viewport": list(viewport)})["session"]
        end = time.monotonic() + 10
        while time.monotonic() < end:
            batches = self.call("poll?session=" + session + "&after=0")["batches"]
            if batches:
                self.assertTrue(batches[0]["snapshot"])
                return session, batches
        self.fail("no snapshot")

    @staticmethod
    def specs(batches):
        result = {}

        def visit(spec):
            if not isinstance(spec, dict):
                return
            result[spec["i"]] = spec
            for child in spec.get("c", []):
                visit(child)
            if spec.get("r"):
                visit(spec["r"])
            if isinstance(spec.get("f"), dict):
                visit(spec["f"])

        for batch in batches:
            for op in batch["ops"]:
                if op[0] == "c":
                    for spec in op[2]:
                        visit(spec)
                # (B201) a frame runtime's document, and one that a frame of this runtime got after its
                # element was sent (B550: a same-site frame's comes while the page goes on)
                if op[0] in ("rf", "f") and isinstance(op[2], dict):
                    visit(op[2])
        return result

    def test_attach_input_and_reconnect(self):
        pid = self.call("runtimes")[0]["pid"]
        time.sleep(1.3)  # Detached timers use the runtime's background throttling.
        a, batches = self.snapshot()
        specs = self.specs(batches)
        elements = {dict(s.get("a", [])).get("id"): s for s in specs.values() if "n" in s}
        self.assertGreater(int(elements["ticks"]["c"][0]["t"]), 0)
        button = elements["increment"]["i"]
        seq = batches[-1]["seq"]
        self.call("input", {"session": a, "ack": seq, "events": []})
        self.call("input", {"session": a, "ack": seq, "events": [{"type": "click", "iface": "MouseEvent", "target": button,
                  "active": button, "task": 1, "bubbles": True, "cancelable": True, "composed": True, "fields": {"button": 0}}]})
        time.sleep(0.25)
        self.call("detach", {"session": a})
        time.sleep(1.1)
        b, batches = self.snapshot((950, 650))
        specs = self.specs(batches)
        elements = {dict(s.get("a", [])).get("id"): s for s in specs.values() if "n" in s}
        self.assertEqual(elements["count"]["c"][0]["t"], "1")
        self.assertEqual(elements["starts"]["c"][0]["t"], "1")
        self.assertEqual(elements["increment"]["i"], button)
        self.assertEqual(self.call("runtimes")[0]["pid"], pid)
        with self.assertRaises(HTTPError) as error:
            self.call("input", {"session": a, "ack": seq, "events": []})
        self.assertEqual(error.exception.code, 409)
        error.exception.close()
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0)
        self.assertFalse(result["firefox_started"])
        self.assertEqual(result["viewer"]["attachments"], 2)
        self.assertEqual(result["viewer"]["events"], 1)
        self.assertTrue(any("hibernated_at" in item for item in result["interactive_hibernations"]))
        self.assertEqual((self.root / "logs" / "demo.log").read_text().count("DEMO_STARTED"), 1)

    def frame_snapshot(self, ready):
        """A snapshot once `ready(elements by id)` holds (the frames load after the page)."""
        end = time.monotonic() + 15
        while True:
            session, batches = self.snapshot()
            elements = {dict(s.get("a", [])).get("id"): s for s in self.specs(batches).values() if "n" in s}
            if ready(elements) or time.monotonic() > end:
                return session, batches, elements
            self.call("detach", {"session": session})
            time.sleep(0.3)

    def modes(self, frames):
        """The snapshot's document modes (task 32304): the page's "mode" op, each frame spec's q.

        `frames` maps each frame element's id to the file it loads. The snapshot is taken once every frame
        shows that file: before it loads, a frame holds its initial about:blank, which is quirks (q=2, as
        in Gecko), so an earlier snapshot reads the wrong mode (task f5937)."""
        loaded = lambda e: all(e.get(name, {}).get("f", {}).get("u", "").endswith("/" + file)
                               for name, file in frames.items())
        a, batches, elements = self.frame_snapshot(loaded)
        self.assertTrue(loaded(elements), {name: elements.get(name, {}).get("f", {}).get("u") for name in frames})
        modes = [op[1] for op in batches[0]["ops"] if op[0] == "mode"]
        self.call("detach", {"session": a})
        return modes, {name: elements[name]["f"].get("q") for name in frames}

    def test_modes(self):
        # a quirks page (no doctype) with a standards frame
        self.assertEqual(self.modes({"child": "modes-standards-child.html"}), ([2], {"child": 0}))

    def test_modes_standards(self):
        self.assertEqual(self.modes({"child": "modes-quirks-child.html"}), ([0], {"child": 2}))

    def test_language(self):
        """The snapshot has each document's language (task 6ab882f4): the page's "lang" op, a frame spec's l."""
        frames = {"child": "language-child.html?language=de", "meta": "language-meta.html", "plain": "language-child.html"}
        loaded = lambda e: all(e.get(name, {}).get("f", {}).get("u", "").endswith("/" + file) for name, file in frames.items())
        session, batches, elements = self.frame_snapshot(loaded)
        self.assertTrue(loaded(elements), elements)
        self.assertEqual([op[1] for op in batches[0]["ops"] if op[0] == "lang"], ["fr"])
        self.assertEqual({name: elements[name]["f"]["l"] for name in frames}, {"child": "de", "meta": "fr", "plain": ""})
        self.call("detach", {"session": session})

    def test_highlights(self):
        """The snapshot has each document's CSS highlights (B604) as an "hl" op: names, priorities, types
        and ranges, without a highlight that has no range."""
        session, batches = self.snapshot()
        ops = lambda batches: [op for batch in batches for op in batch["ops"] if op[0] == "hl"]
        # (without a viewer for a while, so that the runtime collects garbage: the registry was lost then)
        self.call("detach", {"session": session})
        time.sleep(7)
        session, batches = self.snapshot()
        batches, elements = self.collect(session, lambda e: False, batches, limit=3)
        found = {op[1]: op[2] for op in ops(batches)}
        self.assertEqual(len(found), 3, found)
        text, across, shadow = elements["text"]["i"], elements["across"]["i"], elements["host"]["r"]["c"][1]["i"]
        self.assertEqual(found.pop(0), [
            ["second", 1, "highlight", [[text, 0, 4, text, 0, 7]]],
            ["first", 0, "highlight", [[text, 0, 4, text, 0, 13], [across, 0, 2, across, 2, 2], [shadow, 0, 0, shadow, 0, 2]]]])
        for highlights in found.values():
            (name, priority, kind, [place]), = highlights
            self.assertEqual((name, priority, kind, place[1:3], place[4:]), ("second", 0, "highlight", [0, 2], [-1, 1]))
        self.call("detach", {"session": session})

    def collect(self, session, ready, batches=None, limit=15):
        """The session's batches after `batches` (its earlier ones), polled until `ready(elements by
        id)` holds over all of them (a frame runtime's document comes in its own batch after the
        page's snapshot): (all batches, elements)."""
        batches = list(batches or [])
        after = batches[-1]["seq"] if batches else 0
        end = time.monotonic() + limit
        while True:
            reply = self.call(f"poll?session={session}&after={after}")
            batches += reply["batches"]
            if reply["batches"]:
                after = reply["batches"][-1]["seq"]
                self.call("input", {"session": session, "ack": after, "events": []})
            elements = self.elements(batches)
            if ready(elements) or time.monotonic() > end:
                return batches, elements

    def elements(self, batches):
        """Each element by its id attribute, as the batches' latest specs and updates have it (text
        children by "c", "d" and "a" ops), for fixtures whose outputs change"""
        specs = self.specs(batches)
        for batch in batches:
            for op in batch["ops"]:
                if op[0] == "c" and op[1] in specs:
                    specs[op[1]] = dict(specs[op[1]], c=[c if isinstance(c, dict) else specs.get(c, {"i": c}) for c in op[2]])
                elif op[0] == "d" and op[1] in specs:
                    specs[op[1]] = dict(specs[op[1]], t=op[2])
                # A frame element's document changed after its spec: ["f", id, doc or null] gives it
                # another (or none); ["rfe", id, frame id or null] makes it a remote frame, as the
                # viewer applies them. A viewer that attached before the page's refresh tick opened a
                # cross-site frame has its initial about:blank in the snapshot, then these (B303).
                elif op[0] in ("f", "rfe") and op[1] in specs:
                    key = "f" if op[0] == "f" else "rf"
                    # (an "f" naming a document id: the copy keeps the document it has)
                    if key == "f" and isinstance(op[2], int):
                        continue
                    spec = {k: v for k, v in specs[op[1]].items() if k != key}
                    if op[2] is not None:
                        spec[key] = op[2]
                    specs[op[1]] = spec
        def text(spec):
            return "".join(c.get("t", "") if "t" in c else text(specs.get(c["i"], c)) for c in spec.get("c", []) if isinstance(c, dict))
        out = {}
        for spec in specs.values():
            if "n" in spec:
                spec = dict(spec, text=text(spec))
                out[dict(spec.get("a", [])).get("id")] = spec
        return out

    def test_direct_fetch_frame_load(self):
        """Replay overlapping fetch and image jobs and check routing, policy and navigation."""
        route = "direct" if os.environ.get("MRT_DIRECT_FETCH", "1") == "1" else "driver"
        cookie_route = "direct" if route == "direct" and os.environ.get("MRT_DIRECT_COOKIE", "1") == "1" else "driver"
        storage_route = "direct" if route == "direct" and os.environ.get("MRT_DIRECT_STORAGE", "1") == "1" else "driver"
        logs = self.root / "logs"
        def result(elements):
            return self.text(elements.get("result", {"c": []}))

        session, batches = self.snapshot()
        batches, elements = self.collect(session, lambda e: result(e) == "16 frames, top ok", batches, limit=30)
        self.assertEqual(result(elements), "16 frames, top ok")
        old_pid = self.call("runtimes")[0]["pid"]
        self.send_input(session, batches[-1]["seq"], elements["next"])
        session, seq, elements = self.navigated(session)
        self.until(lambda: result(self.document()[2]) == "next ok")
        self.assertNotEqual(self.call("runtimes")[0]["pid"], old_pid)
        self.assertEqual(bool(list((self.root / "ipc").glob("mrt-fetch-*"))), route == "direct")

        self.call("stop", {})
        self.assertEqual(self.proc.wait(timeout=10), 0)
        summary = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertGreaterEqual(summary["requests"]["image"], 6)
        self.assertFalse(list((self.root / "ipc").glob("mrt-fetch-*")))
        main = (logs / "demo.log").read_text()
        page = [float(ms) for ms in re.findall(rf"mrt-fetch-rtt {route} \w+ ([\d.]+)", main)]
        self.assertGreaterEqual(len(page), 190)
        frames = list(logs.glob("demo-frame*.log"))
        self.assertGreaterEqual(sum(f"mrt-fetch-rtt {route} start" in f.read_text() for f in frames), 16)
        self.assertIn(f"mrt-fetch-rtt {route} start", (logs / "demo-nav1.log").read_text())
        self.assertIn(f"mrt-fetch-rtt {route} cancel", main)
        for call in ("start", "poll", "cancel"):
            self.assertIn(f"mrt-image-rtt {route} {call}", main)
        self.assertTrue(self.image_requested.is_set())
        requests = [json.loads(line) for line in (logs / "demo-requests.jsonl").read_text().splitlines()]
        images = [item for item in requests if item["method"] == "IMAGE"]
        self.assertTrue(any(item["ok"] is True and item["size"] == [3, 2] for item in images))
        self.assertTrue(any(item["ok"] is False for item in images))
        self.assertNotIn("direct fetch:", main)
        stalls = [int(ms) for ms in re.findall(r"trace \d+: task (\d+) ms", main) if int(ms) >= 30]
        # (task ba430) the top document's document.cookie calls, on the route MRT_DIRECT_COOKIE selects
        cookies = sorted(float(ms) for ms in re.findall(rf"mrt-cookie-rtt {cookie_route} \w+ ([\d.]+)", main))
        self.assertGreaterEqual(len(cookies), 109)
        self.assertEqual(len(cookies), main.count("mrt-cookie-rtt"))
        # (task fe183) and its localStorage calls: a round's snapshot fill and its write (the read after
        # a burst is in the next round's task), and the last round's fill
        storage = sorted(float(ms) for ms in re.findall(rf"mrt-storage-rtt {storage_route} \w+ ([\d.]+)", main))
        self.assertGreaterEqual(len(storage), 25)
        self.assertEqual(len(storage), main.count("mrt-storage-rtt"))
        page.sort()
        if os.environ.get("MRT_FETCH_BENCHMARK") == "1":
            print(json.dumps({"route": route, "calls": len(page), "p50_ms": statistics.median(page),
                              "p95_ms": page[(len(page) * 95 + 99) // 100 - 1],
                              "cookie_route": cookie_route, "cookie_calls": len(cookies), "cookie_p50_ms": statistics.median(cookies),
                              "cookie_p95_ms": cookies[(len(cookies) * 95 + 99) // 100 - 1], "cookie_block_ms": round(sum(cookies), 3),
                              "storage_route": storage_route, "storage_calls": len(storage), "storage_p50_ms": statistics.median(storage),
                              "storage_p95_ms": storage[(len(storage) * 95 + 99) // 100 - 1], "storage_block_ms": round(sum(storage), 3),
                              "fetch_block_ms": round(sum(page), 3),
                              "tasks_ge_30_ms": len(stalls), "tasks_ge_30_total_ms": sum(stalls)}))

    def test_direct_cookie(self):
        """Task ba430: document.cookie on the route MRT_DIRECT_FETCH and MRT_DIRECT_COOKIE select:
        reads and writes, a write then a fetch, cookies set by a fetch and by a WebSocket handshake,
        a same-origin frame, another site's frame and the page's site under it (the foreign-ancestor
        partition), a navigation, and a new driver on the same store. Run on both routes and compare
        the COOKIE_COMPARE lines (printed with MRT_COOKIE_COMPARE=1)."""
        direct = os.environ.get("MRT_DIRECT_FETCH", "1") == "1" and os.environ.get("MRT_DIRECT_COOKIE", "1") == "1"
        route = "direct" if direct else "driver"
        logs = self.root / "logs"
        def logged(name, tag):
            text = (logs / name).read_text() if (logs / name).exists() else ""
            found = re.search(tag + r" (.*)", text)
            return json.loads(found.group(1)) if found else None

        self.until(lambda: logged("demo.log", "COOKIE_VALUES"), timeout=60)
        values = logged("demo.log", "COOKIE_VALUES")
        self.assertEqual(values["readWrite"], ["direct", "persist"])
        self.assertEqual(values["writeThenFetch"], ["1", "2"])
        self.assertEqual(values["fromFetch"], ["fromfetch"])
        self.assertTrue(values["deleted"])
        self.assertIs(values["fromWebSocket"], True)
        frames = values["frames"]
        self.assertEqual(frames["same"], {"seen": True, "names": ["direct", "framed", "fromfetch", "fromws", "persist"]})
        self.assertEqual(frames["cross"], {"seen": False, "names": ["cross"]})
        # the page's site under another site's frame: the foreign-ancestor jar, on both routes (task d74f0)
        self.assertEqual(frames["ancestor"], {"seen": False, "names": ["ancestor"]})
        self.assertEqual(values["afterFrames"], ["direct", "framed", "fromfetch", "fromws", "persist"])
        main = (logs / "demo.log").read_text()
        times = [float(ms) for ms in re.findall(rf"mrt-cookie-rtt {route} \w+ ([\d.]+)", main)]
        self.assertGreaterEqual(len(times), 12)
        self.assertEqual(len(times), main.count("mrt-cookie-rtt"), "every call took the selected route")
        frame_logs = "".join(f.read_text() for f in logs.glob("demo-frame*.log"))
        self.assertIn(f"mrt-cookie-rtt {route} set", frame_logs)
        self.assertEqual(frame_logs.count(f"mrt-cookie-rtt {route}"), frame_logs.count("mrt-cookie-rtt"))

        session, batches = self.snapshot()
        batches, elements = self.collect(session, lambda e: self.text(e.get("result", {"c": []})) == "cookies done", batches, limit=30)
        self.assertEqual(self.text(elements["result"]), "cookies done")
        self.send_input(session, batches[-1]["seq"], elements["next"])
        self.navigated(session)
        self.until(lambda: logged("demo-nav1.log", "COOKIE_NEXT"), timeout=30)
        after_navigation = logged("demo-nav1.log", "COOKIE_NEXT")
        self.assertEqual(after_navigation["names"], ["direct", "framed", "fromfetch", "fromws", "persist"])
        self.assertIn(f"mrt-cookie-rtt {route} get", (logs / "demo-nav1.log").read_text())

        self.call("stop", {})
        self.assertEqual(self.proc.wait(timeout=10), 0)
        summary = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertGreaterEqual(summary["requests"]["cookie"], len(times))
        self.proc.stdout.close()
        # a new driver on the same store: the persistent cookie is still there
        self.start_driver()
        self.until(lambda: logged("demo.log", "COOKIE_RESTART"), timeout=30)
        restart = logged("demo.log", "COOKIE_RESTART")
        self.assertIn("persist", restart["names"])
        self.assertIn(f"mrt-cookie-rtt {route} get", (logs / "demo.log").read_text())
        if os.environ.get("MRT_COOKIE_COMPARE") == "1":
            times.sort()
            print("COOKIE_COMPARE " + json.dumps({"route": route, "values": values, "next": after_navigation, "restart": restart,
                                                  "calls": len(times), "rtt_p50_ms": statistics.median(times),
                                                  "rtt_p95_ms": times[(len(times) * 95 + 99) // 100 - 1]}, sort_keys=True))

    def test_direct_storage(self):
        """Task fe183: localStorage on the route MRT_DIRECT_FETCH and MRT_DIRECT_STORAGE select: get,
        set, overwrite, remove and clear, key order, the quota, lone surrogates, a write seen at once
        by a same-origin frame, the storage events between the page and that frame in order, another
        site's frame and the page's site under it (the foreign-ancestor partition), a navigation, and
        a new driver on the same store. Run on the routes and compare the STORAGE_COMPARE lines
        (printed with MRT_STORAGE_COMPARE=1)."""
        direct = os.environ.get("MRT_DIRECT_FETCH", "1") == "1" and os.environ.get("MRT_DIRECT_STORAGE", "1") == "1"
        route = "direct" if direct else "driver"
        logs = self.root / "logs"
        def logged(name, tag):
            text = (logs / name).read_text() if (logs / name).exists() else ""
            found = re.search(tag + r" (.*)", text)
            return json.loads(found.group(1)) if found else None

        self.until(lambda: logged("demo.log", "STORAGE_VALUES") or logged("demo.log", "STORAGE_FAILED"), timeout=60)
        self.assertIsNone(logged("demo.log", "STORAGE_FAILED"))
        values = logged("demo.log", "STORAGE_VALUES")
        self.assertEqual(values["basic"], [[["a", "one"], ["c", "3"]], None, None, 2])
        self.assertEqual(values["nextTask"], [["a", "one"], ["c", "3"]])
        self.assertEqual(values["lone"], [True, True])
        self.assertEqual(values["loneNextTask"], [True, '"lone\\ud800"'])
        self.assertEqual([values["quota"], values["afterQuota"]], ["QuotaExceededError", None])
        self.assertEqual([values["cleared"], values["clearedNextTask"]], [[0, []], 0])
        self.assertEqual(values["syncRead"], "s1")
        self.assertEqual(values["frameEvents"], [["sync", None, "s1", True], ["e", None, "1", True], ["e", "1", "2", True], ["e", "2", None, True]])
        self.assertEqual(values["pageEventsOwn"], [])
        self.assertEqual(values["pageEvents"], [["fromFrame", None, "f", True], ["fromFrame", "f", None, True]])
        frames = values["frames"]
        self.assertEqual(frames["cross"], {"seen": None, "items": [["cross", "c"]]})
        # the page's site under another site's frame: the foreign-ancestor store, on every route (task d74f0)
        self.assertEqual(frames["ancestor"], {"seen": None, "items": [["ancestor", "a"]]})
        expected = [["persist", "p"], ["sync", "s1"]]
        self.assertEqual(values["afterFrames"], expected)
        main = (logs / "demo.log").read_text()
        times = [float(ms) for ms in re.findall(rf"mrt-storage-rtt {route} \w+ ([\d.]+)", main)]
        self.assertGreaterEqual(len(times), 20)
        self.assertEqual(len(times), main.count("mrt-storage-rtt"), "every call took the selected route")
        frame_logs = "".join(f.read_text() for f in logs.glob("demo-frame*.log"))
        self.assertIn(f"mrt-storage-rtt {route} setItem", frame_logs)
        self.assertEqual(frame_logs.count(f"mrt-storage-rtt {route}"), frame_logs.count("mrt-storage-rtt"))

        session, batches = self.snapshot()
        batches, elements = self.collect(session, lambda e: self.text(e.get("result", {"c": []})) == "storage done", batches, limit=30)
        self.assertEqual(self.text(elements["result"]), "storage done")
        self.send_input(session, batches[-1]["seq"], elements["next"])
        self.navigated(session)
        self.until(lambda: logged("demo-nav1.log", "STORAGE_NEXT"), timeout=30)
        after_navigation = logged("demo-nav1.log", "STORAGE_NEXT")
        self.assertEqual(after_navigation["items"], expected)
        self.assertIn(f"mrt-storage-rtt {route} items", (logs / "demo-nav1.log").read_text())

        self.call("stop", {})
        self.assertEqual(self.proc.wait(timeout=10), 0)
        summary = json.loads((self.root / "result.json").read_text())["demo"]
        if direct:
            self.assertGreaterEqual(summary["requests"]["storage"], len(times))
        self.proc.stdout.close()
        # a new driver on the same store: the items are still there
        self.start_driver()
        self.until(lambda: logged("demo.log", "STORAGE_RESTART"), timeout=30)
        restart = logged("demo.log", "STORAGE_RESTART")
        self.assertEqual(restart["items"], expected)
        self.assertIn(f"mrt-storage-rtt {route} items", (logs / "demo.log").read_text())
        if os.environ.get("MRT_STORAGE_COMPARE") == "1":
            times.sort()
            print("STORAGE_COMPARE " + json.dumps({"route": route, "values": values, "next": after_navigation, "restart": restart,
                                                   "calls": len(times), "rtt_p50_ms": statistics.median(times),
                                                   "rtt_p95_ms": times[(len(times) * 95 + 99) // 100 - 1]}, sort_keys=True))

    # (task 6a3e0) the decisions test_direct_permissions saves in the profile: the page's origin, and
    # its frames' origins (another site, and an insecure context), which the page's site never reads
    def write_permission_profile(self, port):
        profile = self.root / "empty-profile"
        profile.mkdir(exist_ok=True)
        page, cross, insecure = (f"http://{host}:{port}" for host in ("localhost", "127.0.0.1", "0.0.0.0"))
        expired = int(time.time() * 1000) - 10000
        rows = [(page, "desktop-notification", 1, 0, 0), (page, "geo", 2, 0, 0), (page, "persistent-storage", 1, 0, 0),
                (page, "camera", 3, 0, 0), (page, "microphone", 1, 0, 0), (page, "midi", 1, 1, expired),
                (cross, "desktop-notification", 1, 0, 0), (cross, "persistent-storage", 1, 0, 0),
                (insecure, "desktop-notification", 1, 0, 0), (insecure, "persistent-storage", 1, 0, 0)]
        with contextlib.closing(sqlite3.connect(profile / "permissions.sqlite")) as db:
            db.execute("CREATE TABLE moz_perms(origin TEXT, type TEXT, permission INT, expireType INT, expireTime INT)")
            db.executemany("INSERT INTO moz_perms VALUES (?,?,?,?,?)", rows)
            db.commit()
        self.permission_rows = rows

    def test_direct_permissions(self):
        """Task 6a3e0: permissions and navigator.storage on the route MRT_DIRECT_FETCH and
        MRT_DIRECT_PERMISSIONS select: every query against the profile's saved decisions (granted,
        denied, Always Ask, expired), Notification's permission and request, geolocation's answer,
        estimate(), persisted() and persist(); the same in a worker, a same-origin frame, another
        site's frame (a third party: no saved decision of its own, so its persist() stays pending) and
        an insecure context's frame; a navigation and a new driver on the same store. No route writes
        the profile or saves a decision it did not read there. Run on the routes and compare the
        PERMISSIONS_COMPARE lines (printed with MRT_PERMISSIONS_COMPARE=1)."""
        direct = os.environ.get("MRT_DIRECT_FETCH", "1") == "1" and os.environ.get("MRT_DIRECT_PERMISSIONS", "1") == "1"
        route = "direct" if direct else "driver"
        logs = self.root / "logs"
        profile_db = self.root / "empty-profile" / "permissions.sqlite"
        profile_bytes = profile_db.read_bytes()
        def logged(name, tag):
            text = (logs / name).read_text() if (logs / name).exists() else ""
            found = re.search(tag + r" (.*)", text)
            return json.loads(found.group(1)) if found else None

        self.until(lambda: logged("demo.log", "PERMISSIONS_VALUES") or logged("demo.log", "PERMISSIONS_FAILED"), timeout=60)
        self.assertIsNone(logged("demo.log", "PERMISSIONS_FAILED"))
        values = logged("demo.log", "PERMISSIONS_VALUES")
        estimate = [10 * 1024 * 1024, "number"]
        page = {"secure": True, "notification": "granted", "storage": "object", "persisted": False, "estimate": estimate, "geolocation": 1,
                "query": {"geolocation": "denied", "notifications": "granted", "push": "granted", "persistent-storage": "granted",
                          "midi": "prompt", "camera": "granted", "microphone": "granted", "screen-wake-lock": "granted",
                          "storage-access": "prompt"}}
        self.assertEqual(values["page"], page)
        self.assertEqual(values["requests"], {"requestNotification": "granted", "persist": True})
        self.assertTrue(values["persistedAfter"])
        self.assertEqual(values["worker"], {"query": {"geolocation": "denied", "notifications": "granted", "persistent-storage": "granted",
                                                      "camera": "granted"}, "persisted": True, "estimate": estimate})
        frames = values["frames"]
        self.assertEqual(frames["same"]["probe"], dict(page, persisted=True))
        self.assertEqual(frames["same"]["requests"], {"requestNotification": "granted", "persist": True})
        # another site's frame: a third party, so not its origin's saved decisions
        self.assertEqual(frames["cross"]["probe"]["query"]["notifications"], "prompt")
        self.assertEqual(frames["cross"]["probe"]["notification"], "default")
        self.assertEqual(frames["cross"]["probe"]["persisted"], False)
        self.assertEqual(frames["cross"]["requests"], {"requestNotification": "default", "persist": "pending"})
        # an insecure context: no notification, no navigator.storage, geolocation refused
        insecure = frames["insecure"]["probe"]
        self.assertEqual([insecure["secure"], insecure["notification"], insecure["geolocation"]], [False, "denied", 1])
        main = (logs / "demo.log").read_text()
        times = [float(ms) for ms in re.findall(rf"mrt-permissions-rtt {route} \w+ ([\d.]+)", main)]
        self.assertGreaterEqual(len(times), 20)
        self.assertEqual(len(times), main.count("mrt-permissions-rtt"), "every call took the selected route")
        frame_logs = "".join(f.read_text() for f in logs.glob("demo-frame*.log"))
        self.assertIn(f"mrt-permissions-rtt {route} query", frame_logs)
        self.assertEqual(frame_logs.count(f"mrt-permissions-rtt {route}"), frame_logs.count("mrt-permissions-rtt"))

        session, batches = self.snapshot()
        batches, elements = self.collect(session, lambda e: self.text(e.get("result", {"c": []})) == "permissions done", batches, limit=30)
        self.assertEqual(self.text(elements["result"]), "permissions done")
        self.send_input(session, batches[-1]["seq"], elements["next"])
        self.navigated(session)
        self.until(lambda: logged("demo-nav1.log", "PERMISSIONS_NEXT"), timeout=30)
        after_navigation = logged("demo-nav1.log", "PERMISSIONS_NEXT")
        self.assertEqual(after_navigation, dict(page, persisted=True))
        self.assertIn(f"mrt-permissions-rtt {route} persisted", (logs / "demo-nav1.log").read_text())

        self.call("stop", {})
        self.assertEqual(self.proc.wait(timeout=10), 0)
        summary = json.loads((self.root / "result.json").read_text())["demo"]
        if direct:
            self.assertGreaterEqual(summary["requests"]["permissions"], len(times))
        self.proc.stdout.close()
        # a new driver on the same store: persist() is still granted
        self.start_driver()
        self.until(lambda: logged("demo.log", "PERMISSIONS_RESTART"), timeout=30)
        restart = logged("demo.log", "PERMISSIONS_RESTART")
        self.assertEqual(restart, dict(page, persisted=True))
        self.assertIn(f"mrt-permissions-rtt {route} persisted", (logs / "demo.log").read_text())
        self.call("stop", {})
        self.assertEqual(self.proc.wait(timeout=10), 0)
        self.proc.stdout.close()
        self.proc = None
        # no new grants: the profile is untouched, and the store holds only decisions the profile
        # saved for an origin read first-party, and the one persist() the page's saved decision granted
        self.assertEqual(profile_db.read_bytes(), profile_bytes)
        saved, persistent = set(), set()
        for path in (self.root / "store").rglob("*.sqlite"):
            with contextlib.closing(sqlite3.connect(path)) as db:
                tables = {row[0] for row in db.execute("SELECT name FROM sqlite_master WHERE type='table'")}
                if "permissions" in tables:
                    saved |= set(db.execute("SELECT origin, kind, action, expires FROM permissions"))
                if "persistent_origins" in tables:
                    persistent |= {row[0] for row in db.execute("SELECT origin FROM persistent_origins")}
        page_origin = f"http://localhost:{self.server.server_port}"
        self.assertTrue(saved <= {r[:3] + (r[4],) for r in self.permission_rows if r[0] == page_origin}, saved)
        self.assertEqual(persistent, {page_origin})
        if os.environ.get("MRT_PERMISSIONS_COMPARE") == "1":
            times.sort()
            print("PERMISSIONS_COMPARE " + json.dumps({"route": route, "values": values, "next": after_navigation, "restart": restart,
                                                       "saved": sorted(saved), "calls": len(times), "rtt_p50_ms": statistics.median(times),
                                                       "rtt_p95_ms": times[(len(times) * 95 + 99) // 100 - 1]}, sort_keys=True))

    def test_direct_idb(self):
        """Task 9a797: IndexedDB on the route MRT_DIRECT_FETCH and MRT_DIRECT_IDB select: an upgrade,
        structured clones, transaction order, auto-increment keys, abort, errors, cursors, a worker's
        connection, a same-origin frame's connection blocking the page's upgrade until it closes, a
        removed frame's connection not blocking one, another site's frame and the page's site under
        it, a navigation that leaves the page's connection open, and a new driver on the same store.
        Run on the routes and compare the IDB_COMPARE lines (printed with MRT_IDB_COMPARE=1)."""
        direct = os.environ.get("MRT_DIRECT_FETCH", "1") == "1" and os.environ.get("MRT_DIRECT_IDB", "1") == "1"
        route = "direct" if direct else "driver"
        logs = self.root / "logs"
        def logged(name, tag):
            text = (logs / name).read_text() if (logs / name).exists() else ""
            found = re.search(tag + r" (.*)", text)
            return json.loads(found.group(1)) if found else None

        self.until(lambda: logged("demo.log", "IDB_VALUES") or logged("demo.log", "IDB_FAILED"), timeout=90)
        self.assertIsNone(logged("demo.log", "IDB_FAILED"))
        values = logged("demo.log", "IDB_VALUES")
        self.assertEqual(values["upgrade"], [[[0, 1, "versionchange"]], 1, ["auto", "s"]])
        self.assertEqual(values["databases"], [["t", 1]])
        self.assertEqual(values["clone"], [["id", "name", "z", "a", "date", "map", "set", "bytes", "nested", "re", "lone", "big", "undef", "nul"],
                                           86400000, [[1, "x"]], ["y"], [1, 2, 3], {"b": {"c": [1, {"d": 2}]}}, "/x/gi", True, "12", True, None])
        # the reader of the written store starts after the writer completes and sees its write; the
        # reader of the other store does not wait for it
        order = values["order"]
        self.assertEqual(sorted(order), sorted(["w put", "w complete", "r1 get four", "r1 complete", "r2 count 0", "r2 complete"]))
        self.assertLess(order.index("w complete"), order.index("r1 get four"))
        self.assertLess(order.index("r2 count 0"), order.index("w complete"))
        self.assertEqual(values["autoKeys"], [1, 2, 3])
        self.assertEqual(values["abort"], ["abort null", "AbortError", None])
        self.assertEqual(values["constraint"], ["ConstraintError", "abort ConstraintError"])
        self.assertEqual(values["syncErrors"], ["DataError", "DataCloneError", "DataError", "NotFoundError", "NotFoundError", "NotFoundError"])
        self.assertEqual([values["inactive"], values["versionError"]], ["TransactionInactiveError", "VersionError"])
        self.assertEqual(values["cursors"], [[4, 3, 2], [["four", 4], ["one", 1], ["three", 3], ["two", 2]]])
        self.assertEqual(values["worker"], [1, "one"])
        self.assertEqual(values["frames"]["same"], 1)
        self.assertEqual(values["frames"]["cross"], [[], ["cross"]])
        # the page's site under another site's frame: the foreign-ancestor partition, no databases,
        # on every route (task d74f0)
        self.assertEqual(values["frames"]["ancestor"], [])
        # blocked at the page for the frame's connection, still open after its event, as in Firefox
        self.assertEqual(values["versionchange"], [[["page versionchange", 1, 2], ["blocked", 1, 2], ["upgradeneeded", 1, 2], ["success", 2]],
                                                   [["versionchange", 1, 2], ["closed"]]])
        # a removed frame's connection is closed with its window (task 9a797, on every route)
        self.assertEqual(values["removedFrame"], ["upgradeneeded 1", "success 2"])
        # and with its document, when the frame gets another one (task fe80fa6f)
        self.assertEqual(values["navigatedFrame"], ["upgradeneeded 1", "success 2"])
        # and so is one of another site's frame, whose runtime was killed (task a3732feb)
        self.assertEqual(values["removedCrossFrame"], ["upgradeneeded 1", "success 2"])
        if direct:
            self.assertEqual(values["endedWorker"], ["upgradeneeded 1", "success 2"])
        self.assertEqual(values["closed"], "InvalidStateError")
        expected = [2, ["auto", "s", "v2"], [[1, "one"], [2, "two"], [3, "three"], [4, "four"]], ["a", "b", "c"]]
        self.assertEqual(values["records"], expected)
        main = (logs / "demo.log").read_text()
        times = [float(ms) for ms in re.findall(rf"mrt-idb-rtt {route} \w+ ([\d.]+)", main)]
        self.assertGreaterEqual(len(times), 50)
        # the removed frame's window and the navigated one's released their connections (idbRelease)
        self.assertEqual(main.count(f"mrt-idb-rtt {route} release"), 2)
        self.assertEqual(len(times), main.count("mrt-idb-rtt"), "every call took the selected route")
        frame_logs = "".join(f.read_text() for f in logs.glob("demo-frame*.log"))
        self.assertIn(f"mrt-idb-rtt {route} open", frame_logs)
        self.assertEqual(frame_logs.count(f"mrt-idb-rtt {route}"), frame_logs.count("mrt-idb-rtt"))

        session, batches = self.snapshot()
        batches, elements = self.collect(session, lambda e: self.text(e.get("result", {"c": []})) == "idb done", batches, limit=30)
        self.assertEqual(self.text(elements["result"]), "idb done")
        self.send_input(session, batches[-1]["seq"], elements["next"])
        self.navigated(session)
        self.until(lambda: logged("demo-nav1.log", "IDB_NEXT") or logged("demo-nav1.log", "IDB_FAILED"), timeout=30)
        self.assertIsNone(logged("demo-nav1.log", "IDB_FAILED"))
        after_navigation = logged("demo-nav1.log", "IDB_NEXT")
        self.assertEqual(after_navigation, {"blocked": [], "upgraded": [3, ["auto", "next", "s", "v2"]] + expected[2:]})
        self.assertIn(f"mrt-idb-rtt {route} open", (logs / "demo-nav1.log").read_text())
        # the page's connection, left open, held nothing back: the replaced document's runtime and
        # API processes ended at the commit (mini_realsites.py switch), and the next document has its
        # own, on the same store; the old runtime sent no release
        self.assertEqual((logs / "demo.log").read_text().count(f"mrt-idb-rtt {route} release"), 2)

        self.call("stop", {})
        self.assertEqual(self.proc.wait(timeout=10), 0)
        summary = json.loads((self.root / "result.json").read_text())["demo"]
        if direct:
            self.assertGreaterEqual(summary["requests"]["idb"], len(times))
        self.proc.stdout.close()
        # a new driver on the same store: the databases are still there
        self.start_driver()
        self.until(lambda: logged("demo.log", "IDB_RESTART"), timeout=30)
        restart = logged("demo.log", "IDB_RESTART")
        self.assertEqual(restart, {"records": [3, ["auto", "next", "s", "v2"]] + expected[2:], "names": [["gone", 2], ["t", 3], ["worker", 2 if direct else 1]]})
        self.assertIn(f"mrt-idb-rtt {route} open", (logs / "demo.log").read_text())
        if os.environ.get("MRT_IDB_COMPARE") == "1":
            times.sort()
            print("IDB_COMPARE " + json.dumps({"route": route, "values": values, "next": after_navigation, "restart": restart,
                                               "calls": len(times), "rtt_p50_ms": statistics.median(times),
                                               "rtt_p95_ms": times[(len(times) * 95 + 99) // 100 - 1]}, sort_keys=True))

    def test_direct_crypto(self):
        """Task 4ea38: Web Crypto on the route MRT_DIRECT_FETCH and MRT_DIRECT_CRYPTO select, in the
        page, a worker, a same-origin frame and another site's frame (its own runtime and partition):
        import, generate, use and export, non-extractable keys refused, errors; then the bridge is
        dropped (a new API generation, no keys) and each global's keys are used again, imported again
        from their material. Run on the routes and compare the CRYPTO_COMPARE lines (printed with
        MRT_CRYPTO_COMPARE=1)."""
        direct = os.environ.get("MRT_DIRECT_FETCH", "1") == "1" and os.environ.get("MRT_DIRECT_CRYPTO", "1") == "1"
        route = "direct" if direct else "driver"
        logs = self.root / "logs"
        def logged(name, tag):
            text = (logs / name).read_text() if (logs / name).exists() else ""
            found = re.search(tag + r" (.*)", text)
            return json.loads(found.group(1)) if found else None

        self.until(lambda: logged("demo.log", "CRYPTO_VALUES") or logged("demo.log", "CRYPTO_FAILED"), timeout=60)
        self.assertIsNone(logged("demo.log", "CRYPTO_FAILED"))
        values = logged("demo.log", "CRYPTO_VALUES")
        self.assertIs(values["dropped"], True)
        first = values["first"]
        self.assertEqual(first["aes"], ["secret", False, "AES-GCM", "encrypt,decrypt"])
        self.assertEqual(first["exportNonExtractable"], "InvalidAccessError")
        self.assertEqual(first["hmac"], [False, 32, True])
        self.assertEqual(first["exportGenerated"], "InvalidAccessError")
        self.assertEqual(first["open"], [32, "o"])
        self.assertEqual(first["ecdsa"], [False, True, True])
        self.assertEqual(first["badLength"], "DataError")
        self.assertEqual(first["badUsage"], "InvalidAccessError")
        self.assertEqual(first["digest"], "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        again = {"decrypt": "sealed", "exportNonExtractable": "InvalidAccessError", "verify": True, "sign": 32,
                 "openSame": True, "ecdsa": True, "ecSign": 64, "newImport": True}
        self.assertEqual(values["again"], again)
        frames = values["frames"]
        for who in ("worker", "same", "cross"):
            with self.subTest(who=who):
                # (the same key material everywhere: the same ciphertext)
                self.assertEqual(frames[who]["first"], first)
                self.assertEqual(frames[who]["again"], again)
        self.assertEqual([frames["same"]["secure"], frames["cross"]["secure"]], [True, True])
        def off_route(text):
            # A connection to the API process the drop ended fails once: a worker's, and another
            # runtime's (the page's bridgeDrop clears only its own windows' connections). That call
            # asks the launcher, which answers bridgeNew; the retry connects again.
            lines = [line for line in text.splitlines() if "mrt-crypto-rtt" in line and f"rtt {route} " not in line]
            self.assertLessEqual(len(lines), 1 if direct else 0, lines)
            return len(lines)
        main = (logs / "demo.log").read_text()
        times = [float(ms) for ms in re.findall(rf"mrt-crypto-rtt {route} \w+ ([\d.]+)", main)]
        # (the page's and its worker's operations and reimports, and the same-origin frame's)
        self.assertGreaterEqual(len(times), 60)
        self.assertEqual(len(times) + off_route(main), main.count("mrt-crypto-rtt"))
        self.assertIn(f"mrt-crypto-rtt {route} token", main)
        frame_log = "".join(f.read_text() for f in logs.glob("demo-frame*.log"))
        self.assertIn(f"mrt-crypto-rtt {route} importKey", frame_log)
        self.assertEqual(frame_log.count(f"mrt-crypto-rtt {route}") + off_route(frame_log), frame_log.count("mrt-crypto-rtt"))

        self.call("stop", {})
        self.assertEqual(self.proc.wait(timeout=10), 0)
        summary = json.loads((self.root / "result.json").read_text())["demo"]
        if direct:
            self.assertGreaterEqual(summary["requests"]["crypto"], len(times))
        if os.environ.get("MRT_CRYPTO_COMPARE") == "1":
            times.sort()
            print("CRYPTO_COMPARE " + json.dumps({"route": route, "values": values, "calls": len(times),
                                                  "rtt_p50_ms": statistics.median(times),
                                                  "rtt_p95_ms": times[(len(times) * 95 + 99) // 100 - 1]}, sort_keys=True))

    def test_direct_ws(self):
        """Task 8b043: WebSockets on the route MRT_DIRECT_FETCH and MRT_DIRECT_WS select: a
        connection's events in order, messages both ways and closes from either side, a refused
        handshake and a close while connecting, the handshake's cookie, a worker's connection,
        another site's frame, a removed frame's connection and an ended frame runtime's, and the bridge dropped (the API process
        ends). While a worker's handshake is held, the page's fetch and document.cookie answer. Run on
        the routes and compare the WS_COMPARE lines (printed with MRT_WS_COMPARE=1)."""
        fetch_direct = os.environ.get("MRT_DIRECT_FETCH", "1") == "1"
        direct = fetch_direct and os.environ.get("MRT_DIRECT_WS", "1") == "1"
        route = "direct" if direct else "driver"
        logs = self.root / "logs"
        def logged(name, tag):
            text = (logs / name).read_text() if (logs / name).exists() else ""
            found = re.search(tag + r" (.*)", text)
            return json.loads(found.group(1)) if found else None

        self.until(lambda: logged("demo.log", "WS_VALUES") or logged("demo.log", "WS_FAILED"), timeout=60)
        self.assertIsNone(logged("demo.log", "WS_FAILED"), (logs / "demo.log").read_text()[-3000:])
        values = logged("demo.log", "WS_VALUES")
        port = self.server.server_port
        self.assertEqual(values["constructed"], [0, f"ws://localhost:{port}/ws/echo?tag=main", ""])
        self.assertEqual(values["opened"], [1, "chat", ""])
        self.assertEqual(values["main"], ["open", "message hello", "message binary 3", "close 1000 true "])
        self.assertEqual(values["closing"], 2)
        self.assertEqual(values["cookieAfterHandshake"], ["ws_main=1"])
        self.assertEqual(values["serverClose"], ["open", "close 4001 true server bye"])
        self.assertEqual(values["refused"], [["error", "close 1006 false "], 3])
        self.assertEqual(values["closedConnecting"], ["error", "close 1006 false "])
        self.assertEqual(values["badUrl"], "SyntaxError")
        self.assertEqual(values["worker"], ["open", "message w", "close 1000 true "])
        self.assertEqual(values["held"], ["open", "close 1000 true "])
        self.assertIs(values["cookieDuringHeld"], True)
        self.assertEqual(values["cross"], {"seen": ["open", "message x", "close 1000 true "], "cookie": ["ws_cross=1"]})
        self.assertIs(values["dropped"], True)
        self.assertEqual(values["lost"], ["open", "close 1006 false "])
        self.assertEqual(values["again"], ["open", "message again", "close 1005 true "])
        log, probes = self.ws_log, self.ws_probes
        # the handshakes sent the page's cookies: main's own, set by its 101, was in the jar for the next
        self.assertIn("ws_main=1", log["bye"]["cookie"] or "")
        self.assertEqual(log["main"]["end"], "close 1000")
        self.assertEqual(log["lost"]["end"], "eof")
        # the page's fetch and document.cookie while the worker's handshake was held (its 101 at 1.5 s):
        # answered within it whenever the API process serves them beside the handshake, i.e. unless
        # every call goes through the launcher's pipe (MRT_DIRECT_FETCH=0)
        held = log["held"]
        during = probes["1"] < held["opened"] and probes["2"] < held["opened"]
        self.assertGreater(probes["1"], held["came"])
        if fetch_direct:
            self.assertTrue(during, (held, probes))
        # a removed frame's connection, and one of a frame runtime that ended with its frame: closed
        # as going away (Firefox's 1001), by the API process when the direct channel ends, by the
        # window's release (bridge.js windowClosed) or the launcher's (close_frame) on its route (task a02c9)
        self.assertEqual(values["childEnd"], "close 1001")
        self.assertEqual(values["crossEnd"], "close 1001")

        main = (logs / "demo.log").read_text()
        times = [float(ms) for ms in re.findall(rf"mrt-ws-rtt {route} \w+ ([\d.]+)", main)]
        # (after the drop, a connection to the ended API process fails once and asks the launcher)
        off = [line for line in main.splitlines() if "mrt-ws-rtt" in line and f"rtt {route} " not in line]
        self.assertLessEqual(len(off), 2 if direct else 0, off)
        self.assertGreaterEqual(len(times), 20)
        frame_log = "".join(f.read_text() for f in logs.glob("demo-frame*.log"))
        self.assertIn(f"mrt-ws-rtt {route} open", frame_log)
        self.call("stop", {})
        self.assertEqual(self.proc.wait(timeout=10), 0)
        summary = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertGreaterEqual(summary["requests"]["ws"], len(times))
        # the launcher logged each open, on either route
        opened = [json.loads(line) for f in logs.glob("demo*requests.jsonl") for line in f.read_text().splitlines() if "WEBSOCKET" in line]
        if os.environ.get("MRT_WS_COMPARE") == "1":
            times.sort()
            print("WS_COMPARE " + json.dumps({"route": route, "fetch_direct": fetch_direct, "values": values, "calls": len(times),
                                              "held_ms": round((held["opened"] - held["came"]) * 1000),
                                              "probes_ms": [round((probes[n] - held["came"]) * 1000) for n in ("1", "2")],
                                              "opened_logged": len(opened),
                                              "rtt_p50_ms": statistics.median(times),
                                              "rtt_p95_ms": times[(len(times) * 95 + 99) // 100 - 1]}, sort_keys=True))

    def test_direct_webgl_values(self):
        """Task f6d0a: the page's WebGL answers with no viewer attached, on the route MRT_DIRECT_WEBGL
        selects; the replay journal's overflow loses the context and the page restores it. Run on
        both routes and compare the WEBGL_VALUES lines (printed with MRT_WEBGL_COMPARE=1)."""
        route = "direct" if os.environ.get("MRT_DIRECT_WEBGL", "1") == "1" else "driver"
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "WEBGL_DONE" in log.read_text(), timeout=60)
        text = log.read_text()
        values = json.loads(re.search(r"WEBGL_VALUES (.*)", text).group(1))
        self.assertEqual(values["red"], [255, 0, 0, 255])
        self.assertEqual(values["texture"][:2], [[0, 0, 255, 255], [0, 255, 0, 255]])
        self.assertEqual(values["errors"], [1280, 1280, 0])
        self.assertEqual(values["webgl2"][0], [3, 4, 5, 6])
        self.assertEqual(values["webgl2Pixel"], [0, 0, 255, 255])
        self.assertEqual(values["lostNow"], [True, 37442, 0])
        self.assertEqual(values["restored"][2:], [[0, 255, 0, 255], ["lost", "restored"]])
        self.assertEqual(values["overflow"], [["lost", "restored", "lost", "restored"], False, [0, 255, 0, 255]])
        self.assertEqual(text.count("mrt-webgl-rtt direct"), 0 if route == "driver" else text.count("mrt-webgl-rtt"))
        self.call("stop", {})
        self.assertEqual(self.proc.wait(timeout=10), 0)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        viewer = result["viewer"]
        self.assertEqual(result["js_errors"], 0)
        self.assertEqual(viewer["webgl_overflows"], 1)
        self.assertEqual(viewer["webgl_dummy"], 0)
        self.assertEqual(viewer["webgl_direct"] > 0, route == "direct")
        self.assertEqual(viewer["webgl_direct"], viewer["webgl_native"] if route == "direct" else 0)
        if os.environ.get("MRT_WEBGL_COMPARE") == "1":
            times = [float(ms) for ms in re.findall(rf"mrt-webgl-rtt {route} batch ([\d.]+)", text)]
            times.sort()
            print("WEBGL_COMPARE " + json.dumps({"route": route, "values": values, "batches": viewer["webgl_native"],
                                                 "rtt_p50_ms": statistics.median(times) if times else None}, sort_keys=True))

    def test_frame_login_initialization(self):
        session, batches = self.snapshot()
        _, elements = self.collect(session, lambda e: "state" in e and self.text(e["state"]) == "removed:1", batches, limit=3)
        self.assertEqual(self.text(elements["state"]), "removed:1")

    def test_frame_document_referrer(self):
        session, batches = self.snapshot()
        _, elements = self.collect(session, lambda e: self.text(e.get("state", {"c": []})).startswith("{"), batches, limit=30)
        origin = f"http://localhost:{self.server.server_port}/"
        self.assertEqual(json.loads(self.text(elements["state"])),
                         {"same": origin + "refs.html?source", "cross": origin, "hidden": ""})

    def test_user_activation_frames(self):
        """Which windows an input in a frame activates (GAPS B570), as Firefox 162 does: the frame's, those
        around it and those of its origin below it; Shift activates none, and showPicker() uses it up in all.
        Each state is the page, its same-origin frame, the frame in that one and a data: URL's frame. The page
        also has a frame of another site, in a runtime of its own, with a frame in it (B645)."""
        session, batches = self.snapshot()
        batches, el = self.collect(session, lambda e: {"in-same", "in-other", "in-deep", "use"} <= e.keys(), batches, limit=30)
        steps = [("keydown", "use", None, "-- -- -- --"), ("click", "in-same", "same", "AH AH AH --"),
                 ("click", "use", None, "-H -H -H --"), ("click", "in-other", "other", "AH -H -H AH")]
        def send(task, kind, target, outer):
            i = el[target]["i"]
            self.call("input", {"session": session, "ack": batches[-1]["seq"], "events": [{
                "type": kind, "iface": "KeyboardEvent" if kind == "keydown" else "MouseEvent", "target": i, "active": i,
                "task": task, "bubbles": True, "cancelable": True, "composed": True, "scroll": [0, 0],
                "fields": {"key": "Shift"} if kind == "keydown" else {"button": 0}, **({"outerActive": el[outer]["i"]} if outer else {})}]})
        for task, (kind, target, outer, _) in enumerate(steps, 1):
            send(task, kind, target, outer)
            wanted = ",".join(state for *_, state in steps[:task])
            batches, el = self.collect(session, lambda e: len(self.text(e["out"])) >= len(wanted), batches)
            self.assertEqual(self.text(el["out"]), wanted, f"{kind} in {target}")
        send(len(steps) + 1, "click", "in-deep", "far")
        batches, el = self.collect(session, lambda e: self.text(e["far-out"]), batches)
        self.assertEqual(self.text(el["far-out"]), "AH AH")

    def test_user_activation_sites(self):
        """Which windows an input activates, and which lose the activation once it is used, when frames of
        another site are among them, each in a runtime of its own (GAPS B645). The lines are what Firefox
        162 logged for the same clicks: the clicked window's state in its listener, then those of the page,
        its frame, another site's, the two frames in that one (the page's site, its own), and one more of
        the other site."""
        session, batches = self.snapshot()
        lines = ["loaded -- -- -- -- -- --",
                 "act same AH: AH AH -- -- -- --",
                 "use top -H: -H -H -- -H -- --",
                 "act far AH: AH -H AH -H AH --",
                 "use far -H: -H -H -H -H -H --",
                 "act back AH: AH -H AH AH -H --",
                 "use top -H: -H -H -H -H -H --",
                 "act top AH: AH AH -H AH -H --",
                 "use far -H: -H -H -H -H -H --",
                 "act deep AH: AH -H AH -H AH --",
                 "act beside AH: AH -H -H -H -H AH"]
        outer = {"same": "frame-same", "far": "frame-far", "back": "frame-far", "deep": "frame-far", "beside": "frame-beside"}
        for task, line in enumerate(lines):
            if task:
                kind, role = line.split()[:2]
                if role == "beside":
                    # (the activation before it runs out; a session that does not poll ends)
                    batches, el = self.collect(session, lambda e: False, batches, limit=5.3)
                i = el[f"{kind}-{role}"]["i"]
                self.call("input", {"session": session, "ack": batches[-1]["seq"], "events": [{
                    "type": "click", "iface": "MouseEvent", "target": i, "active": i, "task": task, "bubbles": True, "cancelable": True,
                    "composed": True, "scroll": [0, 0], "fields": {"button": 0}, **({"outerActive": el[outer[role]]["i"]} if role in outer else {})}]})
            wanted = "".join(f"{l};" for l in lines[:task + 1])
            batches, el = self.collect(session, lambda e: "act-deep" in e and len(self.text(e["out"])) >= len(wanted), batches, limit=30)
            self.assertEqual(self.text(el["out"]).split(";")[-2:-1], [line])

    def frame_top_navigation(self, outer="f"):
        """GAPS B443: wait until the frame's unactivated top navigation was refused, click its
        Log in button, and return the destination's info, once the first document was replaced,
        and the request the driver made for it"""
        def attached():
            # (the first document's session is refused, 409, while a navigation replaces it)
            try:
                return self.document()
            except HTTPError as e:
                e.close()
                return None, None, {}
        # (a cross-site frame's nodes come in its remote frame's batches: collect has them)
        session, batches = self.snapshot()
        batches, el = self.collect(session, lambda e: self.text(e.get("s", {"c": []})).startswith("unactivated"), batches, limit=30)
        seq = batches[-1]["seq"]
        self.assertEqual(self.text(el["s"]), "unactivated SecurityError")
        go = el["go"]["i"]
        self.call("input", {"session": session, "ack": seq, "events": [{
            "type": "click", "iface": "MouseEvent", "target": go, "active": go, "outerActive": el[outer]["i"], "task": 1,
            "bubbles": True, "cancelable": True, "composed": True, "fields": {"button": 0}, "scroll": [0, 0]}]})
        end = time.monotonic() + 30
        while time.monotonic() < end:
            _, _, el = attached()
            if "info" in el:
                return self.info(el), self.nav_requests[-1]
            time.sleep(0.2)
        self.fail("the top did not navigate; driver log: " + (self.root / "driver.log").read_text()[-3000:])

    def test_frame_top_navigation_same_site(self):
        """Task 058f4 (GAPS B443): a same-site frame of another origin (a window of the page's
        runtime, as Schwab's login frame) sets top.location.href to a URL of the same site after
        its load, with no user activation: the top navigates, as Firefox 164 allows (bug 2095354),
        with the frame's origin as referrer (strict-origin-when-cross-origin) and a new history
        entry; the javascript: URL it tried did not run in the top."""
        port, port2 = self.server.server_port, self.server2.server_port
        end = time.monotonic() + 30
        while time.monotonic() < end:
            try:
                el = self.document()[2]
            except HTTPError as e:
                e.close()
                el = {}
            if "info" in el:
                break
            time.sleep(0.2)
        else:
            self.fail("the top did not navigate; driver log: " + (self.root / "driver.log").read_text()[-3000:])
        info, request = self.info(el), self.nav_requests[-1]
        self.assertEqual(info["href"], f"http://localhost:{port}/nav-echo?step=frametop-href")
        self.assertEqual((info["referrer"], info["length"]), (f"http://localhost:{port2}/", 2))
        self.assertEqual(request["Referer"], f"http://localhost:{port2}/")

    def test_frame_top_navigation_same_site_at_load(self):
        """GAPS B444 (task e08bf): as _same_site, from the frame's load handler, when the top has
        not completely loaded (its load waits for the frame's): the navigation replaces the top's
        history entry, history.length 1, as Firefox 164 (test-data/results/058f4/
        firefox164-at-load.txt)"""
        port, port2 = self.server.server_port, self.server2.server_port
        end = time.monotonic() + 30
        while time.monotonic() < end:
            try:
                el = self.document()[2]
            except HTTPError as e:
                e.close()
                el = {}
            if "info" in el:
                break
            time.sleep(0.2)
        else:
            self.fail("the top did not navigate; driver log: " + (self.root / "driver.log").read_text()[-3000:])
        info = self.info(el)
        self.assertEqual(info["href"], f"http://localhost:{port}/nav-echo?step=frametop-href")
        self.assertEqual((info["referrer"], info["length"]), (f"http://localhost:{port2}/", 1))

    def test_frame_top_navigation_same_site_to_cross_site(self):
        """GAPS B443 (tasks ae8ce, 058f4): the same-site frame sets top.location.href to a URL of
        another site: refused without user activation (the same-site exemption needs the
        destination of the top's site, Firefox 164), then, from its button's click, the top
        navigates with the frame's origin as referrer and a new history entry, as in Firefox."""
        port, port2 = self.server.server_port, self.server2.server_port
        info, request = self.frame_top_navigation()
        self.assertEqual(info["href"], f"http://127.0.0.1:{port}/nav-echo?step=frametop-href")
        self.assertEqual((info["referrer"], info["length"]), (f"http://localhost:{port2}/", 2))
        self.assertEqual(request["Referer"], f"http://localhost:{port2}/")

    def frame_top_navigation_late(self):
        """Task b9351: click the late frame's Log in button and return the time the click was
        sent, the session and its batches so far"""
        session, batches = self.snapshot()
        batches, el = self.collect(session, lambda e: "go" in e and "s" in e, batches, limit=30)
        go = el["go"]["i"]
        clicked = time.monotonic()
        self.call("input", {"session": session, "ack": batches[-1]["seq"], "events": [{
            "type": "click", "iface": "MouseEvent", "target": go, "active": go, "outerActive": el["f"]["i"], "task": 1,
            "bubbles": True, "cancelable": True, "composed": True, "fields": {"button": 0}, "scroll": [0, 0]}]})
        return clicked, session, batches

    def test_frame_top_navigation_same_site_late(self):
        """Task b9351 (Schwab's sign-in): the same-site frame's click starts a login request that
        answers 5.5 s later, then it sets top.location.href to a same-site URL. Its activation has
        run out by then (5 s), but the same-site exemption (Firefox 164, task 058f4) lets the top
        navigate, as Schwab's iframeBust$ redirect needs in a viewer slower than Firefox."""
        port, port2 = self.server.server_port, self.server2.server_port
        clicked, _, _ = self.frame_top_navigation_late()
        end = time.monotonic() + 30
        while time.monotonic() < end:
            try:
                el = self.document()[2]
            except HTTPError as e:
                e.close()
                el = {}
            if "info" in el:
                break
            time.sleep(0.2)
        else:
            self.fail("the top did not navigate; driver log: " + (self.root / "driver.log").read_text()[-3000:])
        self.assertGreater(time.monotonic() - clicked, 5.5)
        info, request = self.info(el), self.nav_requests[-1]
        self.assertEqual(info["href"], f"http://localhost:{port}/nav-echo?step=frametop-href")
        self.assertEqual((info["referrer"], info["length"]), (f"http://localhost:{port2}/", 2))
        self.assertEqual(request["Referer"], f"http://localhost:{port2}/")

    def test_frame_top_navigation_same_site_to_cross_site_late(self):
        """Task b9351: as _same_site_late, to a URL of another site: refused (SecurityError), as
        Firefox refuses it once the click's 5 s of activation have passed; the top stays."""
        clicked, session, batches = self.frame_top_navigation_late()
        batches, el = self.collect(session, lambda e: self.text(e.get("s", {"c": []})).startswith("late"), batches, limit=60)
        self.assertEqual(self.text(el["s"]), "late SecurityError")
        self.assertGreater(time.monotonic() - clicked, 5.5)
        self.assertFalse(any(r["path"].startswith("/nav-echo") for r in self.nav_requests))

    def test_frame_top_navigation_cross_site(self):
        """GAPS B443 (task ae8ce): a cross-site frame (a runtime of its own) calls
        top.location.replace(): refused without user activation, then, from its button's click,
        the top navigates through the driver, replacing its history entry, with the frame's origin
        as referrer, as in Firefox 162"""
        port = self.server.server_port
        info, request = self.frame_top_navigation()
        self.assertEqual(info["href"], f"http://localhost:{port}/nav-echo?step=frametop-replace")
        self.assertEqual((info["referrer"], info["length"]), (f"http://127.0.0.1:{port}/", 1))
        self.assertEqual(request["Referer"], f"http://127.0.0.1:{port}/")

    def direct_env_run(self):
        """Task 3ff29: load nav-env (page, worker, frame runtime), attach a second viewer session,
        navigate to an isolated document; return every env reply from the runtimes' logs, by log,
        after checking each took the route MRT_DIRECT_ENV selects and the driver counted it. With
        MRT_ENV_COMPARE=1 print them, to compare the two routes' runs."""
        route = "direct" if os.environ.get("MRT_DIRECT_ENV", "1") == "1" else "driver"
        session, batches = self.snapshot()
        batches, elements = self.collect(session, lambda e: self.text(e.get("state", {"c": []})) == "env-page true", batches, limit=30)
        pid = self.call("runtimes")[0]["pid"]
        # (a viewer reconnect: the runtime and its environment stay)
        session, seq, elements = self.document((640, 480))
        self.assertEqual(self.call("runtimes")[0]["pid"], pid)
        self.send_input(session, seq, elements["next"])
        self.navigated(session)
        self.until(lambda: self.text(self.document()[2].get("state", {"c": []})) == "isolated", timeout=20)
        self.call("stop", {})
        self.assertEqual(self.proc.wait(timeout=10), 0)
        logs = self.root / "logs"
        replies, times = {}, []
        for log in sorted(logs.glob("demo*.log")):
            lines = re.findall(r"^mrt-env (\w+) ([\d.]+) (.*)$", log.read_text(), re.M)
            if lines:
                self.assertEqual({r for r, _, _ in lines}, {route}, log.name)
                replies[log.name] = [json.loads(reply) for _, _, reply in lines]
                times += [float(ms) for _, ms, _ in lines]
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(result["js_errors"], 0)
        # (the page's window and worker, the frame runtime and the navigation's runtime)
        self.assertEqual(result["requests"]["env"], sum(map(len, replies.values())))
        if os.environ.get("MRT_ENV_COMPARE") == "1":
            print("ENV_COMPARE " + json.dumps({"route": route, "replies": replies, "ms": times}, sort_keys=True))
        return replies

    def test_direct_env_replies(self):
        """Task 3ff29: env's replies with the built-in profile, on either route"""
        replies = self.direct_env_run()
        page, frame, nav = replies["demo.log"][0]["ok"], next(v for k, v in replies.items() if "frame" in k)[0]["ok"], replies["demo-nav1.log"][0]["ok"]
        self.assertTrue(page["navigator"]["userAgent"].endswith(" MiniRuntime/0.1"))
        self.assertEqual([page["innerWidth"], page["innerHeight"]], [1280, 720])
        self.assertTrue(page["csp"])
        self.assertTrue(page["httpViewer"] and page["fetchAsync"] and page["imageAsync"])
        self.assertNotIn("remoteFrame", page)
        self.assertIsInstance(frame["remoteFrame"], int)
        self.assertEqual([frame["innerWidth"], frame["innerHeight"]], [320, 160])
        self.assertEqual(nav["navigation"]["history"]["index"], 1)
        # (the viewport of the viewer session the navigation started from)
        self.assertEqual([nav["innerWidth"], nav["innerHeight"]], [640, 480])

    def test_direct_env_explicit_profile(self):
        """Task 3ff29: env's replies from an explicit comparison recording (API_ENV), on either route"""
        replies = self.direct_env_run()
        page, nav = replies["demo.log"][0]["ok"], replies["demo-nav1.log"][0]["ok"]
        self.assertEqual(page["navigator"], {"userAgent": "explicit-profile", "platform": "Test", "languages": ["fr"]})
        self.assertEqual([page["innerWidth"], page["innerHeight"]], [1000, 700])
        self.assertEqual(nav["navigator"], {"userAgent": "explicit-isolated", "languages": ["fr"]})

    def test_frame_churn_releases_descriptors(self):
        """Retiring frames must release pipes/logs even while diagnostic Runtime objects live."""
        session, batches = self.snapshot()
        elements = self.elements(batches)
        self.call("input", {"session": session, "ack": batches[-1]["seq"], "events": []})
        baseline = len(list(Path(f"/proc/{self.proc.pid}/fd").iterdir()))
        self.send_input(session, batches[-1]["seq"], elements["start"])
        batches, elements = self.collect(session, lambda e: e.get("cycles", {}).get("text") == "50", batches, limit=40)
        self.assertEqual(elements["cycles"]["text"], "50", self.stderr.name)
        self.until(lambda: len(list(Path(f"/proc/{self.proc.pid}/fd").iterdir())) <= baseline + 8)
        # Opening another document and then processing input must still work under the limit.
        self.send_input(session, batches[-1]["seq"], elements["next"], task=2)
        session, seq, elements = self.navigated(session)
        self.send_input(session, seq, elements["increment"], task=3)
        self.until(lambda: self.text(self.document()[2]["count"]) == "1")

    def fds(self):
        """How many descriptors the driver (the viewer service's process) holds"""
        return len(list(Path(f"/proc/{self.proc.pid}/fd").iterdir()))

    def nofile_soft(self):
        """The driver's open-files soft limit, from /proc"""
        for line in Path(f"/proc/{self.proc.pid}/limits").read_text().splitlines():
            if line.startswith("Max open files"):
                return int(line.split()[3])

    def flood_open_window(self, session, seq, element, task):
        """Click frame-flood.html's window.open; the new window's state once it is ready or failed"""
        self.send_input(session, seq, element, task=task)
        done = lambda ws: any(w["state"] in ("ready", "failed") for w in ws.values())
        states = self.window_states(session, seq, done)
        self.until(lambda: self.text(self.document()[2]["opened"]) == "object")
        return [w for w in states.values() if w["state"] in ("ready", "failed")][0]

    def test_frame_flood_raises_descriptor_limit(self):
        """B365: started at a soft open-files limit of 64, the driver raises it as Firefox does
        (to 65536 or the hard limit), so 40 live frame runtimes, which hold more descriptors than
        64, and a window.open after them work."""
        hard = resource.getrlimit(resource.RLIMIT_NOFILE)[1]
        self.assertEqual(self.nofile_soft(), min(65536, hard) if hard != resource.RLIM_INFINITY else 65536)
        session, batches = self.snapshot()
        elements = self.elements(batches)
        self.call("input", {"session": session, "ack": batches[-1]["seq"], "events": []})
        self.send_input(session, batches[-1]["seq"], elements["start"])
        batches, elements = self.collect(session, lambda e: e.get("loaded", {}).get("text") == "40", batches, limit=60)
        self.assertEqual(elements["loaded"]["text"], "40", self.stderr.name)
        # (the live frames' descriptors are past the limit the driver was started with)
        self.assertGreater(self.fds(), 64)
        self.assertEqual(self.flood_open_window(session, batches[-1]["seq"], elements["open"], task=2)["state"], "ready")
        self.assertIsNone(self.proc.poll())

    def test_frame_flood_at_descriptor_limit(self):
        """B365: with the limit kept at 64 (MRT_NOFILE_RAISE=0), the frames past it fail one by one
        (EMFILE) and the service goes on: once they are removed, input and window.open work."""
        session, batches = self.snapshot()
        elements = self.elements(batches)
        self.call("input", {"session": session, "ack": batches[-1]["seq"], "events": []})
        baseline = self.fds()
        self.send_input(session, batches[-1]["seq"], elements["start"])
        log = Path(self.stderr.name)
        end = time.monotonic() + 60
        while "not started" not in log.read_text() and time.monotonic() < end:
            time.sleep(0.5)
        self.assertIn("Too many open files", log.read_text())
        time.sleep(3)
        self.assertIsNone(self.proc.poll(), log.read_text()[-3000:])
        # The service answers again once the frames are gone (its own requests need descriptors too).
        session, seq, el = self.retry(self.document)
        self.retry(lambda: self.send_input(session, seq, el["clear"], task=2))
        self.until(lambda: self.fds() <= baseline + 8, timeout=60)
        session, seq, el = self.document()
        self.send_input(session, seq, el["increment"], task=3)
        self.until(lambda: self.text(self.document()[2]["count"]) == "1")
        session, seq, el = self.document()
        self.assertEqual(self.flood_open_window(session, seq, el["open"], task=4)["state"], "ready")
        self.assertIsNone(self.proc.poll())

    def retry(self, call, timeout=30):
        """`call()`, retried while the service cannot take the request (out of descriptors)"""
        end = time.monotonic() + timeout
        while True:
            try:
                return call()
            except (OSError, HTTPError):
                if time.monotonic() > end:
                    raise
                time.sleep(1)

    def policy_log(self, path):
        """The frame-policy lines of a runtime's log, from "frame-policy" on. In the *_equiv tests
        (task dd9cd) a script decision is written back as the built-in decision it stands for, so
        the pilot tests' expected lines apply unchanged: `reason=script rule=X` is `reason=ad rule=X`,
        the labels `same-site`, `hidden` and `ad-runtime.X` are those reasons, and `script=pass` and
        the geometry phase's own eager lines (which only a script adds) are left out."""
        lines = [l[l.index("frame-policy"):] for l in path.read_text().splitlines() if "frame-policy " in l]
        if not self._testMethodName.endswith("_equiv"):
            return lines
        # (the script did decide: it answered, and was never off or failing)
        self.assertTrue(not lines or [l for l in lines if "reason=script" in l or "script=pass" in l], lines)
        self.assertFalse([l for l in lines if re.search(r"script(-|=)(off|error|invalid|budget)", l)], lines)
        out = []
        for l in lines:
            if " trigger=geometry " in l and l.startswith("frame-policy eager "):
                continue
            l = l.replace(" script=pass", "")
            l = re.sub(r"reason=script cond=(\S+) rule=hidden\b", r"reason=hidden cond=\1", l)
            l = re.sub(r"reason=script rule=ad-runtime\.(\S+)", r"reason=ad-runtime rule=\1", l)
            l = l.replace("eager reason=script rule=same-site ", "eager reason=same-site ")
            out.append(l.replace("reason=script rule=", "reason=ad rule="))
        return out

    def frame_ads_click(self, elements, name, task):
        el = elements[name]["i"]
        return {"type": "click", "iface": "MouseEvent", "target": el, "active": el, "task": task,
                "bubbles": True, "cancelable": True, "composed": True, "fields": {"button": 0}}

    def test_frame_ad_policy(self):
        """Task ded77: with the launch's rules, a cross-site /ads/ frame below the fold waits: no
        request, no frame runtime, its about:blank in the copy, content reads leave it waiting, page
        script's clicks do not load it; the viewer's click loads it once. The same-site /ads/ frame,
        srcdoc, an ad with loading=eager and an unmatched cross-site frame load at once; an ad in
        view loads at the next tick; a lazy ad keeps the standard rule; a legacy <frame> ad waits.
        Each decision is a frame-policy line of the runtime's log."""
        port, port2 = self.server.server_port, self.server2.server_port
        logs = self.root / "logs"
        ads = lambda: sorted(path for host, path in self.ad_requests if host.startswith("127.0.0.1"))
        frame_runtimes = lambda: sorted(p.name for p in logs.glob("demo-frame*.log"))
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        # (the legacy frameset's same-site frame loads too, GAPS B387)
        loaded = lambda e: e.get("state", {}).get("text") == "parent loaded" and \
            {"same", "legacy-same"} <= set(e.get("ran", {}).get("text", "").split(",")) and "same" in e.get("loads", {}).get("text", "").split(",")
        batches, elements = self.collect(a, loaded)
        self.assertTrue(loaded(elements), {k: v.get("text") for k, v in elements.items() if k})
        time.sleep(1.0)  # (ticks and tasks that would release a held frame)
        batches, elements = self.collect(a, lambda e: False, batches, limit=0.5)
        # held: no 127.0.0.1 request at all (each ad, the legacy frame's, the lazy one), no frame runtime
        self.assertEqual(ads(), [])
        self.assertEqual(frame_runtimes(), [])
        self.assertEqual(sorted(path for host, path in self.ad_requests if host == f"localhost:{port2}"), ["/ads/ad.html?same"])
        self.assertEqual(elements["ran"]["text"], "legacy-same,same")
        self.assertEqual(elements["access"]["text"], "window about:blank")
        # the copy: the held frame is its about:blank placeholder, of this runtime, not a remote frame
        self.assertIn("f", elements["ad-far"])
        self.assertNotIn("rf", elements["ad-far"])
        # the viewer's click on the held frame: one request, one frame runtime, its load
        self.call("input", {"session": a, "ack": batches[-1]["seq"], "events": [self.frame_ads_click(elements, "ad-far", 1)]})
        released = lambda e: "far" in e.get("ran", {}).get("text", "").split(",") and "ad-far" in e.get("loads", {}).get("text", "").split(",")
        batches, elements = self.collect(a, released, batches)
        self.assertTrue(released(elements), (elements["ran"]["text"], elements["loads"]["text"]))
        self.assertEqual(ads(), ["/ads/ad.html?far"])
        self.assertEqual(len(frame_runtimes()), 1, frame_runtimes())
        # More: page script clicks a held ad (nothing), then an eager ad and an unmatched widget far
        # down (both at once) and an ad in view (at the next tick)
        self.call("input", {"session": a, "ack": batches[-1]["seq"], "events": [self.frame_ads_click(elements, "more", 2)]})
        more = lambda e: set(e.get("ran", {}).get("text", "").split(",")) >= {"eager", "widget", "near", "switch2"}
        batches, elements = self.collect(a, more, batches)
        self.assertTrue(more(elements), elements["ran"]["text"])
        time.sleep(1.0)
        self.assertEqual(ads(), ["/ads/ad.html?eager", "/ads/ad.html?far", "/ads/ad.html?near", "/ads/ad.html?switch2", "/widget.html?widget"])
        self.assertEqual(elements["ran"]["text"], "eager,far,legacy-same,near,same,switch2,widget")
        self.call("stop", {})
        self.proc.wait(timeout=15)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0)
        log = self.policy_log(logs / "demo.log")
        ad = lambda q: f"url=http://127.0.0.1:{port}/ads/ad.html?{q}"
        expect = [
            f"frame-policy eager reason=srcdoc trigger=insert frame=iframe id=srcdoc url=about:srcdoc",
            f"frame-policy eager reason=same-site trigger=insert frame=iframe id=same url=http://localhost:{port2}/ads/ad.html?same",
            f"frame-policy defer reason=ad rule=test-ads trigger=insert frame=iframe id=ad-far {ad('far')}",
            f"frame-policy defer reason=ad rule=test-ads trigger=insert frame=iframe id=ad-far2 {ad('far2')}",
            f"frame-policy eager reason=unmatched trigger=insert frame=iframe id=legacy url=frame-ads-set.html",
            f"frame-policy defer reason=ad rule=test-ads trigger=insert frame=frame id=legacy-ad {ad('legacy')}",
            f"frame-policy access reason=ad rule=test-ads via=contentWindow frame=iframe id=ad-far {ad('far')}",
            f"frame-policy release reason=ad rule=test-ads by=request outcome=started frame=iframe id=ad-far {ad('far')}",
            f"frame-policy defer reason=ad rule=test-ads trigger=attribute frame=iframe id=ad-switch {ad('switch2')}",
            f"frame-policy release reason=ad rule=test-ads by=loading outcome=started frame=iframe id=ad-switch {ad('switch2')}",
            f"frame-policy drop reason=ad rule=test-ads by=removed frame=iframe id=ad-gone {ad('gone')}",
            f"frame-policy eager reason=loading-eager trigger=insert frame=iframe id=ad-eager {ad('eager')}",
            f"frame-policy eager reason=unmatched trigger=insert frame=iframe id=widget url=http://127.0.0.1:{port}/widget.html?widget",
            f"frame-policy defer reason=ad rule=test-ads trigger=insert frame=iframe id=ad-near {ad('near')}",
            f"frame-policy release reason=ad rule=test-ads by=viewport outcome=started frame=iframe id=ad-near {ad('near')}",
        ]
        for line in expect:
            self.assertIn(line, log, "\n".join(log))
        # the lazy frame keeps the standard rule: deferred as lazy, never as an ad, not released
        self.assertFalse([l for l in log if "id=ad-lazy" in l and "reason=ad" in l], log)
        self.assertFalse([l for l in log if "release" in l and ("id=ad-far2" in l or "id=ad-lazy" in l)], log)

    def test_frame_ad_policy_expanded(self):
        """Task f07c5: the expanded pilot (VIEWER_FRAME_AD_EXPANDED) on frame-ads-expanded.html. A
        cross-site frame that is display:none or 1x1 out of view waits ("hidden", decided at the tick
        that would open its runtime) and loads when it becomes visible, or when the page reads its
        content (a helper it talks to), its latest src once; the visible, in-view 1x1, eager and
        same-site ones load at once, and one read before the first layout is never held. An ad's
        runtime holds its own frames ("ad-runtime", the rule inherited across two runtimes) until
        they near its viewport."""
        port, port2 = self.server.server_port, self.server2.server_port
        logs = self.root / "logs"
        got = lambda host: sorted(path.split("?")[1] for h, path in self.ad_requests if h.startswith(host) and "?" in path)
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        loaded = lambda e: e.get("state", {}).get("text") == "parent loaded" and \
            {"helper", "helper-early"} <= set(e.get("echo", {}).get("text", "").split(","))
        batches, elements = self.collect(a, loaded, limit=20)
        self.assertTrue(loaded(elements), {k: v.get("text") for k, v in elements.items() if k in ("state", "ran", "echo")})
        time.sleep(2.0)  # (ticks and tasks that would release a held frame; the nested runtimes)
        batches, elements = self.collect(a, lambda e: False, batches, limit=0.5)
        self.assertEqual(got("127.0.0.1"), ["grandchild", "helper", "helper-early", "nest", "none-eager", "tiny-near", "visible"])
        self.assertEqual(got("localhost"), ["child-near", "none-same"])
        self.call("input", {"session": a, "ack": batches[-1]["seq"], "events": [self.frame_ads_click(elements, "more", 1)]})
        more = lambda e: {"none-show", "none-switch3", "tiny-far"} <= set(e.get("ran", {}).get("text", "").split(","))
        batches, elements = self.collect(a, more, batches)
        self.assertTrue(more(elements), elements["ran"]["text"])
        time.sleep(1.0)
        self.assertEqual(got("127.0.0.1"), ["grandchild", "helper", "helper-early", "nest", "none-eager", "none-show",
                                            "none-switch3", "tiny-far", "tiny-near", "visible"])
        self.call("stop", {})
        self.proc.wait(timeout=15)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0)
        policy = self.policy_log
        log = policy(logs / "demo.log")
        w = lambda q: f"url=http://127.0.0.1:{port}/widget.html?{q}"
        expect = [
            f"frame-policy eager reason=unmatched trigger=insert frame=iframe id=visible {w('visible')}",
            f"frame-policy eager reason=loading-eager trigger=insert frame=iframe id=none-eager {w('none-eager')}",
            f"frame-policy defer reason=hidden cond=display-none trigger=geometry frame=iframe id=none {w('none')}",
            f"frame-policy defer reason=hidden cond=display-none trigger=geometry frame=iframe id=helper {w('helper')}",
            f"frame-policy access reason=hidden cond=display-none via=contentWindow frame=iframe id=helper {w('helper')}",
            f"frame-policy release reason=hidden cond=display-none by=access outcome=started frame=iframe id=helper {w('helper')}",
            f"frame-policy defer reason=hidden cond=tiny trigger=geometry frame=iframe id=tiny-far {w('tiny-far')}",
            f"frame-policy release reason=hidden cond=display-none by=visible outcome=started frame=iframe id=none-show {w('none-show')}",
            f"frame-policy defer reason=hidden cond=display-none trigger=geometry frame=iframe id=none-switch {w('none-switch3')}",
            f"frame-policy release reason=hidden cond=display-none by=visible outcome=started frame=iframe id=none-switch {w('none-switch3')}",
            f"frame-policy release reason=hidden cond=tiny by=visible outcome=started frame=iframe id=tiny-far {w('tiny-far')}",
            f"frame-policy drop reason=hidden cond=tiny by=removed frame=iframe id=tiny-gone {w('tiny-gone')}",
            f"frame-policy defer reason=ad rule=test-ads trigger=insert frame=iframe id=ad-nest url=http://127.0.0.1:{port}/ads/ad.html?nest",
            f"frame-policy release reason=ad rule=test-ads by=viewport outcome=started frame=iframe id=ad-nest url=http://127.0.0.1:{port}/ads/ad.html?nest",
        ]
        for line in expect:
            self.assertIn(line, log, "\n".join(log))
        # held for geometry only where it applies: never the visible, in-view, eager, same-site or early-read ones
        for name in ("visible", "tiny-near", "none-eager", "none-same", "helper-early"):
            self.assertFalse([l for l in log if f"id={name} " in l and "reason=hidden" in l], log)
        # the switched frame: its held navigation replaced, the latest one released once
        self.assertEqual(len([l for l in log if "release" in l and "id=none-switch " in l]), 1, log)
        self.assertFalse([l for l in log if "release" in l and "id=none " in l], log)
        # the ad's runtime and its child's: each frame held as ad-runtime with the inherited rule
        nested = [l for p in sorted(logs.glob("demo-frame*.log")) for l in policy(p)]
        for line in [
            f"frame-policy defer reason=ad-runtime rule=test-ads trigger=insert frame=iframe id=child-near url=http://localhost:{port2}/widget.html?child-near",
            f"frame-policy release reason=ad-runtime rule=test-ads by=viewport outcome=started frame=iframe id=child-near url=http://localhost:{port2}/widget.html?child-near",
            f"frame-policy defer reason=ad-runtime rule=test-ads trigger=insert frame=iframe id=child-far {w('child-far')}",
            f"frame-policy defer reason=ad-runtime rule=test-ads trigger=insert frame=iframe id=grandchild {w('grandchild')}",
            f"frame-policy release reason=ad-runtime rule=test-ads by=viewport outcome=started frame=iframe id=grandchild {w('grandchild')}",
        ]:
            self.assertIn(line, nested, "\n".join(nested))
        self.assertFalse([l for l in nested if "release" in l and "id=child-far " in l], nested)

    def frame_ad_handshake(self):
        """Task a22d1: frame-ads-handshake.html through one path: load, 3 s for the ticks and tasks
        that would release a held frame, then the Show button. Returns the completed handshakes and
        the 127.0.0.1 frame requests at each stage, and the policy lines of the runtime's log."""
        logs = self.root / "logs"
        got = lambda: sorted(path.split("?")[1] for h, path in self.ad_requests if h.startswith("127.0.0.1") and "?" in path)
        split = lambda e: sorted(set(e.get("done", {}).get("text", "").split(",")) - {""})
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        loaded = lambda e: e.get("state", {}).get("text") == "parent loaded"
        batches, elements = self.collect(a, loaded, limit=20)
        self.assertTrue(loaded(elements), {k: v.get("text") for k, v in elements.items() if k in ("state", "done")})
        time.sleep(3.0)
        batches, elements = self.collect(a, lambda e: False, batches, limit=0.5)
        st = {"loaded": {"done": split(elements), "requests": got()}}
        self.call("input", {"session": a, "ack": batches[-1]["seq"], "events": [self.frame_ads_click(elements, "show", 1)]})
        batches, elements = self.collect(a, lambda e: "hs-show" in split(e), batches, limit=10)
        time.sleep(1.0)
        batches, elements = self.collect(a, lambda e: False, batches, limit=0.5)
        st["shown"] = {"done": split(elements), "requests": got()}
        self.call("stop", {})
        self.proc.wait(timeout=15)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        st["js_errors"] = result["js_errors"]
        st["policy"] = self.policy_log(logs / "demo.log")
        return st

    def test_frame_ad_policy_handshake_expanded(self):
        """Task a22d1: frame-ads-handshake.html with the expanded pilot, against _off. Only the helper
        whose contentWindow the page reads, and the one made visible, load and complete their
        handshakes. A helper the page waits for through its load handler, or that speaks first, is
        held for its geometry for good: the expansion's compatibility regression (task a22d1's
        result; this test pins it, so a fix changes these lists)."""
        port = self.server.server_port
        st = self.frame_ad_handshake()
        self.assertEqual(st["loaded"]["done"], ["hs-read"])
        self.assertEqual(st["loaded"]["requests"], ["parent-first=hs-read"])
        self.assertEqual(st["shown"]["done"], ["hs-read", "hs-show"])
        self.assertEqual(st["shown"]["requests"], ["child-first=hs-show", "parent-first=hs-read"])
        self.assertEqual(st["js_errors"], 0)
        u = lambda q: f"url=http://127.0.0.1:{port}/frame-ads-hs-child.html?{q}"
        log = st["policy"]
        for line in [f"defer reason=hidden cond=display-none trigger=geometry frame=iframe id=hs-onload {u('parent-first=hs-onload')}",
                     f"defer reason=hidden cond=display-none trigger=geometry frame=iframe id=hs-child {u('child-first=hs-child')}",
                     f"defer reason=hidden cond=tiny trigger=geometry frame=iframe id=hs-tiny {u('child-first=hs-tiny')}",
                     f"release reason=hidden cond=display-none by=access outcome=started frame=iframe id=hs-read {u('parent-first=hs-read')}",
                     f"release reason=hidden cond=display-none by=visible outcome=started frame=iframe id=hs-show {u('child-first=hs-show')}"]:
            self.assertIn("frame-policy " + line, log, "\n".join(log))
        self.assertFalse([l for l in log if "release" in l and ("id=hs-onload " in l or "id=hs-child " in l or "id=hs-tiny " in l)], log)

    def test_frame_ad_policy_handshake_off(self):
        """Task a22d1: frame-ads-handshake.html without the pilot, the reference for _expanded: every
        hidden helper loads at insertion and completes its port handshake with the page, whoever
        speaks first."""
        st = self.frame_ad_handshake()
        every = ["hs-child", "hs-onload", "hs-read", "hs-show", "hs-tiny"]
        self.assertEqual(st["loaded"]["done"], every)
        self.assertEqual(st["shown"]["done"], every)
        self.assertEqual(st["js_errors"], 0)
        self.assertEqual(st["policy"], [])

    def frame_ad_script(self):
        """Task 85de4: frame-ads-script.html through one path: load, 2 s for the ticks and tasks that
        would release a held frame and for the ad's nested runtimes, then the viewer's click on the
        held s-defer frame, then the page's Read button (reads the hidden g-hide frame's content).
        Returns the 127.0.0.1 and localhost frame queries requested at each stage, the policy lines
        of the page's runtime and of the nested ones, and the run's js_errors."""
        logs = self.root / "logs"
        got = lambda: sorted(path.split("?")[1] for h, path in self.ad_requests if "?" in path)
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        loaded = lambda e: e.get("state", {}).get("text") == "parent loaded"
        start = time.monotonic()
        batches, elements = self.collect(a, loaded, limit=20)
        self.assertTrue(loaded(elements), {k: v.get("text") for k, v in elements.items() if k in ("state", "ran")})
        st = {"load_s": time.monotonic() - start}
        time.sleep(2.0)
        batches, elements = self.collect(a, lambda e: False, batches, limit=0.5)
        st["loaded"] = got()
        self.call("input", {"session": a, "ack": batches[-1]["seq"], "events": [self.frame_ads_click(elements, "s-defer", 1)]})
        batches, elements = self.collect(a, lambda e: "s-defer" in got(), batches, limit=10)
        self.call("input", {"session": a, "ack": batches[-1]["seq"], "events": [self.frame_ads_click(elements, "read", 2)]})
        batches, elements = self.collect(a, lambda e: "g-hide" in got(), batches, limit=10)
        time.sleep(1.0)
        st["end"] = got()
        self.call("stop", {})
        self.proc.wait(timeout=15)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        st["js_errors"] = result["js_errors"]
        policy = lambda path: [l[l.index("frame-policy"):] for l in path.read_text().splitlines() if "frame-policy " in l]
        st["policy"] = policy(logs / "demo.log")
        st["nested"] = [l for p in sorted(logs.glob("demo-frame*.log")) for l in policy(p)]
        return st

    def test_frame_ad_policy_script(self):
        """Task 85de4: the scripted frame policy with the rules. The script's defer holds a frame
        (reason=script, its label), released in view or by the viewer's click; its load beats a rule;
        pass, a throw, an invalid answer or label and a busy loop fall back to the rule, logged with
        script=<why>. loading=eager, loading=lazy and srcdoc are never asked. It is asked about a
        same-site frame too, and may hold it. Its facts are as documented; it sees no DOM, network or
        runtime natives. At the geometry check it holds a hidden frame (released by a content read)
        and lets a visible one load. An ad's runtime gives its frames' facts the inherited rule."""
        port, port2 = self.server.server_port, self.server2.server_port
        st = self.frame_ad_script()
        # (the busy loop costs its 5 ms budget, nothing more)
        self.assertLess(st["load_s"], 15)
        self.assertEqual(st["loaded"], ["child-far", "child-near", "g-visible", "grandchild", "nest", "s-eager", "s-facts", "s-load", "s-near"])
        self.assertEqual(st["end"], ["child-far", "child-near", "g-hide", "g-visible", "grandchild", "nest", "s-defer", "s-eager",
                                     "s-facts", "s-load", "s-near"])
        self.assertEqual(st["js_errors"], 0)
        w = lambda q: f"url=http://127.0.0.1:{port}/widget.html?{q}"
        ad = lambda q: f"url=http://127.0.0.1:{port}/ads/ad.html?{q}"
        log = st["policy"]
        for line in [
            f"defer reason=script rule=test-script trigger=insert frame=iframe id=s-near {w('s-near')}",
            f"release reason=script rule=test-script by=viewport outcome=started frame=iframe id=s-near {w('s-near')}",
            f"defer reason=script rule=test-script trigger=insert frame=iframe id=s-defer {w('s-defer')}",
            f"release reason=script rule=test-script by=request outcome=started frame=iframe id=s-defer {w('s-defer')}",
            f"eager reason=script trigger=insert frame=iframe id=s-load {ad('s-load')}",
            f"defer reason=ad rule=test-ads script=pass trigger=insert frame=iframe id=s-pass {ad('s-pass')}",
            f"defer reason=ad rule=test-ads script=error trigger=insert frame=iframe id=s-throw {ad('s-throw')}",
            f"defer reason=ad rule=test-ads script=invalid trigger=insert frame=iframe id=s-invalid {ad('s-invalid')}",
            f"defer reason=ad rule=test-ads script=invalid trigger=insert frame=iframe id=s-badlabel {ad('s-badlabel')}",
            f"defer reason=ad rule=test-ads script=budget trigger=insert frame=iframe id=s-loop {ad('s-loop')}",
            f"eager reason=loading-eager trigger=insert frame=iframe id=s-eager {w('s-eager')}",
            f"defer reason=script rule=same-site-held trigger=insert frame=iframe id=s-same url=http://localhost:{port2}/widget.html?s-same",
            f"eager reason=script rule=facts-ok trigger=insert frame=iframe id=s-facts url=http://127.0.0.1:{port}/widget.html/x/y?s-facts",
            f"defer reason=script rule=isolated trigger=insert frame=iframe id=s-probe {w('s-probe')}",
            f"eager reason=unmatched script=pass trigger=insert frame=iframe id=g-hide {w('g-hide')}",
            f"defer reason=script cond=display-none rule=geo-none trigger=geometry frame=iframe id=g-hide {w('g-hide')}",
            f"release reason=script cond=display-none rule=geo-none by=access outcome=started frame=iframe id=g-hide {w('g-hide')}",
            f"defer reason=script cond=tiny rule=geo-tiny trigger=geometry frame=iframe id=g-tiny {w('g-tiny')}",
            f"eager reason=script rule=geo-visible trigger=geometry frame=iframe id=g-visible {w('g-visible')}",
            f"defer reason=ad rule=test-ads script=pass trigger=insert frame=iframe id=ad-nest {ad('nest')}",
            f"release reason=ad rule=test-ads by=viewport outcome=started frame=iframe id=ad-nest {ad('nest')}",
        ]:
            self.assertIn("frame-policy " + line, log, "\n".join(log))
        self.assertIn('frame-policy script-error message="Error: thrown for s-throw"', [l[:l.index(" frame=")] for l in log], log)
        # never asked: eager, lazy and srcdoc frames
        self.assertFalse([l for l in log if "never-asked" in l or ("id=s-lazy " in l and "reason=lazy" not in l) or "id=s-srcdoc" in l and "script=" in l], log)
        # the ad's runtime: its in-view frame's facts carry the rule it inherits
        nested = st["nested"]
        self.assertIn(f"frame-policy defer reason=script rule=prov-test-ads trigger=insert frame=iframe id=child-near url=http://localhost:{port2}/widget.html?child-near", nested, nested)
        self.assertIn(f"frame-policy release reason=script rule=prov-test-ads by=viewport outcome=started frame=iframe id=child-near url=http://localhost:{port2}/widget.html?child-near", nested, nested)

    def test_frame_ad_policy_script_only(self):
        """Task 85de4: the scripted frame policy with no rules: the built-in policy it falls back to
        loads every frame at once, so a pass or a failure loads; the script's own holds stay."""
        port = self.server.server_port
        st = self.frame_ad_script()
        for q in ("s-pass", "s-throw", "s-invalid", "s-loop", "nest"):
            self.assertIn(q, st["loaded"])
        for q in ("s-defer", "s-probe", "s-same", "g-hide", "g-tiny"):
            self.assertNotIn(q, st["loaded"])
        self.assertIn("s-defer", st["end"])
        self.assertIn("g-hide", st["end"])
        self.assertEqual(st["js_errors"], 0)
        log = st["policy"]
        ad = lambda q: f"url=http://127.0.0.1:{port}/ads/ad.html?{q}"
        for line in [f"eager reason=unmatched script=pass trigger=insert frame=iframe id=s-pass {ad('s-pass')}",
                     f"eager reason=unmatched script=budget trigger=insert frame=iframe id=s-loop {ad('s-loop')}",
                     f"defer reason=script cond=display-none rule=geo-none trigger=geometry frame=iframe id=g-hide url=http://127.0.0.1:{port}/widget.html?g-hide"]:
            self.assertIn("frame-policy " + line, log, "\n".join(log))

    def test_frame_ad_policy_script_broken(self):
        """Task 85de4: a policy script that does not compile is left out: one script-off line, and
        every decision is the rules' alone (script=off)."""
        port = self.server.server_port
        st = self.frame_ad_script_broken()
        log = st
        off = [l for l in log if l.startswith("frame-policy script-off ")]
        self.assertEqual(len(off), 1, log)
        self.assertIn("setup: SyntaxError", off[0])
        ad = lambda q: f"url=http://127.0.0.1:{port}/ads/ad.html?{q}"
        for line in [f"defer reason=ad rule=test-ads script=off trigger=insert frame=iframe id=s-load {ad('s-load')}",
                     f"eager reason=unmatched script=off trigger=insert frame=iframe id=s-defer url=http://127.0.0.1:{port}/widget.html?s-defer"]:
            self.assertIn("frame-policy " + line, log, "\n".join(log))
        self.assertFalse([l for l in log if "reason=script" in l], log)

    def test_frame_ad_policy_script_overrun(self):
        """Task dd9cd: a decide that never returns. Each call is stopped at its 5 ms budget and the
        rules decide (script=budget); after the third overrun the script is off in that runtime
        (one script-off line, then script=off), and the page loads in about the time it takes with no
        script."""
        port = self.server.server_port
        start = time.monotonic()
        log = self.frame_ad_script_broken()
        self.assertLess(time.monotonic() - start, 15)
        asked = [l for l in log if " script=" in l and l.split()[1] in ("defer", "eager")]
        self.assertEqual([l for l in asked if "script=budget" in l], asked[:3], log)
        self.assertEqual(len(asked[:3]), 3, log)
        self.assertTrue(asked[3:] and all("script=off" in l for l in asked[3:]), log)
        off = [l for l in log if l.startswith("frame-policy script-off ")]
        self.assertEqual(len(off), 1, log)
        self.assertFalse([l for l in log if "reason=script" in l], log)
        self.assertIn(f"frame-policy defer reason=ad rule=test-ads script=off trigger=insert frame=iframe id=s-loop url=http://127.0.0.1:{port}/ads/ad.html?s-loop", log)

    def test_frame_ad_policy_script_setup_loop(self):
        """Task dd9cd: a script whose top level never ends is stopped at its 100 ms setup budget and
        is off from the start: one script-off line and every decision the rules' (script=off)."""
        start = time.monotonic()
        log = self.frame_ad_script_broken()
        self.assertLess(time.monotonic() - start, 15)
        off = [l for l in log if l.startswith("frame-policy script-off ")]
        self.assertEqual(len(off), 1, log)
        asked = [l for l in log if " script=" in l and l.split()[1] in ("defer", "eager")]
        self.assertTrue(asked and all("script=off" in l for l in asked), log)

    def test_frame_ad_policy_script_nodecide(self):
        """Task dd9cd: a script that defines no decide function is off from the start."""
        log = self.frame_ad_script_broken()
        off = [l for l in log if l.startswith("frame-policy script-off ")]
        self.assertEqual(len(off), 1, log)
        self.assertFalse([l for l in log if "reason=script" in l], log)

    # (task dd9cd) The pilot's tests again, with the policy written as a script (bench/frame-policy/):
    # the same behaviour and, read back through policy_log, the same frame-policy lines.
    def test_frame_ad_policy_equiv(self):
        """test_frame_ad_policy with test-rules.js alone, no rules"""
        self.test_frame_ad_policy()

    def test_frame_ad_policy_legacy_frame_equiv(self):
        """test_frame_ad_policy_legacy_frame with test-rules.js alone, no rules"""
        self.test_frame_ad_policy_legacy_frame()

    def test_frame_ad_policy_compat_equiv(self):
        """test_frame_ad_policy_compat with test-rules.js alone, no rules: hibernation and wake,
        reconnect, reinsertion, src changes while held and while loading, srcdoc, sandbox, eager"""
        self.test_frame_ad_policy_compat()

    def test_frame_ad_policy_expanded_equiv(self):
        """test_frame_ad_policy_expanded with the rules and test-expanded.js, no expansion"""
        self.test_frame_ad_policy_expanded()

    def test_frame_ad_policy_compat_expanded_equiv(self):
        """test_frame_ad_policy_compat_expanded with the rules and test-expanded.js, no expansion"""
        self.test_frame_ad_policy_compat_expanded()

    def test_frame_ad_policy_handshake_expanded_equiv(self):
        """test_frame_ad_policy_handshake_expanded with the rules and test-expanded.js: the script
        reproduces the expansion's regression (B397) too"""
        self.test_frame_ad_policy_handshake_expanded()

    def frame_ad_script_broken(self):
        """the policy lines of frame-ads-script.html's runtime once the page has loaded"""
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        batches, elements = self.collect(a, lambda e: e.get("state", {}).get("text") == "parent loaded", limit=20)
        time.sleep(1.0)
        self.call("stop", {})
        self.proc.wait(timeout=15)
        self.assertEqual(self.proc.returncode, 0)
        return [l[l.index("frame-policy"):] for l in (self.root / "logs" / "demo.log").read_text().splitlines() if "frame-policy " in l]

    def test_frame_ad_policy_legacy_frame(self):
        """Task ded77: a legacy <frame> of a held ad waits like an iframe, and one of the page's own
        site loads (legacy frames load since GAPS B387, task b4bef)."""
        port = self.server.server_port
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        loaded = lambda e: "legacy-same" in e.get("ran", {}).get("text", "").split(",")
        batches, elements = self.collect(a, loaded)
        self.assertTrue(loaded(elements), elements.get("ran", {}).get("text"))
        self.assertNotIn((f"127.0.0.1:{port}", "/ads/ad.html?legacy"), self.ad_requests)
        self.call("stop", {})
        self.proc.wait(timeout=15)
        log = "\n".join(self.policy_log(self.root / "logs" / "demo.log"))
        self.assertIn(f"frame-policy defer reason=ad rule=test-ads trigger=insert frame=frame id=legacy-ad url=http://127.0.0.1:{port}/ads/ad.html?legacy", log)
        self.assertIn("frame-policy eager reason=same-site trigger=insert frame=frame id=legacy-same url=/ads/ad.html?legacy-same", log)

    def test_frame_ad_policy_off(self):
        """Task ded77: without rules (the default) the same page loads every frame at once but the
        lazy one, and the runtime writes no frame-policy line."""
        logs = self.root / "logs"
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        # (the legacy frames' too since GAPS B387; the cross-site one, "legacy", runs but its
        # top.postMessage from inside the same-origin frame-ads-set.html does not reach this page: B389)
        everything = {"far", "far2", "gone", "legacy-same", "same", "switch"}
        loaded = lambda e: set(e.get("ran", {}).get("text", "").split(",")) >= everything and e.get("state", {}).get("text") == "parent loaded"
        batches, elements = self.collect(a, loaded, limit=20)
        self.assertTrue(loaded(elements), elements.get("ran", {}).get("text"))
        self.assertEqual(elements["ran"]["text"], ",".join(sorted(everything)))
        self.assertNotIn("/ads/ad.html?lazy", [path for host, path in self.ad_requests])
        self.call("stop", {})
        self.proc.wait(timeout=15)
        self.assertNotIn("frame-policy", (logs / "demo.log").read_text())

    def frame_ad_compat(self, pilot):
        """Task a9f54: frame-ads-compat.html with the pilot on or off, through one fixed path: load,
        hibernate and wake (detach, attach), two viewer clicks on the far ad and one on the sandboxed
        ad, step 1 (a held ad reinserted far down, another's src changed, the nested scroller
        scrolled), step 2 (the reinserted ad moved into view, the changed one made eager and given a
        new src), and a reconnect. Returns what each stage saw: ran, seen, the 127.0.0.1 requests
        and the frame runtime count, and the policy lines of the runtime's log."""
        logs = self.root / "logs"
        ads = lambda: sorted(path for host, path in self.ad_requests if host.startswith("127.0.0.1"))
        runtimes = lambda: len(list(logs.glob("demo-frame*.log")))
        split = lambda e, k: set(e.get(k, {}).get("text", "").split(",")) - {""}
        stages = {}
        def stage(name, elements):
            stages[name] = {"ran": sorted(split(elements, "ran")), "seen": sorted(split(elements, "obs")),
                            "requests": ads(), "runtimes": runtimes(), "time": time.monotonic()}
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        deps = {"visible", "hidden", "offscreen", "legacy-same", "srcdoc"}
        loaded = lambda e: e.get("state", {}).get("text") == "parent loaded" and split(e, "ran") >= deps and \
            {"echo visible", "echo hidden-dep", "echo offscreen-dep"} <= split(e, "obs")
        batches, elements = self.collect(a, loaded, limit=20)
        self.assertTrue(loaded(elements), {k: v.get("text") for k, v in elements.items() if k})
        time.sleep(1.0)
        batches, elements = self.collect(a, lambda e: False, batches, limit=0.5)
        stage("loaded", elements)
        stages["loaded"]["placeholder"] = "f" in elements["ad-far"] and "rf" not in elements["ad-far"]
        # hibernate and wake: no viewer, then one again
        self.call("detach", {"session": a})
        time.sleep(2.0)
        b = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        woke = lambda e: "visibility visible" in split(e, "obs")
        batches, elements = self.collect(b, woke)
        time.sleep(0.5)
        batches, elements = self.collect(b, lambda e: False, batches, limit=0.5)
        stage("woke", elements)
        stages["woke"]["placeholder"] = "f" in elements["ad-far"] and "rf" not in elements["ad-far"]
        # the viewer's clicks: twice on the far ad, once on the sandboxed one
        clicks = [self.frame_ads_click(elements, "ad-far", 1), self.frame_ads_click(elements, "ad-far", 2), self.frame_ads_click(elements, "ad-sandbox", 3)]
        self.call("input", {"session": b, "ack": batches[-1]["seq"], "events": clicks})
        clicked = lambda e: {"far", "sandbox"} <= split(e, "ran")
        batches, elements = self.collect(b, clicked, batches)
        time.sleep(1.0)
        batches, elements = self.collect(b, lambda e: False, batches, limit=0.5)
        stage("clicked", elements)
        self.call("input", {"session": b, "ack": batches[-1]["seq"], "events": [self.frame_ads_click(elements, "step1", 4)]})
        batches, elements = self.collect(b, lambda e: "nested" in split(e, "ran"), batches)
        time.sleep(1.0)
        batches, elements = self.collect(b, lambda e: False, batches, limit=0.5)
        stage("step1", elements)
        self.call("input", {"session": b, "ack": batches[-1]["seq"], "events": [self.frame_ads_click(elements, "step2", 5)]})
        batches, elements = self.collect(b, lambda e: {"reinsert", "swap3"} <= split(e, "ran"), batches)
        time.sleep(1.0)
        batches, elements = self.collect(b, lambda e: False, batches, limit=0.5)
        stage("step2", elements)
        # a reconnect: the released far ad is a remote frame of the new copy
        self.call("detach", {"session": b})
        time.sleep(0.5)
        c = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        batches, elements = self.collect(c, lambda e: "rf" in e.get("ad-far", {}), limit=10)
        stages["reconnect"] = {"far_remote": "rf" in elements.get("ad-far", {}), "never_remote": "rf" in elements.get("ad-never", {})}
        self.call("stop", {})
        self.proc.wait(timeout=15)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        stages["js_errors"] = result["js_errors"]
        # (the page did hibernate while no viewer was attached)
        stages["hibernated"] = any("hibernated_at" in item for item in result["interactive_hibernations"])
        stages["policy"] = self.policy_log(logs / "demo.log")
        if os.environ.get("FRAME_AD_COMPAT_DUMP"):
            Path(os.environ["FRAME_AD_COMPAT_DUMP"] + ("-on" if pilot else "-off") + ".json").write_text(json.dumps(stages, indent=1))
        return stages

    # (task a9f54) what frame-ads-compat.html's page script sees by the end, with the pilot on; off,
    # also the loads of the ad never released and the reinserted ad's first window
    FRAME_AD_COMPAT_SEEN = ["echo hidden-dep", "echo offscreen-dep", "echo visible"] + [
        f"load {id} same=true doc=null access=SecurityError" for id in ("ad-far", "ad-nested")] + [
        "load ad-reinsert same=false doc=null access=SecurityError"] + [
        f"load {id} same=true doc=null access=SecurityError" for id in ("ad-sandbox",)] + [
        "load ad-srcdoc same=true doc=doc access=readable"] + [
        f"load {id} same=true doc=null access=SecurityError" for id in ("ad-swap", "hidden-dep", "offscreen-dep", "visible")] + [
        "post ok", "reads same=true index=true named=true framesNamed=true doc=true", "visibility hidden", "visibility visible"]

    def test_frame_ad_policy_compat(self):
        """Task a9f54: with the pilot on, page script sees what it sees without (_compat_off) for
        every frame it loads, and nothing more: the same WindowProxy across a release, no document
        access to a released ad, srcdoc winning over an ad src, the non-ad dependencies (hidden, far
        down, visible) loaded and answering at once. Held ads make no request and start no runtime
        through hibernation, wake and reconnect; two viewer clicks load an ad once; a removed and
        reinserted ad waits again; the nested scroller releases its ad; a src changed while held and
        again while its navigation starts loads only the last one."""
        port = self.server.server_port
        st = self.frame_ad_compat(True)
        widgets = ["/widget.html?hidden", "/widget.html?offscreen", "/widget.html?visible"]
        deps = ["hidden", "legacy-same", "offscreen", "srcdoc", "visible"]
        for name in ("loaded", "woke"):
            self.assertEqual(st[name]["requests"], widgets, name)
            self.assertEqual(st[name]["runtimes"], 3, name)
            self.assertTrue(st[name]["placeholder"], name)
            self.assertEqual(st[name]["ran"], deps, name)
        self.assertIn("visibility hidden", st["woke"]["seen"])
        self.assertEqual(st["clicked"]["requests"], sorted(widgets + ["/ads/ad.html?far", "/ads/ad.html?sandbox"]))
        self.assertEqual(st["clicked"]["runtimes"], 5)
        self.assertEqual(st["step1"]["requests"], sorted(widgets + ["/ads/ad.html?far", "/ads/ad.html?nested", "/ads/ad.html?sandbox"]))
        final = sorted(widgets + ["/ads/ad.html?" + q for q in ("far", "nested", "reinsert", "sandbox", "swap3")])
        self.assertEqual(st["step2"]["requests"], final)
        self.assertEqual(st["step2"]["runtimes"], 8)
        # each once: two clicks on one ad, one request
        hosts = [path for host, path in self.ad_requests if host.startswith("127.0.0.1")]
        self.assertEqual(sorted(hosts), final, hosts)
        self.assertEqual(st["step2"]["ran"], sorted(deps + ["far", "nested", "reinsert", "sandbox", "swap3"]))
        self.assertEqual(st["step2"]["seen"], sorted(self.FRAME_AD_COMPAT_SEEN))
        self.assertEqual(st["reconnect"], {"far_remote": True, "never_remote": False})
        self.assertTrue(st["hibernated"])
        self.assertEqual(st["js_errors"], 0)
        ad = lambda q: f"url=http://127.0.0.1:{port}/ads/ad.html?{q}"
        log = st["policy"]
        for line in [f"eager reason=srcdoc trigger=insert frame=iframe id=ad-srcdoc url=about:srcdoc",
                     f"eager reason=unmatched trigger=insert frame=iframe id=hidden-dep url=http://127.0.0.1:{port}/widget.html?hidden",
                     f"release reason=ad rule=test-ads by=request outcome=started frame=iframe id=ad-far {ad('far')}",
                     f"release reason=ad rule=test-ads by=request outcome=started frame=iframe id=ad-sandbox {ad('sandbox')}",
                     f"drop reason=ad rule=test-ads by=removed frame=iframe id=ad-reinsert {ad('reinsert')}",
                     f"release reason=ad rule=test-ads by=viewport outcome=started frame=iframe id=ad-nested {ad('nested')}",
                     f"release reason=ad rule=test-ads by=viewport outcome=started frame=iframe id=ad-reinsert {ad('reinsert')}",
                     f"eager reason=loading-eager trigger=attribute frame=iframe id=ad-swap {ad('swap3')}"]:
            self.assertIn("frame-policy " + line, log, "\n".join(log))
        self.assertEqual(len([l for l in log if "release" in l and "id=ad-far " in l]), 1, log)
        self.assertFalse([l for l in log if "release" in l and ("id=ad-never" in l or "id=legacy-ad" in l)], log)

    def test_frame_ad_policy_compat_expanded(self):
        """Task a22d1: the a9f54 compatibility path with the expanded pilot. Every frame of the fixture
        is read by page script at insertion or matches a rule, so the expansion adds no hold: the
        stages, requests and runtimes are those of _compat (the rules alone), with no hidden or
        ad-runtime line in the page runtime's log."""
        st = self.frame_ad_compat(True)
        widgets = ["/widget.html?hidden", "/widget.html?offscreen", "/widget.html?visible"]
        for name in ("loaded", "woke"):
            self.assertEqual(st[name]["requests"], widgets, name)
            self.assertEqual(st[name]["runtimes"], 3, name)
        final = sorted(widgets + ["/ads/ad.html?" + q for q in ("far", "nested", "reinsert", "sandbox", "swap3")])
        self.assertEqual(st["step2"]["requests"], final)
        self.assertEqual(st["step2"]["seen"], sorted(self.FRAME_AD_COMPAT_SEEN))
        self.assertEqual(st["reconnect"], {"far_remote": True, "never_remote": False})
        self.assertTrue(st["hibernated"])
        self.assertEqual(st["js_errors"], 0)
        self.assertFalse([l for l in st["policy"] if "reason=hidden" in l or "reason=ad-runtime" in l], st["policy"])

    def test_frame_ad_policy_compat_off(self):
        """Task a9f54: frame-ads-compat.html without the pilot, the reference for _compat: every
        frame loads at insertion, and page script sees the same lines plus the never-released ad's
        load and the reinserted ad's first one."""
        st = self.frame_ad_compat(False)
        extra = ["load ad-never same=true doc=null access=SecurityError", "load ad-reinsert same=true doc=null access=SecurityError"]
        self.assertEqual(st["step2"]["seen"], sorted(self.FRAME_AD_COMPAT_SEEN + extra))
        self.assertTrue({"far", "never", "nested", "reinsert", "sandbox", "swap", "swap2", "swap3"} <= set(st["step2"]["ran"]), st["step2"]["ran"])
        self.assertEqual(st["reconnect"], {"far_remote": True, "never_remote": True})
        self.assertTrue(st["hibernated"])
        self.assertEqual(st["js_errors"], 0)
        self.assertEqual(st["policy"], [])

    def test_cross_origin_frames(self):
        """B201 (task d0ea9): standalone, a cross-site frame runs in a runtime of its own and its
        document is a frame of the page's copy (["rf"], with ids from its own base); a same-site frame
        of another origin is a window of the page's runtime. Input on each frame's nodes reaches its
        window, messages go both ways, and a new viewer gets both again."""
        port, port2 = self.server.server_port, self.server2.server_port
        loaded = lambda e: e.get("child-state", {}).get("text", "").startswith("child http") and \
            e.get("same-state", {}).get("text", "").startswith("same http") and e.get("state", {}).get("text") == "parent loads 2"
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        batches, elements = self.collect(a, loaded)
        self.assertTrue(loaded(elements), {k: v.get("text") for k, v in elements.items() if k})
        self.assertEqual(elements["child-state"]["text"], f"child http://127.0.0.1:{port} top true SecurityError")
        self.assertEqual(elements["same-state"]["text"], f"same http://localhost:{port2} SecurityError")
        # (B390) its runtime's window has the name of its element, as SafeFrame's ads need
        self.assertEqual(elements["child-name"]["text"], 'name "1-0-46;5;hello{}"')
        # the cross-site frame's document: a remote frame of the page's element, ids from its base
        fid = elements["remote"].get("rf")
        rf = [op for b in batches for op in b["ops"] if op[0] == "rf"]
        self.assertTrue(fid and rf and rf[0][1] == fid, (elements["remote"], rf[:1]))
        self.assertGreaterEqual(elements["child-send"]["i"], fid * http_viewer.REMOTE_BASE)
        self.assertNotIn("f", elements["remote"])
        # the same-site one: a frame document of the page's runtime, as d6de7's
        self.assertTrue(elements["same"]["f"]["u"].endswith("/xsite-same.html"), elements["same"])
        self.assertLess(elements["same-send"]["i"], http_viewer.REMOTE_BASE)
        # each frame document fetched as a frame's: destination iframe, partitioned cookies
        docs = {r["path"]: r for r in self.xsite_requests}
        self.assertEqual((docs["/xsite-child.html"]["Sec-Fetch-Dest"], docs["/xsite-child.html"]["host"]), ("iframe", f"127.0.0.1:{port}"))
        self.assertEqual(docs["/xsite-same.html"]["Sec-Fetch-Dest"], "iframe")
        # (the default policy, strict-origin-when-cross-origin: the page's origin only, as Firefox sends it)
        self.assertEqual(docs["/xsite-child.html"]["Referer"], f"http://localhost:{port}/")
        seq = batches[-1]["seq"]
        def click(name, task, outer="remote"):
            el = elements[name]["i"]
            return {"type": "click", "iface": "MouseEvent", "target": el, "active": el, "outerActive": elements[outer]["i"],
                    "task": task, "bubbles": True, "cancelable": True, "composed": True, "fields": {"button": 0}, "scroll": [0, 0]}
        self.call("input", {"session": a, "ack": seq, "events": [click("child-send", 1)]})
        got = lambda e: e.get("got", {}).get("text", "").startswith("remote ")
        batches, elements = self.collect(a, got, batches)
        self.assertEqual(elements["got"]["text"], f'remote http://127.0.0.1:{port} {{"clicks":1,"trusted":true,"own":true}}')
        self.call("input", {"session": a, "ack": batches[-1]["seq"], "events": [click("ping", 2, "ping"), click("same-send", 3, "same")]})
        pinged = lambda e: (e.get("child-got", {}).get("text", "") != "none"
                           and e.get("got", {}).get("text", "").startswith("same ")
                           and e.get("port-result", {}).get("text") == "creative ready")
        batches, elements = self.collect(a, pinged, batches)
        self.assertEqual(elements["child-got"]["text"], f'http://localhost:{port} {{"ping":1}}')
        self.assertEqual(elements["got"]["text"], f'same http://localhost:{port2} {{"same":1,"trusted":true}}')
        self.assertEqual(elements["port-result"]["text"], "creative ready")
        # (task 7f4cfbed) the page's frames by index: itself, and the one that runs in the page's runtime
        self.assertEqual(elements["child-siblings"]["text"], "me SecurityErrortrue true true SecurityError")
        # (task b99e8b26) and the page reads the frames of the cross-site one
        self.assertEqual(elements["remote-frames"]["text"], "1 true true true true")
        # (task 3514e5bf) and posts to the frame in it, which answers e.source
        batches, elements = self.collect(a, lambda e: e.get("far-answer", {}).get("text"), batches)
        self.assertEqual(elements["far-answer"]["text"], f"http://127.0.0.1:{port} true 0 http://localhost:{port} false")
        # (task 049ebce7) the two frames, in different runtimes, post to each other by parent[n] and answer e.source
        asked = ("child-asked", "child-answered", "same-asked", "same-answered")
        batches, elements = self.collect(a, lambda e: all(e.get(k, {}).get("text") for k in asked), batches)
        far, near = f"http://127.0.0.1:{port}", f"http://localhost:{port2}"
        self.assertEqual([elements[k].get("text") for k in asked],
                         [f"{near} true from same", f"{near} true from child", f"{far} true from child", f"{far} true from same"])
        # the frame laid out at a new size resizes its runtime's viewport (its content box: 420x150, then 500x180)
        self.assertEqual((elements["child-size"]["text"], elements["child-scheme"]["text"]), ("420x150", "light"))
        self.call("input", {"session": a, "ack": batches[-1]["seq"], "events": [click("grow", 4, "grow")]})
        # (B572) and its element's color-scheme is what its document prefers, with a change event
        grown = lambda e: e.get("child-size", {}).get("text") == "500x180" and e.get("child-scheme", {}).get("text") != "light"
        batches, elements = self.collect(a, grown, batches)
        self.assertEqual((elements["child-size"]["text"], elements["child-scheme"]["text"]), ("500x180", "light to dark"))
        # a new viewer: the page's snapshot, then the frame runtime's document again, as it is now
        self.call("detach", {"session": a})
        b = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        again = lambda e: e.get("child-got", {}).get("text", "").startswith("http://localhost") and "remote" in e
        batches, elements = self.collect(b, again)
        self.assertTrue(again(elements), sorted(k for k in elements if k))
        self.assertEqual(elements["remote"].get("rf"), fid)
        self.assertEqual(elements["child-send"]["i"], click("child-send", 0)["target"])
        # (GAPS B608) a link in the frame: its next document is another remote frame of the same element
        self.call("input", {"session": b, "ack": batches[-1]["seq"], "events": [click("child-next", 1)]})
        moved = lambda e: e["remote"].get("rf") != fid and e.get("child-send", {}).get("i", 0) >= (e["remote"].get("rf") or 0) * http_viewer.REMOTE_BASE > 0
        batches, elements = self.collect(b, moved, batches)
        self.assertTrue(moved(elements), elements["remote"])
        self.assertEqual(elements["child-got"]["text"], "none")
        self.assertEqual((elements["child-size"]["text"], elements["child-scheme"]["text"]), ("500x180", "dark"))
        self.call("input", {"session": b, "ack": batches[-1]["seq"], "events": [click("child-send", 2)]})
        batches, elements = self.collect(b, got, batches)
        self.assertEqual(elements["got"]["text"], f'remote http://127.0.0.1:{port} {{"clicks":1,"trusted":true,"own":true}}')
        # (GAPS B616) it is a new entry of the tab's history, which the toolbar's Back is enabled by. A link to the
        # URL that the document has loads it again in the same entry, as in Firefox (task d2b8ac80)
        history = lambda: [op[1:3] for batch in batches for op in batch["ops"] if op[0] == "history"][-1]
        self.assertEqual(history(), [1, 2])
        fid = elements["remote"]["rf"]
        self.call("input", {"session": b, "ack": batches[-1]["seq"], "events": [click("child-same", 3)]})
        batches, elements = self.collect(b, moved, batches)
        self.assertTrue(moved(elements), elements["remote"])
        self.call("input", {"session": b, "ack": batches[-1]["seq"], "events": [click("ping", 4, "ping")]})
        batches, elements = self.collect(b, again, batches)
        self.assertEqual(elements["child-got"]["text"], f'http://localhost:{port} {{"ping":1}}')
        self.assertEqual(history(), [1, 2])
        self.call("stop", {})
        self.proc.wait(timeout=15)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertFalse(result.get("unsupported_ops"), result.get("unsupported_ops"))
        # (task 19e0d) messages, ports, loads and resizes between the runtimes: all authorized
        self.assertFalse(result.get("ipc_denied"), result.get("ipc_denied"))
        self.assertEqual(result["js_errors"], 0)
        self.assertGreaterEqual(result["viewer"].get("frame_events", 0), 1)

    def test_base_href_loads(self):
        """Task c6e96 (B440), Fidelity's empty portfolio page: with live fetch jobs (the viewer's), what a
        page with a <base href> loads, and what the preload scan starts for it (B415), comes from the
        <base>'s directory. No request goes to the page's own directory instead, none is made twice, and
        the copy is given the page's base URL, against which its images and stylesheets resolve."""
        from test_no_firefox import BASE_HREF_LOADS
        done = lambda e: "changed base" in e.get("state", {}).get("text", "")
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        batches, elements = self.collect(a, done)
        self.assertEqual(elements.get("state", {}).get("text", "").split("; "), BASE_HREF_LOADS)
        root = f"http://localhost:{self.server.server_port}/"
        bases = [op[1] for batch in batches for op in batch["ops"] if op[0] == "base"]
        self.assertTrue(bases)
        self.assertEqual(bases[-1], root + "base-href-loads/app/")
        app = ["style.css", "preload.js", "classic.js", "deferred.js", "module.js", "dep.js", "inline-dep.js", "dynamic.js", "image.png",
               "inserted.js", "inserted.css", "inserted.png", "data.txt"]
        want = ["/base-href-loads.html", "/base-href-loads/before.js", "/base-href-loads/next/next.js"] + ["/base-href-loads/app/" + n for n in app]
        self.assertEqual(sorted(path for _, path in self.base_requests if path != "/favicon.ico"), sorted(want))
        self.call("stop", {})
        self.proc.wait(timeout=15)
        self.assertEqual(json.loads((self.root / "result.json").read_text())["demo"]["js_errors"], 0)

    def test_script_integrity(self):
        """Task 5da7b588: with live fetch jobs, a script or style sheet that does not have the hash its
        integrity asks for is refused with an error event, whether the parser met it, its fetch started by the
        preload scan, or a script inserted it. Each is requested once."""
        done = lambda e: e.get("state", {}).get("text", "") != ""
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        batches, elements = self.collect(a, done)
        scripts, others = ["parser", "async", "defer", "inserted"], ["module", "inserted-module", "sheet", "inserted-sheet", "preload"]
        want = [f"{k}-good load ran" for k in scripts] + [f"{k}-good load" for k in others] + [f"{k}-bad error" for k in scripts + others]
        self.assertEqual(elements["state"]["text"].split("; "), sorted(want))
        asked = [path.split("?")[1] for who, path in self.base_requests if who == "runtime" and "?" in path]
        self.assertEqual(sorted(asked), sorted(f"{k}-{v}" for k in scripts + others for v in ("good", "bad")))
        self.call("stop", {})
        self.proc.wait(timeout=15)
        self.assertEqual(json.loads((self.root / "result.json").read_text())["demo"]["js_errors"], 0)

    def test_module_credentials(self):
        """Task 913bb8e1: with live fetch jobs, a module script with crossorigin=use-credentials and the modules
        it imports are asked for with the cookies of their origin, and refused when a response does not allow
        that. An import() does as the module or classic script that makes it (task 5d91cf8c), and resolves against
        its URL. Each request says that it is for a script, or for a
        worker if a module worker imports it statically (task ca91f2a7). A module worker's credentials option
        counts for all its imports (task da83b10b)."""
        done = lambda e: e.get("state", {}).get("text", "") != ""
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        batches, elements = self.collect(a, done)
        self.assertEqual(elements["state"]["text"].split("; "), [
            "anonymous load", "anonymous refused load", "classic-anonymous load", "classic-with load", "import() anonymous ok",
            "import() classic-anonymous ok", "import() classic-with ok", "import() with ok", "import() with refused TypeError",
            "with load", "with refused error", "with refused import error", "worker ok", "worker-include ok", "worker-omit ok"])
        names = ("top", "below", "refused/top", "import")
        want = [(f"anonymous/{name}", False) for name in names] + [(f"with/{name}", True) for name in names]
        want += [("with/refused/import", True), ("with/refused/below", True), ("with/top-refused", True)]
        want += [(f"classic-{mode}/{name}", mode == "with") for mode in ("anonymous", "with") for name in ("top", "import")]
        self.assertEqual(sorted(self.module_requests), sorted(
            [(name, cookie, "script") for name, cookie in want] +
            [(f"{worker}/{name}", worker == "worker-include", dest) for worker in ("worker", "worker-include", "worker-omit")
             for name, dest in (("import", "worker"), ("dynamic", "script"), ("below", "worker"))]))
        self.call("stop", {})
        self.proc.wait(timeout=15)
    def test_module_load_failures(self):
        """Task 0ace144c: with live fetch jobs, a module that did not load is asked for again by the next
        script or import(), and those that waited for the same load share its failure. The lines are
        release Firefox 162's (compare_bridge.py module-load-failures, which runs without live jobs)."""
        done = lambda e: e.get("state", {}).get("text", "") != ""
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        batches, elements = self.collect(a, done, limit=40)
        self.assertEqual(elements["state"]["text"].split("\n"), [
            "markup: markup bad error, markup none error, markup 404 error",
            "markup-integrity was loaded: true",
            "markup-404 was loaded: true",
            "scripts, 404: error, error; requests: 2",
            "imports, 404: TypeError, TypeError, error, TypeError; requests: 4",
            "scripts, no CORS header: error, error; requests: 2",
            "imports, no CORS header: TypeError, TypeError, error, TypeError; requests: 4",
            "scripts, a wrong type: error, error; requests: 2",
            "imports, a wrong type: TypeError, TypeError, error, TypeError; requests: 4",
            "integrity bad, good: error, load ran; requests: 2",
            "integrity bad, none: error, load ran; requests: 2",
            "integrity bad, bad: error, error; requests: 2",
            "integrity bad, bad, good: error, error, load ran; requests: 3",
            "integrity bad, then import(): error, loaded, load; requests: 2",
            "a script's module as JSON: TypeError, TypeError, loaded; requests: 3",
            "no server: error, error, TypeError",
            "a syntax error: false, false; requests: 1",
            "a throw: false, false; requests: 1",
            "together, 404: error, TypeError, error, TypeError; requests: 1",
            "together, bad and good: error, error, TypeError; requests: 1",
            "and after them: load ran; requests: 2",
            "together, good and bad: load ran, load ran; requests: 1",
            "a dependency: error, error, error, TypeError, TypeError; requests: 5",
            "its importers: 1, 1",
            "two importers of one: error; requests: 1",
            "and again: error; requests: 2",
            "a late importer: error; requests: 1",
            "ordered: load, error, load ran; requests: 2",
            "ordered, 404: load, error, error, TypeError; requests: 2",
            "a module worker: TypeError, TypeError, TypeError, TypeError; requests: 3"])
        self.call("stop", {})
        self.proc.wait(timeout=15)
        self.assertEqual(json.loads((self.root / "result.json").read_text())["demo"]["js_errors"], 0)

    def test_blob_loads(self):
        """Task 4cf0836c: with live fetch jobs, blob: URLs load as scripts, style sheets and preloads, also when
        the page revokes them at once, and nothing asks the server for them. The copy, whose browser does not
        have the page's blob: URLs, gets the sheet's rules when it reports the link."""
        from urllib.parse import unquote
        done = lambda e: e.get("state", {}).get("text", "") != "" and "sheet" in e
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        batches, elements = self.collect(a, done)
        kinds = ["written-first", "written-blocking", "written-async", "written-defer", "inserted", "ordered"]
        want = [f"{k} load ran" for k in kinds] + [f"{k} load" for k in ("written-sheet", "sheet", "print", "preload-script", "preload-style", "preload-image")]
        self.assertEqual(elements["state"]["text"].split("; "), sorted([*want, "revoked error", "width 321px"]))
        href = dict(elements["sheet"]["a"])["href"]
        self.assertTrue(href.startswith("blob:"), href)
        self.call("input", {"session": a, "ack": batches[-1]["seq"], "events": [{"type": "viewer-style", "target": elements["sheet"]["i"], "url": href, "task": 1}]})
        got, after, end = None, batches[-1]["seq"], time.monotonic() + 10
        while got is None and time.monotonic() < end:
            for batch in self.call("poll?session=" + a + "&after=" + str(after))["batches"]:
                after = batch["seq"]
                for op in batch["ops"]:
                    if op[0] == "a" and op[1] == elements["sheet"]["i"]:
                        got = dict(op[2])["href"]
        self.assertIn("width: 321px", unquote((got or "").removeprefix("data:text/css;charset=utf-8,")))
        self.call("stop", {})
        self.proc.wait(timeout=15)
        self.assertEqual(json.loads((self.root / "result.json").read_text())["demo"]["js_errors"], 0)

    def test_form_target_frame(self):
        """B462 (task 13437): forms whose target names an iframe of the page, a GET then a POST, into a
        frame of this origin and one of another site, whose document runs in a runtime of its own: the
        server gets each body, and the page stays."""
        done = lambda e: e.get("state", {}).get("text", "").count(";") == 4
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        batches, elements = self.collect(a, done)
        self.assertEqual(sorted(elements["state"]["text"].strip("; ").split("; ")), [
            "far GET a=1 []", "far POST p=2 [b=x+y]", "near GET a=1 []", "near POST p=2 [b=x+y]"])
        self.assertTrue(elements["far"].get("rf"), elements["far"])
        self.assertTrue(elements["near"].get("f"), elements["near"])
        self.call("stop", {})
        self.proc.wait(timeout=15)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0)

    def test_frame_form_submission(self):
        """B427 (task 91ad6): a form submitted in a frame's window navigates the frame, as Facebook's
        Arkose check needs: a 1 x 1 inner frame's onload submits a GET form to another site, whose
        document then runs in a runtime of its own and is the frame's document in the copy; a submit
        button's click in another frame loads this origin's document there."""
        port = self.server.server_port
        done = lambda e: e.get("state", {}).get("text", "") == "target ?ctx=abc loads 2" and \
            e.get("same-state", {}).get("text", "").startswith("same ?") and "target-q" in e
        a = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        batches, elements = self.collect(a, done)
        self.assertTrue(done(elements), {k: v.get("text") for k, v in elements.items() if k})
        # each frame's element fired load twice: the referer page, then the submission's document
        self.assertEqual(elements["state"]["text"], "target ?ctx=abc loads 2")
        self.assertEqual(elements["same-state"]["text"], "same ?ctx=abc&go=1 loads 2")
        # the other site's document: a remote frame of the page's element, with the submitted query
        self.assertTrue(elements["cap"].get("rf"), elements["cap"])
        self.assertEqual(elements["target-q"]["text"], "http://127.0.0.1 ?ctx=abc")
        self.call("stop", {})
        self.proc.wait(timeout=15)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0)

    def test_frames(self):
        text = lambda elements, name: "".join(c.get("t", "") for c in elements[name]["c"] if isinstance(c, dict))
        loaded = lambda e: "nested-button" in e and "inline-text" in e and text(e, "child-state").startswith("child ")
        a, batches, elements = self.frame_snapshot(loaded)
        self.assertTrue(loaded(elements), sorted(k for k in elements if k))
        # each frame element carries its runtime document; ids are unique across the documents
        child, inline, nested = elements["child"]["f"], elements["inline"]["f"], elements["nested"]["f"]
        self.assertTrue(child["u"].endswith("/frames-child.html"), child["u"])
        self.assertTrue(inline["u"].endswith("/frames.html"), inline["u"])  # about:srcdoc resolves against its parent
        self.assertEqual(nested["u"], child["u"])
        ids = []
        def collect(spec):
            if isinstance(spec, dict):
                ids.append(spec["i"])
                for c in spec.get("c", []):
                    collect(c)
                collect(spec.get("r"))
                collect(spec.get("f"))
        for batch in batches:
            for op in batch["ops"]:
                if op[0] == "c":
                    for spec in op[2]:
                        collect(spec)
        self.assertEqual(len(ids), len(set(ids)))
        self.assertEqual(text(elements, "child-state"), "child true")  # reCAPTCHA's sibling lookup by name
        send = elements["send"]["i"]
        seq = batches[-1]["seq"]
        self.call("input", {"session": a, "ack": seq, "events": []})
        def click(name, task, outer):
            return {"type": "click", "iface": "MouseEvent", "target": elements[name]["i"], "active": elements[name]["i"],
                    "outerActive": elements[outer]["i"], "task": task, "bubbles": True, "cancelable": True, "composed": True,
                    "fields": {"button": 0}}
        self.call("input", {"session": a, "ack": seq, "events": [click("send", 1, "child"), click("inline-button", 2, "inline"),
                                                               click("nested-button", 3, "child")]})
        done = lambda e: text(e, "child-reply").startswith("reply 1") and text(e, "nested-count") != "0"
        self.call("detach", {"session": a})
        b, batches, elements = self.frame_snapshot(done)
        self.assertEqual(text(elements, "child-reply"), "reply 1 sum 6 owned true detached true")
        self.assertEqual(text(elements, "replies"), "1")
        self.assertEqual(text(elements, "bytes"), "1,2,3")
        self.assertEqual(text(elements, "focus"), "true true")
        self.assertEqual(text(elements, "inline-count"), "1 true")
        self.assertEqual(text(elements, "nested-count"), "1 true true")
        # reconnected: the same documents and ids, and input still reaches the frame's window
        self.assertEqual(elements["child"]["f"]["i"], child["i"])
        self.assertEqual(elements["send"]["i"], send)
        seq = batches[-1]["seq"]
        self.call("input", {"session": b, "ack": seq, "events": []})
        self.call("input", {"session": b, "ack": seq, "events": [click("send", 4, "child")]})
        self.call("detach", {"session": b})
        _, batches, elements = self.frame_snapshot(lambda e: text(e, "child-reply").startswith("reply 2"))
        self.assertEqual(text(elements, "child-reply"), "reply 2 sum 7 owned true detached true")
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertFalse(result["unsupported_ops"], result)
        self.assertEqual(result["bridge_tab"], {"made": False})

    def test_scroll_anchoring_event_before_trim(self):
        # Task 3d11f (Facebook's feed, view-burst-1 of 3d2cf): the page removes two 500 px posts
        # above the visible part and its layout is flushed (a box read), and then an owner event
        # reaches the runtime that the tab sent before the trim, at the page's scroll number, with the
        # owner's offset in the layout before it (3100). Firefox has the trim's adjustment: 2100, p6
        # at -100. The runtime must not take 3100 in the new layout (p6 at -1100, 1000 px away from
        # what the owner sees).
        log = self.root / "logs" / "demo.log"
        lines = lambda prefix: [l.split(prefix, 1)[1] for l in log.read_text().splitlines() if prefix in l]
        self.until(lambda: log.exists() and "ANCHOR_READY" in log.read_text())
        session, batches = self.snapshot()
        elements = {dict(s.get("a", [])).get("id"): s for s in self.specs(batches).values() if "n" in s}
        seq = batches[-1]["seq"]
        scroll_seq = [op[1] for b in batches for op in b["ops"] if op[0] == "scroll"][-1]
        self.call("input", {"session": session, "ack": seq, "events": []})
        def click(name, task, scroll=None):
            ev = {"type": "click", "iface": "MouseEvent", "target": elements[name]["i"], "active": None,
                  "task": task, "bubbles": True, "cancelable": True, "composed": True, "fields": {"button": 0}}
            if scroll is not None: ev.update({"scroll": scroll, "scrollSeq": scroll_seq})
            return ev
        def wheel(task, scroll):
            return {"type": "wheel", "iface": "WheelEvent", "target": elements["p6"]["i"], "active": None, "task": task,
                    "bubbles": True, "cancelable": True, "composed": True, "fields": {"deltaY": 120, "deltaMode": 0},
                    "scroll": scroll, "scrollSeq": scroll_seq}
        # the owner scrolls the copy to 3100
        self.call("input", {"session": session, "ack": seq, "events": [{"type": "scroll", "iface": "UIEvent", "target": 0,
            "active": None, "task": 1, "bubbles": True, "cancelable": False, "composed": False, "fields": {},
            "scroll": [0, 3100], "scrollSeq": scroll_seq}]})
        self.until(lambda: lines("console: SCROLL ")[-1:] == ["3100"])
        # the trim and its flush, then the owner's wheel from before it
        self.call("input", {"session": session, "ack": seq, "events": [click("trimflush", 2, [0, 3100]), wheel(3, [0, 3100])]})
        self.until(lambda: lines("console: FLUSH_TRIM "))
        time.sleep(0.5)
        self.call("input", {"session": session, "ack": seq, "events": [click("report", 4)]})
        self.until(lambda: lines("console: NOW "))
        self.assertEqual(lines("console: FLUSH_TRIM "), ["-100"])
        self.assertEqual(lines("console: NOW "), ["2100 -100"])

    def test_scroll_anchoring_element_event_before_trim(self):
        # B434 (task 85044), the element scroll container variant of the test above: the owner scrolls
        # #box to 450, the page removes a0 and a1 (200 px) and reads a5's box, and then a scroll of the
        # box arrives that the tab sent before the trim, at the box's old number, at 450. Firefox: 250,
        # a5 at 50. The runtime must not go back to 450 in the new layout (a5 at -150).
        log = self.root / "logs" / "demo.log"
        lines = lambda prefix: [l.split(prefix, 1)[1] for l in log.read_text().splitlines() if prefix in l]
        self.until(lambda: log.exists() and "ANCHOR_READY" in log.read_text())
        session, batches = self.snapshot()
        elements = {dict(s.get("a", [])).get("id"): s for s in self.specs(batches).values() if "n" in s}
        seq = batches[-1]["seq"]
        self.call("input", {"session": session, "ack": seq, "events": []})
        def click(name, task):
            return {"type": "click", "iface": "MouseEvent", "target": elements[name]["i"], "active": None,
                    "task": task, "bubbles": True, "cancelable": True, "composed": True, "fields": {"button": 0}}
        def box_scroll(task, y):
            return {"type": "scroll", "iface": "UIEvent", "target": elements["box"]["i"], "active": None, "task": task,
                    "bubbles": False, "cancelable": False, "composed": False, "fields": {}, "elementScroll": [0, y, 0]}
        # the owner scrolls the box to 450
        self.call("input", {"session": session, "ack": seq, "events": [box_scroll(1, 450)]})
        self.until(lambda: lines("console: BOXSCROLL ")[-1:] == ["450"])
        # the trim and its flush, then the owner's scroll of the box from before it
        self.call("input", {"session": session, "ack": seq, "events": [click("trimboxflush", 2), box_scroll(3, 450)]})
        self.until(lambda: lines("console: BOXFLUSH_TRIM "))
        time.sleep(0.5)
        self.call("input", {"session": session, "ack": seq, "events": [click("boxreport", 4)]})
        self.until(lambda: lines("console: BOXNOW "))
        self.assertEqual(lines("console: BOXFLUSH_TRIM "), ["50"])
        self.assertEqual(lines("console: BOXNOW "), ["250 50"])

    def test_input_before_reconnect_snapshot(self):
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "SCROLL_STATE 700" in log.read_text())
        session, batches = self.snapshot()
        specs = self.specs(batches)
        elements = {dict(s.get("a", [])).get("id"): s for s in specs.values() if "n" in s}
        seq = batches[-1]["seq"]
        scroll_seq = next(op[1] for b in batches for op in b["ops"] if op[0] == "scroll")
        self.call("input", {"session": session, "ack": seq, "events": []})
        def click(name, task):
            return {"type": "click", "iface": "MouseEvent", "target": elements[name]["i"], "active": None,
                    "task": task, "bubbles": True, "cancelable": True, "composed": True, "fields": {"button": 0}}
        self.call("input", {"session": session, "ack": seq, "events": [click("busy", 1)]})
        self.until(lambda: "BUSY_START" in log.read_text())
        events = [{"type": "scroll", "iface": "UIEvent", "target": 0, "active": None, "task": 2,
                   "bubbles": True, "cancelable": False, "composed": False, "fields": {},
                   "scroll": [0, 900], "scrollSeq": scroll_seq}, click("poke", 3)]
        self.call("input", {"session": session, "ack": seq, "events": events})
        self.call("detach", {"session": session})
        _, batches = self.snapshot()
        specs = self.specs(batches)
        count = next(s for s in specs.values() if dict(s.get("a", [])).get("id") == "count")
        self.assertEqual(count["c"][0]["t"], "1", "accepted click was lost or snapshot preceded its task")
        position = [op[3] for b in batches for op in b["ops"] if op[0] == "scroll"]
        self.assertEqual(position, [900], "accepted scroll was lost or snapshot preceded its task")

    def test_media_replay_quota(self):
        self.check_media_replay_quota()

    def test_media_replay_quota_with_zero(self):
        self.check_media_replay_quota()

    def test_media_replay_unlimited(self):
        self.check_media_replay_quota(unlimited=True)

    def check_media_replay_quota(self, unlimited=False):
        # The test answers the media ops (sourceopen, each append's end) as a viewer would
        log = self.root / "logs" / "demo.log"
        sent = []
        def serve(session, marker, seconds=45):
            after = 0
            end = time.monotonic() + seconds
            while time.monotonic() < end:
                reply = self.call("poll?session=" + session + "&after=" + str(after))
                if reply.get("mediaType"):
                    self.call("media-type", {"session":session, "id":reply["mediaType"]["id"], "reply":[True,"probably"]})
                events = []
                for batch in reply["batches"]:
                    after = batch["seq"]
                    for op in batch["ops"]:
                        if op[0] != "m": continue
                        m = op[1]
                        sent.append(m)
                        if m["o"] == "attach": events.append({"k":"ms", "ms":m["ms"], "ev":"sourceopen"})
                        # (a piece of a larger append is answered as one, as media.js reports it)
                        elif m["o"] == "append": events.append({"k":"sb", "sb":m["sb"], "n":m["n"], "buffered":[], "dur":1,
                                                                **({"part":m["part"], "more":m["more"]} if "more" in m else {})})
                if events:
                    self.call("media-events", {"session":session, "epoch":reply["mediaEpoch"], "events":events})
                if after: self.call("input", {"session":session, "ack":after, "events":[]})
                text = log.read_text() if log.exists() else ""
                self.assertNotIn("QUOTA_ERROR", text)
                if marker in text:
                    return text
            self.fail(f"quota fixture did not reach {marker}: " + (log.read_text() if log.exists() else ""))
        session = self.call("attach", {"runtime":"demo", "viewport":[800,600]})["session"]
        if unlimited:
            text = serve(session, "UNLIMITED_DONE")
            for marker in ("UNLIMITED_BYTES", "UNLIMITED_COMMANDS", "LIVE_APPEND_PIECES"):
                self.assertIn(marker, text)
            # the 5 MiB append: a piece of just under 4 MiB, then the rest
            self.assertEqual([(m["part"], m["more"], len(base64.b64decode(m["b64"]))) for m in sent if m["o"] == "append" and "part" in m],
                             [(0, True, (4 << 20) - (4 << 20) % 3), (1, False, (5 << 20) - (4 << 20) + (4 << 20) % 3)])
        else:
            text = serve(session, "BEFORE_RECONNECT")
            self.assertIn("LIVE_PAST_BUDGET 20", text)
            self.assertIn("COMMANDS_PAST_BUDGET", text)
            # the sources by element: the first attach is the 20 MiB one, the second the small one,
            # the third the one past the command budget
            first = [m["ms"] for m in sent if m["o"] == "attach"]
            self.assertEqual(len(first), 3, first)
            # a new viewer: the small source is rebuilt; the two dropped ones are not
            self.call("detach", {"session": session})
            del sent[:]
            session = self.call("attach", {"runtime":"demo", "viewport":[800,600]})["session"]
            text = serve(session, "CACHE_RELEASED")
            self.assertIn("DROPPED_LOST Media replay history dropped; rebuild MediaSource", text)
            replayed = {m["ms"] for m in sent if m["o"] == "attach" and m.get("replay")}
            self.assertIn(first[1], replayed)
            self.assertNotIn(first[0], replayed)
            self.assertNotIn(first[2], replayed)
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["exit"], 0)
        self.assertEqual(result["js_errors"], 0)
        self.assertFalse(result["firefox_started"])
        self.assertEqual(result["bridge_tab"], {"made": False})
        self.assertFalse(result["unsupported_ops"])


    def test_media_out_of_copy_bytes(self):
        # B212 follow-up (task daa9b): appends queued for elements no longer in the copy do not
        # count against appendBuffer's 8 MiB transport limit, and one put back is sent then
        log = self.root / "logs" / "demo.log"
        session = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        sent, after = [], 0
        end = time.monotonic() + 45
        while time.monotonic() < end:
            reply = self.call("poll?session=" + session + "&after=" + str(after))
            if reply.get("mediaType"):
                self.call("media-type", {"session": session, "id": reply["mediaType"]["id"], "reply": [True, "probably"]})
            events = []
            for batch in reply["batches"]:
                after = batch["seq"]
                for op in batch["ops"]:
                    if op[0] != "m":
                        continue
                    m = op[1]
                    sent.append(m)
                    if m["o"] == "attach":
                        events.append({"k": "ms", "ms": m["ms"], "ev": "sourceopen"})
                    elif m["o"] == "append":
                        events.append({"k": "sb", "sb": m["sb"], "n": m["n"], "buffered": [], "dur": 1})
            if events:
                self.call("media-events", {"session": session, "epoch": reply["mediaEpoch"], "events": events})
            if after:
                self.call("input", {"session": session, "ack": after, "events": []})
            text = log.read_text() if log.exists() else ""
            self.assertNotIn("OUT_OF_COPY_ERROR", text)
            if "PUT_BACK_APPENDED" in text:
                break
        else:
            self.fail("fixture did not finish: " + (log.read_text() if log.exists() else ""))
        self.assertIn("IN_COPY_APPENDED", text)
        # the four in-copy appends, then the put-back video's; the other two removed ones never left
        self.assertEqual(sum(1 for m in sent if m["o"] == "append"), 5, [m["o"] for m in sent])
        self.call("stop", {})

    def test_media_detached_twin(self):
        # Task 4fee0 (Dailymotion shorts): a media element out of the document plays in a twin in the
        # viewer, named by `d` (its ops and events): its play() is settled by the viewer's answer, a
        # data: source goes as it is, and a changed source is sent again. Here a fake viewer refuses
        # the audible play(), allows the muted one and fails the bad source.
        log = self.root / "logs" / "demo.log"
        session = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        sent, twins, after = [], {}, 0
        end = time.monotonic() + 45
        state = {"readyState": 4, "networkState": 1, "currentTime": 1.0, "duration": 3, "paused": False, "ended": False,
                 "seeking": False, "volume": 1, "muted": True, "playbackRate": 1, "defaultPlaybackRate": 1, "buffered": [[0, 3]],
                 "seekable": [[0, 3]], "played": [[0, 1]], "videoWidth": 64, "videoHeight": 64, "error": None}
        while time.monotonic() < end:
            reply = self.call("poll?session=" + session + "&after=" + str(after))
            if reply.get("mediaType"):
                self.call("media-type", {"session": session, "id": reply["mediaType"]["id"], "reply": [True, "probably"]})
            events = []
            for batch in reply["batches"]:
                after = batch["seq"]
                for op in batch["ops"]:
                    if op[0] != "m":
                        continue
                    m = op[1]
                    sent.append(m)
                    if m["o"] == "twin":
                        twins[m["d"]] = dict(m["attrs"]).get("src")
                    elif m["o"] == "play" and "d" in m:
                        src = twins.get(m["d"]) or ""
                        if src.endswith("AAAAAAAA"):
                            events.append({"k": "el", "d": m["d"], "ev": "error", "seq": m["seq"],
                                           "s": dict(state, readyState=0, currentTime=0, paused=True, error=[4, "bad"])})
                            events.append({"k": "play", "p": m["p"], "ok": False, "name": "NotSupportedError", "message": "bad"})
                        elif not m["muted"]:
                            events.append({"k": "play", "p": m["p"], "ok": False, "name": "NotAllowedError", "message": "refused"})
                        else:
                            events.append({"k": "el", "d": m["d"], "ev": "playing", "seq": m["seq"], "s": state})
                            events.append({"k": "play", "p": m["p"], "ok": True})
            if events:
                self.call("media-events", {"session": session, "epoch": reply["mediaEpoch"], "events": events})
            if after:
                self.call("input", {"session": session, "ack": after, "events": []})
            text = log.read_text() if log.exists() else ""
            self.assertNotIn("PROBE_ERROR", text)
            if "PROBE_DONE" in text:
                break
        else:
            self.fail("fixture did not finish: " + (log.read_text() if log.exists() else ""))
        self.assertIn("PROBE_AUDIBLE NotAllowedError paused true", text)
        self.assertIn("PROBE_MUTED ok paused false connected false", text)
        self.assertIn("PROBE_TIME true 64x64", text)
        self.assertIn("PROBE_EVENTS playing", text)
        self.assertIn("BAD_SOURCE NotSupportedError error 4", text)
        mine = [m for m in sent if "d" in m]
        self.assertTrue(mine and not any("el" in m for m in mine), mine)
        made = [m for m in mine if m["o"] == "twin"]
        # the probe's twin (with its data: source as it is, muted as the page last set it), the same
        # without its src after the cleanup, and the bad source's
        self.assertTrue(made[0]["attrs"] and dict(made[0]["attrs"])["src"].startswith("data:video/mp4;base64,AAAA"), made[0])
        self.assertEqual(made[0]["kind"], "video")
        self.assertIn(["playsinline", ""], made[0]["attrs"])
        self.assertIn("src", dict(made[0]["attrs"]))
        self.assertTrue(any(m["d"] == made[0]["d"] and "src" not in dict(m["attrs"]) for m in made[1:]), made)
        self.assertEqual(len({m["d"] for m in made}), 2, made)
        ops = [m["o"] for m in mine if m["d"] == made[0]["d"]]
        self.assertEqual([o for o in ops if o in ("play", "pause", "load")], ["play", "pause", "play", "pause", "load"], ops)
        self.call("stop", {})

    def test_media_play_before_viewer_and_large_appends(self):
        # B220 (task f378d): a play() made before any viewer waits for the first one instead of being
        # refused (a pause() before then rejects it, as Gecko's does); appends larger than one op
        # carries go in pieces of at most 4 MiB and end with the last; the pieces the viewer has
        # not answered stay within 8 MiB, the rest waiting for later flushes
        log = self.root / "logs" / "demo.log"
        end = time.monotonic() + 30
        while "BEFORE_VIEWER" not in (log.read_text() if log.exists() else ""):
            self.assertLess(time.monotonic(), end, "the page did not start before the viewer")
            time.sleep(0.1)
        time.sleep(1)
        text = log.read_text()
        self.assertIn("BEFORE_VIEWER paused false", text)
        self.assertIn("PLAY_B AbortError paused true", text)
        self.assertNotIn("PLAY_A", text)
        session = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        plays, pieces, unanswered, peak, after = [], [], [], 0, 0
        end = time.monotonic() + 45
        while time.monotonic() < end:
            reply = self.call("poll?session=" + session + "&after=" + str(after))
            if reply.get("mediaType"):
                self.call("media-type", {"session": session, "id": reply["mediaType"]["id"], "reply": [True, "probably"]})
            # the viewer answers what it was sent before this poll; what this poll brings is in flight
            events = [{"k": "sb", "sb": m["sb"], "n": m["n"], "buffered": [], "dur": 1, **({"part": m["part"], "more": m["more"]} if "more" in m else {})}
                      for m in unanswered]
            unanswered = []
            for batch in reply["batches"]:
                after = batch["seq"]
                for op in batch["ops"]:
                    if op[0] != "m":
                        continue
                    m = op[1]
                    if m["o"] == "attach":
                        events.append({"k": "ms", "ms": m["ms"], "ev": "sourceopen"})
                    elif m["o"] == "play":
                        plays.append(m)
                        events.append({"k": "play", "p": m["p"], "ok": True})
                    elif m["o"] == "append" and not m.get("replay"):
                        pieces.append({k: m.get(k) for k in ("sb", "n", "part", "more")} | {"bytes": len(base64.b64decode(m["b64"])), "counted": len(m["b64"]) * 3 / 4})
                        unanswered.append(m)
            peak = max(peak, sum(len(m["b64"]) * 3 // 4 for m in unanswered))
            if events:
                self.call("media-events", {"session": session, "epoch": reply["mediaEpoch"], "events": events})
            if after:
                self.call("input", {"session": session, "ack": after, "events": []})
            text = log.read_text()
            self.assertNotIn("FIXTURE_ERROR", text)
            self.assertNotIn("APPEND_ERROR", text)
            if "ALL_APPENDED" in text and "PLAY_A" in text:
                break
        else:
            self.fail("fixture did not finish: " + log.read_text())
        self.assertIn("PLAY_A ok", text)
        self.assertEqual(len(plays), 1, plays)
        # each 6 MiB append: a piece just under 4 MiB (as the viewer counts its base64), then the
        # rest; one updateend, after the last
        piece = (4 << 20) - (4 << 20) % 3
        self.assertEqual(sorted((p["part"], p["more"], p["bytes"]) for p in pieces),
                         [(0, True, piece), (0, True, piece), (1, False, (6 << 20) - piece), (1, False, (6 << 20) - piece)], pieces)
        self.assertTrue(all(p["counted"] <= 4 << 20 for p in pieces), pieces)
        self.assertIn("APPENDED 0 updateends 1 updating false", text)
        self.assertIn("APPENDED 1 updateends 1 updating false", text)
        self.assertLessEqual(peak, 8 << 20)
        self.call("stop", {})

    def test_media_src_attribute(self):
        # B428 (task 44b3a, Facebook's Reels): a MediaSource URL set with setAttribute('src') sends
        # the viewer its attach op, the source opens when the viewer's does, and the appends follow
        # (before, the source stayed closed and nothing was sent)
        log = self.root / "logs" / "demo.log"
        session = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        attaches, appended, unanswered, after = [], 0, [], 0
        end = time.monotonic() + 30
        while time.monotonic() < end:
            reply = self.call("poll?session=" + session + "&after=" + str(after))
            if reply.get("mediaType"):
                self.call("media-type", {"session": session, "id": reply["mediaType"]["id"], "reply": [True, "probably"]})
            events = [{"k": "sb", "sb": m["sb"], "n": m["n"], "buffered": [[0, 1]], "dur": 1} for m in unanswered]
            unanswered = []
            for batch in reply["batches"]:
                after = batch["seq"]
                for op in batch["ops"]:
                    if op[0] != "m":
                        continue
                    m = op[1]
                    if m["o"] == "attach":
                        attaches.append(m)
                        events.append({"k": "ms", "ms": m["ms"], "ev": "sourceopen"})
                    elif m["o"] == "append" and not m.get("more"):
                        appended += 1
                        unanswered.append(m)
            if events:
                self.call("media-events", {"session": session, "epoch": reply["mediaEpoch"], "events": events})
            if after:
                self.call("input", {"session": session, "ack": after, "events": []})
            text = log.read_text() if log.exists() else ""
            self.assertNotIn("ATTR_ERROR", text)
            if "ATTR_APPENDED" in text:
                break
        else:
            self.fail("fixture did not finish: " + (log.read_text() if log.exists() else ""))
        self.assertIn("ATTR_OPEN open", text)
        self.assertEqual(len(attaches), 1, attaches)
        self.assertEqual(appended, 2)
        self.call("stop", {})

    def test_media_events_before_load_dropped(self):
        # The tab's pause and ended for a source the page has replaced arrive after the page's load():
        # they are dropped, as Gecko's load drops them, or YouTube takes an ad's end for the video's
        # (task f03f2). The new load's abort and emptied still arrive.
        session = self.call("attach", {"runtime":"demo", "viewport":[800,600]})["session"]
        after, el, seq, sent_playing, sent_stale, load_seq = 0, None, 0, False, False, None
        log = self.root / "logs" / "demo.log"
        end = time.monotonic() + 30
        while time.monotonic() < end:
            reply = self.call("poll?session=" + session + "&after=" + str(after))
            if reply.get("mediaType"):
                self.call("media-type", {"session":session, "id":reply["mediaType"]["id"], "reply":[True,"probably"]})
            events = []
            for batch in reply["batches"]:
                after = batch["seq"]
                for op in batch["ops"]:
                    if op[0] != "m": continue
                    m = op[1]
                    if m["o"] in ("load", "detach") and load_seq is None:
                        load_seq = m["seq"]
                    elif load_seq is None:
                        el, seq = m["el"], m["seq"]
                    if m["o"] == "attach": events.append({"k":"ms", "ms":m["ms"], "ev":"sourceopen"})
                    elif m["o"] == "append": events.append({"k":"sb", "sb":m["sb"], "n":m["n"], "buffered":[[0, 4]], "dur":4})
            text = log.read_text() if log.exists() else ""
            if "STALE_READY" in text and not sent_playing:
                sent_playing = True
                events.append({"k":"el", "el":el, "ev":"playing", "seq":seq, "s":{"readyState":4, "paused":False, "ended":False, "currentTime":1}})
            if load_seq is not None and not sent_stale:
                sent_stale = True
                ended = {"readyState":2, "paused":True, "ended":True, "currentTime":4}
                emptied = {"readyState":0, "networkState":0, "paused":True, "ended":False, "currentTime":0}
                events += [{"k":"el", "el":el, "ev":"pause", "seq":seq, "s":ended}, {"k":"el", "el":el, "ev":"ended", "seq":seq, "s":ended},
                           {"k":"el", "el":el, "ev":"abort", "seq":load_seq, "s":emptied}, {"k":"el", "el":el, "ev":"emptied", "seq":load_seq, "s":emptied}]
            if events:
                self.call("media-events", {"session":session, "epoch":reply["mediaEpoch"], "events":events})
            if after: self.call("input", {"session":session, "ack":after, "events":[]})
            if "STALE_DONE" in text:
                break
        else:
            self.fail("stale-event fixture timed out: " + (log.read_text() if log.exists() else ""))
        text = log.read_text()
        self.assertIn("LOADED", text)
        self.assertIn("EVENT abort after load", text)
        self.assertIn("STALE_DONE ended=false paused=true", text)
        self.assertNotIn("EVENT pause after load", text)
        self.assertNotIn("EVENT ended after load", text)
        self.call("stop", {})
        self.proc.wait(timeout=10)

    def test_media_replay_after_queued_input(self):
        # A viewer replaced while an input group is still queued: the runtime defers the snapshot until
        # the input has run, and the media replay must wait for it too. Sent before it, the server
        # dropped it as an update ahead of the snapshot, and the new viewer's video never loaded (51aca).
        log = self.root / "logs" / "demo.log"
        session, batches = self.snapshot()
        after, ms, elements = 0, None, {}
        end = time.monotonic() + 20
        while time.monotonic() < end and not (log.exists() and "MEDIA_READY" in log.read_text()):
            reply = self.call("poll?session=" + session + "&after=" + str(after))
            if reply.get("mediaType"):
                self.call("media-type", {"session":session, "id":reply["mediaType"]["id"], "reply":[True,"probably"]})
            events = []
            batches += reply["batches"]
            for batch in reply["batches"]:
                after = batch["seq"]
                for op in batch["ops"]:
                    if op[0] != "m": continue
                    m = op[1]
                    if m["o"] == "attach": ms = m["ms"]; events.append({"k":"ms", "ms":m["ms"], "ev":"sourceopen"})
                    elif m["o"] == "append": events.append({"k":"sb", "sb":m["sb"], "n":m["n"], "buffered":[[0, 1]], "dur":1})
            if events:
                self.call("media-events", {"session":session, "epoch":reply["mediaEpoch"], "events":events})
            if after: self.call("input", {"session":session, "ack":after, "events":[]})
        self.assertIn("MEDIA_READY", log.read_text())
        elements = {dict(s.get("a", [])).get("id"): s for s in self.specs(batches).values() if "n" in s}
        def click(name, task):
            return {"type": "click", "iface": "MouseEvent", "target": elements[name]["i"], "active": None,
                    "task": task, "bubbles": True, "cancelable": True, "composed": True, "fields": {"button": 0}}
        self.call("input", {"session": session, "ack": after, "events": [click("busy", 1)]})
        self.until(lambda: "BUSY_START" in log.read_text())
        self.call("input", {"session": session, "ack": after, "events": [click("poke", 2)]})
        self.call("detach", {"session": session})
        session, batches = self.snapshot()
        end = time.monotonic() + 3
        while time.monotonic() < end:
            batches += self.call("poll?session=" + session + "&after=" + str(batches[-1]["seq"]))["batches"]
        replays = [op[1]["o"] for b in batches for op in b["ops"] if op[0] == "m" and op[1].get("ms") == ms and op[1].get("replay")]
        self.assertEqual(replays[:1] + replays[-1:], ["attach", "resume"], replays)

    def test_media_types_before_attachment(self):
        # The page checks its codecs while it loads, before any viewer attaches: the queries wait for
        # the first viewer, which answers them (task 6416e). Later sessions do not rerun them.
        log_path = self.root / "logs" / "demo.log"
        time.sleep(1)
        self.assertNotIn("MEDIA_TYPES ", log_path.read_text() if log_path.exists() else "")
        answer = lambda kind: [kind == "video/mp4", "maybe" if kind.startswith("video/mp4") else ""]
        session = self.call("attach", {"runtime": "demo", "viewport": [800, 600]})["session"]
        end = time.monotonic() + 30
        while not (log_path.exists() and "MEDIA_TYPES " in log_path.read_text()):
            self.assertLess(time.monotonic(), end, "the page's capability queries were not answered")
            query = self.call("poll?session=" + session + "&after=0").get("mediaType")
            if query:
                self.call("media-type", {"session": session, "id": query["id"], "reply": answer(query["type"])})
        self.call("detach", {"session": session})
        pid = self.call("runtimes")[0]["pid"]
        previous = None
        for turn in range(3):
            session, batches = self.snapshot()
            specs = self.specs(batches)
            caps = next(s for s in specs.values() if dict(s.get("a", [])).get("id") == "caps")
            text = "".join(s.get("t", "") for s in caps.get("c", []))
            lines = json.loads(text)
            self.assertGreater(len(lines), 30)
            for line in lines:
                kind, *found = json.loads(line)
                supported, verdict = answer(kind)
                self.assertEqual(found, [supported and kind != "", verdict, verdict])
            self.assertEqual(self.call("runtimes")[0]["pid"], pid)
            if previous:
                with self.assertRaises(HTTPError) as error:
                    self.call("poll?session=" + previous + "&after=0")
                self.assertEqual(error.exception.code, 409)
                error.exception.close()
            previous = session
            if turn == 0:
                self.call("detach", {"session": session})
                previous = None
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertFalse(result["unsupported_ops"])
        self.assertGreater(result["requests"]["mediaType"], 0)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_transition_completion(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        expected = "1 transform 300 true true TransitionEvent"
        def read(viewer):
            browser.switch_to_frame()
            if viewer:
                if not browser.execute_script('return document.getElementById("status").textContent').startswith("Connected"):
                    return None
                browser.switch_to_frame(browser.find_element("id", "page"))
            return browser.execute_script('return document.getElementById("result")?.textContent')
        try:
            browser.set_context("content")
            # Plain Firefox is the local baseline, with a real CSS transition.
            browser.navigate(f"http://localhost:{self.server.server_port}/transition-completion.html")
            browser.find_element("id", "next").click()
            self.until(lambda: read(False) == expected)
            self.assertTrue(browser.find_element("id", "continue").is_enabled())
            # The mirrored page must complete in the runtime and accept the next real click.
            browser.navigate(self.viewer_url)
            self.until(lambda: read(True) == "idle")
            browser.find_element("id", "next").click()
            self.until(lambda: read(True) == "busy")
            # Disconnect after the runtime accepted the click, before completion.
            browser.switch_to_frame()
            browser.find_element("id", "detach").click()
            time.sleep(0.5)
            browser.find_element("id", "attach").click()
            try:
                self.until(lambda: read(True) == expected, 15)
            except AssertionError:
                seen = read(True)
                logs = "\n".join(p.read_text()[-3000:] for p in (self.root / "logs").glob("demo*.log"))
                self.fail(f"transition result {seen!r}; runtime logs: {logs}")
            self.assertTrue(browser.find_element("id", "continue").is_enabled())
            self.assertFalse(browser.find_element("id", "progress").is_displayed())
            browser.find_element("id", "continue").click()
            self.until(lambda: read(True) == expected and browser.execute_script('return document.getElementById("count").textContent') == "1")
            self.assertEqual(browser.execute_script('return document.querySelectorAll("#old").length'), 0)
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(result["js_errors"], 0, result)
        self.assertEqual(result["exit"], 0, result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_slow_fetch(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "start").click()
            self.assertTrue(self.slow_requested.wait(2), "native fetch did not start")
            browser.find_element("id", "increment").click()
            self.until(lambda: browser.execute_script('return document.getElementById("count").textContent === "1"'), timeout=2)
            self.assertEqual(browser.execute_script('return document.getElementById("fetch").textContent'), "pending")
            browser.switch_to_frame()
            pid = self.call("runtimes")[0]["pid"]
            browser.find_element("id", "detach").click()
            browser.find_element("id", "attach").click()
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('return document.getElementById("fetch").textContent === "255,0,65 true" && document.getElementById("xhr").textContent === "255,0,65"'), timeout=15)
            self.assertEqual(browser.execute_script('return document.getElementById("error").textContent'), "rejected")
            self.assertEqual(browser.execute_script('return document.getElementById("aborted").textContent'), "reused fast")
            browser.find_element("id", "increment").click()
            self.until(lambda: browser.execute_script('return document.getElementById("count").textContent === "2"'))
            self.assertEqual(self.call("runtimes")[0]["pid"], pid)
            self.assertEqual(len(self.slow_cookies), 3)
            self.assertTrue(all("slow=page" in c for c in self.slow_cookies), self.slow_cookies)
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["exit"], 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertFalse(result["unsupported_ops"], result)
        self.assertEqual(result["bridge_tab"], {"made": False})

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_slow_image(self):
        """(B218) An image loads as a live job of the API process: the task that inserted it goes on,
        its change reaches the copy and input is taken while the image's response is held, and the
        load event comes with the image's size once it arrives. (B222) So does a beacon the same task
        sends: sendBeacon returns true at once and input is taken while the server holds it."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "start").click()
            self.assertTrue(self.image_requested.wait(3), "the runtime's image request did not start")
            self.assertTrue(self.beacon_requested.wait(3), "the runtime's beacon did not start")
            self.until(lambda: browser.execute_script('return document.getElementById("state").textContent === "inserted"'), timeout=2)
            self.assertEqual(browser.execute_script('return document.getElementById("beacon").textContent'), "true")
            browser.find_element("id", "increment").click()
            self.until(lambda: browser.execute_script('return document.getElementById("count").textContent === "1"'), timeout=2)
            self.assertEqual(browser.execute_script('return document.getElementById("loaded").textContent'), "pending")
            self.beacon_release.set()
            self.image_release.set()
            self.until(lambda: browser.execute_script('return document.getElementById("loaded").textContent === "3x2 true,3x2 true,3x2 true"'), timeout=5)
        finally:
            self.image_release.set()
            self.beacon_release.set()
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["exit"], 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertFalse(result["unsupported_ops"], result)
        self.assertEqual(result["bridge_tab"], {"made": False})

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_detached_image(self):
        """(B222) An image the page loads outside its document: the viewer's browser loads it too
        before the page inserts it (Google Images inserts its full-size image once loaded), so the
        copy shows it at once from that browser's cache."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "detach").click()
            self.until(lambda: browser.execute_script('return document.getElementById("detached").textContent === "loaded"'), timeout=5)
            self.until(lambda: "viewer" in self.detached_requests, timeout=3)
            self.assertEqual(browser.execute_script('return document.getElementById("detached").textContent'), "loaded")
            browser.find_element("id", "insert").click()
            self.until(lambda: browser.execute_script('const i = document.querySelector("#list img"); return !!i && i.complete && i.naturalWidth === 3'), timeout=5)
            self.assertEqual(self.detached_requests.count("viewer"), 1, self.detached_requests)
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(result["js_errors"], 0, result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_document_input(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            for count, text in enumerate(("first prompt", "second prompt"), 1):
                browser.switch_to_frame(browser.find_element("id", "page"))
                field = browser.find_element("id", "draft")
                field.click()
                field.send_keys(text)
                self.until(lambda: browser.execute_script('return document.getElementById("echo").textContent === arguments[0] && !document.getElementById("send").disabled', script_args=(text,)))
                browser.find_element("id", "send").click()
                self.until(lambda: browser.execute_script('return document.querySelectorAll("#submitted li").length === arguments[0] && document.getElementById("draft").value === "" && document.getElementById("send").disabled', script_args=(count,)))
                browser.switch_to_frame()
            browser.find_element("id", "detach").click()
            browser.find_element("id", "attach").click()
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.assertEqual(browser.execute_script('return [...document.querySelectorAll("#submitted li")].map(e => e.textContent)'), ["first prompt", "second prompt"])
            self.assertEqual(browser.execute_script('return document.getElementById("draft").value'), "")
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["exit"], 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertFalse(result["unsupported_ops"], result)
        self.assertEqual(result["bridge_tab"], {"made": False})

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_rule_style(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        def shown(step):
            return browser.execute_script('''const p=getComputedStyle(document.querySelector('.probe'));
                return [document.getElementById('stage').textContent,p.width,p.height,
                        getComputedStyle(document.querySelector('.adopt')).opacity];''') == [
                            str(step), str(32 + step) + "px", str(33 + step) + "px",
                            "0.7" if step == 0 else ("0.8" if step % 2 else "0.4")]
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: shown(0))
            for step in range(1, 7):
                browser.find_element("id", "advance").click()
                self.until(lambda: shown(step))
                if step == 3:
                    browser.switch_to_frame()
                    browser.find_element("id", "detach").click()
                    browser.find_element("id", "attach").click()
                    self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
                    browser.switch_to_frame(browser.find_element("id", "page"))
                    self.until(lambda: shown(step))
            self.assertEqual(browser.execute_script('return window.__log || null'), None, "page scripts ran in the viewer")
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_svg_search(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            # the page's own interface checks (SVGElement, SVGSVGElement for task 3caa0), mirrored
            self.until(lambda: browser.execute_script('return document.getElementById("checks").textContent.endsWith("done")'))
            checks = browser.execute_script('return document.getElementById("checks").textContent')
            self.assertNotIn(" false", checks)
            self.assertIn("svg DOMParser true", checks)
            browser.find_element("id", "fallback").click()
            self.until(lambda: browser.execute_script('return !!document.getElementById("search")'))
            search = browser.find_element("id", "search")
            self.assertTrue(search.is_displayed())
            self.assertEqual(search.get_attribute("data-namespace"), "html")
            search.click(); search.send_keys("Wikipedia")
            self.until(lambda: browser.execute_script('return document.getElementById("echo").textContent === "Wikipedia"'))
            browser.switch_to_frame()
            browser.find_element("id", "detach").click()
            browser.find_element("id", "attach").click()
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.assertEqual(browser.find_element("id", "search").get_property("value"), "Wikipedia")
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertFalse(result["unsupported_ops"], result)
        self.assertEqual(result["bridge_tab"], {"made": False})

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_editable(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            editor=browser.find_element("id", "editor")
            editor.click()
            for count,c in enumerate("abcdef",1):
                editor.send_keys(c)
                self.until(lambda: browser.execute_script('return document.getElementById("model").textContent') == "abcdef"[:count])
                self.assertEqual(browser.execute_script('return document.getElementById("editor").textContent'), "abcdef"[:count])
            editor.send_keys("ghijklmnopqrstuvwxyz")
            self.until(lambda: browser.execute_script('return document.getElementById("model").textContent') == "abcdefghijklmnopqrstuvwxyz")
            def state(expected):
                self.until(lambda: browser.execute_script('return [document.getElementById("model").textContent,document.getElementById("editor").textContent]') == [expected,expected])
            def select(anchor,focus):
                browser.execute_script('const t=document.getElementById("editor").firstChild.firstChild;getSelection().setBaseAndExtent(t,arguments[0],t,arguments[1]);',script_args=(anchor,focus))
            from marionette_driver.keys import Keys
            select(3,3)
            editor.send_keys("XY")
            expected="abcXYdefghijklmnopqrstuvwxyz"
            state(expected)
            # Backward selection retains its direction through replacement text nodes.
            select(7,2)
            editor.send_keys("Q")
            expected=expected[:2]+"Q"+expected[7:]
            state(expected)
            editor.send_keys(Keys.BACK_SPACE)
            expected=expected[:2]+expected[3:]
            state(expected)
            select(2,2)
            editor.send_keys(Keys.DELETE)
            expected=expected[:2]+expected[3:]
            state(expected)
            select(len(expected),len(expected))
            editor.send_keys(" \U0001f642")
            expected+=" \U0001f642"
            state(expected)
            browser.switch_to_frame()
            browser.find_element("id","detach").click()
            browser.find_element("id","attach").click()
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id","page"))
            state(expected)
            editor=browser.find_element("id","editor")
            editor.click()
            select(len(expected.encode("utf-16-le"))//2,len(expected.encode("utf-16-le"))//2)
            editor.send_keys(" done")
            state(expected+" done")
            native=browser.find_element("id","native")
            native.click()
            native.send_keys("Native editor abc 123")
            self.until(lambda: browser.execute_script('return document.getElementById("native-model").textContent') == "Native editor abc 123")
            browser.switch_to_frame()
            browser.find_element("id","detach").click()
            browser.find_element("id","attach").click()
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id","page"))
            self.assertEqual(browser.execute_script('return document.getElementById("native").textContent'),"Native editor abc 123")


        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result=json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode,0,result)
        self.assertEqual(result["exit"],0,result)
        self.assertEqual(result["js_errors"],0,result)
        self.assertFalse(result["unsupported_ops"],result)
        self.assertEqual(result["bridge_tab"],{"made":False})

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_target_ranges(self):
        """A Slate-style editor that edits its model only at beforeinput's getTargetRanges()[0] keeps the typed
        text, through the owner's keys and the control service's (task 0e329, B423)"""
        from marionette_driver.marionette import Marionette
        from marionette_driver.keys import Keys
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            editor = browser.find_element("id", "editor")
            editor.click()
            def state(expected):
                self.until(lambda: browser.execute_script('return [document.getElementById("model").textContent,document.getElementById("editor").textContent]') == [expected, expected])
            typed = ""
            for c in "hi there":
                editor.send_keys(c)
                typed += c
                state(typed)
            editor.send_keys(Keys.BACK_SPACE)
            typed = typed[:-1]
            state(typed)
            def select(anchor, focus):
                browser.execute_script('const t=document.getElementById("editor").firstChild.firstChild;getSelection().setBaseAndExtent(t,arguments[0],t,arguments[1]);', script_args=(anchor, focus))
            select(0, 2)
            editor.send_keys("H")
            typed = "H" + typed[2:]
            state(typed)
            select(1, 1)
            editor.send_keys(Keys.DELETE)
            typed = typed[:1] + typed[2:]
            state(typed)
            ranges = browser.execute_script('return document.getElementById("ranges").textContent').split(",")
            self.assertEqual(set(ranges), {"1s"}, ranges)
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertFalse(result["unsupported_ops"], result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_canceled_keys(self):
        """Keys the page cancels in the runtime do not keep the edit the viewer's Firefox made (task 464ad)"""
        from marionette_driver.marionette import Marionette
        from marionette_driver.keys import Keys
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            text = lambda id: browser.execute_script("return document.getElementById(arguments[0]).textContent", script_args=(id,))
            box = lambda id: browser.execute_script("const b = document.getElementById(arguments[0]); return [b.value, b.selectionStart, b.selectionEnd]", script_args=(id,))
            # Enter submits the search box: the newline the viewer's textarea inserted is taken back, with the caret
            search = browser.find_element("id", "search")
            search.click()
            search.send_keys("javascript")
            self.until(lambda: text("search-model") == '"javascript"')
            presses = text("keypress")
            search.send_keys(Keys.ENTER)
            self.until(lambda: text("submitted") == "1")
            self.until(lambda: box("search") == ["javascript", 10, 10])
            self.assertEqual(text("keypress"), presses)  # (no keypress after a cancelled keydown, as in Firefox)
            # the next edit is the user's: no stale newline comes back; a changed query submits once per Enter
            search.send_keys(Keys.BACK_SPACE * 10 + "rust")
            self.until(lambda: text("search-model") == '"rust"')
            self.assertEqual(box("search"), ["rust", 4, 4])
            search.send_keys(Keys.ENTER)
            self.until(lambda: text("submitted") == "2")
            self.until(lambda: box("search") == ["rust", 4, 4])
            # a caret inside the text goes back there, not to the end
            browser.execute_script("document.getElementById('search').setSelectionRange(2, 2)")
            search.send_keys(Keys.ENTER)
            self.until(lambda: text("submitted") == "3")
            self.until(lambda: box("search") == ["rust", 2, 2])
            # Enter in a textarea that does not cancel it is a newline in both copies
            notes = browser.find_element("id", "notes")
            notes.click()
            notes.send_keys("one" + Keys.ENTER + "two")
            self.until(lambda: text("notes-model") == '"one\\ntwo"')
            self.assertEqual(box("notes")[0], "one\ntwo")
            # letters the page refuses do not stay in the viewer's field; digits typed after them do
            digits = browser.find_element("id", "digits")
            digits.click()
            digits.send_keys("1a2b3")
            try: self.until(lambda: text("digits-model") == '"123"')
            except AssertionError: raise AssertionError(f"digits model {text('digits-model')} viewer {box('digits')}")
            self.until(lambda: box("digits") == ["123", 3, 3])
            # an editing host that sends on Enter: the viewer's line break is taken back
            chat = browser.find_element("id", "chat")
            chat.click()
            chat.send_keys("hi")
            self.until(lambda: text("chat-model") == '"hi"')
            chat.send_keys(Keys.ENTER)
            self.until(lambda: text("sent") == '["hi"]')
            self.until(lambda: browser.execute_script('return document.getElementById("chat").innerHTML') == "")
            chat.send_keys("again")
            self.until(lambda: text("chat-model") == '"again"')
            self.assertEqual(text("chat"), "again")
            # Enter in a box whose cancelling handler navigates (Google Search): the runtime waits for the
            # new document and takes no more input, so the viewer undoes the newline itself ("kc")
            go = browser.find_element("id", "go")
            go.click()
            go.send_keys("javascript")
            self.until(lambda: text("go-model") == '"javascript"')
            go.send_keys(Keys.ENTER)
            browser.switch_to_frame()
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Loading")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: box("go") == ["javascript", 10, 10])
            browser.switch_to_frame()
            self.assertTrue(browser.execute_script('return document.getElementById("status").textContent.startsWith("Loading")'))
            self.until(lambda: "/searched?q=javascript" in browser.execute_script('return document.getElementById("status").textContent'))
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["exit"], 0, result)
        self.assertEqual(result["js_errors"], 0, result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_frame_ad_policy(self):
        """Task ded77 in Firefox: the copy's held ad frame has no src (the viewer's browser never
        fetches it; only the runtime does, on release), shows its empty placeholder, and scrolling
        the copy to it releases it: its document is requested once."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        port = self.server.server_port
        far = (f"127.0.0.1:{port}", "/ads/ad.html?far")
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        text = lambda id: browser.execute_script("return document.getElementById(arguments[0])?.textContent ?? null", script_args=(id,))
        connected = lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")')
        def page():
            browser.switch_to_frame()
            browser.switch_to_frame(browser.find_element("id", "page"))
        def state(value):
            def check():
                try:
                    page()
                    return text("state") == value
                except Exception:
                    return False
            return check
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(connected)
            self.until(state("parent loaded"))
            time.sleep(1.5)
            page()
            copy = browser.execute_script('const f = document.getElementById("ad-far"); '
                                          'return [f.getAttribute("src"), f.contentDocument ? f.contentDocument.body?.textContent ?? "" : null]')
            self.assertEqual(copy, [None, ""])
            self.assertNotIn(far, self.ad_requests)
            self.assertFalse([r for r in self.ad_requests if r[0].startswith("127.0.0.1")], self.ad_requests)
            browser.execute_script('document.getElementById("ad-far").scrollIntoView()')
            self.until(lambda: far in self.ad_requests)
            time.sleep(1.0)
            self.assertEqual(self.ad_requests.count(far), 1)
            page()
            self.assertIsNone(browser.execute_script('return document.getElementById("ad-far").getAttribute("src")'))
        finally:
            firefox_exit.close(browser)
        log = (self.root / "logs" / "demo.log").read_text()
        self.assertIn(f"frame-policy release reason=ad rule=test-ads by=viewport outcome=started frame=iframe id=ad-far url=http://127.0.0.1:{port}/ads/ad.html?far", log)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_cross_origin_frames(self):
        """B201 (task d0ea9) in Firefox: the cross-site frame's document (its own runtime) and the
        same-site one (a window of the page's runtime) are shown in the copy's frames, with their
        styles; trusted clicks in each reach their window, and a reconnect shows them again."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        port, port2 = self.server.server_port, self.server2.server_port
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        text = lambda id: browser.execute_script("return document.getElementById(arguments[0])?.textContent ?? null", script_args=(id,))
        connected = lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")')
        def into(*path):
            browser.switch_to_frame()
            browser.switch_to_frame(browser.find_element("id", "page"))
            for id in path:
                browser.switch_to_frame(browser.find_element("id", id))
        def reached(path, id, value):
            def check():
                try:
                    into(*path)
                    return text(id) == value
                except Exception:
                    return False
            self.until(check)
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(connected)
            reached(["remote"], "child-state", f"child http://127.0.0.1:{port} top true SecurityError")
            reached(["same"], "same-state", f"same http://localhost:{port2} SecurityError")
            reached([], "state", "parent loads 2")
            into("remote")
            self.assertEqual(browser.execute_script('return getComputedStyle(document.getElementById("child-state")).color'), "rgb(200, 30, 30)")
            self.assertGreater(browser.execute_script('return document.getElementById("child-send").getBoundingClientRect().width'), 0)
            browser.find_element("id", "child-send").click()
            reached([], "got", f'remote http://127.0.0.1:{port} {{"clicks":1,"trusted":true,"own":true}}')
            into()
            browser.find_element("id", "ping").click()
            reached(["remote"], "child-got", f'http://localhost:{port} {{"ping":1}}')
            reached([], "port-result", "creative ready")
            self.assertTrue(browser.find_element("id", "port-result").is_displayed())
            into("same")
            browser.find_element("id", "same-send").click()
            reached([], "got", f'same http://localhost:{port2} {{"same":1,"trusted":true}}')
            # reconnect: the frame runtime's document comes back, and input still reaches it
            browser.switch_to_frame()
            browser.find_element("id", "detach").click()
            browser.find_element("id", "attach").click()
            self.until(connected)
            reached(["remote"], "child-got", f'http://localhost:{port} {{"ping":1}}')
            browser.find_element("id", "child-send").click()
            reached([], "got", f'remote http://127.0.0.1:{port} {{"clicks":2,"trusted":true,"own":true}}')
            # (GAPS B608) a link in the frame shows its next document there, which gets clicks too
            into("remote")
            browser.find_element("id", "child-next").click()
            reached(["remote"], "child-got", "none")
            into("remote")
            self.assertEqual(browser.execute_script('return getComputedStyle(document.getElementById("child-state")).color'), "rgb(200, 30, 30)")
            browser.find_element("id", "child-send").click()
            reached([], "got", f'remote http://127.0.0.1:{port} {{"clicks":1,"trusted":true,"own":true}}')
            # (GAPS B616) the toolbar's Back and Forward go through the frame's documents; the page stays. A
            # click in each reaches the document shown: it counts from 1 in one that was loaded again
            for button, other in (("back", "forward"), ("forward", "back")):
                browser.switch_to_frame()
                self.until(lambda: browser.execute_script("return !document.getElementById(arguments[0]).disabled", script_args=(button,)))
                self.assertTrue(browser.execute_script("return document.getElementById(arguments[0]).disabled", script_args=(other,)))
                into("remote")
                browser.find_element("id", "child-send").click()
                reached([], "got", f'remote http://127.0.0.1:{port} {{"clicks":2,"trusted":true,"own":true}}')
                browser.switch_to_frame()
                browser.find_element("id", button).click()
                self.until(lambda: browser.execute_script("return document.getElementById(arguments[0]).disabled && !document.getElementById(arguments[1]).disabled",
                                                          script_args=(button, other)))
                def clicked():
                    try:
                        into("remote")
                        browser.find_element("id", "child-send").click()
                        into()
                        return text("got").endswith('{"clicks":1,"trusted":true,"own":true}')
                    except Exception:
                        return False
                self.until(clicked)
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=15)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertFalse(result["unsupported_ops"], result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_cross_origin_media(self):
        """B201 (task d0ea9) in Firefox: an audible MSE video of a cross-site frame (its own runtime)
        plays in the copy's frame from a click there, with sound, and plays again after a reconnect
        (the frame runtime's media replay; ids from its own base)."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        connected = lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")')
        def into(*path):
            browser.switch_to_frame()
            browser.switch_to_frame(browser.find_element("id", "page"))
            for id in path:
                browser.switch_to_frame(browser.find_element("id", id))
        def holds(path, script, timeout=20):
            def check():
                try:
                    into(*path)
                    return browser.execute_script(script)
                except Exception:
                    return False
            self.until(check, timeout=timeout)
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(connected)
            holds(["remote"], 'return document.getElementById("log").textContent.includes("MSE_READY")')
            into("remote")
            browser.find_element("id", "play").click()
            holds(["remote"], 'return document.getElementById("log").textContent.includes("PLAY_OK")')
            # the copy's own video plays, audibly, and the runtime's element follows it
            holds(["remote"], 'const v=document.getElementById("mse");return !v.paused&&!v.muted&&v.currentTime>0.5&&v.videoWidth>0')
            holds(["remote"], 'const s=document.getElementById("state").textContent.split(" ");return Number(s[0])>0.3&&s[1]==="false"&&s[2]==="false"')
            holds([], 'return document.getElementById("state").textContent === \'parent "playing"\'')
            into("remote")
            browser.find_element("id", "pause").click()
            holds(["remote"], 'return document.getElementById("mse").paused&&document.getElementById("state").textContent.split(" ")[1]==="true"')
            # reconnect: the frame runtime's source is rebuilt in the new copy and plays again
            browser.switch_to_frame()
            browser.find_element("id", "detach").click()
            browser.find_element("id", "attach").click()
            self.until(connected)
            holds(["remote"], 'const v=document.getElementById("mse");return v.readyState>=3&&v.buffered.length>0&&v.paused')
            into("remote")
            browser.find_element("id", "play").click()
            holds(["remote"], 'const v=document.getElementById("mse");return !v.paused&&v.currentTime>0.3')
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=15)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertFalse(result["unsupported_ops"], result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_frames(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        text = lambda id: browser.execute_script("return document.getElementById(arguments[0])?.textContent ?? null", script_args=(id,))
        connected = lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")')
        def into(*path):
            """The copy's document, then each frame of `path` in it."""
            browser.switch_to_frame()
            browser.switch_to_frame(browser.find_element("id", "page"))
            for id in path:
                browser.switch_to_frame(browser.find_element("id", id))
        def reached(path, id, value):
            def check():
                try:
                    into(*path)
                    return text(id) == value
                except Exception:
                    return False
            self.until(check)
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(connected)
            reached(["child"], "child-state", "child true")
            reached(["child", "nested"], "nested-count", "0")
            # scripts disabled in every copied document; frames have no src; the service's origin
            into()
            service = browser.execute_script("return window.origin")
            self.assertEqual(browser.execute_script("return [window.__frameStarts ?? null, document.getElementById('child').hasAttribute('src'),"
                                                    " document.getElementById('child').contentWindow.origin]"), [None, False, service])
            for path in (["child"], ["inline"], ["child", "nested"]):
                into(*path)
                self.assertIsNone(browser.execute_script("return window.__frameStarts ?? null"), path)
            into("child")
            self.assertEqual(browser.execute_script('return getComputedStyle(document.getElementById("child-state")).color'), "rgb(150, 40, 20)")
            into("inline")
            self.assertEqual(browser.execute_script('return getComputedStyle(document.getElementById("inline-text")).color'), "rgb(10, 120, 30)")
            # trusted clicks in each displayed frame reach the window that owns the node
            into("child")
            browser.find_element("id", "send").click()
            reached(["child"], "child-reply", "reply 1 sum 6 owned true detached true")
            reached([], "focus", "true true")
            self.assertEqual([text("replies"), text("bytes")], ["1", "1,2,3"])
            into("inline")
            browser.find_element("id", "inline-button").click()
            reached(["inline"], "inline-count", "1 true")
            into("child", "nested")
            browser.find_element("id", "nested-button").click()
            reached(["child", "nested"], "nested-count", "1 true true")
            # reconnect: the frames' state is the runtime's, and input still reaches them
            browser.switch_to_frame()
            browser.find_element("id", "detach").click()
            browser.find_element("id", "attach").click()
            self.until(connected)
            reached(["child"], "child-reply", "reply 1 sum 6 owned true detached true")
            browser.find_element("id", "send").click()
            reached(["child"], "child-reply", "reply 2 sum 7 owned true detached true")
            reached([], "replies", "2")
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertFalse(result["unsupported_ops"], result)
        self.assertEqual(result["bridge_tab"], {"made": False})

    def browser_modes(self, page, frames, follow=None):
        """Each document of the copy has the mode and the mode-dependent layout (an image's line box, a
        height:100% table) of the same document in Firefox (task 32304); `follow`, a link the copy
        follows, to a page of the other mode, checked the same way."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        # (a height:100% table in a quirks document fills the viewport, smaller in the viewer: its
        # height is given from the viewport's)
        measure = """const box = id => Math.round(document.getElementById(id)?.getBoundingClientRect().height * 100) / 100;
            const grid = box("grid");
            return [document.compatMode, box("inl"), grid > innerHeight / 2 ? "viewport " + (grid - innerHeight) : grid];"""
        def into(viewer, *path):
            browser.switch_to_frame()
            if viewer:
                browser.switch_to_frame(browser.find_element("id", "page"))
            for id in path:
                browser.switch_to_frame(browser.find_element("id", id))
        def documents(viewer, page_frames):
            values = {}
            for path in [()] + [(f,) for f in page_frames]:
                into(viewer, *path)
                values[path] = browser.execute_script(measure)
            return values
        def copy(page_frames, reference):
            def check():
                try:
                    return documents(True, page_frames) == reference
                except Exception:
                    return False
            end = time.monotonic() + 15
            while not check() and time.monotonic() < end:
                time.sleep(0.2)
            self.assertEqual(documents(True, page_frames), reference)
        connected = lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")')
        base = f"http://localhost:{self.server.server_port}/"
        try:
            browser.set_context("content")
            pages = [(page, frames)] + ([follow] if follow else [])
            reference = {}
            for name, names in pages:
                browser.navigate(base + name)
                time.sleep(0.5)
                reference[name] = documents(False, names)
            browser.navigate(self.viewer_url)
            self.until(connected)
            copy(frames, reference[page])
            if follow:
                into(True)
                browser.find_element("id", "go").click()
                browser.switch_to_frame()
                self.until(lambda: connected() and browser.execute_script('return document.getElementById("status").textContent').endswith(follow[0]))
                copy(follow[1], reference[follow[0]])
            return reference
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_modes(self):
        reference = self.browser_modes("modes-quirks.html", ["child"])
        self.assertEqual([v[0] for v in reference["modes-quirks.html"].values()], ["BackCompat", "CSS1Compat"])

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_modes_standards(self):
        reference = self.browser_modes("modes-standards.html", ["child"], ("modes-quirks.html", ["child"]))
        self.assertEqual([v[0] for v in reference["modes-standards.html"].values()], ["CSS1Compat", "BackCompat"])

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_language(self):
        """:lang() matches in each document of the copy what it matches in the same document in Firefox
        (task 6ab882f4), also after a <meta> comes, changes and leaves, after frames load other
        documents, after a navigation to a page without a language, and after a new attach."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        colors = "return Object.fromEntries([...document.querySelectorAll('p[id]')].map(p => [p.id, getComputedStyle(p).color]));"
        url = f"http://localhost:{self.server.server_port}/language.html?language=fr&far={self.server2.server_port}"
        def into(viewer, *path):
            browser.switch_to_frame()
            for id in (["page"] if viewer else []) + list(path):
                browser.switch_to_frame(browser.find_element("id", id))
        def documents(viewer, frames):
            values = {}
            for path in [()] + [(f,) for f in frames]:
                into(viewer, *path)
                values["/".join(path)] = browser.execute_script(colors)
            return values
        def settled(viewer, frames, reached):
            last = None
            end = time.monotonic() + 15
            while time.monotonic() < end:
                try:
                    last = documents(viewer, frames)
                    if reached(last):
                        break
                except Exception as e:
                    last = repr(e)
                time.sleep(0.2)
            return last
        frames = ["child", "meta", "plain", "far"]
        blue, red, green, purple, black = "rgb(0, 0, 200)", "rgb(200, 0, 0)", "rgb(0, 120, 0)", "rgb(120, 0, 120)", "rgb(0, 0, 0)"
        page = {"first": blue, "own": red}
        inserted, altered = {"inserted": green}, {"altered": green, "removed": green}
        rest = {"meta": {"first": blue}, "far": {"first": purple}}
        steps = [(None, frames, {"": page, "child": {"first": red}, "plain": {"first": black}, **rest}),
                 ("insert", frames, {"": page | inserted, "child": {"first": red}, "plain": {"first": black}, **rest}),
                 ("alter", frames, {"": page | inserted | altered, "child": {"first": red}, "plain": {"first": black}, **rest}),
                 ("swap", frames, {"": page | inserted | altered, "child": {"first": black}, "plain": {"first": green}, **rest}),
                 ("go", [], {"": {"first": black}})]
        connected = lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")')
        def attached():
            browser.switch_to_frame()
            browser.navigate(self.viewer_url)
            self.until(connected)
        try:
            browser.set_context("content")
            for viewer in (False, True):
                attached() if viewer else browser.navigate(url)
                for button, names, wanted in steps:
                    with self.subTest(viewer=viewer, step=button):
                        if button:
                            if viewer:
                                browser.switch_to_frame()
                                self.until(connected)
                            into(viewer)
                            browser.find_element("id", button).click()
                        self.assertEqual(settled(viewer, names, lambda v: v == wanted), wanted)
            # a new copy of a page whose document has no language, in a new document of the viewer
            attached()
            self.assertEqual(settled(True, [], lambda v: v == steps[-1][2]), steps[-1][2])
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_highlights(self):
        """The copy draws the page's CSS highlights as Firefox draws them in the page itself (B604), pixel by
        pixel: at first, after each of the page's steps, and in a new copy."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        places = [((), "text"), ((), "across"), ((), "nested"), ((), "host"), (("child",), "words"), (("far",), "words")]
        steps = [None, "more", "data", "move", "top", "swap", "clear"]
        def into(viewer, path=()):
            browser.switch_to_frame()
            for id in (["page"] if viewer else []) + list(path):
                browser.switch_to_frame(browser.find_element("id", id))
        def drawn(viewer):
            shots = {}
            for path, id in places:
                into(viewer, path)
                shots["/".join((*path, id))] = browser.screenshot(element=browser.find_element("id", id), format="base64", full=False)
            return shots
        def settled(viewer, reached):
            """The drawn places once `reached` holds for them, else the last ones"""
            last, end = {}, time.monotonic() + 10
            while time.monotonic() < end:
                try:
                    last = drawn(viewer)
                    if reached(last):
                        break
                except Exception as e:
                    last = {"error": repr(e)}
                time.sleep(0.1)
            return last
        def stable(viewer):
            seen = []
            def same(shots):
                seen.append(shots)
                return len(seen) > 4 and all(s == shots for s in seen[-5:])
            return settled(viewer, same)
        def differ(a, b):
            return [k for k in a.keys() | b.keys() if a.get(k) != b.get(k)]
        def attached():
            browser.switch_to_frame()
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
        try:
            browser.set_context("content")
            browser.navigate(f"http://localhost:{self.server.server_port}/highlights.html?far={self.server2.server_port}")
            wanted = []
            for step in steps:
                if step:
                    into(False)
                    browser.find_element("id", step).click()
                wanted.append(stable(False))
            # (each step shows in the page itself)
            changes = [sorted(differ(a, b)) for a, b in zip(wanted, wanted[1:])]
            self.assertEqual(changes, [["nested", "text"], ["text"], [], ["text"], ["child/words"], ["across", "host", "nested", "text"]])
            attached()
            for step, shots in zip(steps, wanted):
                with self.subTest(step=step):
                    if step:
                        into(True)
                        browser.find_element("id", step).click()
                    self.assertEqual(differ(settled(True, lambda v: v == shots), shots), [])
                    if step == "swap":
                        attached()
                        self.assertEqual(differ(settled(True, lambda v: v == shots), shots), [], "a new copy")
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_shadow_adopted(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        state = """return ['one','two','outside'].map(id => {
            const host=document.getElementById(id), el=host.shadowRoot?.querySelector('.probe') || host;
            return getComputedStyle(el).color;
        });"""
        rgb = lambda c: "rgb(%s)" % ", ".join(str(n) for n in c)
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.assertEqual(browser.execute_script(state), [rgb((50,60,70)), rgb((20,30,40)), rgb((9,9,9))])
            # (a frame's shadow root with an adopted sheet: built while the frame document has no window, a303b)
            framed = """const doc=document.getElementById('framed').contentDocument;
                const p=doc?.getElementById('fhost')?.shadowRoot?.querySelector('.probe');
                return p ? getComputedStyle(p).color : null;"""
            self.until(lambda: browser.execute_script(framed) == rgb((70,80,90)))
            expected = [(50,60,70), (50,60,70), (50,60,70), (80,90,100), (100,110,120), (1,2,3), (100,110,120), (160,170,180)]
            shared = [(100,110,120), (130,140,150), (100,110,120), (100,110,120), (100,110,120), (100,110,120), (100,110,120), (160,170,180)]
            for step, (a,b) in enumerate(zip(expected, shared), 1):
                browser.find_element("id", "advance").click()
                self.until(lambda: browser.execute_script(state) == [rgb(a), rgb(b), rgb((9,9,9))])
                self.assertEqual(browser.execute_script('return document.getElementById("stage").textContent'), str(step))
                if step == 7:
                    browser.switch_to_frame()
                    browser.find_element("id", "detach").click()
                    browser.find_element("id", "attach").click()
                    self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
                    browser.switch_to_frame(browser.find_element("id", "page"))
                    self.assertEqual(browser.execute_script(state), [rgb(a), rgb(b), rgb((9,9,9))])
                    self.until(lambda: browser.execute_script(framed) == rgb((70,80,90)))
            self.assertEqual(browser.execute_script('return document.getElementById("one").shadowRoot.children.length'), 2)
            self.assertEqual(browser.execute_script('return window.__shadowFixtureStarts || 0'), 0, "page scripts ran in viewer")
            browser.switch_to_frame()
            self.assertTrue(browser.execute_script('return document.getElementById("status").textContent').startswith("Connected"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            # Exercise the driver's exact privileged consumer in its persistent Xray sandbox.
            apply = bridge_tab_apply()
            browser.switch_to_frame()
            browser.navigate("about:blank")
            sheet = {"text": "p{color:rgb(20,30,40)}", "media": "", "disabled": False}
            child = {"i": 3, "n": "p", "a": [], "c": [{"i": 4, "t": "Shadow"}]}
            host = {"i": 1, "n": "div", "a": [["id", "host"]], "c": [],
                    "r": {"i": 2, "o": "open", "c": [child], "adopted": [sheet]}}
            def privileged(ops):
                result = browser.execute_script(apply, script_args=(ops,), sandbox="mirror", new_sandbox=False)
                self.assertEqual(result["refused"]["count"], 0)
            def color():
                return browser.execute_script('return getComputedStyle(document.getElementById("host").shadowRoot.firstChild).color')
            privileged([["c", 0, [host]]])
            self.assertEqual(color(), rgb((20,30,40)))
            sheet = dict(sheet, text="p{color:rgb(50,60,70)}")
            privileged([["adopted-root", 2, [sheet]], ["c", 2, [child]]])
            self.assertEqual(color(), rgb((50,60,70)))
            privileged([["adopted-root", 2, []]])
            self.assertEqual(browser.execute_script('return document.getElementById("host").shadowRoot.adoptedStyleSheets.length'), 0)
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["exit"], 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertFalse(result["unsupported_ops"], result)
        self.assertEqual(result["bridge_tab"], {"made": False})

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "increment").click()
            browser.find_element("id", "draft").send_keys("a surviving draft")
            self.until(lambda: browser.execute_script('return document.getElementById("count").textContent === "1" && document.getElementById("echo").textContent === "a surviving draft"'))
            self.assertEqual(browser.execute_script('return window.__starts || 0'), 0, "page scripts ran in the viewer")
            self.assertEqual(browser.execute_script('return document.getElementById("starts").textContent'), "1")
            self.assertEqual(browser.execute_script('return document.getElementById("shadow").shadowRoot.textContent'), "Shadow tree: ready")
            self.assertEqual(browser.execute_script('return getComputedStyle(document.querySelector("h1")).color'), "rgb(35, 66, 120)")
            self.until(lambda: browser.execute_script('return getComputedStyle(document.getElementById("shadow")).borderLeftWidth === "3px"'))
            browser.execute_script('window.scrollTo(0, 500)')
            self.until(lambda: browser.execute_script('return Number(document.getElementById("scroll").textContent) > 0'))
            count_before = browser.execute_script('return Number(document.getElementById("ticks").textContent)')
            browser.switch_to_frame()
            pid = self.call("runtimes")[0]["pid"]
            spare = browser.open(type="tab")["handle"]
            browser.close()
            browser.switch_to_window(spare)
            time.sleep(1.2)
            new_tab = browser.open(type="tab", focus=True)["handle"]
            browser.switch_to_window(new_tab)
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.assertEqual(browser.execute_script('return document.getElementById("count").textContent'), "1")
            self.assertEqual(browser.execute_script('return document.getElementById("draft").value'), "a surviving draft")
            self.assertGreater(browser.execute_script('return Number(document.getElementById("ticks").textContent)'), count_before)
            self.assertGreater(browser.execute_script('return window.scrollY'), 0)
            browser.find_element("id", "increment").click()
            self.until(lambda: browser.execute_script('return document.getElementById("count").textContent === "2"'))
            browser.switch_to_frame()
            browser.set_window_rect(width=1100, height=800)
            try:
                self.until(lambda: browser.execute_script('const f=document.getElementById("page");return f.contentDocument.getElementById("size").textContent === f.clientWidth+" × "+f.clientHeight'))
            except AssertionError:
                print("VIEWER STATE", browser.execute_script('const f=document.getElementById("page");return {status:document.getElementById("status").textContent, size:f.contentDocument.getElementById("size").textContent, viewport:[f.clientWidth,f.clientHeight]}'))
                print("RUNTIME LOG", (self.root / "logs" / "demo.log").read_text()[-6000:])
                raise
            self.assertEqual(self.call("runtimes")[0]["pid"], pid)
            # Viewport text can arrive before B170's geometry acknowledgement.
            self.until(lambda: browser.execute_script('return document.getElementById("page").style.pointerEvents === "auto"'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "increment").click()
            self.until(lambda: browser.execute_script('return document.getElementById("count").textContent === "3"'))
            browser.switch_to_frame()
            if os.environ.get("VIEWER_SHOT"):
                import base64
                Path(os.environ["VIEWER_SHOT"]).write_bytes(base64.b64decode(browser.screenshot()))
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_webgl(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        # before any viewer: the API process's context (GAPS B169) drew the real pixels
        self.until(lambda: log.exists() and "WEBGL_READY" in log.read_text())
        self.assertIn("WEBGL_PIXELS 255,0,0,255", log.read_text())
        pid = self.call("runtimes")[0]["pid"]
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "webgl.force-enabled": True, "webgl.disabled": False,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        sample = '''const c=document.getElementById("page").contentDocument.getElementById("surface");
          if(!c) return null;const gl=c.getContext("webgl"); if(!gl) return null;
          const p=new Uint8Array(4);gl.readPixels(8,8,1,1,gl.RGBA,gl.UNSIGNED_BYTE,p);return Array.from(p);'''
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script(sample) == [255,0,0,255])
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "read").click()
            self.until(lambda: browser.execute_script('return document.getElementById("pixels").textContent') == "255,0,0,255")
            self.assertEqual(browser.execute_script('return document.getElementById("losses").textContent'), "0")
            browser.switch_to_frame()
            # A fresh snapshot must preserve the actual context and its pixels.
            browser.set_window_rect(width=1050, height=760)
            self.until(lambda: browser.execute_script(sample) == [255,0,0,255])
            spare = browser.open(type="tab")["handle"]
            browser.close(); browser.switch_to_window(spare)
            self.until(lambda: "WEBGL_DETACHED_DRAW" in log.read_text())
            self.assertIn("WEBGL_PIXELS 0,255,0,255", log.read_text())
            # Connect in a fresh tab: shader, typed buffer and stable uniform id
            # were created before the first viewer existed and replay again.
            tab = browser.open(type="tab", focus=True)["handle"]
            browser.switch_to_window(tab); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script(sample) == [0,255,0,255])
            self.assertEqual(self.call("runtimes")[0]["pid"], pid)
            self.assertEqual(browser.execute_script('return document.getElementById("page").contentDocument.getElementById("losses").textContent'), "0")
            browser.execute_script('document.getElementById("page").contentDocument.getElementById("surface").getContext("webgl").getExtension("WEBGL_lose_context").loseContext()')
            self.until(lambda: browser.execute_script('return document.getElementById("page").contentDocument.getElementById("losses").textContent') == "1")
        finally:
            firefox_exit.close(browser)
        self.call("stop", {}); self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0)
        self.assertGreater(result["viewer"]["webgl_native"], 0)
        self.assertEqual(result["viewer"]["webgl_dummy"], 0)
        self.assertGreater(result["viewer"]["webgl_replays"], 0)
        self.assertFalse(result["unsupported_ops"])
        # (task f6d0a) every batch took the route MRT_DIRECT_WEBGL selects
        direct = os.environ.get("MRT_DIRECT_WEBGL", "1") == "1"
        self.assertEqual(result["viewer"]["webgl_direct"], result["viewer"]["webgl_native"] if direct else 0)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_webgl_attached_timing(self):
        """Task bd856: 300 WebGL batches drawn while a Firefox viewer is attached, on the route
        MRT_DIRECT_WEBGL selects. The viewer must show the last frame. With MRT_WEBGL_BENCHMARK=1,
        print the batches' round trips and the page's tasks of 30 ms or more during the run."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        route = "direct" if os.environ.get("MRT_DIRECT_WEBGL", "1") == "1" else "driver"
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "WEBGL_READY" in log.read_text())
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "webgl.force-enabled": True, "webgl.disabled": False,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        sample = '''const c=document.getElementById("page").contentDocument.getElementById("surface");
          if(!c) return null;const gl=c.getContext("webgl"); if(!gl) return null;
          const p=new Uint8Array(4);gl.readPixels(8,8,1,1,gl.RGBA,gl.UNSIGNED_BYTE,p);return Array.from(p);'''
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script(sample) == [255,0,0,255])
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            started = time.monotonic()
            browser.find_element("id", "start").click()
            browser.switch_to_frame()
            self.until(lambda: "WEBGL_ANIM_DONE" in log.read_text(), timeout=120)
            wall = time.monotonic() - started
            self.until(lambda: browser.execute_script(sample) == [0,0,255,255])
        finally:
            firefox_exit.close(browser)
        self.call("stop", {}); self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0)
        self.assertEqual(result["viewer"]["webgl_direct"], result["viewer"]["webgl_native"] if route == "direct" else 0)
        text = log.read_text()
        run = text[text.index("WEBGL_ANIM_START"):text.index("WEBGL_ANIM_DONE")]
        times = sorted(float(ms) for ms in re.findall(rf"mrt-webgl-rtt {route} batch ([\d.]+)", run))
        self.assertNotIn("mrt-webgl-rtt " + ("driver" if route == "direct" else "direct"), text)
        # (each of the 30 pixel reads sends its batch; the frames' draws share the batch sent at
        # the runtime's next event-loop wait)
        self.assertGreaterEqual(len(times), 30)
        stalls = [int(ms) for ms in re.findall(r"trace \d+: task (\d+) ms", run) if int(ms) >= 30]
        if os.environ.get("MRT_WEBGL_BENCHMARK") == "1":
            print("WEBGL_ATTACHED " + json.dumps({"route": route, "batches": len(times),
                  "p50_ms": statistics.median(times), "p95_ms": times[(len(times) * 95 + 99) // 100 - 1],
                  "max_ms": times[-1], "total_ms": round(sum(times), 1), "wall_s": round(wall, 2),
                  "page_ms": float(re.search(r"WEBGL_ANIM_DONE \d+ ([\d.]+)", text).group(1)),
                  "tasks_ge_30_ms": len(stalls), "tasks_ge_30_total_ms": sum(stalls)}))

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_canvas2d(self):
        """B242: the page's 2d canvas drawn in the viewer, from an offscreen canvas, a blob: image, a
        clip, a gradient and a Path2D; live drawing without a clear; a frame drawn while detached
        rebuilt from the journal in a new tab."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "C2D_READY" in log.read_text())
        pid = self.call("runtimes")[0]["pid"]
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        # what the copy's <canvas> shows on screen: its element screenshot, decoded here
        def sample():
            browser.switch_to_frame(browser.find_element("id", "page"))
            try:
                shot = browser.screenshot(element=browser.find_element("id", "map"))
            except Exception:
                return None
            finally:
                browser.switch_to_frame()
            return browser.execute_async_script('''const [b64, done] = arguments;
              const bytes = Uint8Array.from(atob(b64), ch => ch.charCodeAt(0));
              createImageBitmap(new Blob([bytes], {type: "image/png"})).then(i => {
                const c = document.createElement("canvas"); c.width = i.width; c.height = i.height;
                const x = c.getContext("2d"); x.drawImage(i, 0, 0); const k = i.width / 64;
                done(i.width < 64 ? "size " + i.width : [[8,8],[40,8],[40,30],[8,40],[56,56],[40,40],[20,20]].map(([a,b]) =>
                  Array.from(x.getImageData(Math.floor((a + .5) * k), Math.floor((b + .5) * k), 1, 1).data).join(","))); },
                e => done("decode error " + e));''', script_args=[shot])
        frame = lambda bg, mark: [bg, "0,255,0,255", "0,0,0,255", "255,255,0,255", "255,0,255,255", "255,255,255,255", mark or bg]
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            # the frame drawn before the viewer came, from the snapshot's journal
            self.until(lambda: sample() == frame("255,0,0,255", None))
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "mark").click()
            browser.switch_to_frame()
            # drawn live, on top of the frame
            self.until(lambda: sample() == frame("255,0,0,255", "0,0,255,255"))
            spare = browser.open(type="tab")["handle"]
            browser.close(); browser.switch_to_window(spare)
            self.until(lambda: "C2D_DETACHED_DRAW" in log.read_text())
            tab = browser.open(type="tab", focus=True)["handle"]
            browser.switch_to_window(tab); browser.navigate(self.viewer_url)
            # the detached frame: its reset point cleared the mark; the tile and the image again
            self.until(lambda: sample() == frame("0,255,255,255", None))
            self.assertEqual(self.call("runtimes")[0]["pid"], pid)
        finally:
            firefox_exit.close(browser)
        self.call("stop", {}); self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0)
        self.assertFalse(result["unsupported_ops"])

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_delayed_scroll(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "SCROLL_STATE 700" in log.read_text())
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content")
            pid = self.call("runtimes")[0]["pid"]
            wanted = 700
            for turn in range(3):
                self.css_requested.clear(); self.css_release.clear()
                browser.navigate(self.viewer_url)
                self.assertTrue(self.css_requested.wait(5), "viewer did not request delayed stylesheet")
                if turn == 1:
                    browser.set_window_rect(width=1100, height=800)
                browser.switch_to_frame(browser.find_element("id", "page"))
                self.until(lambda: browser.execute_script('return document.getElementById("poke") !== null'))
                self.assertEqual(browser.execute_script('return scrollY'), 0)
                # Focus is trusted in Firefox and carries the viewer offset just
                # as real input does. It cannot overwrite saved scroll while
                # resources prevent the snapshot from reaching that offset.
                browser.execute_script('document.getElementById("poke").focus()')
                time.sleep(0.2)
                self.css_release.set()
                self.until(lambda: browser.execute_script('return scrollY') == wanted)
                browser.switch_to_frame()
                self.until(lambda: browser.execute_script('return document.getElementById("page").style.pointerEvents === "auto"'))
                browser.switch_to_frame(browser.find_element("id", "page"))
                self.assertEqual(browser.execute_script('return document.getElementById("scroll").textContent'), str(wanted))
                # A subsequent user scroll must be forwarded normally.
                wanted += 100
                browser.execute_script('window.scrollTo(0, arguments[0])', script_args=[wanted])
                self.until(lambda: browser.execute_script('return document.getElementById("scroll").textContent') == str(wanted))
                browser.switch_to_frame()
                self.assertEqual(self.call("runtimes")[0]["pid"], pid)
                spare = browser.open(type="tab")["handle"]
                browser.close(); browser.switch_to_window(spare)
                tab = browser.open(type="tab", focus=True)["handle"]
                browser.switch_to_window(tab)
            self.assertNotIn("SCROLL_STATE 0", log.read_text())
        finally:
            self.css_release.set()
            firefox_exit.close(browser)
        self.call("stop", {}); self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0)


    def media_get(self, url, rng):
        try:
            with urlopen(Request(url, headers={} if rng is None else {"Range": rng}), timeout=10) as response:
                return response.status, dict(response.headers), response.read()
        except HTTPError as e:
            with e:
                return e.code, dict(e.headers), e.read()

    def assert_media_route(self):
        """(task 2b7f7) every /media/ load took the selected route: the launcher's direct connection
        by default (task a5bfb), the API process's pipe with MRT_DIRECT_MEDIA=0. Returns their
        times, ms."""
        route = "direct" if os.environ.get("MRT_DIRECT_MEDIA", "1") == "1" else "pipe"
        self.stderr.flush()
        lines = [line.split() for line in (self.root / "driver.log").read_text().splitlines() if line.startswith("media-trace ")]
        self.assertTrue(lines, "no media loads traced")
        self.assertEqual({line[1] for line in lines}, {route}, [l for l in lines if l[1] != route][:3])
        return [float(line[-2]) for line in lines]

    def test_direct_media_held(self):
        """(task 2b7f7) six viewer loads of a video, all held by their server, take the viewer's
        connections to that host; the page's own fetch, image and document.cookie keep answering
        meanwhile, and the held loads then complete with the right bytes."""
        log = self.root / "logs" / "demo.log"
        ticks = lambda: [line.split()[1:] for line in log.read_text().splitlines() if line.startswith("console: TICK ")]
        try:
            self.until(lambda: log.exists() and len(ticks()) >= 2)
        except AssertionError:
            print("MEDIA_HELD LOG", log.read_text()[-3000:] if log.exists() else None); raise
        session, batches = self.snapshot()
        src = next(dict(spec["a"])["src"] for spec in self.specs(batches).values()
                   if spec.get("n") == "video" and dict(spec["a"]).get("id") == "held")
        data = (HERE / "bridge-cases" / "media-plain.mp4").read_bytes()
        results = {}
        def load(i):
            results[i] = self.media_get(src, f"bytes={i * 100}-")
        loads = [threading.Thread(target=load, args=(i,)) for i in range(6)]
        for thread in loads:
            thread.start()
        try:
            self.until(lambda: len(self.media_held) >= 6, timeout=4)
            held_at, before = time.monotonic(), len(ticks())
            self.until(lambda: len(ticks()) >= before + 3, timeout=3)
            took = time.monotonic() - held_at
            # (still held: the page's work did not wait for the media)
            self.assertFalse(self.media_release.is_set())
            for tick in ticks()[before:before + 3]:
                self.assertEqual(tick[2:5], ["fast", "3", "true"], tick)
        finally:
            self.media_release.set()
            for thread in loads:
                thread.join(15)
        for i in range(6):
            status, headers, body = results[i]
            self.assertEqual((status, headers["Content-Range"], body), (206, f"bytes {i * 100}-{len(data) - 1}/{len(data)}", data[i * 100:]))
        self.assertTrue(all(r["Cookie"] == "mediaauth=page-secret" and r["Sec-Fetch-Dest"] == "video" for r in self.media_held))
        times = self.assert_media_route()
        print(f"MEDIA_HELD route={os.environ.get('MRT_DIRECT_MEDIA', '1')} three_ticks_s={took:.2f} "
              f"tick_ms={[int(t[-1]) for t in ticks()[before:before + 3]]} loads_ms={sorted(round(t) for t in times)}", flush=True)
        self.call("detach", {"session": session})

    def test_direct_media_fallback(self):
        """(task 2b7f7) with the direct media pilot on and its grant refused, each /media/ response
        loads by the API process's pipe instead: the same bytes, cookie and Range."""
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "BLOB_SET" in log.read_text())
        session, batches = self.snapshot()
        src = next(dict(spec["a"])["src"] for spec in self.specs(batches).values()
                   if spec.get("n") == "video" and dict(spec["a"]).get("id") == "cookie")
        data = (HERE / "bridge-cases" / "media-plain.mp4").read_bytes()
        for rng, want in (("bytes=0-", data), ("bytes=9000-9999", data[9000:10000])):
            status, _, body = self.media_get(src, rng)
            self.assertEqual((status, body), (206, want))
        self.stderr.flush()
        routes = [line.split()[1] for line in (self.root / "driver.log").read_text().splitlines() if line.startswith("media-trace ")]
        self.assertEqual(routes.count("fallback"), 2, routes)
        self.assertNotIn("direct", routes)
        self.assertEqual(routes.count("pipe"), 7, routes)  # 6 ranges of the 41 KB file, then one
        self.assertTrue(all(r["Cookie"] == "mediaauth=page-secret" for r in self.media_requests if r["path"] == "media-auth.mp4"))
        self.call("detach", {"session": session})

    def test_direct_media_long(self):
        """(task a5bfb) a longer video, 6.5 MiB, streamed whole in the viewer's default 1 MiB chunks:
        its bytes arrive with the page's cookie, each chunk on the selected route. MEDIA_LONG prints
        the response's total time and each chunk's load time."""
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "PAGE_READY" in log.read_text())
        session, batches = self.snapshot()
        src = next(dict(spec["a"])["src"] for spec in self.specs(batches).values()
                   if spec.get("n") == "video" and dict(spec["a"]).get("id") == "long")
        t = time.perf_counter()
        status, headers, body = self.media_get(src, "bytes=0-")
        took = (time.perf_counter() - t) * 1000
        data = self.media_long
        self.assertEqual((status, headers["Content-Range"]), (206, f"bytes 0-{len(data) - 1}/{len(data)}"))
        self.assertTrue(body == data, (len(body), len(data)))
        long = [r for r in self.media_requests if r["path"] == "media-long.mp4"]
        self.assertEqual([r["Range"] for r in long], [f"bytes={i << 20}-{min(len(data), (i + 1) << 20) - 1}" for i in range(7)])
        self.assertTrue(all(r["Cookie"] == "mediaauth=page-secret" for r in long))
        times = self.assert_media_route()
        print(f"MEDIA_LONG route={os.environ.get('MRT_DIRECT_MEDIA', '1')} bytes={len(data)} chunks={len(times)} "
              f"total_ms={took:.1f} chunk_ms={[round(x, 1) for x in times]}", flush=True)
        self.call("detach", {"session": session})

    def test_image_resources(self):
        """GAPS B229: an <img> the viewer reports it could not load gets a service URL, which loads
        it through the API process as the page's image (its origin, cookies, CORP); one the page may
        not have stays refused; a URL that is not the element's changes nothing."""
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "PAGE_READY" in log.read_text())
        a, batches, elements = self.frame_snapshot(lambda e: "framed" in e)
        self.assertIn("framed", elements)
        page = f"http://localhost:{self.server.server_port}/"
        self.assertEqual(dict(elements["corp"]["a"])["src"], "corp-image.png?top")  # directly, until it fails
        seq = batches[-1]["seq"]
        self.call("input", {"session": a, "ack": seq, "events": []})
        failed = {"corp": page + "corp-image.png?top", "set": page + "corp-image.png?set", "cookie": page + "corp-image.png?cookie",
                  "refused": f"http://127.0.0.1:{self.server.server_port}/corp-image.png?refused", "framed": page + "corp-image.png?frame",
                  "plain": page + "corp-image.png?other"}
        events = [{"type": "viewer-image", "target": elements[name]["i"], "url": url, "task": n + 1} for n, (name, url) in enumerate(failed.items())]
        self.call("input", {"session": a, "ack": seq, "events": events})
        names = {elements[name]["i"]: name for name in failed}
        changed, after, end = {}, seq, time.monotonic() + 10
        while len(changed) < 5 and time.monotonic() < end:
            for batch in self.call("poll?session=" + a + "&after=" + str(after))["batches"]:
                after = batch["seq"]
                for op in batch["ops"]:
                    if op[0] == "a" and op[1] in names:
                        changed[names[op[1]]] = dict(op[2])
        self.assertEqual(sorted(changed), ["cookie", "corp", "framed", "refused", "set"])
        for name in ("corp", "cookie", "framed", "refused"):
            self.assertTrue(changed[name]["src"].startswith(self.origin + "/media/"), changed[name])
        url, _, density = changed["set"]["srcset"].partition(" ")
        self.assertTrue(url.startswith(self.origin + "/media/") and density == "2x", changed["set"])
        self.assertNotIn("src", changed["set"])
        png = (HERE / "http-viewer" / "corp-image.png").read_bytes()
        for name, src in (("corp", changed["corp"]["src"]), ("set", url), ("cookie", changed["cookie"]["src"]), ("framed", changed["framed"]["src"])):
            status, headers, body = self.media_get(src, None)
            self.assertEqual((name, status, headers["Content-Type"], body), (name, 200, "image/png", png))
        self.assertEqual(self.media_get(changed["refused"]["src"], None)[0], 502)  # the page's CORP check refuses it
        fetched = {r["query"]: r for r in self.corp_requests if r["by"] == "runtime"}
        for query in ("top", "set", "cookie", "frame", "refused"):
            self.assertEqual((fetched[query]["Sec-Fetch-Dest"], fetched[query]["Sec-Fetch-Mode"], fetched[query]["Range"]), ("image", "no-cors", None), query)
            self.assertTrue(fetched[query]["Accept"].startswith("image/webp"), fetched[query])
        self.assertEqual(fetched["cookie"]["Cookie"], "imgauth=page")
        self.assertTrue(fetched["frame"]["Referer"].endswith("/image-corp-child.html"), fetched["frame"])
        # the copy's next load of it is served from what the service kept
        count = len(self.corp_requests)
        self.assertEqual(self.media_get(changed["corp"]["src"], None)[0], 200)
        self.assertEqual(len(self.corp_requests), count)
        self.assert_media_route()
        self.call("detach", {"session": a})

    def test_canvas_image_resources(self):
        """B692: each image that a 2d canvas draws goes to the viewer with a service URL besides its own,
        which loads it as the page does. The service gives nothing but images that way."""
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and log.read_text().count("IMAGES_DRAWN") == 2)
        session, batches = self.snapshot()
        images = [op[2] for batch in batches for op in batch["ops"] if op[0] == "c2di"]
        page = f"http://localhost:{self.server.server_port}/"
        urls = [page + "corp-image.png?plain", page + "corp-image.png?top", page + "corp-image.png?cookie",
                f"http://127.0.0.1:{self.server.server_port}/corp-image.png?plain-other"]
        self.assertEqual(sorted(i["url"] for i in images), sorted(urls * 2))
        # one context for the page and one for its frame
        self.assertEqual(len({i["service"].rpartition("/")[0] for i in images}), 2)
        png = (HERE / "http-viewer" / "corp-image.png").read_bytes()
        self.corp_requests.clear()
        for image in images:
            status, headers, body = self.media_get(image["service"], None)
            self.assertEqual((image["url"], status, headers["Content-Type"], body), (image["url"], 200, "image/png", png))
        self.assertEqual({r["by"] for r in self.corp_requests}, {"runtime"})
        for query in ("plain", "top", "cookie"):
            self.assertEqual(sorted(r["Referer"] for r in self.corp_requests if r["query"] == query),
                             [page + "canvas-images.html", page + "canvas-images.html?frame"])
        context, _, payload = images[0]["service"].rpartition("/")
        payload = json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))
        for kind in ("style", "font", "track"):
            other = base64.urlsafe_b64encode(json.dumps(dict(payload, k=kind)).encode()).decode().rstrip("=")
            self.assertEqual(self.media_get(f"{context}/{other}", None)[0], 404, kind)
        self.call("detach", {"session": session})

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Chromium")
    def test_browser_canvas_image_resources(self):
        """B692: in Chromium the canvas of the page and that of its frame show all these images"""
        from test_viewer_chromium import CHROMIUM, Chromium
        from test_viewer_webkit import FIND
        if not CHROMIUM:
            self.skipTest("missing: a Chromium (CHROMIUM_BIN)")
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and log.read_text().count("IMAGES_DRAWN") == 2)
        browser = Chromium()
        self.addCleanup(browser.close)
        browser.navigate(self.viewer_url)
        for path in ([], ["child"]):
            seen = []
            def shown():
                points = browser.script(FIND + """const r = doc?.getElementById("map")?.getBoundingClientRect();
                    return r ? [0, 1, 2, 3].map(i => [x + r.x + 20 * i + 10, y + r.y + 10]) : [];""", path)
                seen[:] = browser.pixels(points) if points else []
                return seen == [[200, 40, 40]] * 4
            try:
                self.until(shown)
            except AssertionError:
                self.fail(f"{path}: {seen} {browser.script('return mrtCanvas2DStats()')}")
        stats = browser.script("return mrtCanvas2DStats()")
        self.assertEqual((stats["serviceImages"], stats["imageErrors"], stats["pictureErrors"]), (8, 0, 0))

    def test_style_resources(self):
        """B410: a stylesheet <link> the viewer reports it could not load gets, as its href, a data:
        URL of the rules the runtime loaded for it, its url()s absolute against the sheet's URL; a URL
        that is not the element's changes nothing, and a changed href loads directly again."""
        from urllib.parse import unquote
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "PAGE_READY" in log.read_text())
        self.assertIn("PAGE_READY 414px", log.read_text())  # the runtime loaded it from the page's origin
        a, batches, elements = self.frame_snapshot(lambda e: "refused" in e)
        page = f"http://localhost:{self.server.server_port}/"
        self.assertEqual(dict(elements["refused"]["a"])["href"], "refused-style.css?top")  # directly, until it fails
        seq = batches[-1]["seq"]
        events = [{"type": "viewer-style", "target": elements["refused"]["i"], "url": page + "refused-style.css?top", "task": 1},
                  {"type": "viewer-style", "target": elements["plain"]["i"], "url": page + "refused-style.css?other", "task": 2}]
        self.call("input", {"session": a, "ack": seq, "events": events})
        names = {elements[name]["i"]: name for name in ("refused", "plain")}
        changed, after, end = {}, seq, time.monotonic() + 10
        while not changed and time.monotonic() < end:
            for batch in self.call("poll?session=" + a + "&after=" + str(after))["batches"]:
                after = batch["seq"]
                for op in batch["ops"]:
                    if op[0] == "a" and op[1] in names:
                        changed[names[op[1]]] = dict(op[2])
        self.assertEqual(sorted(changed), ["refused"])
        href = changed["refused"]["href"]
        self.assertTrue(href.startswith("data:text/css;charset=utf-8,"), href)
        css = unquote(href.partition(",")[2])
        self.assertIn("width: 414px", css)
        self.assertIn(f'url("{page}corp-image.png?plain")', css)
        # (B412) the site's own text: a declaration the runtime drops is kept, each URL form made
        # absolute, a comment and a string that only looks like a URL left as they were
        self.assertIn("grid-template-columns: subgrid;", css)
        self.assertIn(f'background-image: url("{page}corp-image.png?plain"), image-set("{page}corp-image.png?set" 1x)', css)
        self.assertIn("/* url(comment.png) */", css)
        self.assertIn('--note: "url(not-a-url)"', css)
        self.call("detach", {"session": a})

    def proxied(self, url):
        """(task 6ba8a) a proxy-resources URL's payload, with its context handle as "ctx" and its fragment"""
        self.assertTrue(url.startswith(self.origin + "/media/x/"), url)
        rest, _, fragment = url.partition("#")
        ctx, payload = rest[len(self.origin + "/media/x/"):].split("/")
        data = json.loads(base64.urlsafe_b64decode(payload + "=" * (-len(payload) % 4)))
        return dict(data, ctx=ctx, fragment=fragment)

    def test_proxy_resources(self):
        """Task 6ba8a: with VIEWER_PROXY_RESOURCES=1 every display URL of the copy is a URL of the
        service (one context handle per document, a payload per resource), the copy's frame CSP allows
        no other origin, a stylesheet comes with its own URLs rewritten (the sheet as their referrer),
        and each load goes through the API process as the page's (cookies, CORS, destinations)."""
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "PAGE_READY" in log.read_text())
        page = f"http://localhost:{self.server.server_port}/"
        other = f"http://127.0.0.1:{self.server2.server_port}/proxy-res/"
        a, batches = self.snapshot()
        specs = self.specs(batches)
        elements = {dict(s.get("a", [])).get("id"): s for s in specs.values() if "n" in s}
        attrs = {name: dict(spec["a"]) for name, spec in elements.items() if name}
        self.assertEqual(self.proxied(attrs["plain"]["src"]), {"u": page + "proxy-res/img.png?plain", "k": "image", "ctx": self.proxied(attrs["plain"]["src"])["ctx"], "fragment": ""})
        ctx = self.proxied(attrs["plain"]["src"])["ctx"]
        one, two = [c.strip().split(" ") for c in attrs["set"]["srcset"].split(",")]
        self.assertEqual([(self.proxied(one[0])["u"], one[1]), (self.proxied(two[0])["u"], two[1])], [(other + "img.png?1x", "1x"), (other + "img.png?2x", "2x")])
        self.assertEqual(self.proxied(attrs["svgimg"]["href"])["u"], other + "img.png?svg")
        self.assertEqual(self.proxied(attrs["vid"]["poster"])["u"], other + "img.png?poster")
        self.assertTrue(attrs["vid"]["src"].startswith(self.origin + "/media/") and "/media/x/" not in attrs["vid"]["src"])  # its own handle (B172)
        self.assertIn(f'url("{self.origin}/media/x/{ctx}/', attrs["styled"]["style"])
        links = [dict(spec["a"]) for spec in specs.values() if spec.get("n") == "link"]
        sheet = next(l for l in links if l.get("rel") == "stylesheet")
        self.assertEqual({k: v for k, v in self.proxied(sheet["href"]).items() if k in ("u", "k")}, {"u": other + "main.css", "k": "style"})
        self.assertNotIn("href", next(l for l in links if l.get("rel") == "preload"))
        style = next(spec for spec in specs.values() if spec.get("n") == "style")["c"][0]["t"]
        self.assertIn(f'@import "{self.origin}/media/x/{ctx}/', style)
        self.assertNotIn("proxy-res/", style.replace(self.origin, ""))  # no URL of the page's left
        # one context for the document
        self.assertEqual({self.proxied(u)["ctx"] for u in (attrs["plain"]["src"], sheet["href"], attrs["svgimg"]["href"])}, {ctx})
        # the copy's frame: this service only
        with urlopen(Request(self.origin + "/frame"), timeout=10) as response:
            csp = response.headers["Content-Security-Policy"]
        self.assertIn(f"default-src {self.origin} data: blob:;", csp)
        self.assertNotIn("http:", csp.replace(self.origin, ""))
        # (GAPS B437) links keep their targets with no host, and the frame turns DNS prefetch off
        named = f"http://b437-link.test:{self.link_port}/named"
        self.assertEqual({k: attrs[k]["href"] for k in ("lnk", "lnkip", "lnkrel", "lnkmail", "area")},
                         {"lnk": "about:blank#" + named, "lnkip": f"about:blank#http://127.0.0.1:{self.link_port}/ip",
                          "lnkrel": "about:blank#proxy-res/linked", "lnkmail": "mailto:b437@example.com",
                          "area": f"about:blank#http://b437-area.test:{self.link_port}/area"})
        self.assertEqual(attrs["svglnk"]["href"], f"about:blank#http://b437-svg.test:{self.link_port}/svg")
        self.assertEqual(response.headers["X-DNS-Prefetch-Control"], "off")
        # (GAPS B439) the documents a frame runtime's script writes into its own frames (about:blank
        # with document.write, srcdoc), at depth 2: links with no host, the sheet and image the service's
        written = lambda e: all(f"{n}{k}" in e for n in ("write", "srcdoc") for k in ("lnk", "hash", "img"))
        batches, elements = self.collect(a, written, batches)
        self.assertTrue(written(elements), sorted(k for k in elements if k))
        xframe = f"http://127.0.0.1:{self.server2.server_port}/proxy-res/"
        for n in ("write", "srcdoc"):
            got = {k: dict(elements[n + k]["a"]) for k in ("lnk", "hash", "img")}
            self.assertEqual(got["lnk"]["href"], f"about:blank#//b439-{n}.test:{self.link_port}/x")
            self.assertEqual(got["hash"]["href"], "about:blank##")
            self.assertEqual(self.proxied(got["img"]["src"])["u"], xframe + "img.png?" + n)
            frame_links = [dict(s["a"]) for s in self.specs(batches).values() if s.get("n") == "link"
                           and any(v.startswith(self.origin + "/media/x/") and self.proxied(v)["u"].endswith("xstyle.css?" + n) for k, v in s["a"] if k == "href")]
            self.assertEqual(len(frame_links), 1, [dict(s["a"]) for s in self.specs(batches).values() if s.get("n") == "link"])
        # (GAPS B383) in the runtime too, the written document's base URL is its parent's
        logs = "".join(f.read_text(errors="replace") for f in (self.root / "logs").glob("*.log"))
        self.assertIn(f"XFRAME_READY {xframe}xframe.html {xframe}img.png?write", logs)
        # the stylesheet, its URLs the service's with the sheet as referrer
        status, headers, body = self.media_get(sheet["href"], None)
        self.assertEqual((status, headers.get("Content-Type")), (200, "text/css"), body[:300])
        css = body.decode()
        urls = re.findall(r'"(http://[^"]+)"', css)
        found = {self.proxied(u)["u"]: self.proxied(u) for u in urls}
        self.assertEqual({u: (p["k"], p.get("r")) for u, p in found.items()},
                         {other + "imported2.css": ("style", other + "main.css"), other + "font.ttf": ("font", other + "main.css"),
                          other + "img.png?main": ("image", other + "main.css")})
        font = next(u for u in urls if self.proxied(u)["k"] == "font")
        status, headers, body = self.media_get(font, None)
        self.assertEqual((status, body), (200, Path("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf").read_bytes()))
        status, _, body = self.media_get(next(u for u in urls if self.proxied(u)["k"] == "style"), None)
        self.assertEqual((status, body), (200, b"#imported2 { width: 77px; height: 4px; }\n"))
        status, headers, body = self.media_get(attrs["plain"]["src"], None)
        self.assertEqual((status, headers["Content-Type"], body), (200, "image/png", (HERE / "http-viewer" / "corp-image.png").read_bytes()))
        # an unavailable one is the server's failure; neither a context alone nor a refused kind is a resource
        missing = self.media_get(attrs["missing"]["src"], None)
        self.assertEqual(missing[0], 404)
        self.assertEqual(self.media_get(f"{self.origin}/media/x/{ctx}", None)[0], 404)
        bad = base64.urlsafe_b64encode(json.dumps({"u": other + "img.png?bad", "k": "document"}).encode()).decode().rstrip("=")
        self.assertEqual(self.media_get(f"{self.origin}/media/x/{ctx}/{bad}", None)[0], 404)
        self.assertEqual(self.media_get(f"{self.origin}/media/x/nothandle/{bad}", None)[0], 404)
        # every load was the API process's, as the page's own
        by = {r["path"]: r for r in self.proxy_requests if r["by"] == "runtime"}
        self.assertEqual([r for r in self.proxy_requests if r["by"] == "viewer"], [])
        self.assertEqual((by["/proxy-res/main.css"]["Sec-Fetch-Dest"], by["/proxy-res/main.css"]["Sec-Fetch-Mode"]), ("style", "no-cors"))
        self.assertEqual((by["/proxy-res/font.ttf"]["Sec-Fetch-Dest"], by["/proxy-res/font.ttf"]["Sec-Fetch-Mode"], by["/proxy-res/font.ttf"]["Origin"]),
                         ("font", "cors", page.rstrip("/")))
        self.assertEqual(by["/proxy-res/font.ttf"]["Referer"], other + "main.css")
        self.assertEqual(by["/proxy-res/img.png?plain"]["Cookie"], "proxyauth=page")
        self.assertEqual(by["/proxy-res/img.png?plain"]["Referer"], page + "proxy-resources.html")
        self.call("detach", {"session": a})
        count = len(self.proxy_requests)
        self.assertEqual(self.media_get(attrs["plain"]["src"], None)[0], 409)  # no viewer attached
        self.assertEqual(len(self.proxy_requests), count)

    def test_proxy_resources_default(self):
        """Task 6ba8a: without the option the copy's URLs and frame CSP are as before"""
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "PAGE_READY" in log.read_text())
        a, batches = self.snapshot()
        elements = {dict(s.get("a", [])).get("id"): s for s in self.specs(batches).values() if "n" in s}
        self.assertEqual(dict(elements["plain"]["a"])["src"], "proxy-res/img.png?plain")
        self.assertEqual(dict(elements["lnk"]["a"])["href"], f"http://b437-link.test:{self.link_port}/named")
        with urlopen(Request(self.origin + "/frame"), timeout=10) as response:
            self.assertIn("default-src http: https: data: blob:", response.headers["Content-Security-Policy"])
            self.assertIsNone(response.headers["X-DNS-Prefetch-Control"])
        self.call("detach", {"session": a})

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_proxy_resources(self):
        """Task 6ba8a, in Firefox: with the option the viewer's browser shows the fixture's images (a
        srcset candidate and a <picture> source among them), both CSS imports, the font, CSS
        backgrounds and a playable video, after a dynamic change and a reconnect too, while neither the
        page's origin nor the other one gets a single request from it; the missing image fails."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "PAGE_READY" in log.read_text())
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        media = self.origin + "/media/"
        probe = """const d = document, img = id => d.getElementById(id), bg = id => getComputedStyle(img(id)).backgroundImage;
          const loaded = i => !!i && i.complete && i.naturalWidth === 60 && i.currentSrc.startsWith(arguments[0]);
          const font = [...d.fonts].find(f => f.family.replace(/"/g, "") === "ProxyFont");
          const vid = img("vid");
          return {plain: loaded(img("plain")), set: loaded(img("set")), pic: loaded(img("pic")),
                  setSrc: img("set")?.currentSrc || "", picSrc: img("pic")?.currentSrc || "",
                  missing: !!img("missing") && img("missing").complete && img("missing").naturalWidth === 0,
                  dyn: img("dyn") ? loaded(img("dyn")) : null,
                  imported: img("imported") ? getComputedStyle(img("imported")).width : null,
                  imported2: img("imported2") ? getComputedStyle(img("imported2")).width : null,
                  font: font ? font.status : null,
                  box: img("box") ? bg("box") : "", inline: img("inline") ? bg("inline") : "", styled: img("styled") ? bg("styled") : "",
                  video: vid ? [vid.readyState >= 1, vid.duration > 0, vid.currentSrc.startsWith(arguments[0])] : null,
                  frame: [loaded(img("child")?.contentDocument?.getElementById("framerel")), loaded(img("child")?.contentDocument?.getElementById("frameimg"))],
                  shadow: [loaded(img("host")?.shadowRoot?.getElementById("shadowimg")),
                           !!img("host")?.shadowRoot?.getElementById("shadowbg") && getComputedStyle(img("host").shadowRoot.getElementById("shadowbg")).backgroundImage.startsWith('url("' + arguments[0] + "x/")]};"""
        def state():
            return browser.execute_script(probe, script_args=[media])
        def ready(want_dyn):
            s = state()
            return (s["plain"] and s["set"] and s["pic"] and s["missing"] and s["imported"] == "123px" and s["imported2"] == "77px"
                    and s["font"] == "loaded" and all(s[k].startswith('url("' + media + "x/") for k in ("box", "inline", "styled"))
                    and s["video"] == [True, True, True] and s["frame"] == [True, True] and s["shadow"] == [True, True]
                    and (s["dyn"] is True) == want_dyn)
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            def canvas_stats():
                browser.switch_to_frame()
                try:
                    return browser.execute_script("return window.wrappedJSObject.mrtCanvas2DStats()")
                finally:
                    browser.switch_to_frame(browser.find_element("id", "page"))
            try:
                self.until(lambda: ready(False))
            except AssertionError:
                self.fail(f"first view: {state()}")
            # the canvas's image, loaded by the viewer (no request of its own reaches a site: below)
            self.until(lambda: "DRAWN" in log.read_text())
            self.until(lambda: (lambda c: c and c["images"] == 1 and c["imageErrors"] == 0 and c["commands"] >= 2)(canvas_stats()))
            s = state()
            self.assertEqual(self.proxied(s["setSrc"])["u"], f"http://127.0.0.1:{self.server2.server_port}/proxy-res/img.png?1x")
            self.assertEqual(self.proxied(s["picSrc"])["u"], f"http://127.0.0.1:{self.server2.server_port}/proxy-res/img.png?picture")
            # a dynamic change: a new image and a new background
            browser.find_element("id", "add").click()
            self.until(lambda: "ADDED" in log.read_text())
            try:
                self.until(lambda: ready(True) and self.proxied(state()["box"][5:-2])["u"].endswith("img.png?dynbg"))
            except AssertionError:
                self.fail(f"after the change: {state()}")
            # a reconnect: a new viewer page, a new snapshot
            browser.switch_to_frame()
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            try:
                self.until(lambda: ready(True))
            except AssertionError:
                self.fail(f"after the reconnect: {state()}")
            self.until(lambda: "VIDEO_META" in log.read_text())
        finally:
            firefox_exit.close(browser)
        viewer = [r for r in self.proxy_requests if r["by"] == "viewer"]
        self.assertEqual(viewer, [])
        fetched = {r["path"] for r in self.proxy_requests if r["by"] == "runtime"}
        for path in ("img.png?plain", "img.png?1x", "img.png?picture", "img.png?svg", "img.png?poster", "img.png?style", "img.png?inline",
                     "img.png?main", "img.png?imported", "img.png?dynamic", "img.png?dynbg", "main.css", "imported.css", "imported2.css",
                     "font.ttf", "missing.png", "v.mp4", "img.png?framerel", "img.png?frame", "img.png?shadow", "img.png?shadowcss", "img.png?canvas"):
            self.assertIn("/proxy-res/" + path, fetched)
        self.assertNotIn("/proxy-res/img.png?preload", fetched)  # a preload is no display resource

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_proxy_resources_links(self):
        """GAPS B437, in Firefox: with the option the viewer's browser neither looks up nor connects
        to a host the page links to, while the copy shows the links and they are hovered, focused,
        pressed and middle-clicked (<a>, <area>, SVG <a>, in a frame and a shadow tree); a middle
        click opens no tab of its own."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "PAGE_READY" in log.read_text())
        names = [f"b437-{n}.test" for n in ("link", "area", "svg", "shadow", "frame")] + ["b439-write.test", "b439-srcdoc.test"]
        # (the b437-*.test names reach the counting listener; every lookup is observed below;
        # speculative connects and anchor DNS prefetch at Firefox's defaults)
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False,
            "network.dns.localDomains": ",".join(names), "network.dns.notifyResolution": True,
            "network.http.speculative-parallel-limit": 6, "dom.prefetch_dns_for_anchor_http_document": True})
        browser.start_session()
        looked_up = """return (window.__b437Hosts || []).slice()"""
        try:
            browser.set_context("chrome")
            browser.execute_script("""window.__b437Hosts = [];
              Services.obs.addObserver((s, t, host) => window.__b437Hosts.push(host), "dns-resolution-request");""")
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            handles = len(browser.window_handles)
            browser.switch_to_frame(browser.find_element("id", "page"))
            shadow_link = 'return document.getElementById("host")?.shadowRoot?.getElementById("shadowlnk")'
            self.until(lambda: browser.execute_script(shadow_link) and browser.execute_script(
                'return !!document.getElementById("child")?.contentDocument?.getElementById("framelnk")'))
            hrefs = browser.execute_script("""const d = document;
              return [d.getElementById("lnk").getAttribute("href"), d.getElementById("svglnk").getAttribute("href"),
                      d.getElementById("host").shadowRoot.getElementById("shadowlnk").getAttribute("href"),
                      d.getElementById("child").contentDocument.getElementById("framelnk").getAttribute("href")]""")
            self.assertEqual(hrefs, [f"about:blank#http://b437-{n}.test:{self.link_port}/{p}"
                                     for n, p in (("link", "named"), ("svg", "svg"), ("shadow", "shadow"), ("frame", "frame"))])
            def mouse():
                return browser.actions.sequence("pointer", "mouse", {"pointerType": "mouse"})
            def touch(el, at=None, middle=False):
                # hover, focus, then a press released elsewhere (no click: the runtime follows none);
                # the pointer goes to `at` when the link has no box of its own (an <area>: its image)
                at = at or el
                browser.execute_script("arguments[0].scrollIntoView({block: 'center'})", script_args=[at])
                browser.actions.perform([mouse().pointer_move(0, 0, origin=at).pause(400).dict])
                browser.execute_script("arguments[0].focus()", script_args=[el])
                if middle:
                    browser.actions.perform([mouse().pointer_move(0, 0, origin=at).pointer_down(1).pointer_up(1).pause(200).dict])
                browser.actions.perform([mouse().pointer_move(0, 0, origin=at).pointer_down(0).pause(200)
                                         .pointer_move(0, 0, origin="viewport").pointer_up(0).pause(400).dict])
            touch(browser.find_element("id", "lnk"), middle=True)
            touch(browser.find_element("id", "lnkip"))
            touch(browser.find_element("id", "area"), at=browser.find_element("id", "mapimg"))
            touch(browser.find_element("id", "svglnk"))
            touch(browser.execute_script(shadow_link))
            browser.switch_to_frame(browser.find_element("id", "child"))
            touch(browser.find_element("id", "framelnk"))
            # (GAPS B439) the frame runtime's script-written frames: links without a host, and their
            # stylesheet (91 px, its background) and image loaded through the service
            for frame, n in (("written", "write"), ("sdoc", "srcdoc")):
                browser.switch_to_frame()
                browser.switch_to_frame(browser.find_element("id", "page"))
                browser.switch_to_frame(browser.find_element("id", "xchild"))
                self.until(lambda: browser.execute_script(f'return !!document.getElementById("{frame}")?.contentDocument?.getElementById("{n}lnk")'))
                browser.switch_to_frame(browser.find_element("id", frame))
                probe = f"""const d = document, img = d.getElementById("{n}img"), box = d.getElementById("{n}box");
                  return [d.getElementById("{n}lnk").getAttribute("href"), d.getElementById("{n}hash").getAttribute("href"),
                          img.complete && img.naturalWidth === 60 && img.currentSrc.startsWith(arguments[0]),
                          getComputedStyle(box).width, getComputedStyle(box).backgroundImage.startsWith('url("' + arguments[0])]"""
                want = [f"about:blank#//b439-{n}.test:{self.link_port}/x", "about:blank##", True, "91px", True]
                try:
                    self.until(lambda: browser.execute_script(probe, script_args=[self.origin + "/media/x/"]) == want)
                except AssertionError:
                    self.fail(f"{frame}: {browser.execute_script(probe, script_args=[self.origin + '/media/x/'])}")
                touch(browser.find_element("id", n + "lnk"))
                touch(browser.find_element("id", n + "hash"))
            browser.switch_to_frame()
            time.sleep(2)
            self.assertEqual(len(browser.window_handles), handles)
            browser.set_context("chrome")
            hosts = browser.execute_script(looked_up)
            # the observer sees lookups: one of this browser's own, after the checks above
            browser.execute_script('Services.dns.asyncResolve("b437-control.test", Ci.nsIDNSService.RESOLVE_TYPE_DEFAULT, 0, null, {onLookupComplete() {}}, null, {})')
            self.until(lambda: "b437-control.test" in browser.execute_script(looked_up))
            # a click on a link of the copy still reaches the runtime, which follows it
            browser.set_context("content")
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "lnkrel").click()
            self.until(lambda: any(r["path"] == "/proxy-res/linked" and r["by"] == "runtime" for r in self.proxy_requests))
        finally:
            firefox_exit.close(browser)
        self.assertEqual([h for h in hosts if h.startswith(("b437-", "b439-"))], [])
        self.assertEqual(self.link_accepts, [])
        # (B439) nothing of the frame runtime's written frames came from the viewer's browser
        self.assertEqual([r for r in self.proxy_requests if r["by"] == "viewer"], [])
        fetched = {r["path"] for r in self.proxy_requests if r["by"] == "runtime"}
        for path in ("xstyle.css?write", "xstyle.css?srcdoc", "img.png?write", "img.png?srcdoc", "img.png?xcss"):
            self.assertIn("/proxy-res/" + path, fetched)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_proxy_resources_default(self):
        """Task 6ba8a: without the option the viewer's browser still loads the page's images itself"""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            page = f"http://localhost:{self.server.server_port}/proxy-res/img.png?plain"
            self.until(lambda: browser.execute_script('const i = document.getElementById("plain"); return !!i && i.complete && i.naturalWidth === 60 && i.currentSrc') == page)
        finally:
            firefox_exit.close(browser)
        viewer = {r["path"] for r in self.proxy_requests if r["by"] == "viewer"}
        self.assertIn("/proxy-res/img.png?plain", viewer)
        self.assertIn("/proxy-res/main.css", viewer)

    def test_media_resources(self):
        """GAPS B172: media srcs go to the viewer as service URLs, loaded with the page's cookies."""
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "BLOB_SET" in log.read_text())
        session, batches = self.snapshot()
        videos = {spec["a"][0][1] if spec["a"] and spec["a"][0][0] == "id" else None: dict(spec["a"])
                  for spec in self.specs(batches).values() if spec.get("n") in ("video", "audio")}
        for name in ("cookie", "blob", "cors", "allowed"):
            self.assertTrue(videos[name]["src"].startswith(self.origin + "/media/"), videos[name])
        data = (HERE / "bridge-cases" / "media-plain.mp4").read_bytes()
        status, headers, body = self.media_get(videos["cookie"]["src"], "bytes=0-")
        self.assertEqual((status, headers["Content-Range"], body), (206, f"bytes 0-{len(data) - 1}/{len(data)}", data))
        cookie = [r for r in self.media_requests if r["path"] == "media-auth.mp4"]
        first = cookie[0]
        self.assertEqual((first["Cookie"], first["Range"], first["Sec-Fetch-Dest"], first["Sec-Fetch-Mode"]),
                         ("mediaauth=page-secret", "bytes=0-8191", "video", "no-cors"))
        self.assertTrue(first["Referer"].endswith("/media-origin.html"))
        self.assertTrue(first["Accept"].startswith("video/webm"))
        self.assertEqual(len(cookie), 6)  # 41 KB in 8 KB ranges
        status, _, body = self.media_get(videos["blob"]["src"], "bytes=100-199")
        self.assertEqual((status, body), (206, data[100:200]))  # revoked by the page once set
        self.assertEqual(self.media_get(videos["cors"]["src"], "bytes=0-")[0], 502)  # no Access-Control-Allow-Origin
        status, _, body = self.media_get(videos["allowed"]["src"], "bytes=8000-8999")
        self.assertEqual((status, body), (206, data[8000:9000]))  # Content-Range read past CORS's filter
        allowed = [r for r in self.media_requests if r["path"] == "media-cors.mp4"]
        self.assertEqual((allowed[0]["Sec-Fetch-Mode"], allowed[0]["Cookie"], allowed[0]["Origin"].startswith("http://localhost:")),
                         ("cors", None, True))
        times = self.assert_media_route()
        if os.environ.get("MRT_MEDIA_COMPARE"):
            print(f"MEDIA_COMPARE route={os.environ.get('MRT_DIRECT_MEDIA', '1')} loads={len(times)} "
                  f"p50_ms={sorted(times)[len(times) // 2]:.2f} max_ms={max(times):.2f}", flush=True)
        self.call("detach", {"session": session})
        count = len(self.media_requests)
        self.assertEqual(self.media_get(videos["cookie"]["src"], "bytes=0-")[0], 409)
        self.assertEqual(len(self.media_requests), count)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_image_resources_quirks(self):
        """The same in a quirks page, whose copy the viewer reloads in quirks mode (task 32304)"""
        self.test_browser_image_resources()

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_nested_relative_image(self):
        """A nested remote frame's relative image loads from its own site in the viewer."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            probe = """const remote = document.getElementById("remote")?.contentDocument;
              const writer = remote?.getElementById("writer")?.contentDocument;
              const creative = writer?.getElementById("creative")?.contentDocument;
              const image = creative?.getElementById("relative");
              return image ? [image.complete, image.naturalWidth, image.currentSrc] : null;"""
            expected = [True, 60, f"http://localhost:{self.server.server_port}/corp-image.png?plain"]
            self.until(lambda: browser.execute_script(probe) == expected)
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_template_namespaces(self):
        """Only an HTML template sends its mirrored children to a content fragment."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            probe = """const html = document.getElementById("html-template");
              const foreign = document.getElementById("svg-template");
              return [html?.content?.firstElementChild?.textContent,
                      foreign?.namespaceURI, foreign?.firstElementChild?.localName];"""
            self.until(lambda: browser.execute_script(probe) == ["inert", "http://www.w3.org/2000/svg", "rect"])
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_xlink_image(self):
        """GAPS B426: the copy keeps an attribute's namespace, so an SVG <image xlink:href> (parsed,
        set by script with setAttributeNS, changed later) has its href and loads; a removed one goes."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            probe = """const XLINK = "http://www.w3.org/1999/xlink";
              if (document.title !== "changed") return null;
              return ["parsed", "scripted"].map(id => {
                const image = document.getElementById(id);
                return image && [image.href.baseVal, image.getAttributeNS(XLINK, "href") !== null,
                  Array.from(image.attributes, a => [a.namespaceURI, a.name]).filter(([, n]) => n.startsWith("xlink:"))];
              });"""
            xlink = "http://www.w3.org/1999/xlink"
            expected = [["corp-image.png?plain-xlink-changed", True, [[xlink, "xlink:href"]]],
                        ["corp-image.png?plain-xlink-scripted", True, [[xlink, "xlink:href"]]]]
            self.until(lambda: browser.execute_script(probe) == expected)
            # the copy's Firefox asked for both images itself
            viewer_asked = lambda: {r["query"] for r in self.corp_requests if r["by"] == "viewer"}
            self.until(lambda: {"plain-xlink-changed", "plain-xlink-scripted"} <= viewer_asked())
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_image_resources(self):
        """GAPS B229 in Firefox: images whose CORP refuses the viewer's origin, or that need the
        page's cookie, show in the copy (the page's and the frame's); one the page may not have
        stays broken, and one the viewer loads itself stays a direct load; again after reconnect."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "PAGE_READY" in log.read_text())
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        state = """return Object.fromEntries(['corp','set','cookie','refused','plain'].map(id => {
            const img = document.getElementById(id); return [id, [img.complete, img.naturalWidth, img.currentSrc.includes('/media/')]];
          }).concat([['framed', (() => { const img = document.getElementById('child').contentDocument?.getElementById('framed');
            return img ? [img.complete, img.naturalWidth, img.currentSrc.includes('/media/')] : null; })()]]));"""
        want = {"corp": [True, 60, True], "set": [True, 30, True], "cookie": [True, 60, True], "refused": [True, 0, True],
                "plain": [True, 60, False], "framed": [True, 60, True]}
        seen = {}
        try:
            for attempt in range(2):
                if attempt:
                    spare = browser.open(type="tab", focus=True)["handle"]; browser.close(); browser.switch_to_window(spare)
                browser.set_context("content"); browser.navigate(self.viewer_url)
                self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
                browser.switch_to_frame(browser.find_element("id", "page"))
                def shown():
                    seen.update(browser.execute_script(state))
                    return seen == want
                self.until(shown, timeout=20)
                # and the owner's input on the copy reaches the page
                browser.find_element("id", "plain").click()
                self.until(lambda: log.read_text().count("CLICK plain") == attempt + 1)
                browser.switch_to_frame()
            # the viewer's own loads of the CORP images were refused; the plain one was its own
            self.assertTrue(any(r["by"] == "viewer" and r["query"] == "top" for r in self.corp_requests))
            self.assertTrue(any(r["by"] == "viewer" and r["query"] == "plain" for r in self.corp_requests))
            self.assert_media_route()
        except Exception:
            print("IMAGES", seen, self.corp_requests[-12:], log.read_text()[-3000:]); raise
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_style_resources(self):
        """B410 in Firefox: a stylesheet its site refuses to the viewer's origin styles the copy with
        the runtime's rules, its relative image loaded from the page's site; one the viewer loads
        itself stays a direct load; again after reconnect."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "PAGE_READY" in log.read_text())
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        page = f"http://localhost:{self.server.server_port}/"
        state = """const box = document.getElementById('box'), cs = box && getComputedStyle(box);
          const cell = document.getElementById('cell2'), grid = document.getElementById('grid');
          return box ? [getComputedStyle(document.getElementById('email')).width, cs.backgroundImage, cs.color,
            document.getElementById('refused').href.startsWith('data:'), document.getElementById('plain').href.startsWith('data:'),
            cell.getBoundingClientRect().left - grid.getBoundingClientRect().left] : null;"""
        # (B412: the second cell sits in the parent grid's second column only through the subgrid)
        want = ["414px", f'url("{page}corp-image.png?plain")', "rgb(0, 128, 0)", True, False, 72]
        seen = [None]
        try:
            for attempt in range(2):
                if attempt:
                    spare = browser.open(type="tab", focus=True)["handle"]; browser.close(); browser.switch_to_window(spare)
                browser.set_context("content"); browser.navigate(self.viewer_url)
                self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
                browser.switch_to_frame(browser.find_element("id", "page"))
                def shown():
                    seen[0] = browser.execute_script(state)
                    return seen[0] == want
                self.until(shown, timeout=20)
                browser.find_element("id", "box").click()
                self.until(lambda: log.read_text().count("CLICK box") == attempt + 1)
                browser.switch_to_frame()
            # the viewer's own load of the refused sheet was refused; the plain one was its own
            self.assertTrue(any(r["by"] == "viewer" and r["query"] == "top" for r in self.style_requests))
            self.assertTrue(any(r["by"] == "viewer" and r["query"] == "plain" for r in self.style_requests))
            self.assertTrue(any(r["query"] == "plain" for r in self.corp_requests if r["by"] == "viewer"))
        except Exception:
            print("STYLES", seen, self.style_requests[-12:], log.read_text()[-3000:]); raise
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_color_scheme_meta(self):
        """Task 1b26fccc (B524) in Firefox: the copy of a page with <meta name=color-scheme content=dark> is dark."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        state = """const p = document.querySelector('p');
          if (!p) return null;
          p.style.backgroundColor = 'canvas';
          const cs = getComputedStyle(p);
          return [p.textContent, cs.color, cs.backgroundColor];"""
        seen = [None]
        def ready():
            seen[0] = browser.execute_script(state)
            return seen[0] == ["child", "rgb(251, 251, 254)", "rgb(28, 27, 34)"]
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(ready, timeout=20)
        except Exception:
            print("COPY", seen); raise
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_base_href(self):
        """Task c6e96 (B440) in Firefox: the copy of a page with a <base href> shows its images and
        applies its stylesheets, loaded by the viewer from the <base>'s directory; again after reconnect."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        app = f"http://localhost:{self.server.server_port}/base-href-loads/app/"
        state = """const p = document.getElementById('styled'), img = document.getElementById('image');
          if (!p || !img) return null;
          const cs = getComputedStyle(p), sheet = document.querySelector('link[rel=stylesheet]');
          return [document.getElementById('state').textContent.endsWith('changed base load true'), document.baseURI,
            img.currentSrc, img.naturalWidth > 0, sheet.href, cs.width, cs.height];"""
        want = [True, app, app + "image.png", True, app + "style.css", "414px", "37px"]
        seen = [None]
        try:
            for attempt in range(2):
                if attempt:
                    spare = browser.open(type="tab", focus=True)["handle"]; browser.close(); browser.switch_to_window(spare)
                browser.set_context("content"); browser.navigate(self.viewer_url)
                self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
                browser.switch_to_frame(browser.find_element("id", "page"))
                def shown():
                    seen[0] = browser.execute_script(state)
                    return seen[0] == want
                self.until(shown, timeout=20)
                browser.switch_to_frame()
            missed = [path for _, path in self.base_requests if path.startswith("/") and path.rsplit("/", 1)[0] == "" and
                      path not in ("/base-href-loads.html", "/favicon.ico")]
            self.assertEqual(missed, [])
        except Exception:
            print("BASE", seen, self.base_requests[-40:]); raise
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_media_resources(self):
        """GAPS B172 in Firefox: the cookie-gated and runtime-Blob videos decode in the viewer and
        play; the CORS-refused audio errors, in the viewer and in the runtime; all survive reconnect."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        self.until(lambda: log.exists() and "BLOB_SET" in log.read_text())
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        loaded = 'const v=document.getElementById(arguments[0]);return v.readyState>=2&&v.videoWidth>0&&!v.error'
        try:
            for attempt in range(2):
                if attempt:
                    # reconnect from a new tab: the same handles load again
                    spare = browser.open(type="tab", focus=True)["handle"]; browser.close(); browser.switch_to_window(spare)
                browser.set_context("content"); browser.navigate(self.viewer_url)
                self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
                browser.switch_to_frame(browser.find_element("id", "page"))
                for name in ("cookie", "blob"):
                    self.until(lambda: browser.execute_script(loaded, script_args=(name,)), timeout=20)
                self.until(lambda: browser.execute_script('const a=document.getElementById("allowed");return a.readyState>=1&&a.duration>0&&!a.error'))
                self.until(lambda: browser.execute_script('const a=document.getElementById("cors");return !!a.error'))
                browser.switch_to_frame()
            self.until(lambda: "EVENT cookie loadedmetadata" in log.read_text() and "EVENT blob loadedmetadata" in log.read_text()
                       and "EVENT cors error" in log.read_text())
            self.assertGreater(len(self.media_requests), 1)
            self.assertTrue(all(r["Cookie"] == "mediaauth=page-secret" and r["Range"] for r in self.media_requests if r["path"] == "media-auth.mp4"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.assertTrue(browser.execute_script('return document.getElementById("cookie").src.includes("/media/")'))
            browser.execute_script('document.getElementById("cookie").play()')
            self.until(lambda: browser.execute_script('return document.getElementById("cookie").currentTime > 0.3'))
            self.assert_media_route()
        except Exception:
            print("RUNTIME MEDIA LOG", log.read_text()[-8000:], self.media_requests[-5:]); raise
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_media_two_buffers(self):
        # task 3caa0 (TikTok): a SourceBuffer added while another one's first append runs still
        # gives the copy's element its track; before, Firefox decided the metadata on the audio
        # buffer alone and the video never had a frame
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('return document.getElementById("log").textContent.includes("TWO_PLAYING")'), timeout=20)
            self.assertNotIn("TWO_ERROR", browser.execute_script('return document.getElementById("log").textContent'))
            self.until(lambda: browser.execute_script('const v=document.getElementById("mse");'
                'return v.videoWidth>0&&v.getVideoPlaybackQuality().totalVideoFrames>0&&v.currentTime>0.5'), timeout=20)
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0, result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_media_src_attribute(self):
        # B428 (task 44b3a, Facebook's Reels): a MediaSource URL set with setAttribute('src') opens
        # the source, its appends reach the copy and the copy's video plays (decoded frames, time
        # moving on); before, the source stayed closed and the reel kept its poster and spinner
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('return document.getElementById("log").textContent.includes("ATTR_PLAYING")'), timeout=20)
            self.assertNotIn("ATTR_ERROR", browser.execute_script('return document.getElementById("log").textContent'))
            self.until(lambda: browser.execute_script('const v=document.getElementById("mse");'
                'return v.videoWidth>0&&v.getVideoPlaybackQuality().totalVideoFrames>0&&v.currentTime>0.5'), timeout=20)
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0, result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_same_site_frame_registry_media(self):
        # task 10818 (Dailymotion's player): a frame of another origin of the page's site is a window
        # of the page's runtime. It has a custom element registry of its own (with one registry the
        # frame's customElements.get returned the page's constructor across compartments and the
        # runtime crashed), navigator.mediaCapabilities, and its MediaSource video plays in the copy
        # (its media ops were queued in its window's own link, which no flush sent)
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        page_log = 'return document.getElementById("log").textContent'
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: "FRAME_PLAYING" in browser.execute_script(page_log) or "FRAME_ERROR" in browser.execute_script(page_log), timeout=30)
            text = browser.execute_script(page_log)
            self.assertIn("FRAME_REG undefined function true", text)
            self.assertIn("FRAME_DECODING true true true TypeError", text)
            self.assertIn("FRAME_PLAYING", text, text)
            browser.switch_to_frame(browser.find_element("id", "same"))
            self.until(lambda: browser.execute_script('const v=document.getElementById("mse");'
                'return v.videoWidth>0&&v.getVideoPlaybackQuality().totalVideoFrames>0&&v.currentTime>0.5'), timeout=20)
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0, result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_media(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        # the page's first capability check waits for the first viewer (task 6416e)
        time.sleep(1)
        self.assertNotIn("MEDIA_INITIAL", log.read_text() if log.exists() else "")
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            self.until(lambda: "MEDIA_INITIAL true" in log.read_text())
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('return document.getElementById("log").textContent.includes("MSE_READY")'), timeout=20)
            browser.find_element("id", "play").click()
            self.until(lambda: browser.execute_script('return document.getElementById("log").textContent.includes("PLAY_OK")'))
            self.until(lambda: browser.execute_script('return document.getElementById("mse").currentTime > 0.5'))
            browser.find_element("id", "pause").click()
            self.until(lambda: browser.execute_script('return document.getElementById("mse").paused'))
            browser.find_element("id", "seek").click()
            self.until(lambda: browser.execute_script('return Math.abs(document.getElementById("mse").currentTime-2)<0.1'))
            self.until(lambda: browser.execute_script('return document.getElementById("state").textContent.includes("2.0")'))
            browser.find_element("id", "remove").click()
            self.until(lambda: browser.execute_script('return document.getElementById("log").textContent.includes("REMOVE_OK")'))
            # Hold the real append in the old backend; only replay can complete it.
            browser.execute_script('window.wrappedJSObject.SourceBuffer.prototype.appendBuffer = function() {};')
            browser.find_element("id", "append").click()
            self.until(lambda: "APPEND_PENDING" in log.read_text())
            browser.find_element("id", "pending").click()
            self.until(lambda: browser.execute_script('return document.getElementById("log").textContent.includes("PENDING_START")'))
            browser.switch_to_frame()
            pid = self.call("runtimes")[0]["pid"]
            browser.set_window_rect(width=1100, height=800)
            self.until(lambda: browser.execute_script('const v=document.getElementById("page").contentDocument.getElementById("mse");return v&&v.readyState>=3&&Math.abs(v.currentTime-2)<0.1'))
            spare=browser.open(type="tab")["handle"]; browser.close(); browser.switch_to_window(spare)
            self.until(lambda: "PENDING_ERROR AbortError" in log.read_text())
            self.assertNotIn("SOURCE_CLOSED", log.read_text())
            self.assertNotIn("UNEXPECTED_PENDING_PLAY", log.read_text())
            tab=browser.open(type="tab",focus=True)["handle"]; browser.switch_to_window(tab); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('const p=document.getElementById("plain");return p.readyState>=1&&Math.abs(p.currentTime-1)<0.1&&p.paused'))
            self.until(lambda: browser.execute_script('const v=document.getElementById("mse");return v.readyState>=3&&v.paused&&Math.abs(v.currentTime-2)<0.1'), timeout=20)
            self.assertTrue(browser.execute_script('const v=document.getElementById("mse");return v.buffered.length>0&&v.videoWidth>0'))
            self.until(lambda: "APPEND_RECOVERED" in log.read_text())
            self.assertEqual(log.read_text().count("APPEND_RECOVERED"), 1)
            self.assertTrue(browser.execute_script('const r=document.getElementById("mse").buffered;return r.length===2&&r.end(r.length-1)>3.9'))
            self.assertEqual(log.read_text().count("MSE_READY"), 1)
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            browser.find_element("id", "play").click()
            self.until(lambda: browser.execute_script('const v=document.getElementById("mse");return !v.paused&&v.currentTime>2.1'))
            browser.switch_to_frame()
            # Replacement without an observed detached wait must also reconstruct.
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('const v=document.getElementById("page").contentDocument.getElementById("mse");return v&&v.readyState>=3&&!v.paused&&v.currentTime>2.1'), timeout=20)
            self.assertEqual(log.read_text().count("MSE_READY"), 1)
            self.assertNotIn("SOURCE_CLOSED", log.read_text())
            self.assertEqual(self.call("runtimes")[0]["pid"],pid)
        except Exception:
            print("RUNTIME MEDIA LOG", log.read_text()[-8000:]); raise
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_media_large_replay(self):
        # Task 3450e: a new viewer's snapshot carries 9.6 MB of replayed appends, more than the 8 MiB
        # journal, while the page's DOM changes every 100 ms. The updates after the snapshot used to
        # overflow the journal before the viewer acknowledged it: a resynchronization, with another
        # such snapshot, without end (the viewer stayed at Synchronizing).
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        frame = 'document.getElementById("page").contentDocument.getElementById("mse")'
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: "LARGE_READY" in log.read_text(), timeout=30)
            self.until(lambda: browser.execute_script(status).startswith("Connected"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "play").click()
            self.until(lambda: browser.execute_script('return document.getElementById("mse").currentTime > 0.5'))
            browser.switch_to_frame()
            pid = self.call("runtimes")[0]["pid"]
            # a reload of the viewer (YouTube's reconnect step) keeps playing: the runtime asks the
            # new viewer to resume; the 4 s video loops, so its time only has to move
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script(status).startswith("Connected") and
                       browser.execute_script(f'const v={frame};return v&&v.readyState>=3&&v.buffered.length>0'), timeout=30)
            start = browser.execute_script(f'return {frame}.currentTime')
            self.until(lambda: browser.execute_script(f'const v={frame};return !v.paused&&Math.abs(v.currentTime-{start})>0.5'), timeout=15)
            # a new tab after the old one closed rebuilds the source again
            spare = browser.open(type="tab")["handle"]; browser.close(); browser.switch_to_window(spare)
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script(status).startswith("Connected") and
                       browser.execute_script(f'const v={frame};return v&&v.readyState>=3&&v.buffered.length>0&&v.videoWidth>0'), timeout=30)
            time.sleep(2)
            self.assertTrue(browser.execute_script(status).startswith("Connected"), browser.execute_script(status))
            self.assertEqual(self.call("runtimes")[0]["pid"], pid)
        except Exception:
            browser.switch_to_frame()
            print("VIEWER STATUS", browser.execute_script(status), browser.execute_script(
                f'const v={frame};return v&&[v.paused,v.currentTime,v.readyState,v.error&&v.error.message]'),
                "RUNTIME MEDIA LOG", log.read_text()[-8000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)
        self.assertNotIn("LARGE_ERROR", log.read_text())
        viewer = result["viewer"]
        self.assertEqual((viewer["attachments"], viewer["snapshots"], viewer["resyncs"]), (3, 3, 0), viewer)
        self.assertGreater(viewer["media_bytes"], 3 * 7_000_000, viewer)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_media_audible_resume(self):
        # Task 3a93c (B207): a new viewer of an audible video that is playing, on Firefox's default
        # autoplay policy. Its document has no user activation, so its play() is refused; that used
        # to reach the page as a pause. The viewer plays its copy muted instead, the page sees
        # neither a pause nor a mute, and the first click in the viewer gives the sound back.
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False,
            # Firefox's defaults, which test profiles change: audible playback needs user activation
            "media.autoplay.default": 1, "media.autoplay.blocking_policy": 0})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        frame = 'document.getElementById("page").contentDocument'
        video = f'{frame}.getElementById("mse")'
        page_state = f'return {frame}.getElementById("state").textContent'
        def plays_muted_copy():
            """A new viewer: Connected, its copy playing (muted), the page still playing unmuted"""
            self.until(lambda: browser.execute_script(status).startswith("Connected") and
                       browser.execute_script(f'const v={video};return v&&v.readyState>=3'), timeout=30)
            start = browser.execute_script(f'return {video}.currentTime')
            self.until(lambda: browser.execute_script(f'const v={video};return !v.paused&&Math.abs(v.currentTime-{start})>0.5'), timeout=15)
            self.assertTrue(browser.execute_script(f'return {video}.muted'))
            self.assertIn("click", browser.execute_script(status))
            self.until(lambda: browser.execute_script(page_state).endswith(" false false"))
            self.assertNotIn("PAGE_PAUSE", log.read_text())
            self.assertNotIn("PAGE_VOLUME", log.read_text())
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: "AUDIBLE_READY" in log.read_text(), timeout=20)
            self.until(lambda: browser.execute_script(status).startswith("Connected"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "play").click()
            self.until(lambda: "PLAY_OK" in log.read_text())
            self.until(lambda: browser.execute_script('const v=document.getElementById("mse");return !v.paused&&!v.muted&&v.currentTime>0.5'))
            browser.switch_to_frame()
            pid = self.call("runtimes")[0]["pid"]
            # reload the viewer (YouTube's reconnect step), then click: the sound comes back
            browser.navigate(self.viewer_url)
            plays_muted_copy()
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            browser.find_element("id", "state").click()
            browser.switch_to_frame()
            self.until(lambda: browser.execute_script(f'const v={video};return !v.muted&&!v.paused'))
            start = browser.execute_script(f'return {video}.currentTime')
            self.until(lambda: browser.execute_script(f'const v={video};return !v.paused&&!v.muted&&Math.abs(v.currentTime-{start})>0.5'))
            self.assertNotIn("click", browser.execute_script(status))
            self.assertNotIn("PAGE_PAUSE", log.read_text())
            self.assertNotIn("PAGE_VOLUME", log.read_text())
            # a new tab after the old one closed (reconnect-new-tab)
            spare = browser.open(type="tab")["handle"]; browser.close(); browser.switch_to_window(spare)
            browser.navigate(self.viewer_url)
            plays_muted_copy()
            self.assertEqual(self.call("runtimes")[0]["pid"], pid)
        except Exception:
            browser.switch_to_frame()
            print("VIEWER STATUS", browser.execute_script(status), browser.execute_script(
                f'const v={video};return v&&[v.paused,v.muted,v.currentTime,v.readyState,v.error&&v.error.message]'),
                "RUNTIME MEDIA LOG", log.read_text()[-8000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_media_audible_page_play(self):
        # Task 035f5 (B207 follow-up): Instagram's reel pauses while the page is hidden and calls
        # play() when it is visible again. After a tab replacement that play() comes from the page,
        # not the viewer's resume, and reaches the new viewer, whose document has no user
        # activation: Firefox refused it and the page's reel stayed paused. The viewer plays its
        # copy muted for it too, as for its resume (B207). Here the play() comes at once.
        self.audible_page_play()

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_media_audible_page_play_later(self):
        # Task 035f5: the same with the page's play() 3 s after it is visible, once the new viewer
        # has rebuilt and resumed the source.
        self.audible_page_play()

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_media_audible_autoplay_refused(self):
        # Task 1335f (B241): the page plays audibly at once, before any viewer (YouTube's watch page
        # on load). The first viewer took over nothing, so its refused play() is not held muted
        # (B207/035f5's hold is for a viewer after an earlier one): the page's play() rejects with
        # NotAllowedError and it sees the video paused, as in Firefox; a click then plays with sound.
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        self.until(lambda: "AUTOPLAY_CALLED" in (log.read_text() if log.exists() else ""), timeout=30)
        time.sleep(1)
        self.assertNotIn("AUTOPLAY_", log.read_text().replace("AUTOPLAY_CALLED", ""))
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False,
            "media.autoplay.default": 1, "media.autoplay.blocking_policy": 0})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        frame = 'document.getElementById("page").contentDocument'
        video = f'{frame}.getElementById("mse")'
        page_state = f'return {frame}.getElementById("state").textContent'
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: "AUDIBLE_READY" in log.read_text() and "AUTOPLAY_ERROR" in log.read_text(), timeout=30)
            self.assertIn("AUTOPLAY_ERROR NotAllowedError paused true", log.read_text())
            self.until(lambda: browser.execute_script(f'const v={video};return v&&v.readyState>=1'), timeout=15)
            time.sleep(2)
            self.assertTrue(browser.execute_script(f'const v={video};return v.paused&&!v.muted'))
            self.assertNotIn("click", browser.execute_script(status))
            self.until(lambda: browser.execute_script(page_state).endswith(" true false"))
            # as in Gecko, which never unpaused it: no pause event
            self.assertNotIn("PAGE_PAUSE", log.read_text())
            # one click plays it, with sound
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "play").click()
            self.until(lambda: "PLAY_OK" in log.read_text())
            self.until(lambda: browser.execute_script('const v=document.getElementById("mse");return !v.paused&&!v.muted&&v.currentTime>0.5'))
            browser.switch_to_frame()
            self.assertNotIn("console: PLAY_ERROR", log.read_text())
            self.assertNotIn("PAGE_VOLUME", log.read_text())
        except Exception:
            browser.switch_to_frame()
            print("VIEWER STATUS", browser.execute_script(status), browser.execute_script(
                f'const v={video};return v&&[v.paused,v.muted,v.currentTime,v.readyState,v.error&&v.error.message]'),
                "RUNTIME MEDIA LOG", log.read_text()[-8000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_media_muted_autoplay_before_viewer(self):
        # Task 1335f: the page mutes its video and plays it before any viewer (Instagram's feed video).
        # The muted value reaches the first viewer with the play, ahead of the source's resume, so
        # Firefox allows the copy's play(): the page's play() resolves and the copy plays muted.
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        self.until(lambda: "AUTOPLAY_CALLED" in (log.read_text() if log.exists() else ""), timeout=30)
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False,
            "media.autoplay.default": 1, "media.autoplay.blocking_policy": 0})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        frame = 'document.getElementById("page").contentDocument'
        video = f'{frame}.getElementById("mse")'
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: "AUTOPLAY_" in log.read_text().replace("AUTOPLAY_CALLED", ""), timeout=30)
            self.assertIn("AUTOPLAY_OK", log.read_text())
            self.until(lambda: browser.execute_script(f'const v={video};return v&&!v.paused&&v.muted&&v.currentTime>0.5'), timeout=15)
            self.assertNotIn("click", browser.execute_script(status))
            self.assertNotIn("PAGE_PAUSE", log.read_text())
            self.assertNotIn("PAGE_VOLUME", log.read_text())
        except Exception:
            browser.switch_to_frame()
            print("VIEWER STATUS", browser.execute_script(status), browser.execute_script(
                f'const v={video};return v&&[v.paused,v.muted,v.currentTime,v.readyState,v.error&&v.error.message]'),
                "RUNTIME MEDIA LOG", log.read_text()[-8000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_media_detached_probe(self):
        # Task 4fee0 (Dailymotion shorts): under Firefox's default policy (audible autoplay blocked,
        # muted allowed) the probe's detached clone is refused audibly and plays muted in its twin,
        # its time moving on; a bad data: source fails its play(); a click then plays the page's video
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False,
            "media.autoplay.default": 1, "media.autoplay.blocking_policy": 0})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: "PROBE_DONE" in log.read_text() or "PROBE_ERROR" in log.read_text(), timeout=40)
            text = log.read_text()
            self.assertIn("PROBE_AUDIBLE NotAllowedError paused true", text)
            self.assertIn("PROBE_MUTED ok paused false connected false", text)
            self.assertIn("PROBE_TIME true 64x64", text)
            # (the lines plain Firefox 157 logs for the fixture, with the same policy)
            self.assertIn("PROBE_EVENTS loadedmetadata,playing,volumechange\n", text)
            self.assertIn("BAD_SOURCE NotSupportedError error 4", text)
            self.assertNotIn("click", browser.execute_script(status))
            # the twins are gone from the copy's document: none of them is in it
            self.assertEqual(browser.execute_script('return document.getElementById("page").contentDocument.querySelectorAll("video").length'), 1)
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "play").click()
            self.until(lambda: "CLICK_PLAY_" in log.read_text())
            self.assertIn("CLICK_PLAY_OK", log.read_text())
            self.until(lambda: browser.execute_script('const v=document.getElementById("player");return !v.paused&&v.currentTime>0.3'))
            browser.switch_to_frame()
        except Exception:
            browser.switch_to_frame()
            print("VIEWER STATUS", browser.execute_script(status), "RUNTIME LOG", log.read_text()[-8000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @staticmethod
    def allow_hidden_when_behind(browser):
        """Let the selected tab's document become hidden once another tab is in front.

        Playwright's Firefox (ms-playwright/firefox-*) sets docShell.forceActiveState on every
        page, so a tab behind another never gets document.hidden or a visibilitychange (task
        2f289). This clears it on the selected tab; a plain Firefox has it false already."""
        with browser.using_context("chrome"):
            browser.execute_script("window.gBrowser.selectedBrowser.messageManager.loadFrameScript("
                "'data:,docShell.forceActiveState = false', false)")

    def audible_page_play(self):
        """A tab replacement over a page that pauses while hidden and plays when visible"""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False,
            "media.autoplay.default": 1, "media.autoplay.blocking_policy": 0})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        frame = 'document.getElementById("page").contentDocument'
        video = f'{frame}.getElementById("mse")'
        page_state = f'return {frame}.getElementById("state").textContent'
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: "AUDIBLE_READY" in log.read_text(), timeout=20)
            self.until(lambda: browser.execute_script(status).startswith("Connected"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "play").click()
            self.until(lambda: "PLAY_OK" in log.read_text())
            browser.switch_to_frame()
            pid = self.call("runtimes")[0]["pid"]
            # the new tab in front hides the old viewer, so the page pauses; then the old one closes
            # without coming to the front again (switch_to_window would show it, and the page plays)
            self.allow_hidden_when_behind(browser)
            spare = browser.open(type="tab", focus=True)["handle"]
            self.until(lambda: "PAGE_VISIBLE false" in log.read_text())
            self.until(lambda: "PAGE_PAUSE" in log.read_text())
            with browser.using_context("chrome"):
                browser.execute_script("const g = window.gBrowser; g.removeTab(g.tabs.find(t => t !== g.selectedTab))")
            browser.switch_to_window(spare)
            plays = log.read_text().count("PLAY_OK")
            browser.navigate(self.viewer_url)
            self.until(lambda: "PAGE_VISIBLE true" in log.read_text(), timeout=30)
            self.until(lambda: log.read_text().count("PLAY_OK") > plays or "PLAY_ERROR" in log.read_text(), timeout=20)
            self.assertNotIn("PLAY_ERROR", log.read_text())
            start = browser.execute_script(f'return {video}.currentTime')
            self.until(lambda: browser.execute_script(f'const v={video};return !v.paused&&Math.abs(v.currentTime-{start})>0.5'), timeout=15)
            self.assertTrue(browser.execute_script(f'return {video}.muted'))
            self.assertIn("click", browser.execute_script(status))
            self.until(lambda: browser.execute_script(page_state).endswith(" false false"))
            self.assertNotIn("PAGE_VOLUME", log.read_text())
            self.assertEqual(self.call("runtimes")[0]["pid"], pid)
            # the first click gives the sound back
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            browser.find_element("id", "state").click()
            browser.switch_to_frame()
            self.until(lambda: browser.execute_script(f'const v={video};return !v.muted&&!v.paused'))
            self.assertNotIn("click", browser.execute_script(status))
            self.assertNotIn("PAGE_VOLUME", log.read_text())
        except Exception:
            browser.switch_to_frame()
            print("VIEWER STATUS", browser.execute_script(status), browser.execute_script(
                f'const v={video};return v&&[v.paused,v.muted,v.currentTime,v.readyState,v.error&&v.error.message]'),
                "RUNTIME MEDIA LOG", log.read_text()[-8000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_element_scroll(self):
        # Task 0bec4 (B208): YouTube's Next short. The page scrolls a snapping element scroll
        # container with scrollIntoView and reads its offset; the viewer's copy follows, and the
        # owner's own scroll of the copy reaches the page. A new MediaSource on a playing <video>
        # (the next short in the same element) starts at 0, paused, as Firefox's load does.
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        feed = 'return document.getElementById("feed").scrollTop'
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: "MEDIA_READY" in log.read_text(), timeout=20)
            self.until(lambda: browser.execute_script(status).startswith("Connected"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            browser.find_element("id", "next").click()
            self.until(lambda: "FEED 1 300" in log.read_text())
            self.until(lambda: browser.execute_script(feed) == 300)
            # the owner scrolls the copy (a trusted scroll event in Firefox, snapped)
            browser.execute_script('document.getElementById("feed").scrollTo(0, 600)')
            self.until(lambda: "FEED 2 600" in log.read_text())
            browser.find_element("id", "next").click()
            self.until(lambda: "FEED 3 900" in log.read_text())
            self.until(lambda: browser.execute_script(feed) == 900)
            browser.find_element("id", "play").click()
            self.until(lambda: "PLAY_OK" in log.read_text())
            self.until(lambda: float(browser.execute_script('return document.getElementById("state").textContent').split()[1]) > 1.5)
            browser.find_element("id", "reload").click()
            self.until(lambda: "RELOADED" in log.read_text())
            self.assertIn("BEFORE_LOAD true", log.read_text())
            self.assertIn("AFTER_LOAD 0 true", log.read_text())
            # Task 994ad (B430): offsets at a part of a pixel reach the copy as they are, the end of a
            # scroll range too, and so do the owner's the page
            copy = 'return scrollY + " " + document.getElementById("plain").scrollTop'
            for name in ("part", "end"):
                # (the copy has the last offset before the viewer takes input again: a click in between is lost)
                self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
                browser.find_element("id", name).click()
                self.until(lambda: name.upper() + " " in log.read_text())
                at = log.read_text().split(name.upper() + " ")[1].splitlines()[0].strip()
                self.assertTrue(all(float(v) % 1 for v in at.split()), at)
                self.until(lambda: browser.execute_script(copy) == at)
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            browser.execute_script('scrollTo(0, 120.25); document.getElementById("plain").scrollTo(0, 60.75)')
            self.until(lambda: "SCROLLED 120.25 60.75" in log.read_text())
            self.assertEqual(browser.execute_script(copy), "120.25 60.75")
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_label_focus(self):
        # Task 74e5d (B464): the owner clicks the label of a custom element that delegates focus into
        # its shadow tree, types there, moves to another field by its label, and presses text inside
        # the custom element, which gives its field the focus again.
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        active = "const a = document.activeElement; return [a.id || a.localName, a.shadowRoot?.activeElement?.id ?? null]"
        body = lambda: browser.find_element("css selector", "body")
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script(status).startswith("Connected"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            browser.find_element("id", "label").click()
            self.until(lambda: "FOCUS field inner" in log.read_text())
            self.until(lambda: browser.execute_script(active) == ["field", "inner"])
            self.assertEqual(log.read_text().count("CLICK field"), 1)
            body().send_keys("ab")
            self.until(lambda: "INPUT ab field inner" in log.read_text())
            browser.find_element("id", "other").click()
            self.until(lambda: "BLUR inner" in log.read_text())
            self.until(lambda: browser.execute_script(active) == ["plain", None])
            browser.execute_script('return document.getElementById("field").shadowRoot.getElementById("text")').click()
            self.until(lambda: log.read_text().count("FOCUS field inner") == 2)
            self.until(lambda: browser.execute_script(active) == ["field", "inner"])
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_label_focus_closed(self):
        # Task 2f532 (B475): the same with a closed shadow root, which the copy has as an open one.
        self.test_browser_label_focus()

    # A file picker for Firefox's parent process that answers at once: with the files at `paths`, or as
    # closed without a choice (none). `asked` has [mode, filters] of each picker opened.
    FILE_PICKER = """
        const {ComponentUtils} = ChromeUtils.importESModule("resource://gre/modules/ComponentUtils.sys.mjs");
        const state = {paths: [], asked: []}, file = path => {
            const f = Cc["@mozilla.org/file/local;1"].createInstance(Ci.nsIFile); f.initWithPath(path); return f; };
        class Picker {
            QueryInterface = ChromeUtils.generateQI(["nsIFilePicker"]);
            filters = [];
            init(context, title, mode) { this.mode = mode; }
            isModeSupported() { return Promise.resolve(true); }
            appendFilters(mask) { this.filters.push(mask); }
            appendFilter(title, filter) { this.filters.push(filter); }
            appendRawFilter(filter) { this.filters.push(filter); }
            open(callback) {
                state.asked.push([this.mode, this.filters]);
                const paths = this.paths = state.paths;
                Services.tm.dispatchToMainThread(() => callback.done(paths.length ? Ci.nsIFilePicker.returnOK : Ci.nsIFilePicker.returnCancel));
            }
            get file() { return file(this.paths[0]); }
            get files() { return this.paths.map(file)[Symbol.iterator](); }
        }
        Components.manager.QueryInterface(Ci.nsIComponentRegistrar).registerFactory(Services.uuid.generateUUID(), "",
            "@mozilla.org/filepicker;1", ComponentUtils.generateSingletonFactory(Picker));
        // (Firefox asks whether to upload a folder: yes, at once, as WebDriver's own answer hangs)
        Services.obs.addObserver(dialog => dialog.setTimeout(() => dialog.Dialog.ui.button0.click(), 0), "common-dialog-loaded");
        globalThis.mrtPicker = state;"""

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_choose_files(self):
        # Task 7e1656e7 (B576): a person chooses files for the page, which gets them with an input and a
        # change event: at a file input, one the page clicks that is in no document, with showPicker(), a
        # folder by a label, and in a frame. Closing the picker fires cancel, a click the page cancels
        # opens none, and a picker the browser refuses to open waits behind the viewer's button.
        from marionette_driver.marionette import ActionSequence, Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        files = self.root / "chosen"
        (files / "docs" / "sub").mkdir(parents=True)
        (files / "a.txt").write_text("the first")
        (files / "b.bin").write_bytes(b"x" * (1300 * 1024))
        (files / "docs" / "sub" / "c.txt").write_text("deep")
        for f in (files / "a.txt", files / "b.bin", files / "docs" / "sub" / "c.txt"):
            os.utime(f, (1700000000, 1700000000))
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False, "security.dialog_enable_delay": 0,
            # (the test names the dropped folder itself: Firefox knows only those of its own drops and pickers)
            "dom.filesystem.pathcheck.disabled": True})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        def chrome(script, *args):
            with browser.using_context("chrome"):
                return browser.execute_script(script, script_args=args, sandbox="system", new_sandbox=False)
        def paths(*names):
            chrome("mrtPicker.paths = arguments[0]; mrtPicker.asked = [];", [str(files / n) for n in names])
        def copy(*frames):
            browser.switch_to_frame()
            for name in ("page",) + frames:
                browser.switch_to_frame(browser.find_element("id", name))
        def click(name):
            """With the mouse: WebDriver refuses its own click at a file input."""
            mouse = ActionSequence(browser, "pointer", "mouse", {"pointerType": "mouse"})
            mouse.pointer_move(0, 0, origin=browser.find_element("id", name)).pointer_down().pointer_up().perform()
        lines = lambda: [line.split("FILES ", 1)[1].strip() for line in log.read_text().splitlines() if "FILES " in line]
        def expect(*wanted):
            """The next lines of the log are `wanted`, and no more."""
            nonlocal seen
            self.until(lambda: len(lines()) >= seen + len(wanted))
            self.assertEqual(lines()[seen:], list(wanted))
            seen += len(wanted)
        def chosen(name, value, *listed):
            out = [[*f[:3], f[3], 1700000000000] for f in listed]
            expect(f"{name} input true true {value} " + json.dumps(out, separators=(",", ":")),
                   f"{name} change true true {value} " + json.dumps([o + [f[4]] for o, f in zip(out, listed)], separators=(",", ":")))
        shown = lambda name: browser.execute_script("return [...document.getElementById(arguments[0]).files].map(f => f.name)", script_args=(name,))
        first, second = ["a.txt", 9, "text/plain", "", "the first"], ["b.bin", 1300 * 1024, "application/octet-stream", "", "x" * 20]
        seen = 0
        try:
            chrome(self.FILE_PICKER)
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script(status).startswith("Connected"))
            copy()
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            paths("a.txt")
            click("plain")
            chosen("plain", "C:\\fakepath\\a.txt", first)
            self.until(lambda: shown("plain") == ["a.txt"])
            mode, filters = chrome("return mrtPicker.asked[0]")
            self.assertEqual(mode, 0)
            self.assertIn("*.txt", " ".join(str(f) for f in filters))
            # closed without a choice: the files stay
            paths()
            click("plain")
            expect('plain cancel true true C:\\fakepath\\a.txt [["a.txt",9,"text/plain","",1700000000000]]')
            # the input is in no document, and the files come in more than one piece
            paths("a.txt", "b.bin")
            click("hidden")
            chosen("hidden", "C:\\fakepath\\a.txt", first, second)
            self.assertEqual(chrome("return mrtPicker.asked.length"), 1)
            paths("b.bin")
            click("show")
            chosen("plain", "C:\\fakepath\\b.bin", second)
            self.until(lambda: shown("plain") == ["b.bin"])
            paths("docs")
            click("label")
            chosen("folder", "C:\\fakepath\\c.txt", ["c.txt", 4, "text/plain", "docs/sub/c.txt", "deep"])
            paths("a.txt")
            copy("frame")
            click("inner")
            chosen("frame", "C:\\fakepath\\a.txt", first)
            copy()
            paths("a.txt")
            click("refused")
            self.until(lambda: "REFUSED" in log.read_text())
            # files the copy's own input gets, as from a drop (here WebDriver's), go the same way
            self.assertEqual(chrome("return mrtPicker.asked.length"), 0)
            browser.find_element("id", "plain").send_keys(str(files / "a.txt"))
            chosen("plain", "C:\\fakepath\\a.txt", first)
            # a folder and a file dropped on the copy's input, as Firefox's drop sets them (DnDListener)
            browser.execute_async_script("""const [name, folder, file, done] = arguments, input = document.getElementById(name);
                File.createFromFileName(file).then(f => { input.mozSetDndFilesAndDirectories([new Directory(folder), f]); done(); });""",
                script_args=("plain", str(files / "docs"), str(files / "a.txt")), sandbox="system")
            self.until(lambda: "ENTRIES plain" in log.read_text())
            self.assertIn('ENTRIES plain ["/docs","/docs/sub","/docs/sub/c.txt=deep","/a.txt=the first"] docs,a.txt', log.read_text())
            self.until(lambda: shown("plain") == ["docs", "a.txt"])
            seen = len(lines())
            # (a click too long ago opens none, as in Firefox)
            click("late")
            self.until(lambda: "LATE" in log.read_text())
            time.sleep(0.5)
            self.assertEqual(chrome("return mrtPicker.asked.length"), 0)
            self.assertEqual(len(lines()), seen)
            # the browser takes no picker without a click of its own: the button asks for one
            browser.switch_to_frame()
            button = browser.find_element("id", "choose-files")
            self.assertFalse(button.is_displayed())
            browser.execute_script('window.wrappedJSObject.openPicker(-1, "", false, false, false)')
            self.assertTrue(button.is_displayed())
            button.click()
            self.until(lambda: not button.is_displayed())
            self.assertEqual(chrome("return mrtPicker.asked.length"), 1)
            self.assertTrue(browser.execute_script(status).startswith("Connected"))
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_clipboard(self):
        # Task 3395f7bd (B598): a person copies, cuts and pastes in the copy with the keyboard. The page gets
        # the events with the clipboard's data, can take a paste over or cancel it, and sets what a copy
        # puts on the clipboard. navigator.clipboard writes after a click, and reads once the person allows it.
        from marionette_driver.keys import Keys
        from marionette_driver.marionette import ActionSequence, Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        seen = 0
        lines = lambda: [line.split("CLIP ", 1)[1].strip() for line in log.read_text().splitlines() if "CLIP " in line]
        def expect(*wanted):
            """The next lines of the log are `wanted`, and no more."""
            nonlocal seen
            try:
                self.until(lambda: len(lines()) >= seen + len(wanted))
            except AssertionError:
                pass
            self.assertEqual(lines()[seen:], list(wanted))
            seen += len(wanted)
        def event(kind, target, items=(), text="", html="", inputs="", data=None):
            data = data or "null"
            shown = "null" if items is None else json.dumps([list(items), text, html], separators=(",", ":"))
            return f"{kind} {target} true {inputs} {data} {shown}"
        def copy(*frames):
            browser.switch_to_frame()
            for name in ("page",) + frames:
                browser.switch_to_frame(browser.find_element("id", name))
        def press(letter):
            ActionSequence(browser, "key", "keys").key_down(Keys.CONTROL).key_down(letter).key_up(letter).key_up(Keys.CONTROL).perform()
        def select(name, start, end):
            browser.execute_script("const t = document.getElementById(arguments[0]); t.focus(); t.setSelectionRange(arguments[1], arguments[2])", script_args=(name, start, end))
        value = lambda name: browser.execute_script("return document.getElementById(arguments[0]).value", script_args=(name,))
        def clipboard(*types):
            """What the browser's clipboard has."""
            with browser.using_context("chrome"):
                return browser.execute_script("""return arguments[0].map(type => {
                    const t = Cc["@mozilla.org/widget/transferable;1"].createInstance(Ci.nsITransferable), out = {};
                    t.init(null); t.addDataFlavor(type);
                    try { Services.clipboard.getData(t, Services.clipboard.kGlobalClipboard); t.getTransferData(type, out); } catch (e) { return null; }
                    return out.value.QueryInterface(Ci.nsISupportsString).data; })""", script_args=(list(types),))
        def put(script, *args):
            with browser.using_context("chrome"):
                browser.execute_script(script, script_args=args)
        def answer(button):
            browser.switch_to_frame()
            allow = browser.find_element("id", button)
            self.until(allow.is_displayed)
            self.assertIn("wants to read what you last copied", browser.find_element("id", "clipboard-text").text)
            # (Allow waits a second, so that the page cannot have it clicked by surprise)
            if button == "clipboard-allow":
                self.assertFalse(allow.is_enabled())
                self.until(allow.is_enabled)
            allow.click()
            self.until(lambda: not allow.is_displayed())
            copy()
        plain = ("string text/plain",)
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script(status).startswith("Connected"))
            copy()
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            # the browser's own copy, paste and cut
            select("text", 0, 5); press("c")
            expect(event("copy", "text"))
            self.assertEqual(clipboard("text/plain"), ["alpha"])
            select("text", 10, 10); press("v")
            expect(event("paste", "text", plain, "alpha"), event("beforeinput", "text", None, inputs="insertFromPaste", data="alpha"),
                   event("input", "text", None, inputs="insertFromPaste", data="alpha"))
            select("text", 0, 6); press("x")
            expect(event("cut", "text"), event("beforeinput", "text", None, inputs="deleteByCut"), event("input", "text", None, inputs="deleteByCut"))
            self.assertEqual(value("text"), "betaalpha")
            # (and the browser's undo has it, though the cut waited for the page: task 9f1f66cc)
            press("z")
            expect(*[event(t, "text", None, inputs="historyUndo") for t in ("beforeinput", "input")])
            self.assertEqual(value("text"), "alpha betaalpha")
            # a copy, cut or key that the page cancels leaves the clipboard and the text as they were
            put('Cc["@mozilla.org/widget/clipboardhelper;1"].getService(Ci.nsIClipboardHelper).copyString("alpha ")')
            def turn(name, line):
                ActionSequence(browser, "pointer", "mouse", {"pointerType": "mouse"}).click(browser.find_element("id", name)).click(browser.find_element("id", name)).perform()
                expect(line)
            for denied, letter in (("keydown", "c"), ("copy", "c"), ("cut", "x")):
                turn("deny", "deny " + denied)
                select("deny", 0, 3); press(letter)
                expect(*[event(denied, "deny")] if denied != "keydown" else [])
                time.sleep(1.3)  # (longer than the viewer holds a copy)
                self.assertEqual((clipboard("text/plain"), value("deny")), (["alpha "], "denied"))
            turn("deny", "deny")
            # a page that is busy for longer does not keep the person's copy or cut from them, nor does the next key
            turn("guard", "busy 2500")
            select("deny", 0, 3); press("c")
            self.assertEqual(clipboard("text/plain"), ["alpha "])
            self.until(lambda: clipboard("text/plain") == ["den"])
            expect(event("copy", "deny"))
            select("deny", 0, 2); press("x"); press("v")
            self.assertEqual((clipboard("text/plain"), value("deny")), (["de"], "denied"))
            expect(event("cut", "deny"), *[event(t, "deny", None, inputs="deleteByCut") for t in ("beforeinput", "input")],
                   event("paste", "deny", plain, "de"), *[event(t, "deny", None, inputs="insertFromPaste", data="de") for t in ("beforeinput", "input")])
            turn("guard", "busy 0")
            put('Cc["@mozilla.org/widget/clipboardhelper;1"].getService(Ci.nsIClipboardHelper).copyString("alpha ")')
            select("text", 0, 6); press("x")
            expect(event("cut", "text"), event("beforeinput", "text", None, inputs="deleteByCut"), event("input", "text", None, inputs="deleteByCut"))
            # an editing host: beforeinput and input have the data too
            browser.execute_script("document.getElementById('host').focus(); getSelection().collapse(document.getElementById('host').firstChild, 3)")
            press("v")
            expect(event("paste", "host", plain, "alpha "), *[event(t, "host", plain, "alpha ", inputs="insertFromPaste") for t in ("beforeinput", "input")])
            # the page sets what is copied and cut, and takes a paste over, at the caret
            select("own", 0, 3); press("c")
            expect(event("copy", "own"))
            self.until(lambda: clipboard("text/plain", "text/html") == ["from the page", "<b data-mine=1>from the page</b>"])
            select("own", 2, 4); press("v")
            expect(event("paste", "own", ("string text/html",) + plain, "from the page", "<b data-mine=1>from the page</b>"),
                   'own ow[from the page]d NoModificationAllowedError 13 []', "after [0,0]")
            self.until(lambda: value("own") == "ow[from the page]d")
            select("own", 0, 2); press("x")
            expect(event("cut", "own"))
            self.until(lambda: clipboard("text/plain") == ["cut by the page"])
            self.until(lambda: value("own") == "ow[from the page]d")
            # a paste the page cancels leaves the text as it was, and the next key types
            select("guard", 7, 7); press("v")
            expect(event("paste", "guard", plain, "cut by the page"))
            self.until(lambda: value("guard") == "guarded")
            # a frame's document
            copy("frame")
            select("inner", 0, 0); press("v")
            expect(event("frame paste", "inner", plain, "cut by the page"), event("frame beforeinput", "inner", None, inputs="insertFromPaste", data="cut by the page"),
                   event("frame input", "inner", None, inputs="insertFromPaste", data="cut by the page"))
            copy()
            # an image, whose bytes go before the event; and a text too long for the event
            put("""const bytes = Uint8Array.from(atob(arguments[0]), c => c.charCodeAt(0)), t = Cc["@mozilla.org/widget/transferable;1"].createInstance(Ci.nsITransferable);
                const image = Cc["@mozilla.org/image/tools;1"].getService(Ci.imgITools).decodeImageFromArrayBuffer(bytes.buffer, "image/png");
                t.init(null); t.addDataFlavor("application/x-moz-nativeimage"); t.setTransferData("application/x-moz-nativeimage", image);
                Services.clipboard.setData(t, null, Services.clipboard.kGlobalClipboard);""", self.PNG)
            select("own", 0, 0); press("v")
            self.until(lambda: len(lines()) >= seen + 3)
            got = lines()[seen:]; seen += 3
            self.assertEqual(got[0], event("paste", "own", ("file image/png",)))
            self.assertRegex(got[1], r'^own \[\]ow\[from the page\]d NoModificationAllowedError 0 \[\["image.png","image/png",\d+,"80,78,71"\]\]$')
            put("""Cc["@mozilla.org/widget/clipboardhelper;1"].getService(Ci.nsIClipboardHelper).copyString("long ".repeat(60000))""")
            select("own", 0, 0); press("v")
            long = ("long " * 60000)[:40]
            expect(event("paste", "own", plain, long), f"own [{long}][]ow[from the page]d NoModificationAllowedError 300000 []", "after [0,0]")
            # navigator.clipboard and execCommand
            browser.find_element("id", "write").click()
            expect("written")
            self.assertEqual(clipboard("text/plain"), ["written \u00e9"])
            browser.find_element("id", "read").click()
            answer("clipboard-allow")
            expect("read written \u00e9")
            browser.find_element("id", "read").click()
            answer("clipboard-refuse")
            expect("refused NotAllowedError Clipboard read operation is not allowed.")
            browser.find_element("id", "command").click()
            expect(event("copy", "words"), "command true")
            self.until(lambda: clipboard("text/plain", "text/html") == ["plain slanted words", "plain <i>slanted</i> words"])
            browser.find_element("id", "cut").click()
            expect(event("cut", "deny"), event("input", "deny", None, inputs="deleteByCut"), "command true")
            self.until(lambda: clipboard("text/plain") == ["denied"] and value("deny") == "")
            browser.find_element("id", "command").click()
            expect(event("copy", "words"), "command true")
            self.until(lambda: clipboard("text/plain") == ["plain slanted words"])
            browser.find_element("id", "readall").click()
            answer("clipboard-allow")
            expect('items ["text/html","text/plain"] ["text/html","text/plain"] plain slanted words')
            browser.switch_to_frame()
            self.assertTrue(browser.execute_script(status).startswith("Connected"))
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)
    PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_box_clicks(self):
        # Task 58a97: the owner clicks checkboxes and radios with the mouse, their labels and the
        # keyboard. The page sees the new state during click, a cancelled click restores the old one in
        # the page and in the copy, and input and change fire once. A key the page cancels makes no
        # click (task b065b). The log is the one the page gives when it is opened in this Firefox. The
        # copy also shows which boxes are indeterminate (task 85d17a69), as the page loads, after a
        # click and after the page's script set or cleared it.
        from marionette_driver.by import By
        from marionette_driver.keys import Keys
        from marionette_driver.marionette import ActionSequence, Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        self.maxDiff = None
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        shown = """const all = [...document.querySelectorAll("input")];
            const framed = document.getElementById("frame").contentDocument.getElementById("framed");
            const ids = test => [...all, framed].filter(b => b && test(b)).map(b => b.id).join();
            return [ids(b => b.checked), ids(b => b.indeterminate), ids(b => b.matches("[type=checkbox]:indeterminate"))]"""
        find = lambda name: browser.find_element(By.ID, name)

        def key(name, value):
            browser.execute_script("document.getElementById(arguments[0]).focus()", script_args=(name,))
            find(name).send_keys(value)

        def quick(name, count):
            """Clicks with no wait for the page's answer between them"""
            mouse = ActionSequence(browser, "pointer", "mouse", {"pointerType": "mouse"})
            mouse.pointer_move(0, 0, origin=find(name))
            for _ in range(count):
                mouse.pointer_down(0).pointer_up(0)
            mouse.perform()

        def held(name):
            """Space held down until its keydown repeats"""
            browser.execute_script("document.getElementById(arguments[0]).focus()", script_args=(name,))
            ActionSequence(browser, "key", "keyboard").key_down(" ").key_down(" ").key_up(" ").perform()

        def framed():
            browser.switch_to_frame(find("frame"))
            find("framed").click()
            browser.switch_to_parent_frame()

        steps = [("load", lambda: None)]
        steps += [(name, lambda name=name: find(name).click()) for name in
                 ("c1", "c1", "c1l", "c2s", "mixed", "held", "no", "nol", "nomixed", "once", "once", "stopl",
                  "r2", "r2", "r3l", "n2", "n2l", "e1", "linked", "linked")]
        steps += [("c1 Space", lambda: key("c1", " ")), ("no Space", lambda: key("no", " ")), ("r1 Space", lambda: key("r1", " ")),
                  ("r1 Right", lambda: key("r1", Keys.ARROW_RIGHT)), ("n1 Right", lambda: key("n1", Keys.ARROW_RIGHT)),
                  ("c1 twice", lambda: quick("c1", 2)), ("no twice", lambda: quick("no", 2)), ("framed", framed),
                  ("mix", lambda: find("mix").click()), ("no mixed", lambda: find("no").click()), ("c1 mixed", lambda: find("c1").click()),
                  ("framed mixed", framed), ("mix again", lambda: find("mix").click())]
        # (task b065b) keys the page cancels, each followed by input that it does not cancel
        steps += [(name + " Space", lambda name=name: key(name, " ")) for name in ("kdown", "kup", "kpress", "s1", "bdown", "bup", "bpress")]
        steps += [(name + " Enter", lambda name=name: key(name, Keys.ENTER)) for name in ("bdown", "bup", "bpress")]
        steps += [("k1 Right", lambda: key("k1", Keys.ARROW_RIGHT)), ("k2 Right", lambda: key("k2", Keys.ARROW_RIGHT)),
                  ("kfirst held", lambda: held("kfirst")), ("klater held", lambda: held("klater")), ("kdown held", lambda: held("kdown"))]
        steps += [(name, lambda name=name: find(name).click()) for name in ("kdown", "kup", "s1", "bdown")]
        steps += [("kup Space again", lambda: key("kup", " ")), ("c1 Space again", lambda: key("c1", " "))]
        steps += [("mix third", lambda: find("mix").click()), ("kdown mixed Space", lambda: key("kdown", " "))]
        marks = lambda: re.findall(r"BOX (.*)", log.read_text())

        try:
            browser.set_context("content")
            browser.navigate(f"http://localhost:{self.server.server_port}/box-clicks.html")
            self.until(lambda: browser.execute_script("return window.wrappedJSObject.seen.length") == 1)
            firefox, last = [], 1
            for name, act in steps:
                act()
                time.sleep(0.1)
                seen = browser.execute_script("return window.wrappedJSObject.seen")
                firefox.append((name, seen[last:], browser.execute_script(shown)))
                last = len(seen)

            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent').startswith("Connected"))
            browser.switch_to_frame(find("page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            self.until(lambda: marks() == ["ready"])
            viewer, last = [], 1
            for name, act in steps:
                expected = firefox[len(viewer)]
                act()
                try:
                    self.until(lambda: len(marks()) - last >= len(expected[1]) and browser.execute_script(shown) == expected[2], 1.5)
                except AssertionError:
                    pass
                # (nothing comes late: no second input or change, and the copy keeps its state)
                time.sleep(0.3)
                seen = marks()
                viewer.append((name, seen[last:], browser.execute_script(shown)))
                last = len(seen)
            self.assertEqual(viewer, firefox)

            # the bridge tab's copy takes the same op
            browser.switch_to_frame()
            browser.navigate("about:blank")
            box = {"i": 1, "n": "input", "a": [["type", "checkbox"], ["id", "box"]], "c": []}
            for ops, state in (([["c", 0, [box]], ["v", 1, "on", True, True]], [True, True]), ([["v", 1, "on", False]], [False, False])):
                browser.execute_script(bridge_tab_apply(), script_args=(ops,), sandbox="mirror", new_sandbox=False)
                self.assertEqual(browser.execute_script('const b = document.getElementById("box"); return [b.checked, b.matches(":indeterminate")]'), state)
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_details_clicks(self):
        # Task 0e8e9: the owner clicks a <details>' summary with the mouse and the keyboard. The page's
        # <details> toggles once, with its toggle event, and not when the page cancels the click or the
        # key; the copy shows the same ones open. The log is the one the page gives in this Firefox.
        from marionette_driver.by import By
        from marionette_driver.keys import Keys
        from marionette_driver.marionette import ActionSequence, Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        self.maxDiff = None
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        shown = """const framed = document.getElementById("frame").contentDocument;
            return [document, framed].map(d => [...d.querySelectorAll("details")].filter(e => e.open).map(e => e.id).join())"""
        find = lambda name: browser.find_element(By.ID, name)

        def key(name, value):
            browser.execute_script("document.getElementById(arguments[0]).focus()", script_args=(name,))
            find(name).send_keys(value)

        def quick(name, count):
            """Clicks with no wait for the page's answer between them"""
            mouse = ActionSequence(browser, "pointer", "mouse", {"pointerType": "mouse"})
            mouse.pointer_move(0, 0, origin=find(name))
            for _ in range(count):
                mouse.pointer_down(0).pointer_up(0)
            mouse.perform()

        def framed(name):
            browser.switch_to_frame(find("frame"))
            find(name).click()
            browser.switch_to_parent_frame()

        clicks = lambda *names: [(name, lambda name=name: find(name).click()) for name in names]
        keys = lambda value, *names: [(f"{name} {value!r}", lambda name=name: key(name, value)) for name in names]
        steps = [("load", lambda: None)]
        steps += clicks("plains", "plainb", "showns", "showns", "nos", "nos", "noshowns", "ups", "onces", "onces", "owns", "owns")
        for value in (" ", Keys.ENTER):
            steps += keys(value, "plains", "plains", "nos", "noshowns", "onces", "kdowns", "kups", "kpresss")
        steps += clicks("kdowns", "kups", "kpresss", "link", "button", "box", "label", "span", "span", "twos", "second", "linkeds", "labelleds", "g1s", "g2s", "g1s", "g1s")
        steps += [("plains twice", lambda: quick("plains", 2)), ("plains three times", lambda: quick("plains", 3)), ("nos twice", lambda: quick("nos", 2))]
        steps += [(name, lambda name=name: framed(name)) for name in ("frameds", "framednos", "frameds")]
        marks = lambda: re.findall(r"DETAILS (.*)", log.read_text())
        # (a toggle event is a task of its own: Enter's keyup can come before it or after it)
        ordered = lambda seen: sorted(seen, key=lambda s: s.startswith("toggle"))

        try:
            browser.set_context("content")
            browser.navigate(f"http://localhost:{self.server.server_port}/details-clicks.html")
            self.until(lambda: browser.execute_script("return window.wrappedJSObject.seen.length") == 1)
            firefox, last = [], 1
            for name, act in steps:
                act()
                time.sleep(0.1)
                seen = browser.execute_script("return window.wrappedJSObject.seen")
                firefox.append((name, ordered(seen[last:]), browser.execute_script(shown)))
                last = len(seen)

            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent').startswith("Connected"))
            browser.switch_to_frame(find("page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            self.until(lambda: marks() == ["ready"])
            viewer, last = [], 1
            for name, act in steps:
                expected = firefox[len(viewer)]
                act()
                try:
                    self.until(lambda: len(marks()) - last >= len(expected[1]) and browser.execute_script(shown) == expected[2], 1.5)
                except AssertionError:
                    pass
                # (nothing comes late: no second toggle, and the copy keeps its state)
                time.sleep(0.3)
                seen = marks()
                viewer.append((name, ordered(seen[last:]), browser.execute_script(shown)))
                last = len(seen)
            # (only the steps that differ: a diff of the whole lists takes a minute)
            self.assertEqual([v for v, f in zip(viewer, firefox) if v != f], [f for v, f in zip(viewer, firefox) if v != f])
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_canceled_press(self):
        # Task e747c: the page cancels the pointerdown or the mousedown of the owner's press. As in this
        # Firefox, a cancelled pointerdown is followed by no mousedown, mousemove or mouseup, neither
        # moves the focus, in the page or in the copy, and a field that keeps the focus fires its
        # change only when it loses it. The log is the one the page gives opened in this Firefox.
        from marionette_driver.by import By
        from marionette_driver.marionette import ActionSequence, Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        self.maxDiff = None
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        # (and task 0b2cd: what is selected in each document, and in the field whose mousedown is cancelled)
        focused = """const name = d => d.activeElement?.id || d.activeElement?.nodeName, inner = document.getElementById("frame").contentDocument;
            const picked = d => { const s = d.getSelection(); return s.isCollapsed ? "" : [s.toString(), s.anchorOffset, s.focusOffset].join(); };
            const field = document.getElementById("mvalue");
            return [name(document), name(inner), picked(document), picked(inner), field.value, field.selectionStart, field.selectionEnd]"""
        find = lambda name: browser.find_element(By.ID, name)

        def press(name, button=0, to=None):
            mouse = ActionSequence(browser, "pointer", "mouse", {"pointerType": "mouse"})
            mouse.pointer_move(0, 0, origin=find(name)).pointer_down(button)
            if to:
                mouse.pointer_move(0, 0, origin=find(to))
            mouse.pointer_up(button).perform()

        def typed(text):
            """Keys at whatever has the focus"""
            keys = ActionSequence(browser, "key", "keyboard")
            for c in text:
                keys.key_down(c).key_up(c)
            keys.perform()

        def quick(name):
            """A double click, with no wait for the page's answer between the clicks"""
            mouse = ActionSequence(browser, "pointer", "mouse", {"pointerType": "mouse"})
            mouse.pointer_move(0, 0, origin=find(name)).pointer_down(0).pointer_up(0).pointer_down(0).pointer_up(0).perform()

        def drag(name, start=-30, end=30, hold=0):
            """A drag in the text of an element, from `start` px from its middle to `end`; `hold`: ms the button
            is down before it moves, so that the page's answer to the press has come"""
            mouse = ActionSequence(browser, "pointer", "mouse", {"pointerType": "mouse"})
            mouse.pointer_move(start, 0, origin=find(name)).pointer_down(0)
            if hold:
                mouse.pause(hold)
            mouse.pointer_move((start + end) // 2, 0, origin=find(name)).pointer_move(end, 0, origin=find(name))
            if hold:
                mouse.pause(hold)
            mouse.pointer_up(0).perform()

        def framed(*args, act=press):
            browser.switch_to_frame(find("frame"))
            act(*args)
            browser.switch_to_parent_frame()

        clicks = lambda *names: [(name, lambda name=name: press(name)) for name in names]
        frames = lambda *names: [(name, lambda name=name: framed(name)) for name in names]
        steps = [("load", lambda: None)]
        # nothing has the focus, then a button, then a field
        steps += clicks("pdown", "mdown", "marea", "plain", "pdown", "mdown", "marea", "area", "field", "pdown", "mdown", "mfield")
        steps += [("pdown right", lambda: press("pdown", 2)), ("mdown right", lambda: press("mdown", 2)), ("pdown middle", lambda: press("pdown", 1)),
                  ("pdown to plain", lambda: press("pdown", 0, "plain")), ("plain to pdown", lambda: press("plain", 0, "pdown"))]
        # an edited field keeps its change until it loses the focus, and the keys after the press go to it
        steps += clicks("field") + [("typed a", lambda: typed("a"))] + clicks("mdown", "pdown") + [("typed b", lambda: typed("b"))]
        steps += clicks("mdown", "plain", "field", "mdown", "plain")
        steps += clicks("field") + [("typed c", lambda: typed("c"))] + clicks("mdown", "plain")
        # a press after which the page moves the focus itself, and a label, whose click moves it
        steps += clicks("area", "refocus", "refocus", "plain", "label", "plain", "mlabel", "field")
        steps += [("pdown twice", lambda: quick("pdown")), ("mdown twice", lambda: quick("mdown"))]
        # an editing host keeps its caret, also when the press was at text outside it
        steps += clicks("edit") + [("typed 1", lambda: typed("\ue0111"))] + clicks("marea") + [("typed 2", lambda: typed("2"))]
        steps += clicks("mdown") + [("typed 3", lambda: typed("3"))] + clicks("pdown") + [("typed 4", lambda: typed("4"))] + clicks("field")
        steps += frames("ffield", "fmdown", "fpdown", "fplain", "fmdown") + clicks("mdown", "field") + frames("fmdown", "fpdown", "fplain", "fmlabel") + clicks("plain") + frames("fmlabel") + clicks("plain")
        # (task 0b2cd) a cancelled press selects nothing, and what was selected stays so
        drags = lambda *names, hold=0: [(f"drag {name} {hold}", lambda name=name: drag(name, hold=hold)) for name in names]
        steps += drags("mtext", "ptext") + drags("text") + clicks("mtext", "ptext", "mdown") + drags("mtext", "ptext")
        steps += drags("mtext", "ptext", hold=300) + [("mtext twice", lambda: quick("mtext")), ("mtext right", lambda: press("mtext", 2))]
        steps += clicks("area") + drags("mtext", hold=300) + clicks("mtext") + drags("text", hold=300)
        # a press between two selections, too quick for the page's answer
        steps += [("mtext, then text", lambda: (press("mtext"), drag("text", -20, 40))), ("text twice", lambda: quick("text")), ("mtext", lambda: press("mtext"))]
        # a field keeps its caret and its selection, whether it has the focus or not
        steps += clicks("mvalue", "tomvalue") + [("typed end", lambda: typed("\ue010"))] + clicks("mvalue") + [("typed 5", lambda: typed("5"))]
        steps += drags("mvalue") + drags("mvalue", hold=300) + [("typed 6", lambda: typed("6"))] + clicks("field") + drags("mvalue") + clicks("tomvalue") + [("typed 7", lambda: typed("7"))]
        steps += clicks("edit") + drags("mtext", hold=300) + [("typed 8", lambda: typed("8"))]
        steps += [("drag ftext", lambda: framed("ftext", -20, 20, act=drag)), ("fmtext", lambda: framed("fmtext")),
                  ("drag fmtext", lambda: framed("fmtext", -20, 20, 300, act=drag))] + clicks("mtext")
        marks = lambda: re.findall(r"PRESS (.*)", log.read_text())
        try:
            browser.set_context("content")
            browser.navigate(f"http://localhost:{self.server.server_port}/canceled-press.html")
            self.until(lambda: browser.execute_script("return window.wrappedJSObject.seen.length") == 1)
            firefox, last = [], 1
            for name, act in steps:
                act()
                time.sleep(0.1)
                seen = browser.execute_script("return window.wrappedJSObject.seen")
                firefox.append((name, seen[last:], browser.execute_script(focused)))
                last = len(seen)

            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent').startswith("Connected"))
            browser.switch_to_frame(find("page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            self.until(lambda: marks() == ["ready"])
            viewer, last = [], 1
            for name, act in steps:
                expected = firefox[len(viewer)]
                act()
                try:
                    self.until(lambda: len(marks()) - last >= len(expected[1]) and browser.execute_script(focused) == expected[2], 1.5)
                except AssertionError:
                    pass
                # (nothing comes late, and the copy keeps its focus)
                time.sleep(0.2)
                seen = marks()
                viewer.append((name, seen[last:], browser.execute_script(focused)))
                last = len(seen)
            self.assertEqual(viewer, firefox)
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_canceled_press_frame(self):
        # Task 0b2cd: a press the page cancels in a frame of another site, which has a runtime of its own, or in
        # the page while a field of that frame has the focus. As in this Firefox, the field keeps the focus and
        # gets no blur, the keys go to it, and a press not cancelled takes the focus from it.
        from marionette_driver.by import By
        from marionette_driver.marionette import ActionSequence, Marionette
        import firefox_exit
        logs = self.root / "logs"
        self.maxDiff = None
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        find = lambda name: browser.find_element(By.ID, name)

        def inside(act, *args):
            browser.switch_to_frame(find("frame"))
            try:
                return act(*args)
            finally:
                browser.switch_to_parent_frame()

        def press(name, times=1):
            mouse = ActionSequence(browser, "pointer", "mouse", {"pointerType": "mouse"})
            mouse.pointer_move(0, 0, origin=find(name))
            for _ in range(times):
                mouse.pointer_down(0).pointer_up(0)
            mouse.perform()

        def typed(text):
            keys = ActionSequence(browser, "key", "keyboard")
            for c in text:
                keys.key_down(c).key_up(c)
            keys.perform()

        page = lambda *names: [(name, lambda name=name: press(name)) for name in names]
        frame = lambda *names: [("frame " + name, lambda name=name: inside(press, name)) for name in names]
        # (Marionette sends keys to the document it is in)
        keys = lambda text: [("typed " + text, lambda: typed(text))]
        frame_keys = lambda text: [("frame typed " + text, lambda: inside(typed, text))]
        steps = [("load", lambda: None)]
        steps += page("field") + frame("mdown", "pdown") + keys("a") + frame("mdown", "pdown") + keys("b") + frame("plain") + page("plain")
        steps += frame("field", "mdown") + page("mdown", "pdown") + frame_keys("c") + page("mdown") + frame_keys("d") + page("pdown", "plain")
        steps += page("field") + [("frame mdown twice", lambda: inside(press, "mdown", 2)), ("frame plain twice", lambda: inside(press, "plain", 2))]
        steps += page("field") + frame("field") + page("field") + frame("mdown", "field") + page("mdown", "field") + keys("e") + frame("pdown", "text") + page("plain")

        def state():
            focused = lambda: browser.execute_script("return document.activeElement.id || document.activeElement.nodeName")
            return focused(), inside(focused)

        try:
            browser.set_context("content")
            browser.navigate(f"http://localhost:{self.server.server_port}/canceled-press-frame.html")
            seen = lambda: browser.execute_script("return window.wrappedJSObject.seen")
            self.until(lambda: seen() == ["ready"])
            firefox, last = [], (1, 1)
            for name, act in steps:
                act()
                time.sleep(0.1)
                now = seen(), inside(seen)
                firefox.append((name, now[0][last[0]:], now[1][last[1]:], state()))
                last = len(now[0]), len(now[1])

            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent').startswith("Connected"))
            browser.switch_to_frame(find("page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))

            def marks():
                text = "".join(f.read_text() for f in logs.glob("demo*.log"))
                return re.findall(r"\bPRESS (.*)", text), re.findall(r"FRAMEPRESS (.*)", text)
            self.until(lambda: marks() == (["ready"], ["ready"]))
            viewer, last = [], (1, 1)
            for name, act in steps:
                expected = firefox[len(viewer)]
                act()
                try:
                    self.until(lambda: all(len(m) - n >= len(e) for m, n, e in zip(marks(), last, expected[1:3])) and state() == expected[3], 1.5)
                except AssertionError:
                    pass
                time.sleep(0.2)
                now = marks()
                viewer.append((name, now[0][last[0]:], now[1][last[1]:], state()))
                last = len(now[0]), len(now[1])
            self.assertEqual(viewer, firefox)
        except Exception:
            print("RUNTIME LOG", (logs / "demo.log").read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_canceled_focus_keys(self):
        # Task ff245 (B614): the page cancels the keydown of Tab, or of an arrow key at a radio. As in this
        # Firefox, the focus stays, in the page and in the copy, the next keys go there, and an edited field
        # fires its change only when it loses the focus. The log is the one the page gives opened in this Firefox.
        from marionette_driver.by import By
        from marionette_driver.marionette import ActionSequence, Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        self.maxDiff = None
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        state = """const name = d => d.activeElement?.id || d.activeElement?.nodeName, inner = document.getElementById("frame").contentDocument;
            return [name(document), name(inner), document.hasFocus(), [...document.querySelectorAll("[type=radio]"), ...inner.querySelectorAll("[type=radio]")].filter(r => r.checked).map(r => r.id)]"""
        find = lambda name: browser.find_element(By.ID, name)
        TAB, SHIFT, DOWN, UP, END = "\ue004", "\ue008", "\ue015", "\ue013", "\ue010"

        def press(name):
            ActionSequence(browser, "pointer", "mouse", {"pointerType": "mouse"}).pointer_move(0, 0, origin=find(name)).pointer_down(0).pointer_up(0).perform()

        def framed(name):
            browser.switch_to_frame(find("frame"))
            press(name)
            browser.switch_to_parent_frame()

        def typed(text, shift=False, hold=0):
            """Keys at whatever has the focus; `hold`: ms between a key's down and up, as a person's"""
            keys = ActionSequence(browser, "key", "keyboard")
            if shift:
                keys.key_down(SHIFT)
            for c in text:
                keys.key_down(c)
                if hold:
                    keys.pause(hold)
                keys.key_up(c)
            if shift:
                keys.key_up(SHIFT)
            keys.perform()

        at = lambda name: (name, lambda: press(name))
        inside = lambda name: (name, lambda: framed(name))
        keys = lambda name, *args, **kw: (name, lambda: typed(*args, **kw))
        tab, back, twice = keys("Tab", TAB), keys("Shift+Tab", TAB, shift=True), keys("Tab twice", TAB + TAB)
        leave, leave_back = keys("Tab out", TAB, hold=250), keys("Shift+Tab out", TAB, shift=True, hold=250)
        steps = [("load", lambda: None),
                 # nothing has the focus, then a field; a key held as long as a person holds it
                 tab, at("field"), tab, keys("a", "a"), tab, keys("b", "b"), back, twice, keys("held Tab", TAB, hold=120), keys("c", "c"), at("other"), tab, at("plain"), tab,
                 # the first and the last element: Tab would leave the page (and a keyup that comes before the
                 # copy has its focus back goes to the viewer)
                 at("first"), leave_back, keys("d", "d"), at("last"), leave, keys("e", "e"), at("plain"),
                 # radios, then the page's own focus moves
                 at("r1"), keys("Down", DOWN), keys("Up", UP), keys("Down twice", DOWN + DOWN), tab, keys("held Down", DOWN, hold=120), at("r2"), keys("Down", DOWN),
                 at("t1"), keys("held Down", DOWN, hold=120), tab, tab, keys("held Down", DOWN, hold=120), at("plain"),
                 # an editing host keeps its caret
                 at("edit"), keys("End 1", END + "1"), tab, keys("2", "2"), back, keys("3", "3"),
                 # in a frame, and out of it
                 inside("ffield"), tab, keys("f", "f"), back, keys("g", "g"), inside("f1"), keys("Down", DOWN), tab, inside("fother"), at("edit"), tab, keys("4", "4"),
                 # keys the page does not cancel move the focus as ever
                 at("plain"), keys("c", "c"), at("first"), tab, keys("h", "h"), tab, back, at("r1"), keys("Down", DOWN), at("plain"), keys("c", "c"), at("field"), tab, keys("i", "i"), at("plain")]
        marks = lambda: re.findall(r"KEY (.*)", log.read_text())
        try:
            browser.set_context("content")
            browser.navigate(f"http://localhost:{self.server.server_port}/canceled-focus-keys.html")
            self.until(lambda: browser.execute_script("return window.wrappedJSObject.seen.length") == 1)
            firefox, last = [], 1
            for name, act in steps:
                act()
                time.sleep(0.1)
                seen = browser.execute_script("return window.wrappedJSObject.seen")
                firefox.append((name, seen[last:], browser.execute_script(state)))
                last = len(seen)

            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent').startswith("Connected"))
            browser.switch_to_frame(find("page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            self.until(lambda: marks() == ["ready"])
            # (the copy has the window's focus, as the page opened in Firefox does)
            browser.execute_script("window.focus()")
            viewer, last = [], 1
            for name, act in steps:
                expected = firefox[len(viewer)]
                act()
                try:
                    self.until(lambda: len(marks()) - last >= len(expected[1]) and browser.execute_script(state) == expected[2], 1.5)
                except AssertionError:
                    pass
                # (nothing comes late, and the copy keeps its focus)
                time.sleep(0.2)
                seen = marks()
                viewer.append((name, seen[last:], browser.execute_script(state)))
                last = len(seen)
            self.assertEqual([(i, *step) for i, step in enumerate(viewer)], [(i, *step) for i, step in enumerate(firefox)])
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_closed_shadow(self):
        # Task 2f532 (B475): the copy shows closed shadow roots, made by script, by the parser, in
        # another one, in a frame and after the page loaded: each box is where the page has it, and
        # where this Firefox has it on the page itself. The owner clicks and types inside one.
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        self.maxDiff = None
        said = 'return JSON.parse(document.body.dataset.shown ?? "null")'
        # the boxes the copy has, through its shadow roots
        boxes = """const out = {};
            const visit = root => { for (const el of root.querySelectorAll("*")) {
              if (el.shadowRoot) visit(el.shadowRoot);
              if (!/^(div|b|p|input)$/.test(el.localName) || !el.id || el.id.startsWith("__mrt")) continue;
              const r = el.getBoundingClientRect();
              out[el.id] = [r.x, r.y, r.width, r.height, getComputedStyle(el).backgroundColor].join();
            } };
            visit(document); return out;"""
        inside = """const find = (root, id) => root.getElementById(id) || [...root.querySelectorAll("*")].map(el => el.shadowRoot && find(el.shadowRoot, id)).find(el => el);
            return find(document, arguments[0]) ?? null;"""
        find = lambda name: browser.execute_script(inside, script_args=(name,))
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()

        def ready():
            browser.switch_to_frame()
            if not browser.execute_script('return document.getElementById("status").textContent').startswith("Connected"):
                return False
            browser.switch_to_frame(browser.find_element("id", "page"))
            return browser.execute_script('return window.frameElement.style.pointerEvents === "auto"')

        def same(firefox):
            """The copy, the page in the runtime and the page in Firefox have the same boxes"""
            self.until(lambda: ready() and browser.execute_script(said) is not None and "in-parsed" in browser.execute_script(boxes))
            page = browser.execute_script(said)
            self.assertEqual(page.pop("hidden"), True)
            self.assertEqual(page, firefox)
            # (the page's script cannot reach the parser's closed root, to say where its box is; the
            # div in it is 60 by 14 at the top of its host)
            page["in-parsed"] = ",".join(page["parsed"].split(",")[:2] + ["60", "14", "rgb(0, 120, 0)"])
            try:
                self.until(lambda: browser.execute_script(boxes) == page)
            except AssertionError:
                pass
            self.assertEqual(browser.execute_script(boxes), page)

        try:
            browser.set_context("content")
            browser.navigate(f"http://localhost:{self.server.server_port}/closed-shadow.html")
            firefox = [browser.execute_script(said)]
            browser.find_element("id", "go").click()
            firefox.append(browser.execute_script(said))
            for shown in firefox:
                self.assertEqual(shown.pop("hidden"), True)

            browser.navigate(self.viewer_url)
            same(firefox[0])
            # (a frame's document, whose root is closed too)
            browser.switch_to_frame(browser.find_element("id", "frame"))
            self.until(lambda: browser.execute_script(boxes).get("in-frame") == "0,0,50,20,rgb(0, 0, 120)")
            ready()
            find("in-nested").click()
            # (the page's listener hears of the host only)
            self.until(lambda: "CLICK made made" in log.read_text())
            find("field").click()
            self.until(lambda: "FOCUS made field" in log.read_text())
            browser.find_element("css selector", "body").send_keys("ab")
            self.until(lambda: "INPUT ab" in log.read_text())
            browser.find_element("id", "go").click()
            self.until(lambda: "in-late" in (browser.execute_script(said) or {}))
            same(firefox[1])
            # a new copy of the changed page
            browser.navigate(self.viewer_url)
            same(firefox[1])
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_style_text(self):
        # Task 6279b (B477): the copy follows a <style> whose text node keeps its place while its data is
        # set, in the page and in a frame: other text, and the same text after script edited the rules.
        from marionette_driver.marionette import Marionette
        import firefox_exit
        plain = "rgba(0, 0, 0, 0)"
        want = [[f"rgb({n}, 0, 0)", back] for n, back in [(1, plain), (2, plain), (3, plain), (2, plain), (4, plain), (5, plain),
                                                           (7, plain), (6, "rgb(8, 0, 0)"), (0, plain)]]
        colors = 'const cs = getComputedStyle(document.getElementById("box")); return [cs.color, cs.backgroundColor];'
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        seen = [None]
        def page():
            browser.switch_to_frame()
            browser.switch_to_frame(browser.find_element("id", "page"))
        def shown(step):
            page()
            said = browser.execute_script('return document.getElementById("step").textContent')
            top = browser.execute_script(colors)
            browser.switch_to_frame(browser.find_element("id", "frame"))
            frame = browser.execute_script(colors)
            page()
            seen[0] = (said, top, frame)
            both = " ".join(want[step])
            return said == json.dumps([step, both, both], separators=(",", ":")) and top == frame == want[step]
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
            for step in range(len(want)):
                if step:
                    browser.find_element("id", "go").click()
                self.until(lambda: shown(step))
        except Exception:
            print("STEP", step, "want", want[step], "seen", seen[0]); raise
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_custom_validity(self):
        # Task 28298 (B498): the errors a page gives native controls with setCustomValidity() match
        # :invalid in the copy, with their messages, as in the page and as in the page opened in this
        # Firefox: at first, after changes and in a new copy. The copy's own Firefox knows the error
        # too, and must leave the submission, its invalid event included, to the page.
        from marionette_driver.marionette import Marionette
        from marionette_driver.keys import Keys
        import firefox_exit

        def logged():
            return "".join(p.read_text() for p in sorted((self.root / "logs").glob("demo*.log")))

        self.maxDiff = None
        lister = (HERE / "http-viewer" / "custom-validity.js").read_text() + "return matched(document)"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()

        def click(name):
            browser.find_element("id", name).click()

        def page(name):
            """What the page itself said it matched at `name`, or None"""
            found = re.findall(r"MATCHED " + name + r" (\{.*\})", logged())
            return json.loads(found[-1]) if found else None

        def ready():
            browser.switch_to_frame()
            if not browser.execute_script('return document.getElementById("status").textContent').startswith("Connected"):
                return False
            browser.switch_to_frame(browser.find_element("id", "page"))
            return browser.execute_script('return window.frameElement.style.pointerEvents === "auto"')

        def same(name):
            self.until(lambda: page(name) and ready(), 20)
            try:
                self.until(lambda: browser.execute_script(lister) == page(name))
            except AssertionError:
                pass
            self.assertEqual(browser.execute_script(lister), page(name), name)

        def events():
            return browser.execute_script('return document.getElementById("log").textContent').split()

        def submits(settled):
            """The events of a click at the submit button and of Enter, with an error and without"""
            seen = []
            for state in ("error", "clear"):
                click(state)
                for act in (lambda: click("submit"), lambda: browser.find_element("id", "field").send_keys(Keys.ENTER)):
                    before = len(events())
                    act()
                    settled(before)
                    seen.append(events()[before:])
            return seen

        def settled(before):
            self.until(lambda: len(events()) > before)
            time.sleep(0.3)  # (a second event would be one too many)

        try:
            browser.set_context("content")
            # (what Firefox itself gives)
            browser.navigate(f"http://localhost:{self.server.server_port}/custom-validity.html")
            firefox = {"first": browser.execute_script(lister)}
            for name, step in (("go", "changed"), ("message", "message")):
                click(name)
                firefox[step] = browser.execute_script(lister)
            firefox["submits"] = submits(settled)
            self.assertIn(":invalid", firefox["first"]["input"])
            self.assertEqual(firefox["submits"], [["invalid"], ["invalid"], ["submit"], ["submit"]])

            browser.navigate(self.viewer_url)
            same("first")
            self.assertEqual(page("first"), firefox["first"])
            for name, step in (("go", "changed"), ("message", "message")):
                click(name)
                same(step)
                self.assertEqual(page(step), firefox[step])
            browser.navigate(self.viewer_url)
            same("message")
            self.assertEqual(submits(settled), firefox["submits"])
        except Exception:
            print("RUNTIME LOG", logged()[-4000:]); raise
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_popovers(self):
        # Task 56a13 (B569): the page's open popovers are open in the copy too, in its Firefox's top
        # layer, and only those: the owner's click on a button, a click outside, Escape canceled by the
        # page or not, a popover the page refuses to open, one removed and put back, and a new copy.
        from marionette_driver.marionette import Marionette
        from marionette_driver.keys import Keys
        import firefox_exit

        def logged():
            return "".join(p.read_text() for p in sorted((self.root / "logs").glob("demo*.log")))

        # (what is open, and what is on top at the middle of each popover)
        state = """const shown = [...document.querySelectorAll(":popover-open")].map(e => e.id);
            return [shown, ["outer", "inner"].map(id => { const top = document.elementFromPoint(360, id === "outer" ? 50 : 110); return top && top.id; })]"""
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()

        def ready():
            browser.switch_to_frame()
            if not browser.execute_script('return document.getElementById("status").textContent').startswith("Connected"):
                return False
            browser.switch_to_frame(browser.find_element("id", "page"))
            return browser.execute_script('return window.frameElement.style.pointerEvents === "auto"')

        def expect(name, *shown):
            """Waits until the page and the copy have the popovers `shown` open, above all else"""
            want = [list(shown), [id if id in shown else "cover" for id in ("outer", "inner")]]
            page = lambda: ([json.loads(m) for m in re.findall(r"OPEN (\[.*?\])", logged())] or [[]])[-1]
            def seen():
                return [page(), browser.execute_script(state)]
            try:
                self.until(lambda: ready() and seen() == [want[0], want], 15)
            except AssertionError:
                self.assertEqual(seen(), [want[0], want], name)
            time.sleep(0.3)
            self.assertEqual(seen(), [want[0], want], name + ", a little later")

        click = lambda name: browser.find_element("id", name).click()
        def escape(canceled):
            before = logged().count("ESCAPE")
            browser.actions.sequence("key", "keyboard_id").send_keys(Keys.ESCAPE).perform()
            self.until(lambda: logged().count("ESCAPE") > before)
            self.assertIn(f"ESCAPE {canceled}", logged().splitlines()[-1] if canceled == "true" else logged())
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            expect("first")
            click("open"); expect("opened", "outer")
            click("more"); expect("the inner one", "outer", "inner")
            browser.navigate(self.viewer_url); expect("a new copy", "outer", "inner")
            click("text"); expect("a click inside", "outer", "inner")
            click("outside"); expect("a click outside")
            click("refused")
            self.until(lambda: "REFUSED" in logged())
            expect("refused by the page")
            click("keeps"); expect("opened by script", "outer")
            escape("true"); expect("Escape canceled", "outer")
            escape("false"); expect("Escape")
            click("remove"); expect("removed and put back")
            click("open"); expect("opened again", "outer")
            click("open"); expect("closed by its button")
        except Exception:
            print("RUNTIME LOG", logged()[-3000:]); raise
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_dialogs(self):
        # Task 35e9f (B642): the page's modal dialogs are modal in the copy too: above all else, with
        # their ::backdrop, the rest inert. Only the page closes them: at the owner's Escape, at a click
        # outside with closedby=any, or by script. The focus is the page's, and its events come once.
        from marionette_driver.marionette import Marionette
        from marionette_driver.keys import Keys
        import firefox_exit

        def logged():
            return "".join(p.read_text() for p in sorted((self.root / "logs").glob("demo*.log")))

        state = """const all = [...document.querySelectorAll("dialog")];
            const top = y => { const el = document.elementFromPoint(350, y); return el && el.id; };
            return [[all.filter(d => d.open).map(d => d.id + (d.matches(":modal") ? " modal" : "")).sort().reverse(), document.activeElement.id || "body"],
                [top(70), top(150)], all.every(d => d.getAttribute("closedby") === "none")]"""
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()

        def ready():
            browser.switch_to_frame()
            if not browser.execute_script('return document.getElementById("status").textContent').startswith("Connected"):
                return False
            browser.switch_to_frame(browser.find_element("id", "page"))
            return browser.execute_script('return window.frameElement.style.pointerEvents === "auto"')

        def expect(name, shown, focus, tops):
            """Waits until the page and the copy have the dialogs `shown` open and the focus at `focus`, and
            the copy has `tops` on top at the middle of each dialog's place"""
            want = [[shown, focus], [[shown, focus], tops, True]]
            def seen():
                return [([json.loads(m) for m in re.findall(r"STATE (\[\[.*?\],\".*?\"\])", logged())] or [None])[-1], browser.execute_script(state)]
            try:
                self.until(lambda: ready() and seen() == want, 15)
            except AssertionError:
                self.assertEqual(seen(), want, name)
            time.sleep(0.3)
            self.assertEqual(seen(), want, name + ", a little later")

        def press(x, y):
            browser.actions.sequence("pointer", "mouse", {"pointerType": "mouse"}).pointer_move(x, y).click().perform()
        def click(name):
            press(*{"modal": (70, 22), "any": (70, 52), "plain": (70, 82), "keeps": (70, 112), "moves": (70, 142), "unfocused": (70, 172), "outside": (70, 212)}[name])
        def escape():
            before = logged().count("ESCAPE")
            browser.actions.sequence("key", "keyboard_id").send_keys(Keys.ESCAPE).perform()
            self.until(lambda: logged().count("ESCAPE") > before)
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            covered = ["cover", "cover"]
            expect("first", [], "body", covered)
            click("modal"); expect("modal", ["outer modal"], "field", ["outer", "outer"])
            self.assertEqual(browser.execute_script('return getComputedStyle(document.getElementById("outer"), "::backdrop").backgroundColor'), "rgb(1, 2, 3)")
            # (the ::backdrop is the dialog's, and the dialog is not closed by a click there)
            before = logged().count("CLICK")
            click("any"); self.until(lambda: logged().count("CLICK") > before)
            self.assertEqual(re.findall(r"CLICK (\w+)", logged())[-1], "outer")
            expect("a click at an inert button", ["outer modal"], "outer", ["outer", "outer"])
            browser.navigate(self.viewer_url); expect("a new copy", ["outer modal"], "outer", ["outer", "outer"])
            browser.find_element("id", "more").click()
            expect("the inner one", ["outer modal", "inner modal"], "done", ["inner", "inner"])
            browser.find_element("id", "done").click()
            expect("closed by its button", ["outer modal"], "more", ["outer", "outer"])
            events = logged().count("EVENT blur more")
            escape(); expect("Escape", [], "modal", covered)
            self.assertEqual(logged().count("EVENT blur more"), events + 1)
            click("any"); expect("closedby=any", ["outer modal"], "field", ["outer", "outer"])
            click("outside"); expect("a click outside", [], "any", covered)
            click("plain"); expect("not modal", ["outer"], "field", covered)
            click("outside"); expect("a click outside one that is not modal", [], "body", covered)
            click("keeps"); expect("opened again", ["outer modal"], "field", ["outer", "outer"])
            escape(); expect("Escape canceled", ["outer modal"], "field", ["outer", "outer"])
            escape(); expect("Escape", [], "keeps", covered)
            click("moves"); expect("removed and put back", ["outer"], "body", covered)
            click("moves"); expect("closed", [], "moves", covered)
            click("unfocused"); expect("the focus taken away", ["outer modal"], "body", ["outer", "outer"])
            escape(); expect("Escape at last", [], "unfocused", covered)
        except Exception:
            print("RUNTIME LOG", logged()[-3000:]); raise
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_custom_states(self):
        # Task 825be (B474): the copy matches :defined, :state() and the validity pseudo-classes on
        # custom elements as the page does, and as the page opened in this Firefox does: at first,
        # after changes, in a new copy, after a label's click, and on a next page that defines none
        # of the names.
        from marionette_driver.marionette import Marionette
        import firefox_exit
        def logged():
            """The page's log, and the next page's"""
            return "".join(p.read_text() for p in sorted((self.root / "logs").glob("demo*.log")))

        self.maxDiff = None
        lister = (HERE / "http-viewer" / "custom-states.js").read_text() + "return matched(document)"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()

        def page(name):
            """What the page itself said it matched at `name`, or None"""
            found = re.findall(r"MATCHED " + name + r" (\{.*?\})", logged())
            return json.loads(found[-1]) if found else None

        def ready():
            browser.switch_to_frame()
            if not browser.execute_script('return document.getElementById("status").textContent').startswith("Connected"):
                return False
            browser.switch_to_frame(browser.find_element("id", "page"))
            return browser.execute_script('return window.frameElement.style.pointerEvents === "auto"')

        def same(name):
            self.until(lambda: page(name) and ready(), 20)
            try:
                self.until(lambda: browser.execute_script(lister) == page(name))
            except AssertionError:
                pass
            self.assertEqual(browser.execute_script(lister), page(name), name)

        try:
            browser.set_context("content")
            # (what Firefox itself gives)
            address = f"http://localhost:{self.server.server_port}/custom-states.html"
            browser.navigate(address)
            firefox = {"first": browser.execute_script(lister)}
            browser.find_element("id", "go").click()
            firefox["changed"] = browser.execute_script(lister)
            browser.navigate(address + "?second")
            firefox["second"] = browser.execute_script(lister)

            browser.navigate(self.viewer_url)
            same("first")
            self.assertEqual(page("first"), firefox["first"])
            browser.find_element("id", "label").click()
            self.until(lambda: "CLICK on" in logged())
            time.sleep(0.3)
            self.assertEqual(logged().count("CLICK on"), 1)
            browser.find_element("id", "go").click()
            same("changed")
            self.assertEqual(page("changed"), firefox["changed"])
            browser.navigate(self.viewer_url)
            same("changed")
            browser.find_element("id", "next").click()
            same("second")
            self.assertEqual(page("second"), firefox["second"])
        except Exception:
            print("RUNTIME LOG", logged()[-4000:]); raise
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_controls_restored(self):
        # Task 4b303 (B473): the owner fills in controls and reloads; the page has the values as it is
        # parsed, and the copy shows them, except the password's. (A select's choice does not reach
        # the runtime: GAPS B154.)
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        shown = """const $ = id => document.getElementById(id);
            return [$("text").value, $("secret").value, $("area").value, $("check").checked, $("r1").checked, $("r2").checked]"""

        def said(text):
            """Whether the viewer is connected and its copy's page says `text`"""
            browser.switch_to_frame()
            if not browser.execute_script('return document.getElementById("status").textContent').startswith("Connected"):
                return False
            browser.switch_to_frame(browser.find_element("id", "page"))
            return browser.execute_script('return window.frameElement.style.pointerEvents === "auto" && document.getElementById("says")?.textContent') == text

        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: said("load 1: d   false true false"), 20)
            for name, keys in (("text", "x"), ("secret", "s"), ("area", "a")):
                browser.find_element("id", name).send_keys(keys)
            browser.find_element("id", "check").click()
            browser.find_element("id", "r2").click()
            left = browser.execute_script(shown)
            self.assertEqual(left[1:], ["s", "a", True, False, True])
            self.assertIn(left[0], ("dx", "xd"))
            time.sleep(0.5)
            browser.find_element("id", "reload").click()
            self.until(lambda: said(f"load 2: {left[0]}  a true false true"), 20)
            self.until(lambda: browser.execute_script(shown) == [left[0], "", *left[2:]])
        except Exception:
            print("SHOWN", browser.execute_script(shown), "SAYS", browser.execute_script('return document.getElementById("says")?.textContent')); raise
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_page_focus(self):
        # Task 0f376 (B213): Instagram's reels. The page focuses its feed (a div with tabindex -1)
        # with focus({preventScroll: true}); the viewer's copy takes the focus, so ArrowDown sent to
        # the frame goes to the feed's keydown handler, which moves to the next item. The page's
        # focus() of a text field takes the owner's typing, and its blur() gives the focus back.
        from marionette_driver.marionette import Marionette
        from marionette_driver.keys import Keys
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        active = 'return document.activeElement.id || document.activeElement.localName'
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script(status).startswith("Connected"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            self.until(lambda: "FOCUSED feed" in log.read_text())
            self.until(lambda: browser.execute_script(active) == "feed")
            browser.find_element("css selector", "body").send_keys(Keys.ARROW_DOWN)
            self.until(lambda: "FEED 1" in log.read_text())
            self.assertIn("KEY ArrowDown feed true", log.read_text())
            self.until(lambda: browser.execute_script('return document.getElementById("feed").scrollTop') == 300)
            # The page cancelled the key: Firefox's own smooth scroll of the copy for it, when it
            # starts after the page's offset arrived, must not move the feed a second item (7932b)
            time.sleep(0.5)
            self.assertEqual(browser.execute_script('return document.getElementById("feed").scrollTop'), 300)
            self.assertNotIn("FEED 2", log.read_text())
            browser.find_element("id", "search").click()
            self.until(lambda: "ACTIVE q" in log.read_text())
            self.until(lambda: browser.execute_script(active) == "q")
            browser.find_element("css selector", "body").send_keys("ab")
            self.until(lambda: "INPUT ab" in log.read_text())
            browser.find_element("css selector", "body").send_keys(Keys.ENTER)
            self.until(lambda: "ACTIVE body" in log.read_text())
            self.until(lambda: browser.execute_script(active) == "body")
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_focus_fixup(self):
        # Task 7647b (B643): the page hides the element that has the owner's focus. Both the runtime
        # and the viewer's Firefox take the focus from it; the page gets the events once, and the
        # owner's next key at its body. The same in a frame. An element shown again takes the focus.
        from marionette_driver.marionette import Marionette
        from marionette_driver.keys import Keys
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        logged = lambda: re.findall(r"\b((?:FRAME )?(?:FOCUS|BLUR|FOCUSIN|FOCUSOUT|KEY) .*)", log.read_text())
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        active = 'return document.activeElement.id || document.activeElement.localName'
        press = lambda key: browser.actions.sequence("key", "keyboard_id").send_keys(key).perform()

        def step(act, end, want):
            """The page's log of `act`, which `end` ends, with no event more a little later"""
            before = len(logged())
            act()
            self.until(lambda: any(line.startswith(end) for line in logged()[before:]))
            time.sleep(0.5)
            self.assertEqual([line.strip() for line in logged()[before:]], want)

        lost = lambda id, at="": [f"{at}BLUR {id}", f"{at}FOCUSOUT {id}"]
        got = lambda id, at="": [f"{at}FOCUS {id}", f"{at}FOCUSIN {id}"]
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script(status).startswith("Connected"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            self.until(lambda: "LOADED" in log.read_text())
            click = lambda id: browser.find_element("id", id).click()
            step(lambda: click("q"), "FOCUSIN", got("q"))
            step(lambda: press(Keys.ENTER), "FOCUSOUT", ["KEY Enter q q", *lost("q")])
            self.assertEqual(browser.execute_script(active), "body")
            step(lambda: press("a"), "KEY", ["KEY a body body"])
            step(lambda: click("open"), "FOCUSIN q", [*got("open"), *lost("open"), *got("q")])
            self.assertEqual(browser.execute_script(active), "q")
            step(lambda: press("b"), "KEY", ["KEY b q q"])
            step(lambda: click("close"), "FOCUSOUT close", [*lost("q"), *got("close"), *lost("close")])
            step(lambda: press("c"), "KEY", ["KEY c body body"])
            browser.switch_to_frame(browser.find_element("id", "f"))
            step(lambda: click("fq"), "FRAME FOCUSIN", got("fq", "FRAME "))
            step(lambda: press(Keys.ENTER), "FRAME FOCUSOUT", ["FRAME KEY Enter fq fq", *lost("fq", "FRAME ")])
            step(lambda: press("d"), "FRAME KEY", ["FRAME KEY d body body"])
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)

    def canceled_scroll(self, own):
        # Task e8782 (B255): the page cancels ArrowDown, Space and PageDown at its document. The
        # viewer's Firefox scrolls the copy's document for each as the key's default before the page's
        # handler runs in the runtime; that scroll must not reach the page's window, nor stay in the
        # copy. With `own` the page moves 300 px per key itself: the copy follows that, and no more.
        from marionette_driver.marionette import Marionette
        from marionette_driver.keys import Keys
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        copy = 'return Math.round(window.scrollY)'
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script(status).startswith("Connected"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            # (the copy's frame takes the keys once the owner clicked in it)
            browser.find_element("id", "slides").click()
            for n, key in enumerate([Keys.ARROW_DOWN, Keys.SPACE, Keys.PAGE_DOWN], 1):
                browser.find_element("css selector", "body").send_keys(key)
                self.until(lambda: f"KEY {n} " in log.read_text())
                want = 300 * n if own else 0
                self.until(lambda: browser.execute_script(copy) == want)
                # Firefox's smooth key scroll lasts a few hundred ms; it may start after the page's
                # offset arrived (7932b). Both the copy and the page must stay where the page put them.
                time.sleep(0.8)
                self.assertEqual(browser.execute_script(copy), want)
                scrolls = [int(l.split()[-1]) for l in log.read_text().splitlines() if l.startswith("console: SCROLL ")]
                # (the key's first scroll can reach the page before the runtime's "kc" op reaches the
                # viewer: then the page sees it and the scroll back; DESIGN "Key scrolling the page cancels")
                self.assertEqual(scrolls[-1] if scrolls else 0, want, scrolls)
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_canceled_scroll(self):
        self.canceled_scroll(own=False)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_canceled_scroll_own(self):
        self.canceled_scroll(own=True)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_scroll_anchoring(self):
        # GAPS B429 (task f8bfa; Facebook's feed trims, task 247ec): the owner scrolled the copy, then
        # the page removes two 500 px posts above the visible part. The runtime's scroll anchoring
        # moves its offset by 1000 at once (scrollY right after the removal, as Firefox), and the
        # copy's Firefox anchors the copy too: both end at 2100, once (1100 would be the adjustment
        # applied twice), p6 keeps its top, and the page sees no other offset. The same for an
        # element scroll container (two 100 px items above, 450 -> 250).
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        copy = 'return [Math.round(scrollY), Math.round(document.getElementById("p6").getBoundingClientRect().top)]'
        box = 'const b = document.getElementById("box"); return [Math.round(b.scrollTop), Math.round(document.getElementById("a5").getBoundingClientRect().top - b.getBoundingClientRect().top)]'
        lines = lambda prefix: [l.split(prefix, 1)[1] for l in log.read_text().splitlines() if prefix in l]
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script(status).startswith("Connected"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            self.until(lambda: "ANCHOR_READY" in log.read_text())
            # the owner scrolls the copy; the page follows
            browser.execute_script('scrollTo(0, 3100)')
            self.until(lambda: lines("console: SCROLL ")[-1:] == ["3100"])
            browser.find_element("id", "trim").click()
            self.until(lambda: lines("console: TRIMMED "))
            self.assertEqual(lines("console: TRIM "), ["3100 -100 -> 2100 -100"])
            self.assertEqual(lines("console: TRIMMED "), ["2100 -100"])
            self.until(lambda: browser.execute_script(copy) == [2100, -100])
            # no second adjustment, in either, after the offsets went both ways
            time.sleep(1)
            self.assertEqual(browser.execute_script(copy), [2100, -100])
            self.assertEqual(lines("console: SCROLL "), ["3100", "2100"])
            # an element scroll container
            browser.execute_script('document.getElementById("box").scrollTop = 450')
            self.until(lambda: lines("console: BOXSCROLL ")[-1:] == ["450"])
            browser.find_element("id", "trimbox").click()
            self.until(lambda: lines("console: BOXTRIMMED "))
            self.assertEqual(lines("console: BOXTRIM "), ["450 50 -> 250 50"])
            self.assertEqual(lines("console: BOXTRIMMED "), ["250 50"])
            self.until(lambda: browser.execute_script(box) == [250, 50])
            time.sleep(1)
            self.assertEqual(browser.execute_script(box), [250, 50])
            self.assertEqual(lines("console: BOXSCROLL "), ["450", "250"])
            self.assertEqual(lines("console: SCROLL "), ["3100", "2100"])
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_scroll_anchoring_in_flight(self):
        # GAPS B433 (task bc1ac; Facebook's feed, task f3d22): the page is busy when the owner scrolls
        # the copy 400 px, then removes two 500 px posts above the visible part before that scroll
        # reaches the runtime. Firefox keeps both: 3100 + 400 - 1000 = 2500, p6's top after the step
        # (-500) kept. Before the fix the runtime's adjustment from 3100 (2100) overrode the copy, and
        # the owner's step was lost (p6 at -100). The same for an element scroll container
        # (450 + 100 - 200 = 350, a5 at -50).
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        copy = 'return [Math.round(scrollY), Math.round(document.getElementById("p6").getBoundingClientRect().top)]'
        box = 'const b = document.getElementById("box"); return [Math.round(b.scrollTop), Math.round(document.getElementById("a5").getBoundingClientRect().top - b.getBoundingClientRect().top)]'
        lines = lambda prefix: [l.split(prefix, 1)[1] for l in log.read_text().splitlines() if prefix in l]
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script(status).startswith("Connected"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            self.until(lambda: "ANCHOR_READY" in log.read_text())
            browser.execute_script('scrollTo(0, 3100)')
            self.until(lambda: lines("console: SCROLL ")[-1:] == ["3100"])
            browser.find_element("id", "trimlate").click()
            self.until(lambda: lines("console: LATE_START"))
            # the owner's step while the page is busy
            browser.execute_script('scrollTo(0, 3500)')
            self.assertEqual(browser.execute_script(copy), [3500, -500])
            self.until(lambda: lines("console: LATE_TRIM "))
            self.assertEqual(lines("console: LATE_TRIM "), ["3100 -> 2100"])
            self.until(lambda: lines("console: TOP ")[-1:] == ["2500 -500"] and browser.execute_script(copy) == [2500, -500])
            time.sleep(1)
            self.assertEqual(browser.execute_script(copy), [2500, -500])
            self.assertEqual(lines("console: TOP ")[-1:], ["2500 -500"])
            # an element scroll container
            browser.execute_script('document.getElementById("box").scrollTop = 450')
            self.until(lambda: lines("console: BOXSCROLL ")[-1:] == ["450"])
            browser.find_element("id", "trimboxlate").click()
            self.until(lambda: lines("console: BOXLATE_START"))
            browser.execute_script('document.getElementById("box").scrollTop = 550')
            self.assertEqual(browser.execute_script(box), [550, -50])
            self.until(lambda: lines("console: BOXLATE_TRIM "))
            self.assertEqual(lines("console: BOXLATE_TRIM "), ["450 -> 250"])
            self.until(lambda: lines("console: BOXTOP ")[-1:] == ["350 -50"] and browser.execute_script(box) == [350, -50])
            time.sleep(1)
            self.assertEqual(browser.execute_script(box), [350, -50])
            self.assertEqual(lines("console: BOXTOP ")[-1:], ["350 -50"])
            self.assertEqual(browser.execute_script(copy), [2500, -500])
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_scroll_anchoring_clamp(self):
        # GAPS B532 (task c715e): content below is removed while the owner is at the end. The runtime
        # and the copy's Firefox both move back to the new end, once. Then the page is busy while the
        # owner scrolls up to an offset within the new range, and removes more: the limit is not added
        # to the owner's offset as an anchoring adjustment is, so it stays. The same for an element
        # scroll container (12 rows of 100 px in 300: 900 -> 700, then 200 stays).
        from marionette_driver.marionette import Marionette
        import firefox_exit
        log = self.root / "logs" / "demo.log"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        status = 'return document.getElementById("status").textContent'
        copy = 'return Math.round(scrollY)'
        box = 'return Math.round(document.getElementById("box").scrollTop)'
        lines = lambda prefix: [l.split(prefix, 1)[1] for l in log.read_text().splitlines() if prefix in l]
        def settled(script, y):
            self.until(lambda: browser.execute_script(script) == y)
            time.sleep(1)
            self.assertEqual(browser.execute_script(script), y)
        try:
            browser.set_context("content"); browser.navigate(self.viewer_url)
            self.until(lambda: browser.execute_script(status).startswith("Connected"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            self.until(lambda: browser.execute_script('return window.frameElement.style.pointerEvents === "auto"'))
            self.until(lambda: "ANCHOR_READY" in log.read_text())
            browser.execute_script('scrollTo(0, 99999)')
            start = browser.execute_script(copy)
            self.until(lambda: lines("console: SCROLL ")[-1:] == [str(start)])
            browser.find_element("id", "cut").click()
            self.until(lambda: lines("console: END "))
            end = int(lines("console: END ")[0])
            self.assertEqual(end, start - 1000)
            self.assertEqual(lines("console: CUT "), [f"{start} -> {end}"])
            settled(copy, end)
            self.assertEqual(lines("console: SCROLL "), [str(start), str(end)])
            browser.find_element("id", "cutlate").click()
            self.until(lambda: lines("console: CUTLATE_START"))
            browser.execute_script('scrollTo(0, 2000)')
            self.until(lambda: lines("console: LATE_CUT "))
            self.assertEqual(lines("console: LATE_CUT "), [f"{end} -> {end - 1000}"])
            self.until(lambda: lines("console: SCROLL ")[-1:] == ["2000"])
            settled(copy, 2000)
            self.assertEqual(lines("console: SCROLL ")[-1:], ["2000"])
            # an element scroll container
            browser.execute_script('document.getElementById("box").scrollTop = 9999')
            self.until(lambda: lines("console: BOXSCROLL ")[-1:] == ["900"])
            browser.find_element("id", "cutbox").click()
            self.until(lambda: lines("console: BOXCUT "))
            self.assertEqual(lines("console: BOXCUT "), ["900 -> 700"])
            settled(box, 700)
            self.assertEqual(lines("console: BOXSCROLL "), ["900", "700"])
            browser.find_element("id", "cutboxlate").click()
            self.until(lambda: lines("console: BOXCUTLATE_START"))
            browser.execute_script('document.getElementById("box").scrollTop = 200')
            self.until(lambda: lines("console: BOXLATE_CUT "))
            self.assertEqual(lines("console: BOXLATE_CUT "), ["700 -> 500"])
            self.until(lambda: lines("console: BOXSCROLL ")[-1:] == ["200"])
            settled(box, 200)
            self.assertEqual(lines("console: BOXSCROLL ")[-1:], ["200"])
        except Exception:
            print("RUNTIME LOG", log.read_text()[-4000:]); raise
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual((result["exit"], result["js_errors"]), (0, 0), result)

    # ---- navigation (DESIGN "Top-level navigation in the HTTP viewer") ----

    def document(self, viewport=(800, 600)):
        """Attach to the runtime's current document: (session, its last sequence number, its
        elements' specs by id)"""
        session, batches = self.snapshot(viewport)
        seq = batches[-1]["seq"]
        self.call("input", {"session": session, "ack": seq, "events": []})
        return session, seq, {dict(s.get("a", [])).get("id"): s for s in self.specs(batches).values() if "n" in s}

    @staticmethod
    def text(spec):
        return "".join(c["t"] if "t" in c else Runtime.text(c) for c in spec.get("c", []) if isinstance(c, dict))

    def info(self, elements):
        return json.loads(self.text(elements["info"]))

    def send_input(self, session, seq, el, kind="click", task=1, **extra):
        iface = {"click": "MouseEvent", "keypress": "KeyboardEvent", "input": "InputEvent"}[kind]
        ev = {"type": kind, "iface": iface, "target": el["i"], "active": el["i"], "task": task, "bubbles": True,
              "cancelable": kind != "input", "composed": True, "fields": extra.pop("fields", {"button": 0} if kind == "click" else {})}
        ev.update(extra)
        self.call("input", {"session": session, "ack": seq, "events": [ev]})

    def navigated(self, session, timeout=30):
        """Wait until a navigation replaced `session`'s document, then attach to the new one"""
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            try:
                self.call("poll?session=" + session + "&after=999999")
            except HTTPError as e:
                message = json.load(e)["error"]
                e.close()
                self.assertTrue(message.startswith("Document replaced by a navigation"), message)
                return self.document()
        self.fail("no navigation; driver log: " + (self.root / "driver.log").read_text()[-3000:])

    def notice(self, session, seq, contains, timeout=15):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            reply = self.call("poll?session=" + session + "&after=" + str(seq))
            if contains in (reply.get("notice") or {}).get("text", ""):
                return reply["notice"]["text"]
        self.fail("no notice containing " + contains)

    def batches_until(self, session, seq, op, timeout=15):
        """Poll until a batch after `seq` has `op`; return the batches after `seq`

        The runtime completes a toolbar command in a task of its own, so an earlier batch or a
        notice can come first."""
        end = time.monotonic() + timeout
        seen = []
        while time.monotonic() < end:
            seen = self.call(f"poll?session={session}&after={seq}")["batches"]
            if any(op in batch["ops"] for batch in seen):
                return seen
            time.sleep(0.05)
        self.fail(f"no {op} after {seq}; the last poll's batches: {seen}")

    @staticmethod
    def children(pid):
        """The names of a process's child processes"""
        out = []
        for d in os.listdir("/proc"):
            try:
                with open(f"/proc/{d}/stat") as f:
                    stat = f.read()
            except (OSError, ValueError):
                continue
            name, rest = stat[stat.index("(") + 1:stat.rindex(")")], stat[stat.rindex(")") + 2:].split()
            if d.isdigit() and int(rest[1]) == pid and rest[0] != "Z":
                out.append(name)
        return out

    def requests_for(self, step):
        return [r for r in self.nav_requests if f"step={step}" in r["path"]]

    def test_fragment_scroll(self):
        pid = self.call("runtimes")[0]["pid"]
        session, batches = self.snapshot()
        self.assertEqual([op[3] for b in batches for op in b["ops"] if op[0] == "scroll"], [1200])
        task = 0

        def state():
            return json.loads(self.text(self.document()[2]["state"]))

        def click(name):
            nonlocal task
            session, seq, elements = self.document()
            task += 1
            self.send_input(session, seq, elements[name], task=task)

        def at(y):
            self.until(lambda: state()["y"] == y)

        click("encoded"); at(1600)
        self.assertEqual(state(), {"y": 1600, "hash": "#caf%C3%A9", "length": 2, "hashes": 1})
        click("reset"); at(300)
        click("encoded"); at(1600)
        self.assertEqual((state()["length"], state()["hashes"]), (2, 1))
        click("named"); at(2000)
        click("literal"); at(2400)
        click("missing")
        self.until(lambda: state()["hash"] == "#missing")
        self.assertEqual(state()["y"], 2400)
        click("cancel"); click("report")
        self.assertEqual(state()["hash"], "#missing")
        click("top"); at(0)
        click("assign"); at(2000)
        click("replace"); at(1200)
        self.assertEqual(state()["length"], 7)
        click("reset"); at(300)
        click("back"); at(0)
        click("forward"); at(300)
        click("push"); click("report")
        self.until(lambda: state()["hash"] == "#caf%C3%A9")
        self.assertEqual(state()["y"], 300, "pushState must not scroll to a fragment")
        click("assign"); at(2000)
        click("empty"); at(0)
        click("manual"); click("back"); click("report")
        self.until(lambda: state()["hash"] == "#legacy")
        self.assertEqual(state()["y"], 0, "manual restoration must leave scroll unchanged")
        self.assertEqual(self.call("runtimes")[0]["pid"], pid)
        self.call("stop", {}); self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(result["js_errors"], 0, result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_fragment_scroll(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        try:
            browser.set_context("content")
            # Establish the same target positions in an ordinary reference document.
            browser.navigate(f"http://localhost:{self.server.server_port}/fragment-scroll.html#initial")
            self.until(lambda: browser.execute_script('return scrollY') == 1200)
            for name, y in (("encoded", 1600), ("reset", 300), ("encoded", 1600), ("named", 2000), ("literal", 2400)):
                browser.find_element("id", name).click()
                self.until(lambda: browser.execute_script('return scrollY') == y)

            def at(y):
                self.until(lambda: browser.execute_script('return scrollY') == y)
                browser.switch_to_frame()
                self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
                browser.switch_to_frame(browser.find_element("id", "page"))

            for turn in range(2):
                browser.navigate(self.viewer_url)
                self.until(lambda: browser.execute_script('return document.getElementById("status").textContent.startsWith("Connected")'))
                browser.switch_to_frame(browser.find_element("id", "page"))
                at(1200 if turn == 0 else 2000)
                if turn == 0:
                    browser.find_element("id", "encoded").click()
                    at(1600)
                    browser.find_element("id", "reset").click()
                    at(300)
                    browser.find_element("id", "encoded").click()
                    at(1600)
                    browser.find_element("id", "named").click()
                    at(2000)
                browser.switch_to_frame()
        finally:
            firefox_exit.close(browser)

    # (task f2ecb) view transitions between documents: the cases of page-transition.html by test. (task ca4e1) The
    # Navigation API: those of navigation-api.html
    TRANSITION_CASES = {
        "test_page_transition_navigations": ["push", "replace", "link", "form", "reload", "back", "cross-origin", "redirect", "redirect-cross"],
        "test_page_transition_rules": ["types", "old-out", "new-out", "last-rule", "media", "script-rule", "rule-in-swap", "rule-in-reveal"],
        "test_page_transition_skips": ["skip-in-swap", "skip-in-reveal", "duplicate-old", "duplicate-new", "name-in-swap", "active-old", "active-new"],
        "test_page_transition_frames": ["frame", "frame-src", "frame-reload", "frame-site", "frame-blank"],
        "test_navigation_api_navigations": ["push", "replace", "link", "form", "navigate", "navigate-replace", "reload"],
        "test_navigation_api_traversals": ["back", "forward", "traverse-to", "cut", "cross-back"],
        "test_navigation_api_leaving": ["prevented", "beforeunload", "unload", "swap-state", "cross-origin", "redirect", "redirect-cross"],
    }

    def page_transitions(self):
        """The pages' logs are Firefox's (page-transition.firefox.txt or navigation-api.firefox.txt), case by case."""
        self.assertTrue(self.transitions.done.wait(60), self.transitions.text(self.TRANSITION_CASES[self._testMethodName]))
        expected = "".join("== " + part for part in self.transitions.page.with_suffix(".firefox.txt").read_text().split("== ")
                           if part.split("\n")[0] in self.TRANSITION_CASES[self._testMethodName])
        cases = [name for name in self.transitions.cases() if name in self.TRANSITION_CASES[self._testMethodName]]
        self.maxDiff = None
        self.assertEqual(self.transitions.text(cases), expected)

    test_page_transition_navigations = test_page_transition_rules = page_transitions
    test_page_transition_skips = test_page_transition_frames = page_transitions
    test_navigation_api_navigations = test_navigation_api_traversals = test_navigation_api_leaving = page_transitions

    def test_navigation(self):
        port = self.server.server_port
        local, other = f"http://localhost:{port}", f"http://127.0.0.1:{port}"
        pid = self.call("runtimes")[0]["pid"]
        a, seq, el = self.document()
        # in the document: a fragment link (an entry of its own), a click the page cancels
        self.send_input(a, seq, el["frag"])
        self.send_input(a, seq, el["cancelled"], task=2)
        self.until(lambda: (lambda d: self.text(d[2]["hashes"]) == "#part" and self.text(d[2]["state"]) == "cancelled click stayed")(self.document()))
        a, seq, el = self.document()
        # refused and failed ones keep the document and say why
        for name, says in (("broken", "failed"), ("nocontent", "HTTP 204"), ("json", "application/json")):
            self.send_input(a, seq, el[name])
            self.notice(a, seq, says)
        self.assertEqual(self.call("runtimes")[0]["pid"], pid)
        self.assertFalse(self.requests_for("cancelled"))
        self.send_input(a, seq, el["increment"], task=3)
        self.until(lambda: self.text(self.document()[2]["count"]) == "1")
        # a same-origin link: a new runtime
        a, seq, el = self.document()
        self.send_input(a, seq, el["same"])
        b, seq, el = self.navigated(a)
        same = self.call("runtimes")[0]
        self.assertNotEqual(same["pid"], pid)
        self.assertEqual(same["url"], f"{local}/nav-echo?step=same")
        self.assertEqual(self.info(el), {"href": f"{local}/nav-echo?step=same", "referrer": f"{local}/nav-start", "length": 3,
                                         "ss": "start", "type": 0, "origin": local})
        r = self.requests_for("same")[-1]
        self.assertEqual((r["Sec-Fetch-Dest"], r["Sec-Fetch-Mode"], r["Sec-Fetch-Site"], r["Sec-Fetch-User"], r["Upgrade-Insecure-Requests"]),
                         ("document", "navigate", "same-origin", "?1", "1"))
        self.assertIn("strict=1", r["Cookie"])
        self.assertIn("lax=1", r["Cookie"])
        self.assertTrue(r["Accept"].startswith("text/html"))
        # the old session's input is refused
        with self.assertRaises(HTTPError) as error:
            self.call("input", {"session": a, "ack": 0, "events": []})
        self.assertEqual(error.exception.code, 409)
        error.exception.close()
        # a script's assign to another origin (in an input task: the user's)
        self.send_input(b, seq, el["cross"])
        c, seq, el = self.navigated(b)
        self.assertEqual(self.info(el), {"href": f"{other}/nav-echo?step=cross", "referrer": f"{local}/", "length": 4,
                                         "ss": None, "type": 0, "origin": other})
        r = self.requests_for("cross")[-1]
        self.assertEqual((r["host"], r["Sec-Fetch-Site"], r["Sec-Fetch-User"], r["Cookie"]), (f"127.0.0.1:{port}", "cross-site", "?1", None))
        # a cross-site link back: Lax cookies, not Strict ones
        self.send_input(c, seq, el["sameSite"])
        d, seq, el = self.navigated(c)
        self.assertEqual(self.info(el)["length"], 5)
        r = self.requests_for("lax")[-1]
        self.assertEqual((r["Sec-Fetch-Site"], "lax=1" in r["Cookie"], "strict=1" in r["Cookie"]), ("cross-site", True, False))
        # back: the earlier document's URL loaded again, with its first load's referrer
        self.send_input(d, seq, el["back"])
        e, seq, el = self.navigated(d)
        self.assertEqual(self.info(el), {"href": f"{other}/nav-echo?step=cross", "referrer": f"{local}/", "length": 5,
                                         "ss": "+cross", "type": 2, "origin": other})
        # a cross-site POST form: neither SameSite kind
        self.send_input(e, seq, el["submit"])
        f, seq, el = self.navigated(e)
        self.assertEqual(self.info(el)["length"], 5)
        self.assertEqual(self.info(el)["ss"], "start+same+lax")
        r = self.requests_for("post")[-1]
        self.assertEqual((r["method"], r["body"], r["Content-Type"], r["Origin"], r["Sec-Fetch-Site"]),
                         ("POST", "a=1&b=x+y%0D%0Az&r=&s=go", "application/x-www-form-urlencoded", other, "cross-site"))
        self.assertNotIn("lax=1", r["Cookie"] or "")
        self.assertNotIn("strict=1", r["Cookie"] or "")
        # replace through a redirect, then reload: the entry count stays
        self.send_input(f, seq, el["replace"])
        g, seq, el = self.navigated(f)
        self.assertEqual(self.info(el)["href"], f"{local}/nav-echo?step=redirected")
        self.assertEqual(self.info(el)["length"], 5)
        self.assertTrue(any(x["path"].startswith("/nav-redirect") for x in self.nav_requests))
        self.send_input(g, seq, el["reload"])
        h, seq, el = self.navigated(g)
        self.assertEqual((self.info(el)["type"], self.info(el)["length"], self.info(el)["href"]), (1, 5, f"{local}/nav-echo?step=redirected"))
        # the old documents' runtimes and API processes are gone: one runtime, and the API process of
        # the one site the last document used
        children = self.children(self.proc.pid)
        self.assertEqual(sorted(children), ["mrt-api", "realsite"], children)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["exit"], 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertFalse(result["unsupported_ops"], result)
        self.assertEqual(result["viewer"]["navigations"], 7, result["navigations"])
        self.assertEqual(result["final_url"], f"{local}/nav-echo?step=redirected")
        kinds = [n.get("refused") or ("error" if "error" in n else n["how"]) for n in result["navigations"]]
        self.assertEqual(kinds, ["error", "error", "error", "push", "push", "push", "traverse", "push", "replace", "reload"])
        self.assertEqual(len({n["pid"] for n in result["navigations"] if "pid" in n}), 7)
        # (task b8ab4) every committed document came by the route MRT_DIRECT_DOCUMENT selects
        route = "file" if os.environ.get("MRT_DIRECT_DOCUMENT") == "0" else "held"
        self.assertEqual({n["document"]["route"] for n in result["navigations"] if "pid" in n}, {route})
        # (task 4df38) the first document too
        self.assertEqual(result["document_route"], route)

    # ---- top-level windows (DESIGN "Top-level windows in the HTTP viewer", GAPS B188) ----

    def window_states(self, session, seq, done, timeout=40):
        """Poll the opener's session until `done(windows by number)` holds; the windows' states"""
        seen = {}
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            reply = self.call(f"poll?session={session}&after={seq}")
            for w in reply.get("windows", []):
                seen[w["id"]] = w
            if done(seen):
                return seen
        self.fail(f"windows: {seen}; driver log: " + (self.root / "driver.log").read_text()[-3000:])

    def in_window(self, viewer_url):
        """Talk to another window's service from now on (call, document, ...); the old one's origin and token"""
        old = (self.origin, self.token)
        parsed = urlsplit(viewer_url)
        self.origin, self.token = f"{parsed.scheme}://{parsed.netloc}", parse_qs(parsed.query)["token"][0]
        return old

    def click_through(self, *buttons):
        """Click each of `buttons` in the window that the one before opened, the first in this page. Each is
        (its id, what the URL of the window it opens has in it, wait(): until that window can be used)"""
        old = (self.origin, self.token)
        try:
            for i, (name, url, wait) in enumerate(buttons):
                a, seq, el = self.document()
                self.send_input(a, seq, el[name])
                wait()
                if i < len(buttons) - 1:
                    opened = lambda ws: [w for w in ws.values() if w["state"] == "ready" and url in (w.get("url") or "")]
                    self.in_window(opened(self.window_states(a, seq, lambda ws: bool(opened(ws))))[0]["viewer"])
        finally:
            self.origin, self.token = old

    def window_info(self, viewer_url, ready=lambda info: True):
        """A window's document's info (nav-win-child.html), once `ready(info)` holds"""
        old = self.in_window(viewer_url)
        try:
            end = time.monotonic() + 20
            while True:
                try:
                    session, seq, el = self.document()
                except HTTPError as e:
                    # (the window navigated just after the attach, which ended the session)
                    if e.code != 409 or time.monotonic() > end:
                        raise
                    continue
                info = self.info(el)
                if ready(info) or time.monotonic() > end:
                    return info, (session, seq, el)
                time.sleep(0.2)
        finally:
            self.origin, self.token = old

    def opener_log(self, done, timeout=20):
        end = time.monotonic() + timeout
        while True:
            log = json.loads(self.text(self.document()[2]["log"]))
            if done(log) or time.monotonic() > end:
                return log
            time.sleep(0.2)

    def encoded_attributes(self):
        """nav-encoded's copy: (session, sequence number, elements), and the URLs it loads"""
        a, seq, el = self.document()
        attrs = {k: dict(el[k]["a"]) for k in ("sheet", "img", "set", "link")}
        return (a, seq, el), attrs

    def test_encoded_urls(self):
        """Task dd4fa (GAPS B482): a page in windows-1252 has its URLs' queries sent in that encoding, by
        its copy in the viewer (a UTF-8 document), by a link and by window.open"""
        (a, seq, el), attrs = self.encoded_attributes()
        self.assertEqual((attrs["sheet"]["href"], attrs["img"]["src"], attrs["set"]["srcset"]),
                         ("/nav-encoded-res?sheet=%E9", "/nav-encoded-res?img=%E9", "/nav-encoded-res?one=%E9 1x, /nav-encoded-res?two=%E9 2x"))
        self.send_input(a, seq, el["open"])
        self.window_states(a, seq, lambda ws: any(w["state"] == "ready" for w in ws.values()))
        self.assertEqual(self.requests_for("open")[-1]["path"], "/nav-win-child?step=open&q=%E9")
        a, seq, el = self.document()
        self.send_input(a, seq, el["link"], task=2)
        self.navigated(a)
        self.assertEqual(self.requests_for("link")[-1]["path"], "/nav-win-child?step=link&q=%E9")
        self.assertIn("/nav-encoded-res?sheet=%E9", [r["path"] for r in self.nav_requests])

    def test_proxy_resources_encoded_urls(self):
        """Task dd4fa (GAPS B482), with VIEWER_PROXY_RESOURCES=1: the service is asked for the same URLs"""
        _, attrs = self.encoded_attributes()
        page = f"http://localhost:{self.server.server_port}/nav-encoded-res?"
        one, two = [c.strip().split(" ")[0] for c in attrs["set"]["srcset"].split(",")]
        self.assertEqual([self.proxied(u)["u"] for u in (attrs["sheet"]["href"], attrs["img"]["src"], one, two)],
                         [page + "sheet=%E9", page + "img=%E9", page + "one=%E9", page + "two=%E9"])

    def test_windows_denied(self):
        """Task 8302b467: a window of another site that window.open opened denies its opener all but the
        cross-origin properties, by get and `in`: also what an ordinary object inherits, and symbols"""
        a, seq, el = self.document()
        self.send_input(a, seq, el["denied"])
        log = self.opener_log(lambda log: any("denied" in e for e in log))
        found = [e for e in log if "denied" in e]
        self.assertEqual(len(found), 1, log)
        self.assertEqual(found[0]["denied"], {name: ["SecurityError", "SecurityError"] for name in (
            "foo", "document", "toString", "valueOf", "constructor", "hasOwnProperty",
            "Symbol(Symbol.iterator)", "Symbol(Symbol.toPrimitive)", "Symbol(own)")})
        self.assertEqual(found[0]["allowed"], {
            "postMessage": ["function", "true"], "closed": ["boolean", "true"], "location": ["object", "true"],
            "then": ["undefined", "true"], "Symbol(Symbol.toStringTag)": ["undefined", "true"],
            "Symbol(Symbol.hasInstance)": ["undefined", "true"]})
        # (task 8a53ff12) a frame of the opener's origin that uses the window: each error is of the frame's
        # realm, and a relative URL is resolved for its document, which is the referrer (as in Firefox 162)
        log = self.opener_log(lambda log: any("frame" in e for e in log))
        self.assertEqual([e["frame"] for e in log if "frame" in e], [{
            **dict.fromkeys(("get", "set", "in", "symbol", "locationGet"), "SecurityError"),
            **dict.fromkeys(("badLocation", "badHref", "badReplace", "badTarget"), "SyntaxError"),
            "badData": "DataCloneError", "goodMessage": "no error"}])
        # (task 43f2bc1d) the source of the frame's message is the frame, which the window finds among its
        # opener's; its answer reaches the frame, from the window that the frame knows as parent.w
        log = self.opener_log(lambda log: any("reply" in e for e in log))
        self.assertEqual([e for e in log if "reply" in e], [{
            "reply": {"fromFrame": True, "length": 1, "named": True, "in": True, "past": True, "other": True, "ends": True, "inner": 0,
                      "parent": True, "top": True, "self": True, "navigate": True},
            "fromWindow": True, "origin": f"http://127.0.0.1:{self.server.server_port}", "goodLocation": "no error"}])
        self.assertNotIn("from the frame", [e.get("data") for e in log])
        self.until(lambda: self.requests_for("relative"))
        r = self.requests_for("relative")[-1]
        self.assertEqual((r["path"], r["Referer"]), ("/nav-win-child?step=relative", f"http://localhost:{self.server.server_port}/nav-win-frame"))

    def test_windows_of_far_frames(self):
        """Task 396c7482: a frame of a third site, in a runtime of its own, uses the windows of another tab:
        the source of a message from there and top.opener, until the page gives that up. Each document of
        nav-win-far.html reports what it saw; Firefox 162 gives the same reports"""
        port = self.server.server_port
        far = http.server.ThreadingHTTPServer(("127.0.0.2", port), self.server.RequestHandlerClass)
        self.addCleanup(far.server_close)
        self.addCleanup(far.shutdown)
        threading.Thread(target=far.serve_forever, daemon=True).start()
        self.until(lambda: self.requests_for("page-frame"))
        a, seq, el = self.document()
        self.send_input(a, seq, el["open"])
        reports = lambda: [json.loads(parse_qs(urlsplit(r["path"]).query)["entry"][0]) for r in self.requests_for("report")]
        end = time.monotonic() + 40
        while time.monotonic() < end and not any(r.get("closed") is True for r in reports()):
            time.sleep(0.1)
        window, third = (f"http://{host}:{port}" for host in ("127.0.0.1", "127.0.0.2"))
        expected = [
            {"at": "page-frame", "got": "from the window", "origin": window, "source": "function", "length": 1, "top": True, "parent": True,
             "closed": False, "denied": "SecurityError", "topOpener": None},
            {"at": "window", "got": "from the page's frame", "origin": third, "fromFrame": True},
            {"at": "window-frame", "got": "to the window's frame", "origin": third, "opener": "function", "same": True, "length": 1,
             "fromFrame": True, "parent": True, "denied": "SecurityError", "navigates": "SecurityError"},
            {"at": "page", "got": "from the window's frame", "origin": third, "fromFrame": True},
            {"at": "page-frame", "got": "from the window's frame", "origin": third, "fromFrame": True},
            {"at": "page-frame", "got": "navigate", "navigates": True},
            {"at": "moved", "opener": "function", "referrer": f"{third}/nav-win-far?step=page-frame"},
            {"at": "moved", "got": "disown", "opener": None},
            {"at": "moved-frame", "got": "disowned", "opener": "function", "topOpener": None},
            {"at": "page", "got": "after disowning", "origin": window, "fromFrame": True},
            {"at": "page-frame", "got": "moved", "fromWindow": True, "length": 1},
            {"at": "page-frame", "closed": True}]
        order = lambda entries: sorted(json.dumps(e, sort_keys=True) for e in entries)
        self.assertEqual(order(reports()), order(expected))
        self.assertEqual(self.requests_for("refused"), [])

    def test_windows_opener(self):
        """Task b641e7c4: the opener of a window that the page opened is the page, also for the page's frames,
        until the window sets it to null or closes. In a window that such a window opened, opener.opener is the
        page (d3bad0b3). Each document of nav-win-opener.html reports what it saw; Firefox 162 gives the same
        reports"""
        port = self.server.server_port
        far = http.server.ThreadingHTTPServer(("127.0.0.2", port), self.server.RequestHandlerClass)
        self.addCleanup(far.server_close)
        self.addCleanup(far.shutdown)
        threading.Thread(target=far.serve_forever, daemon=True).start()
        reports = lambda: [json.loads(parse_qs(urlsplit(r["path"]).query)["entry"][0]) for r in self.requests_for("report")]

        def wait(test):
            end = time.monotonic() + 30
            while not any(test(r) for r in reports()):
                self.assertLess(time.monotonic(), end, reports())
                time.sleep(0.05)
        wait(lambda r: r.get("ready"))
        expected = [{"at": "page", "ready": True}]
        for by in ("own", "other"):
            for name, end in ((by, "done"), ("again-" + by, "closed")):
                a, seq, el = self.document()
                self.send_input(a, seq, el[name])
                wait(lambda r: r.get(end) and r["by"] == by)
            expected += [
                {"at": "page", "by": by, "done": True},
                {"at": "page", "by": by, "when": "at once", "opener": "page", "parentW": "page"},
                {"at": "window", "by": by, "openerOpener": None},
                {"at": "page", "by": by, "when": "opened again", "same": by == "own"},
                {"at": "page", "by": by, "when": "closed", "opener": None, "parentW": None, "closed": True}]
            # (when, the document that sent the message, its opener, that of its top)
            for when, sender, opener, top_opener in (("open", "window", "page", "page"), ("open", "window-frame", None, "page"),
                                                     ("disowned", "window", None, None), ("disowned", "window-frame", None, None),
                                                     ("again", "again", "page", "page")):
                expected += [{"at": at, "by": by, "when": when, "from": sender, "opener": opener, "topOpener": top_opener, "has": True}
                             for at in ("page", "own-frame", "far-frame")]
        self.click_through(("nest", "step=nest", lambda: wait(lambda r: r["at"] == "nest")), ("inner", "step=inner", lambda: wait(lambda r: r["at"] == "inner")))
        expected += [{"at": "nest", "ready": True}, {"at": "inner", "openerOpener": "object", "disowned": None, "done": True}]
        order = lambda entries: sorted(json.dumps(e, sort_keys=True) for e in entries)
        self.assertEqual(order(reports()), order(expected))

    def test_windows_opener_chain(self):
        """Task d3bad0b3: windows that are more than one opener away from each other: opener.opener, messages
        both ways and their source, frames, who may set whose location, and what is left once a window gave up
        its opener, closed itself or was closed. Each document of nav-win-chain.html reports what it saw;
        Firefox 162 gives the same reports, but that it lets the last window of "own" read the page's document
        (synchronous access, B271)"""
        port, port2 = self.server.server_port, self.second.server_port
        far = http.server.ThreadingHTTPServer(("127.0.0.2", port), self.server.RequestHandlerClass)
        self.addCleanup(far.server_close)
        self.second.RequestHandlerClass = self.server.RequestHandlerClass
        for server in (far, self.second):
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.shutdown)
        reports = lambda: [json.loads(parse_qs(urlsplit(r["path"]).query)["entry"][0]) for r in self.requests_for("report")]

        def wait(test):
            end = time.monotonic() + 30
            while not any(test(r) for r in reports()):
                self.assertLess(time.monotonic(), end, reports())
                time.sleep(0.05)
        yes, no = "no error", "SecurityError"
        host = {"localhost": "http://localhost:PORT", "port2": "http://localhost:PORT2", "other": "http://127.0.0.1:PORT", "third": "http://127.0.0.2:PORT"}
        expected = [{"at": "A", "by": None, "ready": True}]
        # what the last window may navigate, the nearest first, and which windows may navigate it; and those of
        # them whose javascript: URL runs, as [from, to]
        chains = {
            "far": (["localhost", "other", "third"], [no, no], [yes, no], []),
            "own": (["localhost", "other", "localhost"], [yes, yes], [yes, yes], ["AC", "CA"]),
            "port": (["localhost", "other", "port2"], [no, yes], [yes, yes], []),
            "same": (["localhost", "localhost", "third"], [no, no], [yes, yes], []),
            "deep": (["localhost", "other", "third", "localhost"], [no, yes, yes], [yes, no, yes], ["AD", "DA"])}
        wait(lambda r: r.get("ready"))
        for by, (hosts, up, down, scripts) in chains.items():
            names = "ABCD"[:len(hosts)]
            last, above = names[-1], names[-2::-1]
            ready = lambda at: lambda: wait(lambda r: r["by"] == by and r["at"] == at and r.get("ready"))
            self.click_through((by, f"by={by}&", ready("B")), *(("next", f"by={by}&", ready(at)) for at in names[2:-1]),
                               ("next", f"by={by}&", lambda: wait(lambda r: r["by"] == by and r.get("done"))))
            frames = int(by == "far")
            lengths = [int(name == "A") for name in above]
            answer = lambda ask, sender, length, origin: {"at": last, "by": by, "answer": ask, "from": sender, "source": True, "length": length, "origin": origin}
            asked = lambda at, ask, source, opener, navigates: {
                "at": at, "by": by, "ask": ask, "from": last, "source": source, "opener": opener, "topOpener": opener, "closed": False,
                "length": frames, "top": True, "navigates": navigates}
            expected += [{"at": name, "by": by, "ready": True} for name in names[1:-1]]
            expected += [{"at": last, "by": by, "done": True},
                         {"at": last, "by": by, "above": len(above), "same": True, "closed": [False] * len(above), "lengths": lengths,
                          "denied": no}]
            for i, name in enumerate(above):
                opener = "this" if i == 0 else "opened" if i == 1 else "object"
                expected += [answer("open", name, lengths[i], host[hosts[names.index(name)]]),
                             asked(name, "open", "opened" if i == 0 else "object", opener, [down[i], yes]),
                             {"at": last, "by": by, "to": name, "navigates": [up[i], yes]}]
                expected += [{"at": name, "by": by, "moved": f"#{by}-{last}-to-{name}"}] if up[i] == yes else []
                expected += [{"at": last, "by": by, "moved": f"#{by}-{name}-to-{last}"}] if down[i] == yes else []
            expected += [{"at": to, "by": by, "ran": source} for source, to in scripts]
            expected += [answer("to the frame", "frame", 0, host["third"]),
                         {"at": "frame", "by": "null", "ask": "to the frame", "from": last, "source": "object", "opener": "object", "topOpener": "object",
                          "closed": False, "length": frames, "top": True}]
            if by == "far":
                expected += [{"at": "last-frame", "by": by, "answer": "frame", "source": True, "length": 1},
                             {"at": "A", "by": by, "ask": "frame", "from": "last-frame", "source": "object", "opener": None, "topOpener": "opened",
                              "closed": False, "length": 0, "top": False},
                             {"at": last, "by": by, "disowned": None}, answer("kept", "A", 1, host["localhost"]),
                             asked("A", "kept", "object", "opened", [no, yes]), {"at": last, "by": by, "to": "kept", "navigates": [no, yes]}]
            if by == "same":
                expected += [answer("given up", "A", 1, host["localhost"]), asked("A", "given up", "object", None, [no, yes])]
            if by == "own":
                expected.append({"at": "A", "by": by, "late": True})
                wait(lambda r: r.get("late"))
            if by == "port":
                expected.append({"at": "A", "by": by, "closed": True, "opener": None, "length": 0})
                wait(lambda r: r["at"] == "A" and r.get("closed") is True)
        time.sleep(0.5)     # (for what must not arrive)
        order = lambda entries: sorted(json.dumps(e, sort_keys=True) for e in entries)
        self.assertEqual(order(reports()), order(expected))

    def test_windows_navigate_frames(self):
        """Task a3eae432: a window sets the location of a frame of another tab if it is of the origin of the
        frame or of a window above it. Each document of nav-win-navigate.html reports what it saw; Firefox 162
        gives the same reports"""
        port, port2 = self.server.server_port, self.second.server_port
        far = http.server.ThreadingHTTPServer(("127.0.0.2", port), self.server.RequestHandlerClass)
        self.addCleanup(far.server_close)
        self.second.RequestHandlerClass = self.server.RequestHandlerClass
        for server in (far, self.second):
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.shutdown)
        reports = lambda: [json.loads(parse_qs(urlsplit(r["path"]).query)["entry"][0]) for r in self.requests_for("report")]

        def wait(test):
            end = time.monotonic() + 20
            while not any(test(r) for r in reports()):
                self.assertLess(time.monotonic(), end, [r["path"] for r in self.nav_requests])
                time.sleep(0.1)
        wait(lambda r: r.get("ready"))
        for name in ("own", "port", "third", "other"):
            a, seq, el = self.document()
            self.send_input(a, seq, el[name])
            wait(lambda r: r.get("done") and r["by"] == name)
        local, third = f"http://localhost:{port}", f"http://127.0.0.2:{port}"
        window = lambda origin, by: f"{origin}/nav-win-navigate?step=window&port1={port}&port2={port2}&by={by}"
        page = f"{local}/nav-win-navigate?step=page&port2={port2}"
        yes, no, ran = "no error", "SecurityError", ["no error", "no error"]
        moved = lambda by, host, referrer: {"at": "moved", "by": by, "host": host, "referrer": referrer}
        expected = [
            {"at": "page", "ready": True},
            {"at": "window", "by": "own", "own": yes, "third": yes, "script": ran},
            {"at": "window", "by": "port", "own": no, "third": no, "script": ran},
            {"at": "window", "by": "third", "own": no, "third": yes, "script": ran},
            {"at": "window", "by": "other", "own": no, "third": no, "script": ran},
            {"at": "moved", "by": "own", "script": 0}, {"at": "moved", "by": "third", "script": 1},
            moved("own-0", "localhost", window(local, "own")), moved("own-1", "127.0.0.2", local + "/"), moved("third-1", "127.0.0.2", window(third, "third")),
            moved("page-own", "localhost", page), moved("page-third", "localhost", page),
            *({"at": "page", "by": by, "navigates": result, "done": True} for by, result in (("own", yes), ("port", no), ("third", yes), ("other", no)))]
        order = lambda entries: sorted(json.dumps(e, sort_keys=True) for e in entries)
        self.assertEqual(order(reports()), order(expected))
        # (task 896cb634) the origin of the window that set the location decides, not the frame's
        self.assertEqual({parse_qs(urlsplit(r["path"]).query)["by"][0]: r["Sec-Fetch-Site"] for r in self.requests_for("moved")},
                         {"own-0": "same-origin", "own-1": "cross-site", "third-1": "same-origin", "page-own": "same-origin", "page-third": "same-origin"})

    def test_windows_navigated_requests(self):
        """Task 896cb634: the request of a window or frame that a window of another tab navigates has the
        Sec-Fetch-Site and the SameSite cookies that the origin of that one gives. Task defa3f3d: so has a
        frame that a window of its own tab navigates; a redirect over another site takes the cookies too,
        and the answer to a window of another site sets no SameSite cookie in a frame. Task 67d2ce47: a frame's
        reload and Back send what the document's first request did. The requests of
        nav-win-initiator.html's documents and the cookies they set are Firefox 162's"""
        port, port2 = self.server.server_port, self.second.server_port
        far = http.server.ThreadingHTTPServer(("127.0.0.2", port), self.server.RequestHandlerClass)
        self.addCleanup(far.server_close)
        self.second.RequestHandlerClass = self.server.RequestHandlerClass
        for server in (far, self.second):
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.shutdown)

        def wait(name):
            end = time.monotonic() + 20
            while not any(json.loads(parse_qs(urlsplit(r["path"]).query)["entry"][0])["done"] == name for r in self.requests_for("report")):
                self.assertLess(time.monotonic(), end, (name, [r["path"] for r in self.nav_requests]))
                time.sleep(0.05)
        wait("page")
        for name in ("third", "own", "named", "again", "port"):
            a, seq, el = self.document()
            self.send_input(a, seq, el[name])
            wait(name)
        local, third = f"http://localhost:{port}", f"http://127.0.0.2:{port}"
        both, lax = {"strict=1", "lax=1"}, {"lax=1"}
        page = f"{local}/nav-win-initiator?step=page&port2={port2}"
        expected = {"frame": ("cross-site", set(), third + "/"), "frame-self": ("cross-site", set(), third + "/"),
                    "home": ("same-origin", both, page),
                    "frame-src": ("same-origin", both, page), "frame-link": ("same-origin", both, page),
                    "frame-parent": ("same-origin", both, page), "frame-redirect": ("cross-site", set(), local + "/"),
                    "away": ("cross-site", lax, local + "/"), "named": ("cross-site", lax, local + "/"),
                    "opener": ("same-site", both, f"http://localhost:{port2}/")}
        got = {}
        for r in self.requests_for("moved"):
            call = parse_qs(urlsplit(r["path"]).query)["call"][0]
            got[call] = (r["Sec-Fetch-Site"], set((r["Cookie"] or "").split("; ")) & both, r["Referer"])
        self.assertEqual(got, expected)
        stored = {e["done"]: set(e["stored"]) for r in self.requests_for("report")
                  for e in [json.loads(parse_qs(urlsplit(r["path"]).query)["entry"][0])] if "stored" in e}
        cookies = lambda calls, kinds: {f"set-{call}-{kind}=1" for call in calls for kind in kinds}
        third_set = cookies(["home"], ["strict", "lax", "unset"]) | cookies(["frame", "frame-self"], ["unset"])
        self.assertEqual(stored, {"third": third_set, "own": third_set | cookies(
            ["frame-src", "frame-link", "frame-parent", "frame-redirect"], ["strict", "lax", "unset"])})
        near = f"http://localhost:{port2}"
        doc = lambda at, step: f"{at}/nav-win-initiator?step={step}&port1={port}&port2={port2}"
        # each: where the document is, and its request, which a reload, a Back and a reload after that repeat
        again = {"self": (local, "cross-site", set(), third + "/"), "self-third": (third, "same-origin", set(), doc(third, "frame")),
                 "self-own": (local, "same-origin", both, doc(local, "frame")),
                 "src": (local, "same-origin", both, page), "src-third": (third, "cross-site", set(), local + "/"),
                 "nested": (near, "same-site", both, local + "/")}
        got = {}
        for r in self.requests_for("again"):
            query = parse_qs(urlsplit(r["path"]).query)
            got.setdefault(query["call"][0], []).append(("to" in query, r["Sec-Fetch-Site"], set((r["Cookie"] or "").split("; ")) & both, r["Referer"]))
        for call, (at, *first) in again.items():
            with self.subTest(call):
                first = (False, *first)
                following = (True, "same-origin", set() if at == third else both, doc(at, "again") + f"&call={call}")
                self.assertEqual(got.get(call), [first, first, following, first, first])

    def test_redirect_referer(self):
        """Task 9bf5d647: after a redirect, a request goes on from the Referer that the hop before sent, so
        one that was cut to the origin or left out stays so, but for a policy that only a cross-site hop did
        not get. The Referer of each request of nav-redirect-referer.html, and document.referrer, are
        Firefox 162's"""
        port, port2 = self.server.server_port, self.second.server_port
        far = http.server.ThreadingHTTPServer(("127.0.0.2", port), self.server.RequestHandlerClass)
        self.addCleanup(far.server_close)
        self.second.RequestHandlerClass = self.server.RequestHandlerClass
        for server in (far, self.second):
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.shutdown)
        a, seq, el = self.document()
        self.send_input(a, seq, el["go"])
        end = time.monotonic() + 60
        while not self.requests_for("report"):
            self.assertLess(time.monotonic(), end, [r["path"] for r in self.nav_requests])
            time.sleep(0.05)
        origin = f"http://localhost:{port}/"
        page, window = f"{origin}nav-redirect-referer?step=page&port2={port2}", f"{origin}nav-redirect-referer?step=window"
        # each: the hops' Referer (P the URL of the page or window, O its origin, - none) by fetch and image, by a frame, by a window
        expected = {"round": ("POO", "POO", "POO"), "round-port": ("POO", "POO", "POO"), "back": ("OO", "OO", "OO"),
                    "unsafe": ("POP", "POO", "PPP"), "unsafe-port": ("PPP", "PPP", "PPP"),
                    "when-cross": ("POP", "POO", "POO"), "when-cross-port": ("POO", "POO", "POO"),
                    "same": ("P--", "P--", "P--"), "header": ("POP", "POO", "PPP"), "header-back": ("OO", "OO", "OO"),
                    "header-none": ("P--", "P--", "P--"), "header-late": ("POO", "POO", "PPP")}
        expected = {f"{call} {by}": sent for call, (other, frame, window) in expected.items()
                    for by, sent in (("fetch", other), ("image", other), ("frame", frame), ("window", window))}
        letter = lambda referrer: {page: "P", window: "P", origin: "O", "": "-"}.get(referrer or "", referrer)
        got = {}
        for r in self.nav_requests:
            query = parse_qs(urlsplit(r["path"]).query)
            if "hop" in query:
                key = f"{query['call'][0]} {query['by'][0]}"
                got[key] = got.get(key, "") + letter(r["Referer"])
        self.maxDiff = None
        self.assertEqual(got, expected)
        saw = json.loads(parse_qs(urlsplit(self.requests_for("report")[0]["path"]).query)["entry"][0])
        self.assertEqual({key: letter(referrer) for key, referrer in saw.items()},
                         {key: sent[-1] for key, sent in expected.items() if key.endswith((" frame", " window"))})

    def test_frame_home(self):
        """Task 6ed4eeeb: a frame of another site that navigates itself to the page's origin has its document in
        the page's runtime, so the page reaches the window and document of one of its origin, in the window
        object that it had before. What nav-frame-home.html's page sees after each step, and the requests of the
        documents, are Firefox 162's"""
        port, port2 = self.server.server_port, self.second.server_port
        far = http.server.ThreadingHTTPServer(("127.0.0.2", port), self.server.RequestHandlerClass)
        self.addCleanup(far.server_close)
        self.second.RequestHandlerClass = self.server.RequestHandlerClass
        for server in (far, self.second):
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.shutdown)
        end = time.monotonic() + 60
        while not self.requests_for("report"):
            self.assertLess(time.monotonic(), end, [r["path"] for r in self.nav_requests])
            time.sleep(0.05)
        saw = json.loads(self.requests_for("report")[0]["body"])
        reached = lambda step, name="": {"step": step, "text": f"{step} sees its parent", "call": f"answer of {step}", "name": name,
                                         "element": True, "document": True, "same": True}
        denied = lambda: {**dict.fromkeys(("step", "text", "call", "name", "element"), "SecurityError"), "document": None, "same": True}
        expected = {"at-load": reached("home"), "before": denied(),
                    **{step: ["load", look] for step, look in {
                        "location": reached("home", "given"), "reload": reached("home", "given"), "next": reached("next", "given"),
                        "next-back": reached("home", "given"), "back": denied(), "again": reached("home", "given"),
                        "replace": reached("home"), "post": reached("posted"), "port": denied(), "sandboxed": denied(),
                        "returned": reached("home"), "returned-back": denied(), "nested": reached("home")}.items()}}
        # (B262: a reload in the page's runtime gives any frame another window object, and that one does not
        # last when the frame goes to another site)
        for step in ("reload", "back"):
            expected[step][1]["same"] = False
        self.maxDiff = None
        self.assertEqual(saw, expected)
        third = f"http://127.0.0.2:{port}/"
        moved = [(r["method"], r["host"], r["Sec-Fetch-Site"], r["Referer"]) for r in self.nav_requests
                 if parse_qs(urlsplit(r["path"]).query).get("step", [""])[0] in ("home", "posted")]
        own = ("GET", f"localhost:{port}", "cross-site", third)
        # (none is asked for twice: the first, then location, reload, Back, again and replace; the POST; the other
        # port's; the sandboxed one, whose Referer is not Firefox's yet; returned and nested)
        moved[8] = moved[8][:3]
        self.assertEqual(moved, [own] * 6 + [("POST", *own[1:]), ("GET", f"localhost:{port2}", *own[2:]), own[:3], own, own])

    def test_frame_redirect_jar(self):
        """Task 0982b872: a frame's document has the cookie jar of its final URL, whatever sites redirected to
        it: the page's own jar for a frame of the page's site, unless a frame of another site is above it. Each
        document of nav-frame-jar.html sees the cookies that Firefox 162 shows it, and the requests send them"""
        end = time.monotonic() + 90
        while not self.requests_for("report"):
            self.assertLess(time.monotonic(), end, [r["path"] for r in self.nav_requests])
            time.sleep(0.05)
        saw = json.loads(parse_qs(urlsplit(self.requests_for("report")[0]["path"]).query)["entry"][0])
        port = self.server.server_port
        local, third, fourth = f"http://localhost:{port}", f"http://127.0.0.2:{port}", f"http://127.0.0.3:{port}"
        kinds, unset = ("lax", "strict", "unset"), ("unset",)
        expected, sent, jars = {}, {}, {}
        # each: the origin, the jar, the cookies that the answer may set, whether the request carries SameSite cookies
        for call, origin, jar, sets, same_site in (
                ("direct", local, "page", kinds, True), ("back", local, "page", kinds, False), ("back2", local, "page", kinds, False),
                ("round", local, "page", kinds, False), ("away", third, "third", unset, False), ("out", third, "third", unset, False), ("self", local, "page", unset, False),
                ("below", local, "page", kinds, False), ("below-direct", local, "page", kinds, True),
                ("nested", local, "nested", unset, False), ("nested-back", local, "nested", unset, False),
                ("nested-round", local, "nested", unset, False), ("nested-away", fourth, "fourth", unset, False),
                ("nested-same", local, "nested", unset, False), ("nested-deep", local, "nested", unset, False),
                ("nested-last", local, "nested", unset, False)):
            jar = jars.setdefault(jar, set())
            sent[call] = {c for c in jar if same_site or c.endswith("-unset")}
            jar |= {f"{call}-{kind}" for kind in sets}
            expected[call] = [origin, sorted(jar)]
        expected["page"] = [local, sorted(jars["page"])]
        # (these two run in the window of the frame's embedder, which has another site's jar: gap a0200)
        for call in ("out", "nested-same"):
            del saw[call], expected[call]
        self.maxDiff = None
        self.assertEqual(saw, expected)
        self.assertEqual({parse_qs(urlsplit(r["path"]).query)["call"][0]: {c[4:-2] for c in (r["Cookie"] or "").split("; ") if c.startswith("set-")}
                          for r in self.requests_for("doc")}, sent)

    def test_windows_navigated_history(self):
        """Task 7e24cb52: a window of another tab that sets the location of the page, or of a window that it
        opened, replaces the history entry with replace(), and with href while the document there loads,
        unless it has user activation. The drivers of nav-win-history.html report by how much history.length
        grew; Firefox 162 gives the same reports"""
        self.addCleanup(self.release_held.set)
        self.second.RequestHandlerClass = self.server.RequestHandlerClass
        threading.Thread(target=self.second.serve_forever, daemon=True).start()
        self.addCleanup(self.second.shutdown)
        reports = lambda: [json.loads(parse_qs(urlsplit(r["path"]).query)["entry"][0]) for r in self.requests_for("report")]

        def wait(test):
            end = time.monotonic() + 30
            while not any(test(r) for r in reports()):
                self.assertLess(time.monotonic(), end, reports())
                time.sleep(0.05)

        def click(name):
            a, seq, el = self.document()
            self.send_input(a, seq, el[name])
            return a, seq
        wait(lambda r: r.get("page"))
        grew = {"href": 1, "replace": 0, "href again": 1, "same URL": 0, "fragment": 1, "replace fragment": 0,
                "to a slow one": 1, "while it loads": 0, "replace by a slow one": 0, "replace while it loads": 0,
                "last slow one": 1, "while it loads, activated": 1, "slow, activated": 1, "replace while it loads, activated": 0}
        opened = {"open": 1, "open while it loads": 1}
        for by, button in (("page-own", "own"), ("page-port", "port"), ("window-own", "from-own"), ("window-port", "from-port")):
            with self.subTest(by):
                a, seq = click(button)
                old = None
                if by.startswith("window-"):
                    # (before the window moves the page, which ends this session)
                    driver = lambda ws: [w for w in ws.values() if w["state"] == "ready" and "drives=" + by[7:] in (w.get("url") or "")]
                    old = self.in_window(driver(self.window_states(a, seq, driver))[0]["viewer"])
                try:
                    wait(lambda r: r.get("ready") and r["by"] == by)
                    click("active")
                    wait(lambda r: r.get("done") and r["by"] == by)
                finally:
                    if old:
                        self.origin, self.token = old
                for done in () if old else ("slow", "opened"):
                    click("open")
                    wait(lambda r: r.get(done) and r["by"] == by)
                self.assertEqual([r["grew"] for r in reports() if r.get("by") == by and "grew" in r][-1], grew | ({} if old else opened))

    def test_windows_named_activation(self):
        """Task 8f6de4fa: window.open, a link and a form with the name of an open window navigate it without
        user activation, and leave the activation as it is if there is one; a name that finds no window needs
        it and uses it up. nav-win-named.html reports each use, and each document that it loads; Firefox 162
        gives the same reports, with its pop-up blocker on"""
        self.maxDiff = None
        self.addCleanup(self.release_held.set)
        self.second.RequestHandlerClass = self.server.RequestHandlerClass
        threading.Thread(target=self.second.serve_forever, daemon=True).start()
        self.addCleanup(self.second.shutdown)
        reports = lambda: [json.loads(parse_qs(urlsplit(r["path"]).query)["entry"][0]) for r in self.requests_for("report")]

        def wait(at, calls):
            end = time.monotonic() + 40
            while not calls <= {r.get("call") for r in reports() if r["at"] == at}:
                self.assertLess(time.monotonic(), end, (calls, reports()))
                time.sleep(0.05)

        def click(name):
            a, seq, el = self.document()
            self.send_input(a, seq, el[name])
        wait("page", {None})
        cases = [(kind, way) for kind in ("named", "slow", "disowned", "disowned-port", "closed", "noopener")
                 for way in (("open",) if kind == "slow" else ("open", "link", "form"))]
        # (a window that gave up its opener is not found from another origin, nor any by window.open with noopener)
        found = [(kind, way) for kind, way in cases if kind in ("named", "slow", "disowned") or (kind == "noopener" and way != "open")]
        for kind, way in cases:
            click(f"first-{kind}-{way}")
        wait("page", {f"passive-{kind}-{way}" for kind, way in cases})
        wait("doc", {f"passive-{kind}-{way}" for kind, way in found})
        for kind, way in cases:
            click(f"again-{kind}-{way}")
            wait("page", {f"again-{kind}-{way}"})
        wait("doc", {f"again-{kind}-{way}" for kind, way in cases})
        expected = [{"at": "page", "ready": True}]
        for kind, way in cases:
            finds = (kind, way) in found
            expected.append({"at": "doc", "call": f"first-{kind}-{way}", "opener": "object", "history": 1})
            for step, active in (("passive", False), ("again", True)):
                call = f"{step}-{kind}-{way}"
                returned = {} if way != "open" else {"returned": "same" if finds else "other" if active and kind != "noopener" else None}
                expected.append({"at": "page", "call": call, "before": active, "after": active and finds, **returned})
                if finds:
                    # (a link or form does not make the page the window's opener again)
                    opener = None if kind == "disowned" and way != "open" else "object"
                    expected.append({"at": "doc", "call": call, "opener": opener, "history": 3 if active else 2})
                elif active:
                    expected.append({"at": "doc", "call": call, "opener": None if kind == "noopener" else "object", "history": 1})
        order = lambda entries: sorted(json.dumps(e, sort_keys=True) for e in entries)
        self.assertEqual(order(reports()), order(expected))

    def test_windows_named_post(self):
        """Task eb861f85: a form, a link or window.open with the name of an open window, and its location, send
        the request there as the page would: the form's method, body and content type, the page's referrer and
        referrer policy, and its user activation. Nothing of the document that the window had counts. The
        requests of nav-win-post.html's documents, and what these report, are Firefox 162's"""
        self.maxDiff = None
        self.second.RequestHandlerClass = self.server.RequestHandlerClass
        threading.Thread(target=self.second.serve_forever, daemon=True).start()
        self.addCleanup(self.second.shutdown)
        reports = lambda: [json.loads(parse_qs(urlsplit(r["path"]).query)["entry"][0]) for r in self.requests_for("report")]

        def wait(name):
            end = time.monotonic() + 45
            while not any(r.get("done") == name for r in reports()):
                self.assertLess(time.monotonic(), end, (name, reports()))
                time.sleep(0.05)
        wait("page")
        for name in [f"{call}-{kind}" for kind in ("own", "port") for call in ("first", "click-form", "click-link")] + ["run"]:
            a, seq, el = self.document()
            self.send_input(a, seq, el[name])
            wait(name)
        origin = f"http://localhost:{self.server.server_port}"
        page = f"{origin}/nav-win-post?step=page&port2={self.second.server_port}"
        urlencoded = ("application/x-www-form-urlencoded", "a=1+%26+%C3%A9&b=x%0D%0Ay")
        part = lambda name, value, more="": f'--BOUNDARY\r\nContent-Disposition: form-data; name="{name}"{more}\r\n\r\n{value}\r\n'
        bodies = {"multipart": ("multipart/form-data; boundary=BOUNDARY", part("a", "1 & \u00e9") + part("b", "x\r\ny") +
                                part("f", "\x01 bytes", '; filename="f.txt"\r\nContent-Type: text/x-test') + "--BOUNDARY--\r\n"),
                  "plain": ("text/plain", "a=1 & \u00e9\r\nb=x\r\ny\r\n"),
                  **{call: urlencoded for call in ("click-form", "urlencoded", "same", "fragment", "form-noreferrer", "meta-form")}}
        clicks = ["first", "click-form", "click-link"]
        cases = ["urlencoded", "multipart", "plain", "same", "fragment", "get", "form-noreferrer", "link", "link-noreferrer", "link-origin",
                 "link-unsafe", "open", "location"]
        meta = ["meta-form", "meta-link", "meta-link-origin", "meta-open", "meta-location"]
        expected = {"own": [], "port": []}
        for kind, steps in expected.items():
            for history, call in enumerate(clicks + cases + meta, 1):
                referrer = ("" if "noreferrer" in call else f"{origin}/" if call.endswith("-origin") else
                            page if kind == "own" or call == "link-unsafe" or call in meta else f"{origin}/")
                content_type, body = bodies.get(call, (None, ""))
                called = "plain" if call in ("same", "fragment") else call
                steps.append((called, "POST" if body else "GET", content_type, body, referrer or None, origin if body else None,
                              "same-origin" if kind == "own" else "same-site", "?1" if call in clicks else None))
                steps.append((called, "#there" if call == "fragment" else "", referrer, history))
        got = {"own": [], "port": []}
        for r in self.nav_requests:
            query = {k: v[0] for k, v in parse_qs(urlsplit(r["path"]).query).items()}
            if query.get("step") == "doc":
                content_type, body = r["Content-Type"], r["body"]
                if boundary := re.search("boundary=(.*)", content_type or ""):
                    content_type, body = (text.replace(boundary[1], "BOUNDARY") for text in (content_type, body))
                got[query["kind"]].append((query["call"], r["method"], content_type, body, r["Referer"], r["Origin"], r["Sec-Fetch-Site"], r["Sec-Fetch-User"]))
            elif query.get("step") == "report" and "call" in (entry := json.loads(query["entry"])):
                got[entry["kind"]].append((entry["call"], entry["hash"], entry["referrer"], entry["history"]))
        self.assertEqual(got, expected)

    def test_windows_navigate_disowned(self):
        """Task 4204a9f2: once a window set opener = null, the page that opened it and the frames there
        navigate it only if they are of its origin or site, and find it by its name only from its origin; a
        window that it opened can no longer navigate it by the opener's origin. window.open by its name makes
        the caller its opener again. Each document of
        nav-win-disown.html reports what it saw; Firefox 162 gives the same reports"""
        port, port2 = self.server.server_port, self.second.server_port
        far = http.server.ThreadingHTTPServer(("127.0.0.2", port), self.server.RequestHandlerClass)
        self.addCleanup(far.server_close)
        self.second.RequestHandlerClass = self.server.RequestHandlerClass
        for server in (far, self.second):
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.shutdown)
        reports = lambda: [json.loads(parse_qs(urlsplit(r["path"]).query)["entry"][0]) for r in self.requests_for("report")]

        def wait(test):
            end = time.monotonic() + 30
            while not any(test(r) for r in reports()):
                self.assertLess(time.monotonic(), end, reports())
                time.sleep(0.05)

        def click(name):
            a, seq, el = self.document()
            self.send_input(a, seq, el[name])
            wait(lambda r: r.get("done") and r["by"] == name)
            return a, seq
        wait(lambda r: r.get("ready"))
        kinds = ("own", "port", "other")
        for name in (*kinds, *(f"{step}-{kind}" for kind in kinds for step in ("named", "again"))):
            click(name)
        nest = lambda ws: [w for w in ws.values() if w["state"] == "ready" and "by=nest" in (w.get("url") or "")]
        a, seq = click("nest")
        old = self.in_window(nest(self.window_states(a, seq, lambda ws: bool(nest(ws))))[0]["viewer"])
        try:
            click("inner")
        finally:
            self.origin, self.token = old
        local, local2, other = f"http://localhost:{port}", f"http://localhost:{port2}", f"http://127.0.0.1:{port}"
        document = lambda origin, step: f"{origin}/nav-win-disown?step={step}&port1={port}&port2={port2}"
        page, frame, frame2 = f"{local}/nav-win-disown?step=page&port2={port2}", document(other, "frame"), document(local2, "frame")
        # (call, the referrer of the window's new document, or None: a SecurityError)
        tried = [
            ("own-page", page), ("own-third", None), ("own-other", None), ("own-port", local2 + "/"), ("own-page", page), ("own-page-replace", page),
            ("own-moved-page", None), ("own-moved-third", None), ("own-moved-other", frame), ("own-moved-port", None),
            ("port-page", local + "/"), ("port-third", None), ("port-other", None), ("port-port", frame2), ("port-page", local + "/"), ("port-page-replace", local + "/"),
            ("port-moved-page", None), ("port-moved-third", None), ("port-moved-other", frame), ("port-moved-port", None),
            ("other-page", None), ("other-third", None), ("other-other", frame), ("other-port", None), ("other-page", None), ("other-page-replace", None),
            ("other-moved-page", page), ("other-moved-third", None), ("other-moved-other", None), ("other-moved-port", local2 + "/")]
        expected = [
            {"at": "page", "ready": True}, {"at": "window", "by": "nest", "opener": None, "done": True},
            {"at": "inner", "by": "inner", "navigates": "SecurityError", "done": True}]
        for call, referrer in tried:
            expected.append({"at": "page", "call": call, **({"result": "SecurityError"} if referrer is None else {"result": "no error", "referrer": referrer})})
            if referrer is not None:
                expected.append({"at": "moved", "call": call, "opener": None})
        for kind in kinds:
            expected += [{"at": "page", "by": kind, "javascript": "no error"}, {"at": "page", "by": kind, "done": True},
                         {"at": "moved", "call": f"{kind}-moves", "opener": None}, {"at": "page", "by": f"named-{kind}", "done": True},
                         {"at": "page", "by": f"again-{kind}", "same": kind == "own", "done": True},
                         {"at": "moved", "call": f"again-{kind}", "opener": "object"}]
        order = lambda entries: sorted(json.dumps(e, sort_keys=True) for e in entries)
        self.assertEqual(order(reports()), order(expected))

    def test_windows_name(self):
        """Task 05e6a32c: the page's next document has its window.name if it is of the same origin. Another
        origin's does not, and Back gives the name again unless it was another site's (NAME_STEPS)"""
        self.window_name_steps("tab")

    def test_windows_name_opener(self):
        """Task 05e6a32c: names kept with history entries next to each other, a page that opened a window, and
        a window that keeps its name in documents of other origins until it gives up its opener (NAME_STEPS)"""
        self.window_name_steps("opener")

    def window_name_steps(self, case):
        """Click through NAME_STEPS[case]: each document must report what Firefox 162's does"""
        self.second.RequestHandlerClass = self.server.RequestHandlerClass
        threading.Thread(target=self.second.serve_forever, daemon=True).start()
        self.addCleanup(self.second.shutdown)
        reports = lambda: [json.loads(parse_qs(urlsplit(r["path"]).query)["entry"][0]) for r in self.requests_for("report")]
        got, old = [], (self.origin, self.token)

        def reported(number):
            end = time.monotonic() + 30
            while len(reports()) < number:
                self.assertLess(time.monotonic(), end, got)
                time.sleep(0.05)
            r = reports()[-1]
            return r["at"], r["name"], r["history"], r["opener"]

        self.assertEqual(reported(1), ("same", "", 1, False))
        try:
            session, seq, el = self.document()
            for i, (clicks, *_) in enumerate(NAME_STEPS[case]):
                for task, name in enumerate(clicks.split(), 1):
                    self.send_input(session, seq, el[name], task=task)
                got.append((clicks, *reported(i + 2)))
                if clicks == "open":
                    here = lambda ws: [w for w in ws.values() if w["state"] == "ready" and "step=doc" in (w.get("url") or "")]
                    self.in_window(here(self.window_states(session, seq, lambda ws: bool(here(ws))))[0]["viewer"])
                    session, seq, el = self.document()
                else:
                    session, seq, el = self.navigated(session)
        finally:
            self.origin, self.token = old
        self.assertEqual("\n".join(map(str, got)), "\n".join(map(str, NAME_STEPS[case])))

    def test_windows_noopener_names(self):
        """Task f8536aca: window.open with noopener or noreferrer finds no window by its name, the page's own
        and a frame included, but a link or a form does; a window opened without an opener is not found by its
        name later. Each document of nav-win-noopener.html reports what it saw; Firefox 162 gives the same reports"""
        self.maxDiff = None
        reports = lambda: [json.loads(parse_qs(urlsplit(r["path"]).query)["entry"][0]) for r in self.requests_for("report")]

        def wait(calls):
            end = time.monotonic() + 40
            while not calls <= {r["call"] for r in reports() if r["at"] == "doc"}:
                self.assertLess(time.monotonic(), end, (calls, reports()))
                time.sleep(0.05)

        def click(*names):
            """Click the buttons, then wait for the document that each of them loads"""
            for name in names:
                a, seq, el = self.document()
                self.send_input(a, seq, el[name])
            wait(set(names))
        end = time.monotonic() + 30
        while not any(r.get("ready") for r in reports()):
            self.assertLess(time.monotonic(), end, reports())
            time.sleep(0.05)
        ways, rels = ("open", "link", "form"), ("noopener", "noreferrer")
        # (the cases do not touch each other's windows: one step of all six at a time)
        for kind, steps in (("named", ("first", "again", "then")), ("fresh", ("again", "then"))):
            for step in steps:
                click(*(f"{step}-{kind}-{way}-{rel}" for way in ways for rel in rels))
        for way in ways:
            for rel in rels:
                click(f"again-frame-{way}-{rel}")
        for case in ("open-noopener", "open-noreferrer", "link-noopener"):      # (the last one replaces the page)
            click("again-own-" + case)

        def document(call, name, opener, history, referrer="page", top=True):
            return {"at": "doc", "call": call, "name": name, "opener": opener, "history": history, "referrer": referrer, "top": top}
        expected, frame_history = [{"at": "page", "ready": True}, document("frame-first", "frame", None, 1, top=False)], 1
        for way in ways:
            for rel in rels:
                case, new = f"{way}-{rel}", way == "open"
                referrer, returned = "page" if rel == "noopener" else "", {"returned": None} if new else {}
                named, fresh = "named-" + case, "fresh-" + case
                frame_history += not new
                expected += [
                    document("first-" + named, named, "object", 1),
                    {"at": "page", "call": named, **returned},
                    document("again-" + named, named, None if new else "object", 1 if new else 2, referrer),
                    {"at": "page", "call": named, "firstHas": ("first-" if new else "again-") + named, "thenFindsFirst": True},
                    document("then-" + named, named, "object", 2 if new else 3),
                    {"at": "page", "call": fresh, **returned},
                    document("again-" + fresh, fresh, None, 1, referrer),
                    {"at": "page", "call": fresh},
                    document("then-" + fresh, fresh, "object", 1),
                    {"at": "page", "call": "frame-" + case, **returned},
                    document("again-frame-" + case, "frame", None, 1 if new else frame_history, referrer, top=new)]
                if new:
                    expected += [{"at": "page", "call": "own-" + case, **returned}, document("again-own-" + case, "own", None, 1, referrer)]
        expected += [{"at": "page", "call": "own-link-noopener"}, document("again-own-link-noopener", "own", None, frame_history + 1)]

        def compared(entry):
            """`entry` without what differs from Firefox for another reason: the page's history does not count
            its frame's entries (B679)"""
            own = entry.get("call") == "again-own-link-noopener" and entry["at"] == "doc"
            return {key: value for key, value in entry.items() if not (own and key == "history")}
        order = lambda entries: sorted(json.dumps(compared(e), sort_keys=True) for e in entries)
        self.assertEqual(order(reports()), order(expected))

    def test_windows(self):
        port = self.server.server_port
        local = f"http://localhost:{port}"
        pid = self.call("runtimes")[0]["pid"]
        # a window.open with no user activation: refused as Firefox's popup blocker does
        self.assertIn({"blocked": True}, self.opener_log(lambda log: {"blocked": True} in log))
        opened = {}

        def open_window(name, task=1, **extra):
            """Click `name` in the opener; the new window's state once ready"""
            a, seq, el = self.document()
            before = dict(opened)
            self.send_input(a, seq, el[name], task=task, **extra)
            fresh = lambda ws: [w for w in ws.values() if w["state"] in ("ready", "failed") and w["id"] not in before]
            new = fresh(self.window_states(a, seq, lambda ws: bool(fresh(ws))))
            self.assertEqual(len(new), 1, new)
            self.assertEqual(new[0]["state"], "ready", new[0])
            opened[new[0]["id"]] = new[0]
            return new[0]

        # target=_blank: no opener (implicit noopener), the opener's referrer, shared cookies; the opener runs on
        blank = open_window("blank")
        info, _ = self.window_info(blank["viewer"])
        self.assertEqual({k: info[k] for k in ("href", "referrer", "opener", "name", "ss", "length")},
                         {"href": f"{local}/nav-win-child?step=blank", "referrer": f"{local}/nav-win-start", "opener": None,
                          "name": "", "ss": None, "length": 1})
        self.assertIn("shared=opener", info["cookie"])
        r = self.requests_for("blank")[-1]
        self.assertEqual((r["Sec-Fetch-Dest"], r["Sec-Fetch-Mode"], r["Sec-Fetch-Site"], r["Sec-Fetch-User"]), ("document", "navigate", "same-origin", "?1"))
        self.assertIn("shared=opener", r["Cookie"])
        self.assertEqual(self.call("runtimes")[0]["pid"], pid)
        a, seq, el = self.document()
        self.send_input(a, seq, el["increment"], task=2)
        self.until(lambda: self.text(self.document()[2]["count"]) == "1")
        # rel=opener: an opener, the opener's sessionStorage copied; its message reaches the opener
        link = open_window("opener-link")
        info, _ = self.window_info(link["viewer"])
        self.assertEqual((info["opener"], info["ss"]), ("object", "opener"))
        self.opener_log(lambda log: any(e.get("data") == "loaded openerlink" for e in log))
        # rel=noreferrer: no referrer
        info, _ = self.window_info(open_window("noreferrer")["viewer"])
        self.assertEqual((info["referrer"], info["opener"]), ("", None))
        self.assertIsNone(self.requests_for("noreferrer")[-1]["Referer"])
        # a named target: the window's name; the same name again navigates that window
        named = open_window("named")
        info, _ = self.window_info(named["viewer"])
        self.assertEqual((info["name"], info["opener"]), ("side", "object"))
        a, seq, el = self.document()
        self.send_input(a, seq, el["named2"])
        info, _ = self.window_info(named["viewer"], lambda i: "named2" in i["href"])
        self.assertEqual((info["href"], info["length"]), (f"{local}/nav-win-child?step=named2", 2))
        # a ctrl click: a new window with no opener
        info, _ = self.window_info(open_window("modified", fields={"button": 0, "ctrlKey": True})["viewer"])
        self.assertEqual((info["href"], info["opener"]), (f"{local}/nav-win-child?step=modified", None))
        # a window whose document does not load: it fails, the notice says why, its tab is closed
        a, seq, el = self.document()
        self.send_input(a, seq, el["failing"])
        states = self.window_states(a, seq, lambda ws: any(w["state"] == "failed" for w in ws.values()))
        failed = [w for w in states.values() if w["state"] == "failed"][0]
        self.assertIn("application/json", failed["why"])
        self.notice(a, seq, "New window for")
        opened[failed["id"]] = failed
        # a form with target=_blank: a POST navigation request
        info, _ = self.window_info(open_window("submit")["viewer"])
        r = self.requests_for("post")[-1]
        self.assertEqual((r["method"], r["body"], r["Origin"]), ("POST", "a=1", local))
        # window.open: a WindowProxy; messages both ways, each with its source
        child = open_window("open")
        log = self.opener_log(lambda log: any(e.get("data") == "loaded open" for e in log))
        self.assertIn({"opened": "object", "closed": False}, log)
        self.assertIn({"data": "loaded open", "origin": local, "fromChild": True}, log)
        a, seq, el = self.document()
        self.send_input(a, seq, el["post-child"], task=3)
        info, _ = self.window_info(child["viewer"], lambda i: i.get("got") == "reply")
        self.assertEqual((info["got"], info["fromOpener"]), ("reply", True))
        self.assertIn({"data": "hello", "origin": local, "fromChild": True}, self.opener_log(lambda log: any(e.get("data") == "hello" for e in log)))
        # noopener: null, but a window; a window opened from a timer soon after the click
        open_window("noopener")
        self.assertIn({"noopener": True}, self.opener_log(lambda log: {"noopener": True} in log))
        open_window("later")
        self.assertIn({"later": True}, self.opener_log(lambda log: {"later": True} in log))
        # the opener closes its window: closed afterwards, and its driver is gone
        a, seq, el = self.document()
        self.send_input(a, seq, el["close-child"], task=4)
        self.window_states(a, seq, lambda ws: ws.get(child["id"], {}).get("state") == "closed")
        a, seq, el = self.document()
        self.send_input(a, seq, el["report"], task=5)
        self.assertIn({"closed": True}, self.opener_log(lambda log: {"closed": True} in log))
        # a window closes itself (window.close()): its viewer is told, the opener sees it closed
        _, (session, seq, el) = self.window_info(blank["viewer"])
        old = self.in_window(blank["viewer"])
        try:
            self.send_input(session, seq, el["close"], task=1)
            end = time.monotonic() + 15
            closed = None
            while time.monotonic() < end and closed is None:
                try:
                    reply = self.call(f"poll?session={session}&after={seq}")
                except OSError:
                    break
                if reply.get("stopped"):
                    closed = reply.get("closed")
            self.assertTrue(closed)
        finally:
            self.origin, self.token = old
        a, seq, el = self.document()
        self.window_states(a, seq, lambda ws: ws.get(blank["id"], {}).get("state") == "closed")
        # the opener's driver ends: so do its windows' drivers
        self.call("stop", {})
        self.proc.wait(timeout=60)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertEqual(len(result["windows"]), 10, result["windows"])
        self.assertEqual(self.children(self.proc.pid), [])
        self.assertEqual(sorted(w["state"] for w in result["windows"]).count("failed"), 1, result["windows"])
        for w in result["windows"]:
            # (a window whose document did not load ends as a failed run does)
            self.assertEqual(w.get("exit"), 1 if w["state"] == "failed" else 0, w)
        # (task 4df38) each loaded window's first document came by the route MRT_DIRECT_DOCUMENT selects
        route = "file" if os.environ.get("MRT_DIRECT_DOCUMENT") == "0" else "held"
        routes = set()
        for report in (self.root / "logs").glob("window-*/report.json"):
            for run in json.loads(report.read_text()).values():
                if "error" not in run:
                    routes.add(run.get("document_route"))
        self.assertEqual(routes, {route})

    def test_navigation_toolbar_commands(self):
        session,seq,el=self.document()
        pid=self.call("runtimes")[0]["pid"]
        # Each command completes even at a history boundary. A replacement
        # viewer may reuse a task number, so completion cannot be state-change-only.
        for _ in range(2):
            self.call("input",{"session":session,"ack":seq,"events":[{"type":"viewer-history","delta":-1,"task":1}]})
            seq=self.batches_until(session,seq,["history",0,1,1])[-1]["seq"]
            self.call("input",{"session":session,"ack":seq,"events":[]})
            self.assertEqual(self.call("runtimes")[0]["pid"],pid)
        # Reload (0) loads the same entry into a new runtime, the page's fragment included.
        self.send_input(session,seq,el["frag"],task=2)
        self.batches_until(session,seq,["history",1,2,1])
        self.call("input",{"session":session,"ack":seq,"events":[{"type":"viewer-history","delta":0,"task":3}]})
        session,seq,el=self.navigated(session)
        runtime=self.call("runtimes")[0]
        self.assertNotEqual(runtime["pid"],pid)
        self.assertTrue(runtime["url"].endswith("/nav-start#part"),runtime)
        self.assertEqual(len([r for r in self.nav_requests if r["path"]=="/nav-start"]),2)
        # A cancelled beforeunload keeps the document and completes the command.
        self.send_input(session,seq,el["leave-guard"],task=1)
        self.call("input",{"session":session,"ack":seq,"events":[{"type":"viewer-history","delta":0,"task":2}]})
        self.notice(session,seq,"beforeunload canceled")
        self.batches_until(session,seq,["history",1,2,2])
        self.assertEqual(self.call("runtimes")[0]["pid"],runtime["pid"])
        self.call("stop",{})
        self.proc.wait(timeout=20)
        result=json.loads((self.root/"result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode,0,result)
        self.assertEqual(result["exit"],0,result)
        self.assertEqual(result["js_errors"],0,result)
        self.assertFalse(result["unsupported_ops"],result)
        self.assertEqual([n.get("how") for n in result["navigations"]],["reload",None],result["navigations"])

    def test_navigation_post_redirect_chain(self):
        # A 307 preserves a form POST. The following 301 changes it to a GET.
        session, seq, elements = self.document()
        self.send_input(session, seq, elements["go"])
        _, _, final = self.navigated(session)
        self.assertTrue(self.info(final)["href"].endswith("/nav-echo?step=done"))
        hops = [r for r in self.nav_requests if r["path"] in
                ("/nav-post-first", "/nav-post-second", "/nav-echo?step=done")]
        body = "sample=a%2Bb%2Fc%3D"
        self.assertEqual([(r["path"], r["method"], r["body"]) for r in hops], [
            ("/nav-post-first", "POST", body), ("/nav-post-second", "POST", body),
            ("/nav-echo?step=done", "GET", "")])
        self.assertEqual(hops[1]["Content-Type"], "application/x-www-form-urlencoded")
        self.assertIsNone(hops[2]["Content-Type"])
        self.assertEqual([r["Cookie"] for r in hops[1:]], ["stage=first", "stage=second"])

    def test_navigation_session_handoff(self):
        # Same site, different origins. The destination runtime must retain the
        # credentialed response cookie and see the fragment only in script.
        session, seq, elements = self.document()
        self.send_input(session, seq, elements["go"])
        self.navigated(session)
        self.until(lambda: self.text(self.document()[2]["state"]) == "done")
        requests = [r for r in self.nav_requests if r["path"].startswith("/nav-session-")]
        self.assertEqual([r["path"] for r in requests], [
            "/nav-session-start", "/nav-session-create", "/nav-session-next", "/nav-session-check"])
        for request in requests[2:]:
            self.assertIn("sid=fresh", (request["Cookie"] or "").split("; "))
        self.assertEqual(requests[-1]["body"], "#/?state=a%2Bb%2Fc%3D")

    def test_navigation_first_document_request(self):
        # (task 59fba) the viewer's first document goes out as a load the browser starts, as a typed
        # URL does in Firefox: Google Accounts' ServiceLogin answers a cors/empty fetch with 401
        self.document()
        r = [r for r in self.nav_requests if r["path"] == "/nav-start"][0]
        self.assertEqual((r["Sec-Fetch-Dest"], r["Sec-Fetch-Mode"], r["Sec-Fetch-Site"], r["Sec-Fetch-User"],
                          r["Upgrade-Insecure-Requests"], r["Referer"], r["Origin"]),
                         ("document", "navigate", "none", "?1", "1", None, None))
        self.assertTrue(r["Accept"].startswith("text/html"))

    def location_early(self, at):
        """GAPS B444 (task e08bf): from nav-start, follow the link to /nav-early?at=`at`, whose
        script sets location.href with no user activation; return the destination's info"""
        local = f"http://localhost:{self.server.server_port}"
        session, seq, elements = self.document()
        self.send_input(session, seq, elements["early" if at == "parse" else "early-" + at])
        final = local + "/nav-echo?step=early-" + at
        self.until(lambda: self.call("runtimes")[0]["url"] == final)
        info = self.info(self.document()[2])
        self.assertEqual((info["href"], info["referrer"]), (final, local + "/nav-early?at=" + at))
        return info

    def test_navigation_location_while_parsing_replaces(self):
        """GAPS B444: an inline script sets location.href while its document parses, before it
        has completely loaded: a replace, as Firefox's MaybeConvertToReplaceLoad makes it
        (nav-start, then the destination: history.length 2)"""
        self.assertEqual(self.location_early("parse")["length"], 2)

    def test_navigation_location_at_load_replaces(self):
        """GAPS B444: the load handler sets location.href; the document completes its load only
        after the load event (Document::mIsCompletelyLoaded): a replace, history.length 2"""
        self.assertEqual(self.location_early("load")["length"], 2)

    def test_navigation_form_while_parsing_replaces(self):
        """GAPS B444: an inline script submits a GET form into its own window while the document
        parses: a replace (nsDocShell::GetLoadTypeForFormSubmission), history.length 2"""
        self.assertEqual(self.location_early("form")["length"], 2)

    def test_navigation_location_after_load_pushes(self):
        """GAPS B444: set in a task after the load event, the navigation is a push: length 3"""
        self.assertEqual(self.location_early("late")["length"], 3)

    def test_navigation_startup_redirects(self):
        local = f"http://localhost:{self.server.server_port}"
        session, seq, elements = self.document()
        self.send_input(session, seq, elements["startup"])
        final = local + "/nav-echo?step=startup-final"
        self.until(lambda: self.call("runtimes")[0]["url"] == final)
        session, seq, elements = self.document()
        info = self.info(elements)
        self.assertEqual((info["href"], info["length"], info["ss"]), (final, 2, "start+one+two"))
        self.assertEqual(info["referrer"], local + "/nav-startup?step=two")
        requests = [r for r in self.nav_requests if r["path"] in
            ("/nav-startup?step=one", "/nav-startup?step=two", "/nav-echo?step=startup-final")]
        self.assertEqual([r["path"] for r in requests],
            ["/nav-startup?step=one", "/nav-startup?step=two", "/nav-echo?step=startup-final"])
        self.assertEqual([r["Referer"] for r in requests],
            [local + "/nav-start", local + "/nav-startup?step=one", local + "/nav-startup?step=two"])
        self.assertEqual([r["Sec-Fetch-User"] for r in requests], ["?1", None, None])
        # A refused redirect keeps the document that initiated it, with its
        # scripts and ordinary input still usable after the startup request.
        self.send_input(session, seq, elements["home"])
        session, seq, elements = self.navigated(session)
        self.send_input(session, seq, elements["startup-failure"])
        self.until(lambda: self.call("runtimes")[0]["url"] == local + "/nav-startup?step=bad")
        session, seq, elements = self.document()
        self.notice(session, seq, "application/json")
        self.assertEqual(self.text(elements["state"]), "startup-bad")
        self.send_input(session, seq, elements["increment"])
        self.until(lambda: self.text(self.document()[2]["count"]) == "1")
        self.assertEqual(self.children(self.proc.pid).count("realsite"), 1)
        self.assertEqual(self.children(self.proc.pid).count("mrt-api"), 1)
        self.call("stop", {})
        self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertEqual(result["viewer"]["navigations"], 5)
        self.assertEqual(result["viewer"]["navigation_failures"], 1)

    def test_navigation_held_document_refused(self):
        """(task b8ab4) A destination runtime that cannot take its held document fails before
        commit: the old document, its runtime and its input stay, and its API process set goes."""
        port = self.server.server_port
        pid = self.call("runtimes")[0]["pid"]
        a, seq, el = self.document()
        self.send_input(a, seq, el["same"])
        self.notice(a, seq, "exited")
        self.assertEqual(self.call("runtimes")[0]["pid"], pid)
        self.send_input(a, seq, el["increment"], task=2)
        self.until(lambda: self.text(self.document()[2]["count"]) == "1")
        self.assertEqual(sorted(self.children(self.proc.pid)), ["mrt-api", "realsite"])
        # another destination takes its document and commits
        a, seq, el = self.document()
        self.send_input(a, seq, el["startup-failure"], task=3)
        self.until(lambda: self.call("runtimes")[0]["url"] == f"http://localhost:{port}/nav-startup?step=bad")
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        first, second = [n for n in result["navigations"] if "refused" not in n][:2]
        self.assertIn("exited", first["error"])
        self.assertEqual(second["document"]["route"], "held", second)

    def test_first_document_failures(self):
        """(task 4df38) A first document that its runtime cannot take from the API process ends the
        run as a first document that cannot be fetched does: no viewer, the document's error in the
        report, the same exit code, and no runtime or API process left. Run on both routes."""
        command, env = self.driver
        route = "file" if os.environ.get("MRT_DIRECT_DOCUMENT") == "0" else "held"
        cases = {"unreachable": dict(env, EXTRA_SITES=json.dumps({"demo": "http://127.0.0.1:9/nav-start"}))}
        if route == "held":
            cases["take refused"] = dict(env, MRT_TEST_HELD_DOCUMENT_REFUSED="/nav-start")
        outcomes = {}
        for case, case_env in cases.items():
            run = subprocess.run(command, env=case_env, stdout=subprocess.PIPE, stderr=self.stderr, text=True, timeout=60)
            self.assertNotIn("VIEWER_URL", run.stdout, case)
            result = json.loads((self.root / "result.json").read_text())["demo"]
            self.assertTrue(result["error"].startswith("document: "), (case, result))
            outcomes[case] = (run.returncode, tuple(sorted(result)))
            # (each driver's children are gone with it: none has the run's directory in its environment)
            left = []
            for pid in filter(str.isdigit, os.listdir("/proc")):
                try:
                    if str(self.root).encode() in Path(f"/proc/{pid}/environ").read_bytes():
                        left.append(Path(f"/proc/{pid}/comm").read_text().strip())
                except OSError:
                    pass
            self.assertEqual(left, [], case)
        if route == "held":
            self.assertIn("held document", json.loads((self.root / "result.json").read_text())["demo"]["error"])
        self.assertEqual(len(set(outcomes.values())), 1, outcomes)

    def test_first_document_large(self):
        """(task 4df38) A 4 MiB first document on the route MRT_DIRECT_DOCUMENT selects: prints the
        time from the driver's start to the document shown in an attached viewer."""
        route = "file" if os.environ.get("MRT_DIRECT_DOCUMENT") == "0" else "held"
        self.until(lambda: "state" in self.document()[2])
        shown_ms = (time.perf_counter() - self.started) * 1000
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["document_route"], route)
        self.assertGreater(result["document_bytes"], 4 << 20)
        print(f"large-first-document {route} shown={shown_ms:.0f} ms", file=sys.stderr)

    def test_navigation_large_document(self):
        """(task b8ab4) A 4 MiB document loaded four times; prints each navigation's fetch, hand-off
        and total time for the route MRT_DIRECT_DOCUMENT selects."""
        a, seq, el = self.document()
        self.send_input(a, seq, el["big"])
        for _ in range(3):
            a, seq, el = self.navigated(a)
            self.send_input(a, seq, el["again"])
        self.navigated(a)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        route = "file" if os.environ.get("MRT_DIRECT_DOCUMENT") == "0" else "held"
        navs = [n for n in result["navigations"] if "document" in n]
        self.assertEqual(len(navs), 4, result["navigations"])
        for n in navs:
            self.assertEqual(n["document"]["route"], route, n)
            self.assertGreater(n["document"]["bytes"], 4 << 20)
            print(f"large-document {route} fetch={n['document']['fetch_ms']} handoff={n['document']['handoff_ms']} total={n['ms']}", file=sys.stderr)

    def test_navigation_forms(self):
        port = self.server.server_port
        a, seq, el = self.document()

        def enter(field, button=None, task=10):
            """The events the copy's Firefox sends for Enter in `field`: with a default `button`, the
            keyboard click it makes at that button (HTMLInputElement::MaybeSubmitForm) after keypress"""
            key = lambda kind, t: {"type": kind, "iface": "KeyboardEvent", "target": el[field]["i"], "active": el[field]["i"], "task": t,
                                   "bubbles": True, "cancelable": True, "composed": True, "fields": {"key": "Enter", "code": "Enter", "keyCode": 13}}
            evs = [key("keydown", task), key("keypress", task + 1)]
            if button:
                evs.append({"type": "click", "iface": "PointerEvent", "target": el[button]["i"], "active": el[field]["i"], "task": task + 2,
                            "bubbles": True, "cancelable": True, "composed": True, "fields": {"button": 0, "detail": 0, "pointerId": -1, "pointerType": ""}})
            evs.append(key("keyup", task + 3))
            try:
                self.call("input", {"session": a, "ack": seq, "events": evs})
            except HTTPError as e:
                self.fail(json.load(e)["error"])
        # (task 1309b) Enter is submitted once: by the copy's click at the default button, not again by the
        # runtime at keypress (Yahoo Finance's handler empties the box, so the second one searched for "");
        # not at all when the page cancels the keydown; by the runtime alone in a form without a button,
        # where the copy's sandboxed Firefox fires nothing
        enter("echo-q", "echo-go", 10)
        enter("echo-c", "echo-cgo", 20)
        enter("echo-s", None, 30)
        # (each document() attaches a new viewer)
        self.until(lambda: "echo-solo" in json.loads(self.text(self.document()[2]["submits"])))
        time.sleep(1)
        a, seq, el = self.document()
        self.assertEqual(json.loads(self.text(el["submits"])), {"echo-form": ["NVDA"], "echo-solo": ["s"]})
        # implicit submission: Enter in the search field, and the copy's click at the form's button
        enter("q", "go", 40)
        b, seq, el = self.navigated(a)
        self.assertEqual(self.info(el)["href"], f"http://localhost:{port}/nav-echo?step=get&q=a+b%26c")
        self.assertEqual(self.requests_for("get")[-1]["method"], "GET")
        # from the start page each time: a multipart form (whose required field, left empty, first
        # stops the submission) and a text/plain one
        session, seq, el = b, seq, el
        for link, enctype in (("multipart", "multipart/form-data"), ("plain", "text/plain")):
            self.send_input(session, seq, el["home"])
            s1, seq1, el1 = self.navigated(session)
            self.send_input(s1, seq1, el1[link])
            s2, seq2, el2 = self.navigated(s1)
            before = len(self.requests_for("post"))
            if link == "multipart":
                self.send_input(s2, seq2, el2["submit"])
                time.sleep(1.5)
                self.assertEqual(len(self.requests_for("post")), before, "submitted with a required field empty")
                self.send_input(s2, seq2, el2["required"], kind="input", task=2, value=["filled", False])
            self.send_input(s2, seq2, el2["submit"], task=3)
            session, seq, el = self.navigated(s2)
            r = self.requests_for("post")[-1]
            self.assertTrue(r["Content-Type"].startswith(enctype), r)
            if link == "multipart":
                boundary = r["Content-Type"].split("boundary=")[1]
                self.assertIn(f'--{boundary}\r\nContent-Disposition: form-data; name="a"\r\n\r\n1\r\n', r["body"])
                self.assertIn('name="r"\r\n\r\nfilled\r\n', r["body"])
                self.assertTrue(r["body"].endswith(f"--{boundary}--\r\n"))
            else:
                self.assertEqual(r["body"], "a=1\r\nb=x y\r\nz\r\nr=\r\ns=go\r\n")

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_navigation(self):
        from marionette_driver.marionette import Marionette
        from marionette_driver.keys import Keys
        import firefox_exit
        port = self.server.server_port
        local, other = f"http://localhost:{port}", f"http://127.0.0.1:{port}"
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        status = lambda: browser.execute_script('return document.getElementById("status").textContent')

        def shown(test):
            """Wait until the viewer is connected and its frame's document passes `test` (a JS body)"""
            def check():
                browser.switch_to_frame()
                if not status().startswith("Connected"):
                    return False
                browser.switch_to_frame(browser.find_element("id", "page"))
                return browser.execute_script(test)
            waiting(check, 30)

        def waiting(check, timeout):
            """until(), with the viewer's and the driver's state when it times out"""
            try:
                self.until(check, timeout)
            except AssertionError:
                browser.switch_to_frame()
                seen = browser.execute_script('const d = document.getElementById("page").contentDocument; '
                                              'return [document.getElementById("status").textContent, d.documentElement.outerHTML.slice(0, 200)]')
                self.call("stop", {})
                self.proc.wait(timeout=20)
                result = json.loads((self.root / "result.json").read_text())["demo"]
                raise AssertionError(f"viewer status and frame {seen!r}; requests {[r['path'] for r in self.nav_requests]}; "
                                     f"navigations {result.get('navigations')} viewer {result.get('viewer')}; runtime logs "
                                     + "".join(p.name + ": " + p.read_text()[-1500:] for p in sorted((self.root / "logs").glob("demo*.log"))))

        def info():
            return browser.execute_script('return JSON.parse(document.getElementById("info").textContent)')

        def click(element_id):
            browser.find_element("id", element_id).click()
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            shown('return !!document.getElementById("same")')
            pids = [self.call("runtimes")[0]["pid"]]
            # a link
            click("same")
            shown('return !!document.getElementById("info")')
            self.assertEqual(info()["href"], f"{local}/nav-echo?step=same")
            # the viewer's frame itself never left the service, and runs no page script
            browser.switch_to_frame()
            self.assertEqual(browser.execute_script('return document.getElementById("page").contentWindow.location.pathname'), "/frame")
            pids.append(self.call("runtimes")[0]["pid"])
            # a script's assign to another origin
            browser.switch_to_frame(browser.find_element("id", "page"))
            click("cross")
            on = lambda key, value: f'const i = document.getElementById("info"); return !!i && JSON.parse(i.textContent).{key}.includes({json.dumps(value)})'
            shown(on("origin", other))
            self.assertEqual(info()["referrer"], f"{local}/")
            # a POST form's submit button
            click("submit")
            shown(on("href", "step=post"))
            self.assertEqual(self.requests_for("post")[-1]["method"], "POST")
            # Enter in the start page's search field
            click("home")
            shown('return !!document.getElementById("q")')
            field = browser.find_element("id", "q")
            field.click()
            field.send_keys(" d" + Keys.ENTER)
            shown('return !!document.getElementById("info")')
            self.assertEqual(info()["href"], f"{local}/nav-echo?step=get&q=a+b%26c+d")
            # failures and refusals: the document stays, the status line says why
            click("home")
            shown('return !!document.getElementById("broken")')
            click("broken")
            browser.switch_to_frame()
            waiting(lambda: "failed" in status(), 30)
            browser.switch_to_frame(browser.find_element("id", "page"))
            # (a new window is a browser tab of its own since B188, test_browser_windows; it is closed here)
            before = browser.window_handles
            viewer_tab = browser.current_window_handle
            click("blank")
            self.until(lambda: len(browser.window_handles) > len(before), 20)
            browser.switch_to_window([h for h in browser.window_handles if h not in before][0])
            browser.close()
            browser.switch_to_window(viewer_tab)
            browser.switch_to_frame()
            start_pid = self.call("runtimes")[0]["pid"]
            # the viewer tab closed, and a new one attached: the current document, same runtime
            browser.switch_to_frame()
            first = browser.current_window_handle
            browser.switch_to_window(browser.open("tab")["handle"])
            browser.navigate(self.viewer_url)
            browser.switch_to_window(first)
            browser.close()
            browser.switch_to_window(browser.window_handles[0])
            shown('return !!document.getElementById("broken")')
            self.assertEqual(self.call("runtimes")[0]["pid"], start_pid)
            self.assertNotEqual(pids[0], pids[1])
            # and it navigates as before
            click("same")
            shown('return !!document.getElementById("info")')
            if os.environ.get("VIEWER_SHOT"):
                browser.switch_to_frame()
                Path(os.environ["VIEWER_SHOT"]).write_bytes(base64.b64decode(browser.screenshot()))
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["exit"], 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertFalse(result["unsupported_ops"], result)
        self.assertEqual(result["bridge_tab"], {"made": False})
        self.assertEqual(result["viewer"]["navigations"], 7, result["navigations"])

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_windows(self):
        """(B188) A new window is a browser tab of its own, with its own runtime; the opener's tab keeps its page"""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        local = f"http://localhost:{self.server.server_port}"
        # (the popup blocker on, as in a user's Firefox: Marionette's own preferences turn it off)
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False, "dom.disable_open_during_load": True})
        browser.start_session()

        def shown(test, timeout=30):
            def check():
                browser.switch_to_frame()
                # (a new tab is blank, "Loading…", until it is pointed at its window's viewer)
                if not browser.execute_script('const s = document.getElementById("status"); return !!s && s.textContent.startsWith("Connected")'):
                    return False
                browser.switch_to_frame(browser.find_element("id", "page"))
                return browser.execute_script(test)
            self.until(check, timeout)

        def new_tab(before):
            self.until(lambda: len(browser.window_handles) > len(before), 20)
            handle = [h for h in browser.window_handles if h not in before][0]
            browser.switch_to_window(handle)
            return handle

        def info():
            return browser.execute_script('return JSON.parse(document.getElementById("info").textContent)')

        def log():
            return browser.execute_script('return JSON.parse(document.getElementById("log").textContent)')
        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            opener = browser.current_window_handle
            shown('return !!document.getElementById("blank")')
            # a target=_blank link: a new tab, showing the new window's runtime page
            before = browser.window_handles
            browser.find_element("id", "blank").click()
            blank = new_tab(before)
            shown('return !!document.getElementById("info")')
            self.assertEqual((info()["href"], info()["opener"], info()["referrer"]),
                             (f"{local}/nav-win-child?step=blank", None, f"{local}/nav-win-start"))
            browser.switch_to_frame()
            self.assertNotEqual(urlsplit(browser.get_url()).netloc, urlsplit(self.viewer_url).netloc)
            # the opener's tab still has its page, which still runs
            browser.switch_to_window(opener)
            shown('return !!document.getElementById("increment")')
            browser.find_element("id", "increment").click()
            shown('return document.getElementById("count").textContent === "1"')
            # window.open: a tab whose page has an opener; their messages
            before = browser.window_handles
            browser.find_element("id", "open").click()
            child = new_tab(before)
            shown('return !!document.getElementById("info")')
            self.assertEqual(info()["opener"], "object")
            browser.switch_to_window(opener)
            shown('return document.getElementById("log").textContent.includes("loaded open")')
            browser.find_element("id", "post-child").click()
            browser.switch_to_window(child)
            shown('return JSON.parse(document.getElementById("info").textContent).got === "reply"')
            # the page closes its window: its tab closes too
            browser.switch_to_window(blank)
            shown('return !!document.getElementById("close")')
            browser.find_element("id", "close").click()
            self.until(lambda: blank not in browser.window_handles, 20)
            browser.switch_to_window(opener)
            shown('return !!document.getElementById("log")')
            self.assertIn({"opened": "object", "closed": False}, log())
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_navigation_empty_document(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()

        def shown(condition):
            browser.switch_to_frame()
            self.until(lambda: browser.execute_script(
                'const f=document.getElementById("page"),d=f.contentDocument;return '
                'document.getElementById("status").textContent.startsWith("Connected") && '
                'f.style.pointerEvents === "auto" && (' + condition + ')'), 10)

        def click(element):
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", element).click()
            browser.switch_to_frame()

        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            shown('!!d.getElementById("empty-document")')
            click("empty-document")
            shown('!d.documentElement && !document.getElementById("back").disabled')
            pid = self.call("runtimes")[0]["pid"]
            # Reconnect while the document remains empty, then recover through outer history UI.
            browser.navigate(self.viewer_url)
            shown('!d.documentElement && !document.getElementById("back").disabled')
            self.assertEqual(self.call("runtimes")[0]["pid"], pid)
            browser.find_element("id", "back").click()
            shown('!!d.getElementById("recover-document")')
            click("recover-document")
            shown('!d.documentElement && !document.getElementById("back").disabled')
            shown('!!d.getElementById("recovered")')
            click("recovered")
            shown('d.getElementById("count").textContent === "1"')
            browser.find_element("id", "back").click()
            shown('!!d.getElementById("empty-document")')
        finally:
            firefox_exit.close(browser)
        self.call("stop", {}); self.proc.wait(timeout=10)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertFalse(result["unsupported_ops"], result)
        self.assertEqual(result["viewer"]["navigations"], 4, result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_navigation_back_while_resyncing(self):
        # Task 1a148 (B358): a toolbar Back pressed while an input call is in flight waits in the
        # viewer's queue; a resynchronization then (a resize here, the page's own scroll in the same
        # way) dropped it and enabled the button again, so the press did nothing. It must be sent.
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        local = f"http://localhost:{self.server.server_port}"

        def shown(suffix, back):
            browser.switch_to_frame()
            self.until(lambda: browser.execute_script(
                "const s = document.getElementById('status').textContent;"
                "return s.startsWith('Connected') && s.endsWith(arguments[0]) && document.getElementById('back').disabled === !arguments[1]",
                script_args=(suffix, back)), 20)

        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            shown(local + "/nav-start", False)
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "frag").click()
            shown(local + "/nav-start#part", True)
            # One task: an input call starts (visibilitychange sends), Back is pressed and queued
            # behind it, and a resize discards the captured input before the call is answered.
            browser.execute_script("""document.dispatchEvent(new Event("visibilitychange"));
                document.getElementById("back").click();
                window.dispatchEvent(new Event("resize"));""")
            shown(local + "/nav-start", False)
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(result["exit"], 0, result)
        self.assertEqual(result["js_errors"], 0, result)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_navigation_controls(self):
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser=Marionette(bin=os.environ["FIREFOX_BIN"],prefs={"marionette.allowSystemAccess":True,
            "browser.aboutwelcome.enabled":False,"browser.shell.checkDefaultBrowser":False})
        browser.start_session()
        local=f"http://localhost:{self.server.server_port}"
        other=f"http://127.0.0.1:{self.server.server_port}"
        def shown(suffix,back,forward):
            browser.switch_to_frame()
            def check():
                return browser.execute_script("""return document.getElementById('status').textContent.startsWith('Connected')
                    && document.getElementById('status').textContent.includes(arguments[0])
                    && document.getElementById('back').disabled===arguments[1]
                    && document.getElementById('forward').disabled===arguments[2];""",script_args=(suffix,not back,not forward))
            self.until(check,30)
            self.assertEqual(browser.get_url(),self.viewer_url)
            self.assertEqual(browser.execute_script("return document.getElementById('page').contentWindow.location.pathname"),"/frame")
        def page_click(id):
            browser.switch_to_frame(browser.find_element("id","page"))
            browser.find_element("id",id).click()
            browser.switch_to_frame()
        def toolbar(id):
            browser.find_element("id",id).click()
        try:
            browser.set_context("content");browser.navigate(self.viewer_url)
            shown(local+"/nav-start",False,False)
            browser.execute_script("""const toolbar=document.querySelector('header');
              toolbar.setAttribute('data-history-violation','');
              new MutationObserver(()=>{
                const status=document.getElementById('status').textContent;
                if ((status.startsWith('Synchronizing')||status.startsWith('Loading')) &&
                    (!document.getElementById('back').disabled||!document.getElementById('forward').disabled))
                  toolbar.setAttribute('data-history-violation',status);
              }).observe(toolbar,{subtree:true,childList:true,characterData:true,attributes:true,attributeFilter:['disabled']});""")
            pid=self.call("runtimes")[0]["pid"]
            page_click("frag")
            shown(local+"/nav-start#part",True,False)
            toolbar("back")
            shown(local+"/nav-start",False,True)
            self.assertEqual(self.call("runtimes")[0]["pid"],pid)
            toolbar("forward")
            shown(local+"/nav-start#part",True,False)
            toolbar("back")
            shown(local+"/nav-start",False,True)
            # Pushing another document drops the forward fragment entry.
            page_click("same")
            shown(local+"/nav-echo?step=same",True,False)
            self.assertNotEqual(self.call("runtimes")[0]["pid"],pid)
            toolbar("back")
            shown(local+"/nav-start",False,True)
            pid=self.call("runtimes")[0]["pid"]
            toolbar("detach")
            self.assertTrue(browser.execute_script("return document.getElementById('back').disabled"))
            self.assertTrue(browser.execute_script("return document.getElementById('forward').disabled"))
            toolbar("attach")
            shown(local+"/nav-start",False,True)
            self.assertEqual(self.call("runtimes")[0]["pid"],pid)
            # Reload keeps the entry and the ones around it, in a new runtime.
            toolbar("reload")
            self.until(lambda: self.call("runtimes")[0]["pid"]!=pid,30)
            shown(local+"/nav-start",False,True)
            toolbar("forward")
            shown(local+"/nav-echo?step=same",True,False)
            page_click("cross")
            shown(other+"/nav-echo?step=cross",True,False)
            toolbar("back")
            shown(local+"/nav-echo?step=same",True,True)
            page_click("replace")
            shown(local+"/nav-echo?step=redirected",True,True)
            page_click("home")
            shown(local+"/nav-start",True,False)
            page_click("scroll-page")
            self.until(lambda: browser.execute_script("return document.getElementById('page').contentWindow.scrollY===200"))
            shown(local+"/nav-start",True,False)
            self.assertEqual(browser.execute_script("return document.querySelector('header').getAttribute('data-history-violation')"),"")
            page_click("broken")
            self.until(lambda: browser.execute_script("return document.getElementById('status').textContent.includes('failed')"),30)
            shown(local+"/nav-start",True,False)
            # A cancelled history traversal must acknowledge the command too.
            page_click("leave-guard")
            self.until(lambda: browser.execute_script("return document.getElementById('page').contentDocument.getElementById('leave-guard').textContent.endsWith('on')"))
            pid=self.call("runtimes")[0]["pid"]
            toolbar("back")
            self.until(lambda: browser.execute_script("return document.getElementById('status').textContent.includes('beforeunload canceled')"),30)
            shown(local+"/nav-start",True,False)
            self.assertEqual(self.call("runtimes")[0]["pid"],pid)
        finally:
            firefox_exit.close(browser)
        self.call("stop",{})
        self.proc.wait(timeout=20)
        result=json.loads((self.root/"result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode,0,result)
        self.assertEqual(result["exit"],0,result)
        self.assertEqual(result["js_errors"],0,result)
        self.assertFalse(result["unsupported_ops"],result)
        self.assertEqual(result["bridge_tab"],{"made":False})

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with the pinned Python environment to drive Firefox")
    def test_browser_images_journey(self):
        """Google Images' journey through the real driver, runtime and API process (task 9316e):
        previews whose CSS is parsed in a temporary document (4215c) and edited through
        CSSStyleRule.style with the panel left open (4336d), a reconnect midway, a pointer burst
        over 160 nested boxes (7c92c, 52da0), then All: a real navigation, reattached on its own"""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()
        local = f"http://localhost:{self.server.server_port}"
        status = lambda: browser.execute_script('return document.getElementById("status").textContent')
        titles = {1: "Red fox", 2: "Green frog", 3: "Blue whale", 4: "Orange cat", 5: "Purple finch"}
        colors = {1: "red", 2: "green", 3: "blue", 4: "orange", 5: "purple"}
        accepted = []  # what the page's handlers should have logged, in order

        def shown(condition, timeout=10):
            """Wait until the viewer is connected, takes input, and its frame passes `condition`
            (a JS expression over `d`, the frame's document); ends in the outer document"""
            browser.switch_to_frame()
            try:
                self.until(lambda: browser.execute_script(
                    'const f=document.getElementById("page"),d=f.contentDocument;return '
                    'document.getElementById("status").textContent.startsWith("Connected") && '
                    'f.style.pointerEvents === "auto" && !!d.documentElement && (' + condition + ')'), timeout)
            except AssertionError:
                seen = browser.execute_script('const d=document.getElementById("page").contentDocument;'
                    'return [document.getElementById("status").textContent, window.wrappedJSObject.__statuses,'
                    '[...d.querySelectorAll("output,pre,h2")].map(e => e.id + "=" + e.textContent)]')
                raise AssertionError(f"waited for {condition}; viewer saw {seen!r}")

        def page_click(element_id):
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", element_id).click()
            browser.switch_to_frame()

        def typed(element_id, text):
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", element_id).send_keys(text)
            browser.switch_to_frame()

        def select(n):
            """Select thumbnail n with the preview open: the mirrored title, image, the size the
            rule's declarations give in both the runtime's layout and the viewer's, and the log"""
            page_click(f"t{n}")
            accepted.append(f"t{n}")
            w, h = 200 + 10 * n, 120 + 5 * n
            shown(f'd.getElementById("title").textContent === {json.dumps(titles[n])} && '
                  f'decodeURIComponent(d.getElementById("preview").getAttribute("src")).includes(\'fill="{colors[n]}"\') && '
                  f'd.getElementById("size").textContent === "{w}x{h}" && '
                  f'getComputedStyle(d.getElementById("panel")).width === "{w}px" && '
                  f'd.getElementById("log").textContent === {json.dumps(" ".join(accepted))}')
            self.assertEqual(browser.execute_script('return document.getElementById("page").contentDocument.getElementById("error").textContent'), "")

        try:
            browser.set_context("content")
            browser.navigate(self.viewer_url)
            shown('!!d.getElementById("t1")')
            # Every status line the viewer shows, to check that none asked for Connect.
            browser.execute_script("""const w = window.wrappedJSObject, s = document.getElementById("status");
                w.__statuses = [s.textContent];
                new MutationObserver(() => { if (w.__statuses.at(-1) !== s.textContent) w.__statuses.push(s.textContent); })
                    .observe(s, {subtree: true, childList: true, characterData: true});""")
            pid = self.call("runtimes")[0]["pid"]
            select(1)
            select(3)
            typed("q", "x")
            accepted.append("q:catsx")
            shown(f'd.getElementById("log").textContent === {json.dumps(" ".join(accepted))}')
            select(2)
            # Reconnect midway: the same runtime, the selection kept, input still works.
            browser.find_element("id", "detach").click()
            browser.find_element("id", "attach").click()
            shown('d.getElementById("title").textContent === "Green frog" && getComputedStyle(d.getElementById("panel")).width === "220px"')
            self.assertEqual(self.call("runtimes")[0]["pid"], pid)
            select(5)
            select(4)
            # The pointer onto All crosses 161 boxes at once: more enter records than the
            # viewer's 256-record local queue holds. Input pauses and resumes on its own.
            browser.switch_to_frame(browser.find_element("id", "page"))
            link = browser.find_element("id", "all")
            browser.actions.perform([browser.actions.sequence("pointer", "mouse", {"pointerType": "mouse"})
                                     .pointer_move(0, 0, origin=link).dict])
            browser.switch_to_frame()
            shown('d.getElementById("enters").textContent === "161 1"')
            self.assertIn("Processing input…", browser.execute_script('return window.wrappedJSObject.__statuses'))
            page_click("all")
            accepted.append("all")
            shown('!!d.getElementById("info")', 30)
            browser.switch_to_frame(browser.find_element("id", "page"))
            info = json.loads(browser.find_element("id", "info").text)
            browser.switch_to_frame()
            self.assertEqual(info, {"href": f"{local}/images-all.html?q=cats", "length": 3, "journey": accepted, "enters": "161 1"})
            self.assertIn(f"{local}/images-all.html?q=cats", status())
            self.assertFalse(browser.execute_script('return document.getElementById("back").disabled'))
            self.assertEqual(browser.execute_script('return document.getElementById("page").contentWindow.location.pathname'), "/frame")
            self.assertNotEqual(self.call("runtimes")[0]["pid"], pid)
            # The destination takes typing and clicks without a manual Connect.
            typed("field", "ok")
            page_click("more")
            shown('d.getElementById("echo").textContent === "ok" && d.getElementById("count").textContent === "1"')
            statuses = browser.execute_script('return window.wrappedJSObject.__statuses')
            self.assertFalse([s for s in statuses if "Click Connect" in s or "queue full" in s.lower()], statuses)
            children = self.children(self.proc.pid)
            self.assertEqual(sorted(children), ["mrt-api", "realsite"], children)
        finally:
            firefox_exit.close(browser)
        self.call("stop", {})
        self.proc.wait(timeout=20)
        result = json.loads((self.root / "result.json").read_text())["demo"]
        self.assertEqual(self.proc.returncode, 0, result)
        self.assertEqual(result["exit"], 0, result)
        self.assertEqual(result["js_errors"], 0, result)
        self.assertFalse(result["unsupported_ops"], result)
        self.assertEqual(result["bridge_tab"], {"made": False})
        self.assertEqual(result["final_url"], f"{local}/images-all.html?q=cats")
        # the first attachment, the manual reconnect, and the destination's own
        self.assertEqual((result["viewer"]["attachments"], result["viewer"]["navigations"]), (3, 1), result["viewer"])
        self.assertEqual((result["viewer"]["navigation_input_dropped"], result["viewer"]["resyncs"]), (0, 0), result["viewer"])

    def until(self, predicate, timeout=10):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            if predicate():
                return
            time.sleep(0.05)
        self.fail("browser condition timed out")


if __name__ == "__main__":
    unittest.main()
