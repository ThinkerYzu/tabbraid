"""Runtime control checks (bench/runtime_control.py): python3 bench/test_runtime_control.py

Broker: the queue, deduplication, cancellation, deadlines, retention and identity checks, against a
viewer channel with no runtime behind it (the test plays the runtime). Service: the real driver and
runtime on local fixtures, with no renderer unless a test attaches one through the viewer API.
"""
import base64
import contextlib
import functools
import http.server
import json
import os
from pathlib import Path
import re
import selectors
import signal
import shutil
import socket
import sqlite3
import ssl
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest.mock import patch
from urllib.parse import quote
from urllib.request import Request, urlopen

import http_viewer
import runtime_control
import ws_echo
from posted_pages import PostedPages
from runtime_control import Broker, ControlError

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent


class Runtime:
    """The test's stand-in for a runtime: takes what Viewer.wait gives and answers control records."""

    def __init__(self, broker, viewer):
        self.broker, self.viewer = broker, viewer

    def take(self):
        # (not the page-state reads the broker sends at readiness: nothing waits for their answer)
        return [e for e in self.viewer.wait({"busy": True, "until": None, "now": 0})["ok"]["events"] if not e.get("id", "").startswith("p-")]

    def answer(self, record, value=None, **reply):
        self.broker.control_result(None, dict({"id": record["id"]}, **({"value": value} if value is not None else {}), **reply))


class BrokerChecks(unittest.TestCase):
    def setUp(self):
        self.broker = Broker()
        self.viewer = http_viewer.Viewer("page", "http://example.test/", [800, 600])
        self.runtime_id = self.broker.runtime_opening("http://example.test/")
        self.broker.runtime_started(self.viewer, None)
        self.broker.waited(None)
        self.doc = self.broker.documents["main"].id
        self.rt = Runtime(self.broker, self.viewer)

    def tearDown(self):
        self.broker.stop()

    def execute(self, op_id, source="return '1'", **kw):
        return self.broker.execute(op_id, self.runtime_id, "main", kw.pop("document_id", self.doc), source, **kw)

    def test_one_order_for_input_and_control(self):
        session = self.viewer.attach([800, 600])["session"]
        self.viewer.ready = self.viewer.viewport_applied = True
        a = self.execute("a")
        self.viewer.input(session, 0, [{"type": "click", "task": 1}])
        b = self.execute("b")
        self.viewer.input(session, 0, [{"type": "click", "task": 2}])
        events = self.rt.take()
        self.assertEqual([e.get("id", e.get("task")) for e in events], [a.record["id"], 1, b.record["id"], 2])
        # (sequence 1: the page-state read at readiness)
        self.assertEqual(a.sequence, [2])
        self.assertEqual(b.sequence, [4])
        self.assertEqual(a.state, "running")
        self.rt.answer(events[2], '"b"')
        self.rt.answer(events[0], '"a"')
        self.assertEqual(self.broker.status("a")["result"], {"kind": "value", "value": "a"})
        self.assertEqual(self.viewer.session, session)

    def test_file_folders(self):
        """page.set_files reads regular files of the given folders only, wherever a path or a link leads (task 7ea6d564)"""
        with tempfile.TemporaryDirectory() as tmp:
            top = Path(tmp).resolve()
            shared, other = top / "shared", top / "shared-not"
            for folder in (shared / "sub", other):
                folder.mkdir(parents=True)
            (shared / "sub" / "a.TXT").write_bytes(b"one")
            (shared / "b.tar.gz").write_bytes(b"")
            (other / "secret").write_bytes(b"secret")
            os.utime(shared / "sub" / "a.TXT", ns=(0, 1700000000123456789))
            for name, to in (("in", "sub/a.TXT"), ("out", other / "secret"), ("dir-out", other), ("gone", "nothing"), ("gone-out", other / "nothing")):
                (shared / name).symlink_to(to)
            (top / "way-in").symlink_to(shared)
            os.mkfifo(shared / "fifo")
            (shared / "closed").write_bytes(b"x")
            (shared / "closed").chmod(0)
            folders = runtime_control.FileFolders([str(top / "way-in")])
            files, data = folders.read([str(shared / "sub/a.TXT"), str(shared / "b.tar.gz"), str(top / "way-in/in"), str(other / "../shared/in")])
            self.assertEqual(files[0], {"name": "a.TXT", "type": "text/plain", "lastModified": 1700000000123, "path": "", "size": 3})
            self.assertEqual([(f["name"], f["type"], f["size"]) for f in files[1:]], [("b.tar.gz", "application/gzip", 0), ("in", "", 3), ("in", "", 3)])
            self.assertEqual(bytes(data), b"oneoneone")

            def refused(path, first=(str(shared / "in"),)):
                with self.assertRaises(ControlError) as caught:
                    folders.read([*first, str(path)])
                self.assertEqual((caught.exception.phase, caught.exception.execution_state), ("admission", "not_started"))
                return caught.exception.code, caught.exception.message.replace(str(path), "PATH", 1)
            outside = refused(other / "secret")
            self.assertEqual(outside, ("file_not_allowed", f"PATH is not in a folder given with --mcp-files: {shared}"))
            for path in (other / "nothing", shared / "out", shared / "dir-out/secret", shared / "dir-out/nothing", shared / "gone-out",
                         shared / "../shared-not/secret", "/etc/passwd", "/dev/null", "/"):
                self.assertEqual(refused(path), outside, path)
            for path in (shared, shared / "sub", shared / "fifo"):
                self.assertEqual(refused(path), ("file_not_allowed", "PATH is not a regular file"))
            self.assertEqual(refused(shared / "gone"), ("file_not_readable", "PATH cannot be read: No such file or directory"))
            if os.getuid():
                self.assertEqual(refused(shared / "closed"), ("file_not_readable", "PATH cannot be read: Permission denied"))
            with patch.object(runtime_control, "MAX_CHOICE_BYTES", 5):
                self.assertEqual(refused(shared / "sub/a.TXT")[0], "files_too_large")
            # a folder on the way is replaced by a link after the check
            real_open = os.open

            def swap(path, *args, **kw):
                (shared / "sub").rename(shared / "was")
                (shared / "sub").symlink_to(other)
                (other / "a.TXT").write_bytes(b"secret")
                return real_open(path, *args, **kw)
            with patch.object(runtime_control.os, "open", swap):
                self.assertEqual(refused(shared / "sub/a.TXT", first=()), outside)
            open_files = [os.readlink(f"/proc/self/fd/{fd}") for fd in os.listdir("/proc/self/fd") if os.path.lexists(f"/proc/self/fd/{fd}")]
            self.assertFalse([f for f in open_files if f.startswith(str(top))])

    def test_set_files_holds_bytes_until_it_ends(self):
        """One page.set_files at a time; its bytes go when it ends, is refused or is cancelled (task 7ea6d564)"""
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "f"
            path.write_bytes(b"x" * (http_viewer.FILE_PIECE + 1))

            def give(op_id, **kw):
                return self.broker.act("page.set_files", op_id, self.runtime_id, "main", kw.pop("document_id", self.doc),
                                       {"target": {"selector": "#f"}, "paths": [str(path)]}, **kw)

            def refused(code, *args, **kw):
                with self.assertRaises(ControlError) as caught:
                    give(*args, **kw)
                self.assertEqual(caught.exception.code, code)
                self.assertEqual((self.viewer.file_pieces, self.broker.files_busy), ({}, False))
            refused("files_disabled", "off")
            self.broker.file_folders = runtime_control.FileFolders([tmp])
            refused("stale_document", "stale", document_id="d-nope")
            refused("invalid_request", "late", timeout_ms=0)
            op = give("a")
            self.assertNotIn(tmp, op.source)
            self.assertEqual(sorted((at, len(piece)) for (_, _, at), piece in self.viewer.file_pieces.items()), [(0, http_viewer.FILE_PIECE), (http_viewer.FILE_PIECE, 1)])
            path.unlink()                               # (a repeat reads nothing)
            self.assertIs(give("a"), op)
            with self.assertRaises(ControlError) as caught:
                give("b")
            self.assertEqual(caught.exception.code, "queue_full")
            self.broker.cancel("a")
            self.assertEqual((op.state, self.viewer.file_pieces, self.broker.files_busy), ("cancelled", {}, False))
            path.write_bytes(b"y")
            op = give("c")
            self.viewer.navigation_committed("http://example.test/2", 2)
            self.assertEqual((op.error["code"], self.viewer.file_pieces, self.broker.files_busy), ("stale_document", {}, False))

    def test_page_needed(self):
        # (GAPS B432) the page-state read sent at readiness is no command
        self.assertIsNone(self.broker.page_needed())
        self.execute("a")
        self.assertEqual(self.broker.page_needed(), "waiting")
        events = self.rt.take()
        self.assertEqual(self.broker.page_needed(), "now")
        self.rt.answer(events[0], '"a"')
        self.assertIsNone(self.broker.page_needed())

    def test_queue_bound_and_control_ops_stay_available(self):
        for i in range(runtime_control.MAX_QUEUED):
            self.execute(f"q{i}")
        with self.assertRaises(ControlError) as e:
            self.execute("over")
        self.assertEqual(e.exception.code, "queue_full")
        self.assertEqual(self.broker.status("q3")["state"], "queued")
        self.assertEqual(self.broker.cancel("q3")["state"], "cancelled")
        self.assertEqual(self.broker.info(self.runtime_id)["runtime_id"], self.runtime_id)
        self.execute("fits")
        big = "x" * runtime_control.MAX_SOURCE
        with self.assertRaises(ControlError):
            self.execute("big", big + "y")

    def test_async_bound(self):
        for i in range(runtime_control.MAX_AWAITING):
            self.execute(f"p{i}", poll="return '1'")
        with self.assertRaises(ControlError) as e:
            self.execute("p-over", poll="return '1'")
        self.assertEqual(e.exception.code, "queue_full")

    def test_duplicate_ids(self):
        a = self.execute("same")
        self.assertIs(self.execute("same"), a)
        with self.assertRaises(ControlError) as e:
            self.execute("same", "return '2'")
        self.assertEqual(e.exception.code, "operation_conflict")
        self.assertEqual(len(self.rt.take()), 1)

    def in_thread(self, fn, *args):
        out = {}
        thread = threading.Thread(target=lambda: out.update(value=fn(*args)))
        thread.start()
        return thread, out

    def take_until(self, predicate, timeout=3):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            for e in self.rt.take():
                if predicate(e):
                    return e
            time.sleep(0.02)
        self.fail("no such record")

    def test_queued_cancel_never_runs_started_cancel_is_acknowledged(self):
        a = self.execute("a")
        out = self.broker.cancel("a")
        self.assertEqual(out["error"]["execution_state"], "not_started")
        self.assertEqual(self.rt.take(), [])
        b = self.execute("b")
        (record,) = self.rt.take()
        self.assertEqual(b.state, "running")
        thread, out = self.in_thread(self.broker.cancel, "b")
        self.rt.answer(record, '"late"')    # (its answer comes before the cancel record's, and is dropped)
        ack = self.take_until(lambda e: e["source"] == 'return "{}"')
        self.rt.answer(ack, "{}")
        thread.join()
        self.assertEqual((out["value"]["state"], out["value"]["error"]["code"], out["value"]["error"]["execution_state"]),
                         ("cancelled", "cancelled", "started"))
        self.assertEqual(self.broker.stats["late_results"], 1)
        self.assertEqual(self.broker.stats["cancel_acks"], 1)
        self.assertNotIn("result", self.broker.status("b"))
        self.assertEqual(self.broker.records, {})

    def test_deadline(self):
        killed = []
        self.broker.kill_runtime = lambda: killed.append(time.monotonic())
        self.execute("queued", timeout_ms=50)
        b = self.execute("taken", timeout_ms=50)
        time.sleep(0.01)
        # (take only the second: the first stays queued)
        self.viewer.withdraw(None, b.record)
        b.record["taken"] = True
        time.sleep(0.2)
        self.assertEqual(self.broker.status("queued")["error"]["execution_state"], "not_started")
        self.assertEqual(self.broker.status("taken")["state"], "cancelling")
        # (its cancel record is never answered: the runtime is terminated, and until it is gone the outcome is unknown)
        self.assertEqual([e["source"] for e in self.rt.take()], ['return "{}"'])
        time.sleep(runtime_control.CANCEL_GRACE_S + 0.2)
        self.assertEqual(len(killed), 1)
        self.assertEqual(self.broker.status("taken")["error"]["code"], "execution_unknown")
        self.assertEqual(self.broker.list()["runtimes"][0]["state"], "terminating")
        with self.assertRaises(ControlError):
            self.execute("after")
        self.broker.runtime_ended()
        out = self.broker.status("taken")
        self.assertEqual((out["state"], out["error"]["code"], out["error"]["execution_state"]),
                         ("failed", "deadline_exceeded", "runtime_terminated"))
        self.assertEqual(self.broker.list()["previous"]["state"], "terminated")
        self.assertEqual(self.broker.list()["previous"]["terminated_by"], {"operation_id": "taken", "reason": "deadline_exceeded"})

    def test_synchronous_turn_limit(self):
        killed = []
        self.broker.kill_runtime = lambda: killed.append(time.monotonic())
        op = self.execute("slow", timeout_ms=60000)
        self.rt.take()          # (taken through Viewer.wait: its turn is timed from now)
        start = time.monotonic()
        while op.state != "cancelling":
            self.assertLess(time.monotonic() - start, runtime_control.SYNC_TURN_S + 0.5)
            time.sleep(0.02)
        self.assertGreaterEqual(time.monotonic() - start, runtime_control.SYNC_TURN_S)
        while not killed:
            self.assertLess(time.monotonic() - start, runtime_control.SYNC_TURN_S + runtime_control.CANCEL_GRACE_S + 0.5)
            time.sleep(0.02)
        self.assertEqual(self.broker.stats["sync_turns"], 1)

    def evaluate(self, op_id, script="() => 1", args=None, **kw):
        return self.broker.evaluate(op_id, self.runtime_id, "main", self.doc, script, args, **kw)

    def test_evaluate_envelopes(self):
        op = self.evaluate("v", "(a) => a", {"s": "'); throw 1; ('"})
        (record,) = self.rt.take()
        # (the arguments travel as JSON text inside a JSON literal, never as code)
        request = json.loads(record["source"].split("__mrtControl.start(", 1)[1].rsplit(");", 1)[0])
        self.assertEqual(json.loads(request["args"]), {"s": "'); throw 1; ('"})
        self.assertNotEqual(request["id"], "v")
        self.rt.answer(record, '{"s":"pending"}')
        self.assertEqual(op.state, "awaiting")
        poll = self.take_until(lambda e: "__mrtControl.poll(" in e["source"])
        self.rt.answer(poll, '{"s":"done","k":"value","v":{"a":[1,null]}}')
        self.assertEqual(self.broker.status("v")["result"], {"kind": "value", "value": {"a": [1, None]}})
        for i, (envelope, expect) in enumerate((
                ('{"s":"done","k":"undefined"}', ("done", None, None)),
                ('{"s":"error","code":"script_error","phase":"compile","message":"SyntaxError"}', ("failed", "script_error", "not_started")),
                ('{"s":"error","code":"unsupported_value","phase":"result","message":"x"}', ("failed", "unsupported_value", "started")),
                ('{"s":"error","code":"made_up","phase":"result","message":"x"}', ("failed", "execution_unknown", "unknown")),
                ('[1]', ("failed", "execution_unknown", "unknown")))):
            self.evaluate(f"e{i}")
            (record,) = self.rt.take()
            self.rt.answer(record, envelope)
            out = self.broker.status(f"e{i}")
            self.assertEqual((out["state"], out.get("error", {}).get("code"), out.get("error", {}).get("execution_state")), expect, envelope)
        self.assertEqual(self.broker.status("e0")["result"], {"kind": "undefined"})

    def test_evaluate_admission(self):
        for args, script in (({"n": float("nan")}, "() => 1"), ({"x": "y" * runtime_control.MAX_ARGS}, "() => 1"),
                             (None, ""), (None, "x" * (runtime_control.MAX_SOURCE + 1)), (None, 5)):
            with self.assertRaises(ControlError) as e:
                self.evaluate("bad", script, args)
            self.assertEqual(e.exception.code, "invalid_request")
        a = self.evaluate("same", "() => 1", [1])
        self.assertIs(self.evaluate("same", "() => 1", [1]), a)
        with self.assertRaises(ControlError) as e:
            self.evaluate("same", "() => 1", [2])
        self.assertEqual(e.exception.code, "operation_conflict")

    def test_evaluate_awaiting_bound(self):
        ops = [self.evaluate(f"a{i}") for i in range(runtime_control.MAX_AWAITING + 1)]
        records = self.rt.take()
        for record in records:
            self.rt.answer(record, '{"s":"pending"}')
        self.assertEqual([o.state for o in ops].count("awaiting"), runtime_control.MAX_AWAITING)
        self.assertEqual(ops[-1].state, "cancelling")
        self.assertEqual(ops[-1].cancel_error[0], "queue_full")
        with self.assertRaises(ControlError) as e:
            self.evaluate("over")
        self.assertEqual(e.exception.code, "queue_full")

    def test_stale_and_replaced_documents(self):
        with self.assertRaises(ControlError) as e:
            self.execute("x", document_id="d-nope")
        self.assertEqual(e.exception.code, "stale_document")
        queued = self.execute("queued")
        running = self.execute("running")
        self.viewer.withdraw(None, running.record)
        running.record["taken"] = True
        self.viewer.navigation_committed("http://example.test/next", 4242)
        self.assertEqual(self.broker.status("queued")["error"]["code"], "stale_document")
        self.assertEqual(self.broker.status("running")["error"]["code"], "document_changed")
        new = self.broker.documents["main"].id
        self.assertNotEqual(new, self.doc)
        self.assertEqual(self.broker.info(self.runtime_id)["pid"], 4242)
        # (a record queued for the old document never reaches the new one)
        self.assertIsNone(self.viewer.control(None, {"type": "control", "id": "c"}, self.viewer.doc_epoch - 1))
        self.assertEqual(self.rt.take(), [])
        with self.assertRaises(ControlError):
            self.execute("old", document_id=self.doc)
        self.execute("new", document_id=new)

    def test_replaced_before_the_first_wait(self):
        """The runtime is ready with the document that replaced the first one before that ever waited, but
        not with a frame's (task 106b0210)."""
        self.broker.runtime_ended()
        self.runtime_id = self.broker.runtime_opening("http://example.test/")
        self.broker.runtime_started(self.viewer, None)
        self.broker.frame_added(7)
        self.broker.document_replaced(7)
        self.assertEqual(self.broker.info(self.runtime_id)["state"], "starting")
        self.viewer.navigation_committed("http://example.test/next", 4242)
        self.assertEqual(self.broker.info(self.runtime_id)["state"], "ready")

    def test_frames(self):
        self.viewer.add_frame(7)
        frame = self.broker.frame_id(7)
        self.assertTrue(frame.startswith("f-"))
        doc = self.broker.documents[frame].id
        op = self.broker.execute("f", self.runtime_id, frame, doc, "return '1'")
        events = self.viewer.wait_frame(7, {"busy": True})["ok"]["events"]
        self.assertEqual([e["id"] for e in events], [op.record["id"]])
        self.assertEqual(self.rt.take(), [])
        self.broker.control_result(7, {"id": events[0]["id"], "value": "5"})
        self.assertEqual(self.broker.status("f")["result"]["value"], 5)
        g = self.broker.execute("g", self.runtime_id, frame, doc, "return '1'")
        self.viewer.remove_frame(7)
        self.assertEqual(self.broker.status("g")["error"]["code"], "stale_document")
        self.assertTrue(g.record is None)
        with self.assertRaises(ControlError) as e:
            self.broker.execute("h", self.runtime_id, frame, doc, "return '1'")
        self.assertEqual(e.exception.code, "frame_not_found")

    # page.info's `injected`: whether a caller's script was admitted since the main document loaded

    def injected(self):
        return self.broker.info(self.runtime_id)["injected"]

    def test_injected_counts_scripts_from_admission(self):
        self.assertIs(self.injected(), False)
        self.execute("queued")
        self.assertIs(self.injected(), True)            # (nothing has taken it)
        self.viewer.navigation_committed("http://example.test/2", 2)
        self.assertIs(self.injected(), False)
        self.doc = self.broker.documents["main"].id
        self.evaluate("e")
        self.assertIs(self.injected(), True)
        # one withdrawn before it ran counts, and its repeat after a navigation is not a new one
        self.assertEqual(self.broker.cancel("e")["error"]["execution_state"], "not_started")
        self.assertIs(self.injected(), True)
        self.viewer.navigation_committed("http://example.test/3", 3)
        self.evaluate("e")
        self.assertIs(self.injected(), False)

    def test_injected_ignores_refused_scripts_and_other_tools(self):
        for refused in (lambda: self.execute("x", document_id="d-nope"), lambda: self.evaluate("y", ""),
                        lambda: self.broker.evaluate("z", self.runtime_id, "f-nope", self.doc, "() => 1")):
            self.assertRaises(ControlError, refused)
        for tool, params in (("page.click", {"target": {"selector": "a"}}), ("page.type", {"target": {"selector": "a"}, "text": "t"}),
                             ("page.key", {"key": "Enter"}), ("page.scroll", {"to": [0, 1]}), ("page.navigate", {"action": "reload"})):
            self.broker.act(tool, tool, self.runtime_id, "main", self.doc, params)
        self.broker.read(self.runtime_id, "main", self.doc)
        self.broker.diagnostics(self.runtime_id)
        self.assertEqual(self.broker.stats["admitted"], 6)
        self.assertIs(self.injected(), False)

    def test_injected_in_a_frame_stays_after_the_frame(self):
        self.viewer.add_frame(7)
        frame = self.broker.frame_id(7)
        self.broker.evaluate("f", self.runtime_id, frame, self.broker.documents[frame].id, "() => 1")
        self.assertIs(self.injected(), True)
        self.broker.document_replaced(7)                # (the frame navigates)
        self.assertIs(self.injected(), True)
        self.viewer.remove_frame(7)
        self.assertIs(self.injected(), True)
        self.viewer.navigation_started("http://example.test/next")
        self.viewer.navigation_committed("http://example.test/next", 2)
        self.assertIs(self.injected(), False)

    def test_injected_stays_when_a_navigation_fails(self):
        self.execute("x")
        self.viewer.navigation_started("http://example.test/next")
        self.viewer.navigation_failed("http://example.test/next", "no")
        self.assertIs(self.injected(), True)

    def test_injected_in_a_frame_of_the_loading_page_carries_over(self):
        # (a destination's frames are listed before it commits; this one is gone again by then)
        self.viewer.navigation_started("http://example.test/next")
        self.viewer.add_frame(8)
        frame = self.broker.frame_id(8)
        self.broker.evaluate("f", self.runtime_id, frame, self.broker.documents[frame].id, "() => 1")
        self.viewer.remove_frame(8)
        self.viewer.navigation_committed("http://example.test/next", 2)
        self.assertIs(self.injected(), True)
        self.viewer.navigation_started("http://example.test/last")
        self.viewer.navigation_committed("http://example.test/last", 3)
        self.assertIs(self.injected(), False)

    def test_injected_carries_over_with_an_open_window(self):
        def navigate(pid, closing=False):
            self.viewer.navigation_started("http://example.test/next")
            if closing:
                self.viewer.window_event(1, "closed")
            self.viewer.navigation_committed("http://example.test/next", pid)
            self.doc = self.broker.documents["main"].id
        self.viewer.window_event(1, "opening", url="http://example.test/w")
        navigate(2)
        self.assertIs(self.injected(), False)           # (no script ever)
        self.execute("x")
        self.viewer.window_event(1, "ready")
        navigate(3)
        self.assertIs(self.injected(), True)
        navigate(4, closing=True)                       # (its last message may have reached this page)
        self.assertIs(self.injected(), True)
        navigate(5)
        self.assertIs(self.injected(), False)

    def test_injected_carries_over_to_a_document_the_page_made(self):
        self.viewer.navigation_committed("http://example.test/", 2, True)
        self.assertIs(self.injected(), False)
        self.doc = self.broker.documents["main"].id
        self.execute("x")
        self.viewer.navigation_committed("http://example.test/", 3, True)
        self.assertIs(self.injected(), True)
        self.viewer.navigation_committed("http://example.test/", 4)
        self.assertIs(self.injected(), False)

    def test_injected_starts_clean_in_a_new_runtime(self):
        self.execute("x")
        self.broker.runtime_ended()
        self.runtime_id = self.broker.runtime_opening("http://example.test/")
        self.assertIs(self.injected(), False)           # (no document yet)
        self.broker.runtime_started(http_viewer.Viewer("page", "http://example.test/", [800, 600]), None)
        self.assertIs(self.injected(), False)

    # page.clear_history

    def clear(self, answers=("main",), timeout_ms=2000, captured=0, cleared=True, before=None, others=()):
        """clear_history while the test answers for the documents named in `answers`; `before` runs once
        their records are out. Its result, or its error's JSON."""
        def call():
            try:
                return self.broker.clear_history(self.runtime_id, self.doc, timeout_ms, others)
            except ControlError as e:
                return e.to_json()
        thread, out = self.in_thread(call)
        end = time.monotonic() + 1
        while not self.broker.clears and thread.is_alive() and time.monotonic() < end:
            time.sleep(0.01)
        if before:
            before()
        for ident, doc in list(self.broker.clears.items()):
            if self.broker.frame_id(doc.fid) in answers:
                self.broker.control_result(doc.fid, {"id": ident, "value": json.dumps(
                    {"s": "done", "k": "value", "v": {"cleared": cleared, "captured": captured}})})
        thread.join(10)
        return out["value"]

    def finish(self, op_id):
        self.execute(op_id)
        self.rt.answer([r for r in self.rt.take() if not r["id"].startswith("h-")][-1], '"secret"')

    def test_clear_history_drops_what_the_broker_keeps(self):
        self.finish("kept")
        self.broker.previous = {"runtime_id": "r-old", "state": "closed", "url": "http://example.test/old"}
        self.broker.request_outcome(None, "fetch", {"url": "http://example.test/late", "call": "start"}, {"ok": {"job": 5}})
        self.viewer.navigation_committed("http://example.test/2", 2)
        self.assertEqual(self.broker.diag.jobs, {})
        self.doc = self.broker.documents["main"].id
        self.broker.request_outcome(None, "fetch", {"url": "http://example.test/x"}, {"ok": {"status": 404}})
        self.broker.diag.commit()
        self.broker.request_outcome(None, "fetch", {"url": "http://example.test/y"}, {"ok": {"status": 404}})   # (staged)
        self.assertEqual(self.clear(captured=3), {"runtime_id": self.runtime_id, "document_id": self.doc, "windows_closed": 0,
                                                  "cleared": list(runtime_control.CLEAR_PARTS)})
        self.assertEqual(self.broker.status("kept"), {"operation_id": "kept", "state": "unknown"})
        self.assertEqual((len(self.broker.retained), self.broker.retained_bytes), (0, 0))
        self.assertNotIn("previous", self.broker.list())
        # a cursor from before stays valid, and what comes later is recorded and kept as ever
        self.broker.request_outcome(None, "fetch", {"url": "http://example.test/z"}, {"ok": {"status": 404}})
        self.broker.documents["main"].ready = False     # (no hand-over: nobody answers one here)
        diag = self.broker.diagnostics(self.runtime_id, 1)
        self.assertEqual([e["url"] for e in diag["entries"]], ["http://example.test/z"])
        self.finish("later")
        self.assertEqual(self.broker.status("later")["state"], "done")
        # (the cleared records are not reported as lost with their document)
        self.viewer.navigation_committed("http://example.test/3", 3)
        self.assertEqual([r for _, _, r in self.broker.diag.staged if r["kind"] == "records_lost"], [])

    def test_clear_history_refuses_another_document(self):
        self.finish("kept")
        for runtime_id, doc, code in ((self.runtime_id, "d-old", "stale_document"), ("r-old", self.doc, "runtime_not_found")):
            with self.assertRaises(ControlError) as e:
                self.broker.clear_history(runtime_id, doc)
            self.assertEqual((e.exception.code, e.exception.execution_state), (code, "not_started"))
        self.assertRaises(ControlError, self.broker.clear_history, self.runtime_id, self.doc, 0)
        self.assertEqual(self.broker.status("kept")["state"], "done")

    def incomplete(self, out, *parts):
        self.assertEqual(out["code"], "clear_incomplete", out)
        self.assertEqual(set(out["not_cleared"]), set(parts), out)
        self.assertEqual(out["cleared"], [p for p in runtime_control.CLEAR_PARTS if p not in parts])
        for part in parts:
            self.assertIn(part, out["message"])
        return out["not_cleared"]

    def test_clear_history_reports_what_is_left(self):
        in_page = ("history", "session_storage", "diagnostics")
        self.finish("kept")
        # the page does not answer, or is about to navigate: the rest is still cleared
        self.incomplete(self.clear(answers=(), timeout_ms=100), *in_page)
        self.assertEqual(self.broker.status("kept")["state"], "unknown")
        self.assertEqual(self.broker.clears, {})
        self.incomplete(self.clear(cleared=False), *in_page)
        # a frame that does not answer; one still loading, and one that goes meanwhile, are no failure
        self.viewer.add_frame(7)
        self.viewer.add_frame(8)
        self.broker.waited(7)
        frame = self.broker.frame_id(7)
        self.assertIn(frame, self.incomplete(self.clear(timeout_ms=300), "session_storage", "diagnostics")["session_storage"])
        self.assertIn("windows_closed", self.clear(before=lambda: self.viewer.remove_frame(7)))
        # an operation that does not finish, here or in the MCP service
        self.execute("running")
        self.assertIn("1 unfinished", self.incomplete(self.clear(timeout_ms=300), "operations")["operations"])
        self.broker.cancel("running")
        self.incomplete(self.clear(others=[lambda: 1]), "operations")
        # the page navigates, or a navigation is loading at the end
        self.incomplete(self.clear(before=lambda: self.viewer.navigation_started("http://example.test/2")), *in_page)
        self.incomplete(self.clear(before=lambda: self.viewer.navigation_committed("http://example.test/2", 2)), *in_page)

    def test_clear_history_closes_windows(self):
        running, forgotten = [4], []

        class Frames:
            close_windows = staticmethod(lambda timeout: (2, list(running)))
            running_windows = staticmethod(lambda: list(running))
            forget_history = staticmethod(lambda: forgotten.append(1))
            frame_url = {}
        self.broker.slot["frames"] = Frames
        self.assertIn("4", self.incomplete(self.clear(), "windows")["windows"])
        running.clear()
        self.assertEqual(self.clear()["windows_closed"], 2)
        # (one that opened while the command ran)
        self.incomplete(self.clear(before=lambda: running.append(5)), "windows")
        self.assertEqual(len(forgotten), 3)

    def test_async_polls_without_holding_the_queue(self):
        op = self.execute("p", poll="return 'poll'")
        (start,) = self.rt.take()
        self.rt.answer(start, '{"pending": true}')
        self.assertEqual(op.state, "awaiting")
        other = self.execute("other")
        deadline = time.monotonic() + 2
        seen = []
        while time.monotonic() < deadline and not any(e.get("source") == "return 'poll'" for e in seen):
            seen += self.rt.take()
            time.sleep(0.02)
        self.assertEqual(seen[0]["id"], other.record["id"])
        poll = next(e for e in seen if e.get("source") == "return 'poll'")
        self.rt.answer(poll, '"settled"')
        self.assertEqual(self.broker.status("p")["result"]["value"], "settled")
        self.assertGreaterEqual(len(op.sequence), 2)

    def test_results_and_retention(self):
        for value, reply, code in ((None, {"error": "threw", "message": "boom"}, "script_error"),
                                   (None, {"error": "result is not a string: object"}, "unsupported_value"),
                                   ("not json", {}, "unsupported_value")):
            op = self.execute("r" + code + str(value))
            (record,) = self.rt.take()
            self.rt.answer(record, value, **reply)
            self.assertEqual(self.broker.status(op.id)["error"]["code"], code)
        for i in range(runtime_control.RETAIN_COUNT + 3):
            self.execute(f"k{i}")
            (record,) = self.rt.take()
            self.rt.answer(record, "null")
        self.assertEqual(self.broker.status("k0"), {"operation_id": "k0", "state": "unknown"})
        self.assertEqual(self.broker.status(f"k{runtime_control.RETAIN_COUNT + 2}")["result"], {"kind": "value", "value": None})
        self.assertLessEqual(len(self.broker.retained), runtime_control.RETAIN_COUNT)

    def test_runtime_end_fails_operations_and_frees_the_slot(self):
        self.execute("q")
        r = self.execute("r")
        self.viewer.withdraw(None, r.record)
        r.record["taken"] = True
        self.broker.runtime_ended("crashed")
        self.assertEqual(self.broker.status("q")["error"]["execution_state"], "not_started")
        self.assertEqual(self.broker.status("r")["error"]["execution_state"], "unknown")
        self.assertEqual(self.broker.list(), {"runtimes": [], "previous": {"runtime_id": self.runtime_id, "state": "exited",
                                                                         "url": "http://example.test/", "error": "crashed"}})
        self.assertNotEqual(self.broker.runtime_opening("http://example.test/"), self.runtime_id)
        with self.assertRaises(ControlError) as e:
            self.broker.runtime_opening("http://example.test/")
        self.assertEqual(e.exception.code, "runtime_exists")


FIXTURES = {
    "main.html": """<!doctype html><title>main</title><button id=b>b</button><output id=n>0</output>
<iframe id=child src="http://127.0.0.1:@PORT@/child.html" width=200 height=100></iframe>
<script>
window.log = [];
let n = 0;
document.getElementById('b').addEventListener('click', () => { log.push('click'); window.clicked = true;
  document.getElementById('n').textContent = String(++n); });
</script>""",
    "child.html": "<!doctype html><title>child</title><p>child</p><script>window.childMark = 'child:' + location.host;</script>",
    # a window that keeps setting its opener's location to a javascript: URL and says what its own
    # title is; a message to it is a URL to send the opener to
    "reach.html": """<!doctype html><title>reach</title><script>
const timer = setInterval(() => {
  opener.location = 'javascript:document.title="reached";void 0';
  opener.postMessage([document.title, location.search], '*');
}, 100);
onmessage = e => { clearInterval(timer); opener.location = e.data; };
</script>""",
    # a window that sets its opener's location as a message tells it to, and says what came of it. A
    # click opens the window at ?next=, which the messages are then for, and whose answers it passes on
    "up.html": """<!doctype html><title>up</title><p id=keep>up</p><script>
const next = new URLSearchParams(location.search).get('next'), tell = data => opener && opener.postMessage(data, '*');
let child = null, onClick = null;
const go = ({ url, how, click }) => {
  const clicked = click ? ' clicked' : '';
  try {
    if (how === 'replace') opener.location.replace(url); else if (how === 'href') opener.location.href = url; else opener.location = url;
    tell(how + ' set' + clicked);
  } catch (e) { tell(how + ' ' + (e instanceof DOMException) + ' ' + e.name + clicked); }
};
onmessage = ({ source, data }) => {
  if (source !== opener) tell(data);
  else if (child) child.postMessage(data, '*');
  else if (data.click) onClick = () => go(data);
  else if (data.delay) setTimeout(() => setInterval(go, 100, data), data.delay);
  else go(data);
};
document.getElementById('keep').onclick = () => { if (next) child = open(next); else if (onClick) onClick(); };
tell('loaded ' + location.pathname + location.search);
</script>""",
    # a window's later document that uses its opener only while it loads, as an OAuth callback page
    # does. ?ask stays in its script until the opener's answer has been sent
    "early.html": """<!doctype html><title>early</title><script>
const [how, url] = location.search.slice(1).split('=').map(decodeURIComponent), tell = data => opener.postMessage(data, '*');
onmessage = e => { if (e.source === opener) tell('got ' + e.data + ' ' + document.readyState); };
tell('early ' + how);
if (how === 'ask') { const end = Date.now() + 1500; while (Date.now() < end); }
if (how === 'go') { try { opener.location = url; tell('set'); } catch (e) { tell(e.name); } }
if (how === 'close') { close(); tell('after close'); }
if (how === 'close-go') { close(); opener.location = url; }
while (how === 'loop');
</script>""",
    "second.html": "<!doctype html><title>second</title><p>second</p>",
    "frames.html": """<!doctype html><title>frames</title><p id=p>frames</p>
<iframe id=same src="same.html"></iframe>
<iframe id=other src="http://127.0.0.1:@PORT@/child.html" width=200 height=100></iframe>""",
    "same.html": "<!doctype html><title>same</title><p id=s>same-origin frame</p>",
    # a cross-origin frame inside a same-origin frame (B249)
    "nested.html": """<!doctype html><title>nested</title><iframe id=outer src="outer.html"></iframe>""",
    "outer.html": """<!doctype html><title>outer</title>
<iframe src="http://127.0.0.1:@PORT@/child.html?nested" width=200 height=100></iframe>""",
    # (a page that replaces what an encoder would use: the helper's captured built-ins are unaffected;
    # nor are the bridge's requests, built without Object.assign and sent with the JSON the window had
    # before the page's scripts, GAPS B250: a result goes back in a request with a `value` member)
    "tampered.html": """<!doctype html><title>tampered</title><script>
Array.isArray = () => false; Object.keys = () => []; Object.getOwnPropertyDescriptor = () => undefined;
Object.defineProperty(Object.prototype, 'enumerable', {get() { return true; }, configurable: true});
Object.prototype.then = undefined;
Promise.prototype.then = function () { throw new Error('tampered then'); };
Reflect.ownKeys = () => []; Function = function () { throw new Error('tampered Function'); };
JSON.stringify = () => '"tampered"'; JSON.parse = () => ({tampered: true});
Object.defineProperty(Object.prototype, 'ok', {get() { return 'tampered'; }, configurable: true});
Object.prototype.toJSON = function () { return 'tampered'; };
Array.prototype.toJSON = function () { return 'tampered'; };
Object.defineProperty(Object.prototype, 'value', {get() { return 'tampered'; }, configurable: true});
</script>""",
    # (a page whose Object.prototype has a `get`: a descriptor literal the runtime makes after the
    # page's scripts would inherit it, GAPS B256; querySelectorAll's NodeList is built then)
    "inherited-get.html": """<!doctype html><title>inherited get</title><script>
Object.defineProperty(Object.prototype, 'get', {value: function () { return 'tampered'; }, configurable: true});
</script>""",
    # (a page that replaces the built-ins' static functions with ones that throw: the runtime's code
    # that runs after the page's scripts uses the ones the window had at load, GAPS B259)
    "replaced-builtins.html": """<!doctype html><title>replaced</title><p>a</p><p>b</p><script>
const no = (o, name) => { o[name] = function () { throw new Error('page ' + name); }; };
for (const n of ['isArray', 'from', 'of']) no(Array, n);
for (const n of ['getPrototypeOf', 'setPrototypeOf', 'assign', 'entries', 'keys', 'create', 'freeze',
                 'getOwnPropertyDescriptor', 'getOwnPropertyDescriptors', 'defineProperty']) no(Object, n);
for (const n of ['max', 'min', 'round', 'floor', 'trunc']) no(Math, n);
for (const n of ['apply', 'get', 'has', 'ownKeys', 'construct']) no(Reflect, n);
for (const n of ['isFinite', 'isNaN', 'isSafeInteger']) no(Number, n);
for (const n of ['resolve', 'reject']) no(Promise, n);
no(String, 'fromCharCode');
</script>""",
    # a Slate-style editor (task 0e329, B423): it cancels each beforeinput and edits its model at the
    # event's first target range; `ranges` has each beforeinput's range count and offsets
    "slate.html": """<!doctype html><title>slate</title>
<div id=ed contenteditable><span>ab</span></div>
<script>
window.model = 'ab'; window.ranges = [];
const ed = document.getElementById('ed');
const at = (n, o) => { const r = document.createRange(); r.setStart(ed, 0); r.setEnd(n, o); return r.toString().length; };
ed.addEventListener('beforeinput', e => {
  const list = e.getTargetRanges();
  if (!list.length) { ranges.push('none'); return; }
  const s = at(list[0].startContainer, list[0].startOffset), t = at(list[0].endContainer, list[0].endOffset);
  ranges.push(list.length + ':' + s + '-' + t);
  e.preventDefault();
  model = model.slice(0, s) + (e.inputType === 'insertText' ? e.data : '') + model.slice(t);
  const span = document.createElement('span'); span.textContent = model; ed.replaceChildren(span);
  getSelection().collapse(span.firstChild || span, s + (e.inputType === 'insertText' ? e.data.length : 0));
});
</script>""",
    # the basic actions' page: every event the actions fire, in order, in `log`
    "form.html": """<!doctype html><title>form</title>
<form id=f action="/second.html" method=get>
<input id=q name=q value="ab"> <input id=cb type=checkbox name=cb> <label id=lab for=cb>check</label>
<input id=r1 type=radio name=r value=1 checked> <input id=r2 type=radio name=r value=2>
<textarea id=ta name=ta></textarea> <button id=go type=submit>go</button>
</form>
<div id=ce contenteditable>hello</div>
<input id=dis disabled> <input id=ro readonly value=x> <input id=nofocus> <button id=keep>keep</button>
<p class=two>1</p><p class=two>2</p><div id=hidden style="display:none">h</div>
<div style="position:relative;height:40px"><button id=covered>c</button>
<div id=cover style="position:absolute;left:0;top:0;width:300px;height:40px;background:red"></div></div>
<a id=frag href="#here">frag</a> <a id=away href="/second.html">away</a>
<div id=box style="overflow:auto;height:50px;width:100px"><div style="height:500px">tall</div></div>
<div id=here style="height:3000px">here</div>
<script>
window.log = [];
const name = t => t === document ? 'document' : t === window ? 'window' : (t.id || t.localName);
for (const t of ['pointerdown', 'mousedown', 'focus', 'blur', 'pointerup', 'mouseup', 'click', 'keydown', 'keypress',
                 'beforeinput', 'input', 'keyup', 'change', 'submit', 'contextmenu', 'auxclick'])
  document.addEventListener(t, e => log.push(e.type + ':' + name(e.target) + (e.isTrusted ? '' : ':untrusted')), true);
document.getElementById('q').addEventListener('keydown', e => { if (e.key === 'z') e.preventDefault(); });
document.getElementById('q').addEventListener('beforeinput', e => { if (e.data === 'y') e.preventDefault(); });
document.getElementById('cb').addEventListener('click', e => { if (window.cancelBox) e.preventDefault(); });
document.getElementById('nofocus').addEventListener('mousedown', e => e.preventDefault());
document.getElementById('keep').addEventListener('pointerdown', () => setTimeout(() => log.push('timer'), 0));
document.getElementById('f').addEventListener('submit', e => { if (window.cancelSubmit) e.preventDefault(); });
window.addEventListener('beforeunload', e => { if (window.stay) e.preventDefault(); });
window.onbeforeunload = () => window.stayText ? {toString: () => 'leave?'} : undefined;
window.addEventListener('popstate', e => log.push('popstate:' + location.hash));
</script>""",
    # page.diagnostics: console errors and warnings, uncaught errors and rejections, at load
    "diag.html": """<!doctype html><title>diag</title>
<iframe id=other src="http://127.0.0.1:@PORT@/diagchild.html" width=200 height=100></iframe>
<script>
console.log('a log line is not recorded');
console.warn('warned', 1, {a: [1, 2]});
console.error(new TypeError('bad thing'));
setTimeout(() => { throw new Error('timer threw'); }, 0);
Promise.reject(new RangeError('nobody caught'));
reportError(new Error('reported'));
window.addEventListener('error', e => { if (String(e.message).includes('cancel me')) e.preventDefault(); });
reportError(new Error('cancel me'));
</script>
<script>throw new SyntaxError('script threw');</script>""",
    "diagchild.html": "<!doctype html><title>diagchild</title><script>console.error('child error', location.host);</script>",
    # page.diagnostics: what the runtime reports itself, with the page's console silenced (B252)
    "diagnative.html": """<!doctype html><title>diagnative</title>
<iframe id=same src="/diagsame.html" width=200 height=100></iframe>
<script>
console.error = () => {};
console.warn = function () {};
console.error('silenced call');
const mo = new MutationObserver(() => { mo.disconnect(); throw new Error('observer threw'); });
mo.observe(document.body, {childList: true});
document.body.append(document.createElement('p'));
customElements.define('x-bad', class extends HTMLElement { connectedCallback() { throw new Error('reaction threw'); } });
document.body.append(document.createElement('x-bad'));
setTimeout(() => { throw new Error('silenced timer threw'); }, 0);
addEventListener('custom', () => { throw new Error('listener threw'); });
dispatchEvent(new Event('custom'));
</script>
<script>throw new Error('silenced script threw');</script>""",
    "diagsame.html": """<!doctype html><title>diagsame</title><script>
console.warn('same warn');
setTimeout(() => { throw new Error('same timer threw'); }, 0);
</script>""",
    "framed.html": """<!doctype html><title>framed</title><p>outer</p>
<iframe id=other src="http://127.0.0.1:@PORT@/childform.html" width=300 height=100></iframe>""",
    "childform.html": """<!doctype html><title>childform</title><input id=c value="in">
<script>window.log = []; document.addEventListener('input', e => log.push('input:' + e.target.id), true);</script>""",
}


class Service(unittest.TestCase):
    """The driver in control mode (VIEWER_CONTROL) with the real runtime."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="mrt-control-")
        self.addCleanup(self.tmp.cleanup)   # (runs even when tearDown fails)
        self.root = Path(self.tmp.name)
        site = self.root / "site"
        site.mkdir()

        class Quiet(PostedPages, http.server.SimpleHTTPRequestHandler):
            counts = {}

            def log_message(self, *args):
                pass

            def end_headers(self):
                if "nostore" in self.path:
                    self.send_header("Cache-Control", "no-store")
                super().end_headers()

            def do_GET(handler):
                if handler.posted_page():
                    return
                if not handler.path.startswith("/slow?"):
                    return super().do_GET()
                slow.append(handler.path.partition("?")[2])
                time.sleep(0.5)
                handler.send_response(200)
                handler.send_header("Content-Type", "text/html")
                handler.end_headers()
                handler.wfile.write(b"<!doctype html><title>slow</title><p>slow</p>")

            def do_POST(handler):
                if handler.posted_page():
                    return
                posted.append((handler.path, handler.headers["Content-Type"], handler.rfile.read(int(handler.headers["Content-Length"]))))
                handler.do_GET()

        self.answers = Quiet.counts     # the requests each page of posted_pages.py had
        self.posted = posted = []   # (path, content type, body) of each form posted
        self.slow = slow = []       # the queries of /slow, which answers after half a second
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(site)))
        for name, text in FIXTURES.items():
            (site / name).write_text(text.replace("@PORT@", str(self.server.server_port)))
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.base = f"http://localhost:{self.server.server_port}/"
        self.proc = None
        self.driver_env = {}        # what a test adds to the driver's environment

    def start(self, url=None):
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(("MRT_", "API_", "REALSITE", "REPLAY", "BRIDGE_", "MINI_", "VIEWER_"))
               and k not in ("ONLY", "EXTRA_SITES", "NO_FIREFOX", "INTERACTIVE", "INTERACTIVE_S", "RENDER", "HEAP_SCAN", "DISPLAY", "WAYLAND_DISPLAY")}
        for key in ("REALSITE_BIN", "API_BIN"):
            if os.environ.get(key):
                env[key] = os.environ[key]
        env.update(VIEWER_HTTP="127.0.0.1:0", VIEWER_CONTROL=str(self.root / "token"), FIREFOX_BIN="/nonexistent/firefox",
                   REALSITES_PROFILE=str(self.root / "profile"), MINI_OUT=str(self.root / "result.json"),
                   MINI_DIR=str(self.root / "logs"), MRT_CONSOLE_DIR=str(self.root / "console"), REALSITE_ARGS="--console", **self.driver_env)
        if url:
            env.update(ONLY="page", EXTRA_SITES=json.dumps({"page": url}))
        # a test may start the driver again (Evaluate.open() does on each call): the old one is
        # stopped first, or it and its interactive realsite outlive the run (task e0299)
        self.stop()
        self.stderr = open(self.root / "driver.log", "w")
        self.proc = subprocess.Popen([sys.executable, "-S", str(HERE / "mini_realsites.py")], env=env,
                                     stdout=subprocess.PIPE, stderr=self.stderr, text=True)
        selector = selectors.DefaultSelector()
        selector.register(self.proc.stdout, selectors.EVENT_READ)
        try:
            self.assertTrue(selector.select(15), "service did not start")
            line = self.proc.stdout.readline()
            self.assertTrue(line.startswith("VIEWER_URL "), line + (self.root / "driver.log").read_text())
        finally:
            selector.close()
        self.viewer_url = line.split()[1]
        self.origin = self.viewer_url.split("/?")[0]
        self.viewer_token = self.viewer_url.split("token=")[1]
        self.proc.stdout.readline()  # CONTROL ...
        self.assertEqual(os.stat(self.root / "token").st_mode & 0o777, 0o600)
        self.token = (self.root / "token").read_text().strip()

    def control(self, op, body=None, token=None, headers=None):
        req = Request(self.origin + "/control/" + op, data=json.dumps(body or {}).encode(),
                      headers={"Authorization": "Bearer " + (token or self.token), "Content-Type": "application/json", **(headers or {})})
        with urlopen(req, timeout=60) as response:
            return json.load(response)

    def ok(self, op, body=None):
        out = self.control(op, body)
        self.assertIn("result", out, out)
        return out["result"]

    def api(self, path, body=None):
        req = Request(self.origin + "/api/" + path, data=None if body is None else json.dumps(body).encode(),
                      headers={"X-Viewer-Token": self.viewer_token, "Content-Type": "application/json"})
        with urlopen(req, timeout=10) as response:
            return json.load(response)

    def run_js(self, info, source, op_id, frame="main", **kw):
        doc = next(f["document_id"] for f in info["frames"] if f["frame_id"] == frame)
        return self.control("broker.execute", dict({"operation_id": op_id, "runtime_id": info["runtime_id"], "frame_id": frame,
                                                    "document_id": doc, "source": source}, **kw))

    def stop(self):
        """Stop the driver start() began, if any; SIGINT lets it end its realsite first."""
        if self.proc:
            if self.proc.poll() is None:
                self.proc.send_signal(signal.SIGINT)
                try:
                    self.proc.wait(timeout=30)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
                    self.proc.wait()
            self.proc.stdout.close()
            self.stderr.close()
            self.proc = None

    def leftovers(self):
        """The processes still alive that this test started: those whose environment holds its MINI_DIR.

        The environment, not the process tree: a realsite whose driver died is reparented away
        from it, but keeps the environment the driver gave it.
        """
        mark = b"\0MINI_DIR=" + str(self.root / "logs").encode() + b"\0"
        found = []
        for entry in Path("/proc").iterdir():
            if not entry.name.isdigit() or int(entry.name) == os.getpid():
                continue
            try:
                environ = b"\0" + (entry / "environ").read_bytes()
                if mark in environ:
                    found.append((int(entry.name), (entry / "cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace").strip()))
            except OSError:   # (gone, or another user's)
                pass
        return found

    def tearDown(self):
        self.stop()
        self.server.shutdown()
        self.server.server_close()
        # every driver and realsite the test started has ended; a leftover is killed, then reported
        end = time.monotonic() + 10
        while (left := self.leftovers()) and time.monotonic() < end:
            time.sleep(0.1)
        for pid, _ in left:
            try:
                os.kill(pid, signal.SIGKILL)
            except OSError:
                pass
        self.assertEqual(left, [], "processes this test started are still running")

    def test_live_class_collections(self):
        self.start()
        info = self.ok("runtime.open", {"url": self.base + "second.html"})
        source = r"""
        const logs = [];
        const console = {log: (...args) => logs.push(args.map(String).join(' '))};

        const root = document.createElement('div');
        root.innerHTML = '<span id="a" class="live-hit x"></span><span id="b" name="alias" class="live-hit x"></span>';
        let conversions = 0;
        const live = root.getElementsByClassName({toString(){conversions++;return 'live-hit x';}});
        const fixed = root.querySelectorAll('.live-hit');
        const doc = document.getElementsByClassName('live-hit');
        console.log(live instanceof HTMLCollection, Array.isArray(live), live.length, conversions, doc.length);
        console.log(live[0].id, live.item(1).id, live.namedItem('alias').id, live.alias?.id, Object.keys(live).join(','));
        root.firstChild.className = 'live-hit';
        console.log(live.length, live[0].id, live.a === undefined, live.item(1) === null, '1' in live);
        root.firstChild.className = 'live-hit x';
        let removed = 0;
        while (live.length && removed < 6) { live[0].remove(); removed++; }
        console.log('remove', removed, live.length, root.children.length, fixed.length, live[0] === undefined);
        const c = document.createElement('span'); c.id = 'fresh'; c.className = 'live-hit x'; root.appendChild(c);
        document.body.appendChild(root);
        console.log('append',live.length,live.fresh === c,doc.length,Object.getOwnPropertyDescriptor(live,'0').value === c);
        const iterator = live[Symbol.iterator]();
        console.log('iterate',iterator.next().value === c);
        const d = document.createElement('span'); d.className = 'live-hit x'; root.appendChild(d);
        console.log('iterate append',iterator.next().value === d,iterator.next().done,doc.length);
        root.remove();
        console.log('detach',live.length,doc.length,conversions);

        return JSON.stringify(logs);
        """
        result = self.run_js(info, source, "live-class-collections")
        self.assertEqual(result["result"]["result"]["value"], [
            "true false 2 1 0", "a b b b 0,1", "1 b true true false",
            "remove 2 0 0 2 true", "append 1 true 1 true", "iterate true",
            "iterate append true true 2", "detach 2 0 1",
        ])

    def test_cross_compartment_node_arguments(self):
        self.start()
        info = self.ok("runtime.open", {"url": self.base + "second.html"})
        source = r"""
        const child = __mrtWindows(14, '<!doctype html><html><body><p id=k>fixture</p></body></html>',
                                   'https://node-fixture.test', true, false, 300, 150);
        const node = child.document.getElementById('k');
        const getter = Object.getOwnPropertyDescriptor(Node.prototype, 'childNodes').get;
        const out = {};
        try {
          try { out.children = Reflect.apply(getter, node, []).length; } catch(e) { out.children = 'rejected'; }
          try {
            document.body.appendChild(node);
            out.adopted = node.parentNode === document.body && node.ownerDocument === document;
            out.clone = Node.prototype.cloneNode.call(node, true).textContent;
            out.identity = Node.prototype.isSameNode.call(node, document.getElementById('k'));
          } catch(e) { out.argument = 'rejected'; }
          out.invalid = [];
          for (const fake of [{}, Object.create(Node.prototype), new Proxy(node, {}),
                              child.eval('new Proxy(document.body, {})')]) {
            let receiver = false, argument = false;
            try { Reflect.apply(getter, fake, []); } catch(e) { receiver = true; }
            try { document.body.appendChild(fake); } catch(e) { argument = true; }
            out.invalid.push([receiver, argument]);
          }
          return JSON.stringify(out);
        } finally { __mrtWindows(15, child); }
        """
        result = self.run_js(info, source, "cross-compartment-nodes")
        self.assertEqual(result["result"]["result"]["value"], {
            "children": 1, "adopted": True, "clone": "fixture", "identity": True,
            "invalid": [[True, True]] * 4,
        })

    def test_access_policy(self):
        self.start()
        # (the renderer's token is not a control token)
        for headers, token, code in (({}, "wrong", 401), ({}, self.viewer_token, 401),
                                     ({"Origin": "http://elsewhere.test"}, None, 403)):
            with self.assertRaises(Exception) as e:
                self.control("runtime.list", token=token, headers=headers)
            self.assertEqual(e.exception.code, code)
            e.exception.close()
        self.assertEqual(self.ok("runtime.list"), {"runtimes": []})
        self.assertEqual(self.api("runtimes"), [])

    def test_detached_open_close_reopen(self):
        self.start()
        info = self.ok("runtime.open", {"url": self.base + "second.html"})
        self.assertEqual((info["state"], info["renderer"]), ("ready", {"attached": False}))
        self.assertTrue(info["runtime_id"].startswith("r-") and str(info["pid"]) not in info["runtime_id"])
        self.assertEqual(self.control("runtime.open", {"url": self.base + "second.html"})["error"]["code"], "runtime_exists")
        out = self.run_js(info, "return JSON.stringify([document.title, document.readyState !== 'loading'])", "t1")
        self.assertEqual(out["result"]["result"]["value"], ["second", True])
        self.assertEqual(self.api("runtimes")[0]["pid"], info["pid"])
        closed = self.ok("runtime.close", {"runtime_id": info["runtime_id"]})
        self.assertEqual(closed["state"], "closed")
        self.assertEqual(self.ok("runtime.list")["runtimes"], [])
        self.assertEqual(self.api("runtimes"), [])
        again = self.ok("runtime.open", {"url": self.base + "second.html"})
        self.assertNotEqual(again["runtime_id"], info["runtime_id"])
        self.assertNotEqual(again["pid"], info["pid"])
        self.assertNotEqual(again["frames"][0]["document_id"], info["frames"][0]["document_id"])
        self.assertEqual(again["viewer_url"], info["viewer_url"])
        self.assertEqual(self.run_js(info, "return '1'", "t2")["error"]["code"], "runtime_not_found")
        self.assertEqual(self.ok("operation.status", {"operation_id": "t1"})["state"], "done")
        # (a failed open frees the slot and says why; the listener stays)
        self.ok("runtime.close", {"runtime_id": again["runtime_id"]})
        failed = self.control("runtime.open", {"url": f"http://127.0.0.1:{self.free_port()}/x.html"})
        self.assertEqual(failed["error"]["code"], "runtime_exited")
        self.assertEqual(self.ok("runtime.list")["previous"]["state"], "failed")
        self.assertEqual(self.ok("runtime.open", {"url": self.base + "second.html"})["state"], "ready")

    def test_open_a_page_that_goes_on_while_it_loads(self):
        """runtime.open returns with the document that a page reloads or leaves for before its first idle
        moment (task 106b0210)."""
        (self.root / "site" / "again.html").write_text("""<!doctype html><title>first</title><script>
if (sessionStorage.again) document.title = 'again';
else { sessionStorage.again = 1; location.reload(); }
</script>""")
        (self.root / "site" / "leaves.html").write_text("<!doctype html><script>location.href = 'second.html';</script>")
        self.start()
        for page, end, title in (("again.html", "again.html", "again"), ("leaves.html", "second.html", "second")):
            with self.subTest(page):
                info = self.ok("runtime.open", {"url": self.base + page})
                self.assertEqual((info["state"], info["url"]), ("ready", self.base + end))
                self.assertEqual(self.run_js(info, "return JSON.stringify(document.title)", page)["result"]["result"]["value"], title)
                self.assertEqual(self.ok("runtime.list")["runtimes"][0]["state"], "ready")
                self.ok("runtime.close", {"runtime_id": info["runtime_id"]})

    @staticmethod
    def free_port():
        import socket
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            return s.getsockname()[1]

    def wait_frame(self, info_id):
        end = time.monotonic() + 20
        while time.monotonic() < end:
            info = self.ok("page.info", {"runtime_id": info_id})
            frames = [f for f in info["frames"] if f["frame_id"] != "main" and f["ready"]]
            if frames:
                return info, frames[0]
            time.sleep(0.2)
        self.fail("the child frame's runtime did not become ready")

    def test_url_launch_frames_and_navigation(self):
        self.start(self.base + "main.html")
        end = time.monotonic() + 30
        while not self.ok("runtime.list")["runtimes"] or self.ok("runtime.list")["runtimes"][0]["state"] != "ready":
            self.assertLess(time.monotonic(), end)
            time.sleep(0.1)
        rid = self.ok("runtime.list")["runtimes"][0]["runtime_id"]
        info, frame = self.wait_frame(rid)
        self.assertTrue(frame["frame_id"].startswith("f-"))
        self.assertTrue(frame["url"].endswith("/child.html"))
        child = self.run_js(info, "return JSON.stringify(window.childMark)", "c1", frame=frame["frame_id"])
        self.assertEqual(child["result"]["result"]["value"], f"child:127.0.0.1:{self.server.server_port}")
        main = self.run_js(info, "return JSON.stringify(window.childMark === undefined && typeof log)", "c2")
        self.assertEqual(main["result"]["result"]["value"], "object")
        old_main = info["frames"][0]["document_id"]
        self.run_js(info, "location.href = '/second.html'; return 'null'", "nav")
        end = time.monotonic() + 30
        while True:
            now = self.ok("page.info", {"runtime_id": rid})
            if now["frames"][0]["document_id"] != old_main:
                break
            self.assertLess(time.monotonic(), end, now)
            time.sleep(0.1)
        self.assertEqual(now["runtime_id"], rid)
        self.assertTrue(now["url"].endswith("/second.html"))
        self.assertNotEqual(now["pid"], info["pid"])
        self.assertEqual([f["frame_id"] for f in now["frames"]], ["main"])
        self.assertEqual(self.run_js(info, "return '1'", "stale")["error"]["code"], "stale_document")
        self.assertEqual(self.run_js(info, "return '1'", "gone", frame=frame["frame_id"])["error"]["code"], "frame_not_found")
        self.assertEqual(self.run_js(now, "return JSON.stringify(document.title)", "new")["result"]["result"]["value"], "second")

    def snapshot(self, runtime="page"):
        session = self.api("attach", {"runtime": runtime, "viewport": [800, 600]})["session"]
        end = time.monotonic() + 10
        while time.monotonic() < end:
            batches = self.api("poll?session=" + session + "&after=0")["batches"]
            if batches:
                return session, batches
        self.fail("no snapshot")

    @staticmethod
    def element(batches, ident):
        found = []

        def visit(spec):
            if isinstance(spec, dict):
                if dict(spec.get("a", [])).get("id") == ident:
                    found.append(spec["i"])
                for c in spec.get("c", []):
                    visit(c)
                visit(spec.get("r"))   # (its shadow root)
                visit(spec.get("f"))   # (its frame's document)
        for batch in batches:
            for op in batch["ops"]:
                if op[0] == "c":
                    for spec in op[2]:
                        visit(spec)
        return found[0]

    def test_shared_order_renderer_coexistence_and_async(self):
        self.start()
        info = self.ok("runtime.open", {"url": self.base + "main.html"})
        session, batches = self.snapshot()
        button, seq = self.element(batches, "b"), batches[-1]["seq"]
        self.api("input", {"session": session, "ack": seq, "events": []})
        click = lambda task: self.api("input", {"session": session, "ack": seq, "events": [
            {"type": "click", "iface": "MouseEvent", "target": button, "active": button, "task": task, "bubbles": True,
             "cancelable": True, "composed": True, "fields": {"button": 0}}]})
        # one order for both: records admitted without waiting, between the renderer's batches
        self.run_js(info, "log.push('A'); return 'null'", "A", wait=False)
        click(1)
        self.run_js(info, "log.push('B'); return 'null'", "B", wait=False)
        click(2)
        last = self.run_js(info, "log.push('C'); return JSON.stringify(log)", "C")
        self.assertEqual(last["result"]["result"]["value"], ["A", "click", "B", "click", "C"])
        # (consecutive dispatches, renderer batches between; what came first was the page-state read at readiness)
        seqs = [self.ok("operation.status", {"operation_id": k})["sequence"][0] for k in "ABC"]
        self.assertEqual([n - seqs[0] for n in seqs], [0, 2, 4])
        # two callers at once; the renderer keeps its session
        results = {}

        def caller(name):
            for i in range(5):
                results[f"{name}{i}"] = self.run_js(info, f"log.push('{name}{i}'); return JSON.stringify({i})", f"{name}{i}")
        threads = [threading.Thread(target=caller, args=(n,)) for n in ("x", "y")]
        for t in threads:
            t.start()
        for t in threads:
            t.join()
        self.assertTrue(all("result" in r for r in results.values()), results)
        self.api("poll?session=" + session + "&after=" + str(seq))  # (a 409 would mean the session was replaced)
        self.assertTrue(self.ok("page.info", {"runtime_id": info["runtime_id"]})["renderer"]["attached"])
        # a pending asynchronous operation does not keep the human's input waiting
        self.run_js(info, "window.clicked = false; return JSON.stringify({pending: true})", "wait-click", wait=False,
                    poll="return JSON.stringify(window.clicked ? 'clicked' : {pending: true})")
        time.sleep(0.3)
        self.assertEqual(self.ok("operation.status", {"operation_id": "wait-click"})["state"], "awaiting")
        click(3)
        end = time.monotonic() + 5
        while (status := self.ok("operation.status", {"operation_id": "wait-click"}))["state"] != "done":
            self.assertLess(time.monotonic(), end, status)
            time.sleep(0.05)
        self.assertEqual(status["result"]["value"], "clicked")
        self.assertGreater(len(status["sequence"]), 1)
        # the same session still works: nothing displaced it
        self.api("input", {"session": session, "ack": seq, "events": []})

    def test_control_wakes_a_hibernated_page(self):
        self.start()
        info = self.ok("runtime.open", {"url": self.base + "second.html"})
        session, _ = self.snapshot()
        self.api("detach", {"session": session})
        log = self.root / "logs" / "page.log"
        end = time.monotonic() + 10
        while "hibernated at" not in log.read_text():
            self.assertLess(time.monotonic(), end, "the detached page did not hibernate")
            time.sleep(0.1)
        out = self.run_js(info, "return JSON.stringify(document.title)", "wake")
        self.assertEqual(out["result"]["result"]["value"], "second")
        self.assertIn("(control)", log.read_text())

    def test_runtime_crash(self):
        self.start()
        info = self.ok("runtime.open", {"url": self.base + "second.html"})
        self.run_js(info, "return JSON.stringify({pending: true})", "forever", wait=False, poll="return JSON.stringify({pending: true})",
                    timeout_ms=60000)
        end = time.monotonic() + 10
        while self.ok("operation.status", {"operation_id": "forever"})["state"] != "awaiting":
            self.assertLess(time.monotonic(), end)
            time.sleep(0.05)
        os.kill(info["pid"], signal.SIGKILL)
        end = time.monotonic() + 15
        while self.ok("runtime.list")["runtimes"]:
            self.assertLess(time.monotonic(), end)
            time.sleep(0.1)
        self.assertEqual(self.ok("runtime.list")["previous"]["state"], "exited")
        failed = self.ok("operation.status", {"operation_id": "forever"})
        self.assertEqual((failed["error"]["code"], failed["error"]["execution_state"]), ("runtime_exited", "unknown"))
        again = self.ok("runtime.open", {"url": self.base + "second.html"})
        self.assertNotEqual(again["runtime_id"], info["runtime_id"])


class Evaluate(Service):
    """page.evaluate in the real runtime, with no renderer attached."""

    def open(self, page="second.html"):
        self.start()
        info = self.ok("runtime.open", {"url": self.base + page})
        self.assertEqual(info["renderer"], {"attached": False})
        return info

    def evaluate(self, info, script, op_id, args=None, frame="main", **kw):
        info = info if any(f["frame_id"] == frame for f in info["frames"]) else self.ok("page.info", {"runtime_id": info["runtime_id"]})
        doc = next(f["document_id"] for f in info["frames"] if f["frame_id"] == frame)
        body = {"operation_id": op_id, "runtime_id": info["runtime_id"], "frame_id": frame, "document_id": doc, "script": script, **kw}
        if args is not None:
            body["args"] = args
        return self.control("page.evaluate", body)

    def value(self, info, script, op_id, args=None, **kw):
        out = self.evaluate(info, script, op_id, args, **kw)
        self.assertIn("result", out, out)
        return out["result"]["result"]

    def error(self, info, script, op_id, args=None, **kw):
        out = self.evaluate(info, script, op_id, args, **kw)
        self.assertIn("error", out, out)
        return out["error"]

    def stats(self, info, op_id, frame="main"):
        return json.loads(self.value(info, "() => __mrtControl.stats()", op_id, frame=frame)["value"])

    def wait_state(self, op_id, states, timeout=10):
        end = time.monotonic() + timeout
        while (status := self.ok("operation.status", {"operation_id": op_id}))["state"] not in states:
            self.assertLess(time.monotonic(), end, status)
            time.sleep(0.05)
        return status

    def test_large_bodies(self):
        """Bodies too long for one bridge request arrive whole, and the page's other tasks run while
        they are on their way (task 32239a8a): on the direct channel and through the launcher."""
        for env in ({}, {"MRT_DIRECT_FETCH": "0"}):
            with self.subTest(env):
                self.driver_env = env
                self.posted.clear()
                self.large_bodies()

    def large_bodies(self):
        info = self.open()
        n = 3_500_000
        want = bytes((i * 7 + (i >> 9)) & 255 for i in range(n))
        self.value(info, """([n]) => {
            window.make = () => { const b = new Uint8Array(n); for (let i = 0; i < n; i++) b[i] = i * 7 + (i >> 9); return b; };
            window.xhr = (path, body, then) => new Promise(done => { const x = new XMLHttpRequest(), log = [];
                for (const t of ['load', 'error', 'abort', 'loadend']) x.addEventListener(t, () => { log.push(t); if (t === 'loadend') done(log); });
                x.open('POST', path); x.send(body); then?.(x, () => done(log)); });
        }""", "make", [n])
        out = self.value(info, """async () => {
            const bytes = make(), post = (path, body) => fetch(path, { method: 'POST', body }).then(r => r.status);
            let ticks = 0, sent = post('/second.html?buffer', bytes.buffer);
            // (the body is what the buffer held at the call)
            bytes.fill(0);
            const timer = setInterval(() => ticks++, 0), out = [await sent];
            clearInterval(timer);
            const form = new FormData(); form.append('f', new File([make()], 'big'));
            out.push(ticks > 2, await post('/second.html?form', form), await xhr('/second.html?xhr', new Blob([make()])));
            return out;
        }""", "send")["value"]
        self.assertEqual(out, [200, True, 200, ["load", "loadend"]])
        bodies = {path.partition("?")[2]: body for path, _, body in self.posted}
        self.assertEqual([k for k in ("buffer", "xhr") if bodies[k] != want], [])
        self.assertEqual(bodies["form"].count(want), 1)
        # text: a pair of surrogates where the first piece ends, a lone one, and characters of 1 to 3 bytes
        out = self.value(info, """async () => {
            const text = 'a'.repeat(0xffffe) + '\\u{1f600}' + '\\ud800' + '\\u00e9\\u20ac'.repeat(600000);
            return [(await fetch('/second.html?text', { method: 'POST', body: text })).status];
        }""", "text")["value"]
        self.assertEqual(out, [200])
        self.assertTrue(self.posted[-1][2] == ("a" * 0xffffe + "\U0001f600\ufffd" + "\u00e9\u20ac" * 600000).encode())
        # a worker's; and one aborted while its body is on its way, which the server never gets
        out = self.value(info, """async () => {
            const source = `onmessage = async e => postMessage((await fetch(e.data.url, { method: 'POST', body: e.data.bytes })).status)`;
            const worker = new Worker(URL.createObjectURL(new Blob([source])));
            const status = await new Promise(done => { worker.onmessage = e => done(e.data); worker.postMessage({ url: new URL('/second.html?worker', location).href, bytes: make() }); });
            worker.terminate();
            await xhr('/second.html?aborted', make(), (x, done) => setTimeout(() => { x.abort(); setTimeout(done, 300); }, 0));
            return [status, (await fetch('/second.html?after', { method: 'POST', body: 'x' })).status];
        }""", "worker")["value"]
        self.assertEqual(out, [200, 200])
        self.assertTrue(self.posted[-2][2] == want)
        self.assertEqual([path.partition("?")[2] for path, _, _ in self.posted[-2:]], ["worker", "after"])

    def test_keepalive_limit(self):
        """The bodies of the keepalive requests under way have 64 KiB together, which come back when an
        answer arrives (task 3ff8461e): with live jobs, which the bridge case fetch-keepalive has not."""
        info = self.open()
        out = self.value(info, """async () => {
            const send = n => fetch('/second.html?' + n, { method: 'POST', keepalive: true, body: new Uint8Array(n) }).then(r => r.status, e => e.name);
            return [await Promise.all([send(65536), send(1)]), await send(65537), await Promise.all([send(32768), send(32767), send(2)]), await send(65535)];
        }""", "keepalive")["value"]
        self.assertEqual(out, [[200, "TypeError"], "TypeError", [200, 200, "TypeError"], 200])
        self.assertEqual(sorted(len(body) for _, _, body in self.posted), [32767, 32768, 65535, 65536])
        # a request that ends gives back its own bytes only, while a slower one goes on
        out = self.value(info, """async () => {
            const send = (n, path = '/second.html?') => fetch(path + n, { method: 'POST', keepalive: true, body: new Uint8Array(n) }).then(r => r.status, e => e.name);
            const slow = send(65535, '/slow?');
            return [await send(1), await send(2), await send(1), await slow, await send(65536)];
        }""", "rolling")["value"]
        self.assertEqual(out, [200, "TypeError", 200, 200, 200])

    def test_keepalive_count(self):
        """256 keepalive requests of an origin may be under way, over its windows and workers, and the next
        one is refused (task 9a034bab): bridge-cases/keepalive-count.html gives Firefox's log."""
        other = http.server.ThreadingHTTPServer(("127.0.0.1", 0), self.server.RequestHandlerClass)
        echo = ws_echo.Server(("127.0.0.1", 0), ws_echo.Handler)
        for server in (other, echo):
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.server_close)
            self.addCleanup(server.shutdown)
        for path in (HERE / "bridge-cases").glob("keepalive-count*"):
            text = path.read_text().replace("@WS_PORT@", str(echo.server_address[1])).replace("@OTHER_PORT@", str(other.server_port))
            (self.root / "site" / path.name.removesuffix(".in")).write_text(text)
        self.maxDiff = None
        info = self.open("keepalive-count.html")
        end, log = time.monotonic() + 60, None
        while log is None and time.monotonic() < end:
            time.sleep(0.2)
            log = self.value(info, "() => window.__log || null", f"log{time.monotonic()}").get("value")
        self.assertEqual("\n".join(log or []), firefox_log("keepalive-count"))

    def test_sandboxed_frames(self):
        """A frame whose sandbox attribute lacks allow-same-origin has an opaque origin, and so have the
        frames in it (task 4771f7a6): bridge-cases/frame-sandbox*.html give Firefox's logs, for a src of the
        page's origin, of its site and of another site, for srcdoc, and for the attribute and the document changed. The page has one window for a frame of
        another site, before and after its document comes, and its messages reach it (xsite-sandboxed-window,
        task 050fb21f)."""
        other = http.server.ThreadingHTTPServer(("127.0.0.1", 0), self.server.RequestHandlerClass)
        threading.Thread(target=other.serve_forever, daemon=True).start()
        self.addCleanup(other.server_close)
        self.addCleanup(other.shutdown)
        for path in [*(HERE / "bridge-cases").glob("frame-sandbox*"), *(HERE / "bridge-cases").glob("xsite-sandboxed-window*")]:
            (self.root / "site" / path.name.removesuffix(".in")).write_text(path.read_text().replace("@OTHER_PORT@", str(other.server_port)))
        self.maxDiff = None
        self.start()
        # (what differs without a sandbox too: the document.domain of an about:srcdoc document; and the
        # scripts of a frame without allow-scripts, which still run)
        known = re.compile(r"srcdoc \[(null|allow-scripts allow-same-origin)\] domain |scripts \[")
        for name in ("frame-sandbox", "frame-sandbox-srcdoc", "frame-sandbox-same-site", "frame-sandbox-site", "frame-sandbox-changes", "xsite-sandboxed-window"):
            with self.subTest(name):
                info = self.ok("runtime.open", {"url": f"http://localhost:{self.server.server_port}/{name}.html"})
                end, log = time.monotonic() + 60, None
                while (log is None or log[-1:] != ["done"]) and time.monotonic() < end:
                    time.sleep(0.2)
                    log = self.value(info, "() => window.__log || null", f"log{time.monotonic()}").get("value")
                self.ok("runtime.close", {"runtime_id": info["runtime_id"]})
                self.assertEqual("\n".join(line for line in log or [] if not known.match(line)),
                                 "\n".join(line for line in firefox_log(name).split("\n") if not known.match(line)))

    def test_filling_a_select(self):
        """2400 options added to a select on the page, each way well inside one turn (1 s): the time
        grew with the cube of their number (task 3f2d6). Then empty it and set its value."""
        info = self.open()
        ways = {
            "innerHTML": "s.innerHTML = html",
            "append": "for (let i = 0; i < n; i++) s.append(new Option('o' + i, 'v' + i))",
            "add": "for (let i = 0; i < n; i++) s.add(new Option('o' + i, 'v' + i))",
            "options.add": "for (let i = 0; i < n; i++) s.options.add(new Option('o' + i, 'v' + i))",
            "options[length]": "for (let i = 0; i < n; i++) s.options[s.options.length] = new Option('o' + i, 'v' + i)",
        }
        for i, (way, fill) in enumerate(ways.items()):
            with self.subTest(way):
                out = self.value(info, """() => {
                  const n = 2400, form = document.createElement('form'), s = document.createElement('select');
                  s.required = true; form.append(s); document.body.append(form); form.offsetWidth;
                  const html = Array.from({length: n}, (_, i) => `<option value=v${i}>o${i}</option>`).join('');
                  %s;
                  form.offsetWidth;
                  const out = [s.length, s.selectedIndex, s.options[n - 1].value, s.item(n), s[n] === undefined];
                  s.value = 'v7'; form.offsetWidth; out.push(s.selectedIndex);
                  s.innerHTML = ''; form.offsetWidth; out.push(s.length, s.selectedIndex);
                  form.remove();
                  return out;
                }""" % fill, f"fill{i}")
                self.assertEqual(out["value"], [2400, 0, "v2399", None, True, 7, 0, -1])

    def test_reading_selected_of_each_option(self):
        """selected and index of each of 2400 options, well inside one turn (1 s): the time grew with
        the square of their number (task 24c19)."""
        info = self.open()
        for i, (kind, setup, chosen) in enumerate([
            ("default pick", "", [0]), ("last one", "s.lastChild.setAttribute('selected', '')", [2399]),
            ("each one", "for (const o of s.options) o.defaultSelected = true", [2399]),
            ("multiple", "s.multiple = true; s.options[3].selected = s.options[9].selected = true", [3, 9]),
            ("none", "s.selectedIndex = -1", []),
        ]):
            with self.subTest(kind):
                out = self.value(info, """() => {
                  const n = 2400, s = document.createElement('select');
                  s.innerHTML = Array.from({length: n}, (_, i) => `<option value=v${i}>o${i}</option>`).join('');
                  document.body.append(s); %s; s.offsetWidth;
                  const on = [], t = performance.now();
                  let wrong = 0, i = 0;
                  for (const o of s.options) { if (o.selected) on.push(i); if (o.index !== i++) wrong++; }
                  const ms = performance.now() - t;
                  s.remove();
                  return [on, wrong, i, ms];
                }""" % setup, f"selected{i}")
                self.assertEqual(out["value"][:3], [chosen, 0, 2400])
                self.assertLess(out["value"][3], 500)

    # Random changes to three selects; after each run of them selected is read, of some options in any
    # order and then of all, and compared with selectedOptions, selectedIndex and :checked, which look
    # at every option. Gives [the runs made, the selected options seen, a hash of every read].
    SELECTED_READS = """() => {
      let seed = 11, hash = 0, seen = 0, run = 0;
      const rand = n => (seed = (Math.imul(seed, 1103515245) + 12345) >>> 0, (seed >>> 16) % n);
      const note = v => { hash = (Math.imul(hash, 31) + v) >>> 0; };
      const form = document.createElement('form');
      form.innerHTML = '<select></select><select size=1></select><select multiple></select>';
      document.body.append(form);
      const selects = [...form.children], all = () => [...form.querySelectorAll('option')];
      const pick = l => l[rand(l.length)], some = f => { const o = pick(all()); if (o) f(o); };
      const make = () => { const o = new Option('x', 'v' + rand(5), !rand(6), !rand(5)); o.disabled = !rand(4); return o; };
      const ops = [
        () => pick(selects).append(make()), () => pick(selects).prepend(make()), () => pick(selects).add(make(), rand(4)),
        () => some(o => o.before(make())), () => some(o => o.remove()), () => some(o => pick(selects).prepend(o)),
        () => { const g = document.createElement('optgroup'); g.disabled = !rand(2); g.append(make(), make()); pick(selects).prepend(g); },
        () => { const g = form.querySelector('optgroup'); if (g) rand(2) ? g.remove() : g.toggleAttribute('disabled'); },
        () => some(o => o.toggleAttribute(pick(['disabled', 'selected']))), () => some(o => { o.selected = !rand(2); }),
        () => { pick(selects).value = 'v' + rand(6); }, () => { pick(selects).selectedIndex = rand(5) - 1; },
        () => pick(selects).toggleAttribute('multiple'), () => pick(selects).setAttribute('size', rand(3)),
        () => { pick(selects).length = rand(5); }, () => form.reset(),
      ];
      for (; run < 1500; run++) {
        for (let k = 1 + rand(5); k > 0; k--) pick(ops)();
        for (let k = rand(4); k > 0; k--) some(o => note(o.selected));
        for (const s of selects) {
          const options = [...s.options], got = options.map(o => o.selected), on = options.filter((o, i) => got[i]);
          got.forEach(v => note(v)); note(options.length); seen += on.length;
          if (on.length !== s.selectedOptions.length || on.some((o, i) => o !== s.selectedOptions[i])) return [run, 'selectedOptions', s.outerHTML];
          if (s.selectedIndex !== got.indexOf(true)) return [run, 'selectedIndex', s.outerHTML];
          if (options.some((o, i) => o.index !== i || s.options.length !== options.length)) return [run, 'index', s.outerHTML];
          const checked = s.querySelectorAll('option:checked');
          if (checked.length !== on.length || on.some((o, i) => o !== checked[i])) return [run, ':checked', s.outerHTML];
          if (options.length > 12) s.length = 3;
        }
      }
      const lone = new Option('x', 'v', false, true), none = document.createElement('option');
      return [run, seen, hash, lone.selected, lone.index, none.selected, none.index];
    }"""

    def test_selected_reads_agree(self):
        """An option's selected, worked out from it alone where that is enough, is what the select's
        whole list says, after any run of changes (task 24c19)."""
        out = self.value(self.open(), self.SELECTED_READS, "reads", timeout_ms=30000)["value"]
        self.assertEqual([out[0], *out[3:]], [1500, True, 0, False, 0], out)
        self.assertGreater(out[1], 2000)

    def test_setting_selected_of_each_option(self):
        """selected set on each of 2400 options, well inside one turn (1 s): the time grew with the
        square of their number (task 0d42d)."""
        info = self.open()
        each = "for (let i = 0; i < n; i++) s.options[i].selected = true"
        for i, (kind, setup, loop, chosen) in enumerate([
            ("single", "", each, [2399]), ("multiple", "s.multiple = true", each, 2400),
            ("read and set", "", "for (const o of s.options) if (!o.selected) o.selected = true", [2399]),
            ("selectedIndex", "", "for (let i = 0; i < n; i++) s.selectedIndex = i", [2399]),
            ("read, all disabled", "for (const o of [...s.options]) o.disabled = true", "for (const o of s.options) o.selected", []),
        ]):
            with self.subTest(kind):
                out = self.value(info, """() => {
                  const n = 2400, s = document.createElement('select');
                  s.innerHTML = Array.from({length: n}, (_, i) => `<option value=v${i}>o${i}</option>`).join('');
                  document.body.append(s); %s; s.offsetWidth;
                  const t = performance.now();
                  %s;
                  const ms = performance.now() - t, on = [...s.options].flatMap((o, i) => (o.selected ? [i] : []));
                  s.remove();
                  return [on.length > 1 ? on.length : on, ms];
                }""" % (setup, loop), f"set{i}")
                self.assertEqual(out["value"][0], chosen)
                self.assertLess(out["value"][1], 500)

    def test_selected_writes_agree(self):
        """After any run of writes to selected, selectedIndex and value among other changes, the options
        selected are those of a model that goes through every option at each write, and a held options
        list has the select's options (task 0d42d). At size 3 no option is picked by default."""
        out = self.value(self.open(), """() => {
          let seed = 5, seen = 0, run = 0;
          const rand = n => (seed = (Math.imul(seed, 1103515245) + 12345) >>> 0, (seed >>> 16) % n);
          const form = document.createElement('form');
          form.innerHTML = '<select size=3></select><select size=3 multiple></select>';
          document.body.append(form);
          const selects = [...form.children], lists = selects.map(s => s.options), set = new Map();
          const of = s => [...s.querySelectorAll('option')], pick = l => l[rand(l.length)];
          const raw = o => (set.has(o) ? set.get(o) : o.hasAttribute('selected'));
          const only = (s, o) => { for (const e of of(s)) set.set(e, false); if (o) set.set(o, true); };
          const some = f => { const s = pick(selects), o = pick(of(s)); if (o) f(o, s); };
          const make = () => { const o = document.createElement('option'); o.value = 'v' + rand(5); if (!rand(4)) o.defaultSelected = true; return o; };
          const on = (o, s) => { o.selected = true; s.multiple ? set.set(o, true) : only(s, o); };
          const index = () => { const s = pick(selects), i = rand(of(s).length + 2) - 1; s.selectedIndex = i; only(s, of(s)[i]); };
          const writes = [
            () => some(on), () => some(on), () => some(on), () => some(o => { o.selected = false; set.set(o, false); }), index, index,
            () => { const s = pick(selects), v = 'v' + rand(6); s.value = v; only(s, of(s).find(o => o.value === v)); },
          ];
          const changes = [
            () => pick(selects).append(make()), () => pick(selects).prepend(make()), () => some(o => o.remove()),
            () => some(o => pick(selects).append(o)), () => some(o => o.toggleAttribute('selected')),
            () => pick(selects).toggleAttribute('multiple'), () => { form.reset(); for (const s of selects) for (const o of of(s)) set.delete(o); },
            () => { const s = pick(selects); s.innerHTML = '<option value=v1>a<option value=v2 selected>b<option value=v3>c'; },
          ];
          for (; run < 3000; run++) {
            for (let k = 1 + rand(6); k > 0; k--) pick(rand(5) ? writes : changes)();
            for (const [i, s] of selects.entries()) {
              const options = of(s), last = options.map(raw).lastIndexOf(true);
              const want = options.map((o, i) => (s.multiple ? raw(o) : i === last)), got = options.map(o => o.selected);
              if (String(got) !== String(want)) return [run, 'selected', String(got), String(want)];
              if (options.length !== lists[i].length || options.some((o, k) => o !== lists[i][k])) return [run, 'options'];
              if (options.some((o, k) => o.matches(':checked') !== want[k])) return [run, ':checked'];
              seen += want.filter(v => v).length;
              if (options.length > 12) s.length = 3;
            }
          }
          return [run, seen > 3000];
        }""", "writes", timeout_ms=30000)
        self.assertEqual(out["value"], [3000, True])

    def test_writing_an_attribute_of_each_member(self):
        """An attribute written on each of 2400 members of a live list of the tree, and selectedOptions
        read to its end, well inside one turn (1 s): the time grew with the square of their number, as
        each write had the list read again (tasks 19c07, bd194 and 619a1)."""
        info = self.open()
        options = "<select multiple>${list('option')}</select>"
        for i, (kind, html, members, step) in enumerate([
            ("options, disabled", options, "root.options", "e.disabled = true"),
            ("options, defaultSelected", options, "root.options", "e.defaultSelected = true"),
            ("selectedOptions", "<select multiple>${list('option selected')}</select>", "root.selectedOptions", "e.value"),
            ("datalist", "<datalist>${list('option')}</datalist>", "root.options", "e.disabled = true"),
            ("childNodes", "<div>${list('i')}</div>", "root.childNodes", "e.title = 'a'"),
            ("children", "<div>${list('i')}</div>", "root.children", "e.className = 'a'"),
            ("getElementsByTagName", "<div>${list('i')}</div>", "root.getElementsByTagName('i')", "e.id = 'a'"),
            ("rows", "<table><tbody>${list('tr')}</tbody></table>", "root.rows", "e.hidden = true"),
            ("form.elements", "<form>${list('input')}</form>", "root.elements", "e.disabled = true"),
            ("a form's RadioNodeList", "<form>${list('input name=r')}</form>", "root.elements.r", "e.disabled = true"),
            ("form.elements[i]", "<form>${list('input')}</form>", "Array(n).keys()", "root.elements[e].disabled = root.elements.length > e"),
            ("radio buttons of a name", "<form>${list('input type=radio name=r')}</form>", "root.elements.r", "e.disabled = true"),
            ("radio buttons of a name, required", "<form>${list('input type=radio name=r')}</form>", "root.elements.r", "e.required = true"),
            ("radio buttons of a name, checked", "<form>${list('input type=radio name=r')}</form>", "root.elements.r", "e.defaultChecked = true"),
            ("radio buttons of a name, renamed", "<form>${list('input type=radio name=r')}</form>", "[...root.elements.r]", "e.name = 'q'"),
            ("getElementsByClassName", "<div>${list('i class=a')}</div>", "root.getElementsByClassName('a')", "e.title = 'a'"),
            ("getElementsByName", "<div>${list('i name=each')}</div>", "document.getElementsByName('each')", "e.title = 'a'"),
            ("links", "<div>${list('a href=#a')}</div>", "document.links", "e.target = 'a'"),
        ]):
            with self.subTest(kind):
                out = self.value(info, """() => {
                  const n = 2400, list = tag => `<${tag}></${tag.split(' ')[0]}>`.repeat(n), box = document.createElement('div');
                  box.innerHTML = `%s`; document.body.append(box); box.offsetWidth;
                  const root = box.firstChild, t = performance.now();
                  let steps = 0;
                  for (const e of %s) { %s; steps++; }
                  const ms = performance.now() - t;
                  box.remove();
                  return [steps, ms];
                }""" % (html, members, step), f"each{i}")
                self.assertEqual(out["value"][0], 2400)
                self.assertLess(out["value"][1], 500)

    def test_held_lists_agree(self):
        """After any run of changes to the tree, attributes and selectedness, live lists held from the
        start have what a new walk of the tree finds, whatever each list's members depend on; and a
        default pick is remembered by a read of selectedOptions (task 19c07)."""
        out = self.value(self.open(), """async () => {
          let seed = 11, run = 0, seen = 0;
          const rand = n => (seed = (Math.imul(seed, 1103515245) + 12345) >>> 0, (seed >>> 16) % n), pick = l => l[rand(l.length)];
          const box = document.createElement('div');
          box.innerHTML = '<form id=f><select></select><select multiple></select><div></div></form><datalist></datalist><table></table>';
          document.body.append(box);
          const form = box.firstChild, [one, many, div] = form.children, data = box.children[1], table = box.children[2];
          const walk = (root, test) => { const out = [], go = n => { for (let c = n.firstChild; c; c = c.nextSibling) { if (test(c)) out.push(c); go(c); } }; go(root); return out; };
          const tag = (...t) => n => n.nodeType === 1 && t.includes(n.localName);
          const kids = (root, test) => walk(root, n => n.parentNode === root && test(n));
          const owned = n => { const f = n.hasAttribute('form') ? walk(document, e => e.nodeType === 1 && e.id === n.getAttribute('form'))[0] : n.closest('form'); return f === form; };
          const controls = () => walk(document, n => tag('input', 'select')(n) && n.type !== 'image' && owned(n));
          // (two controls named a, so that the form has a radio list of them to hold)
          one.setAttribute('name', 'a'); many.setAttribute('name', 'a');
          const lists = {
            childNodes: [div.childNodes, () => kids(div, () => true)], children: [div.children, () => kids(div, n => n.nodeType === 1)],
            tag: [box.getElementsByTagName('input'), () => walk(box, tag('input'))], ns: [box.getElementsByTagNameNS('*', 'option'), () => walk(box, tag('option'))],
            class: [box.getElementsByClassName('a'), () => walk(box, n => n.nodeType === 1 && n.classList.contains('a'))],
            name: [document.getElementsByName('a'), () => walk(document, n => n.nodeType === 1 && n.getAttribute('name') === 'a')],
            links: [document.links, () => walk(document, n => tag('a')(n) && n.hasAttribute('href'))],
            elements: [form.elements, () => controls()],
            radios: [form.elements.namedItem('a'), () => controls().filter(n => n.id === 'a' || n.getAttribute('name') === 'a')],
            anchors: [document.anchors, () => walk(document, n => tag('a')(n) && n.hasAttribute('name'))], images: [document.images, () => walk(document, tag('img'))],
            labels: [one.labels, () => walk(box, n => tag('label')(n) && n.htmlFor === 'one' && one.id === 'one')],
            options: [one.options, () => walk(one, tag('option'))], many: [many.options, () => walk(many, tag('option'))],
            selected: [one.selectedOptions, () => walk(one, tag('option')).filter(o => o.selected)],
            selectedMany: [many.selectedOptions, () => walk(many, tag('option')).filter(o => o.selected)],
            datalist: [data.options, () => walk(data, tag('option'))], tBodies: [table.tBodies, () => kids(table, tag('tbody'))],
            rows: [table.rows, () => ['thead', 'tbody', 'tfoot'].flatMap(t => kids(table, tag(t)).flatMap(b => kids(b, tag('tr'))))],
          };
          const make = t => document.createElement(t), any = () => pick(walk(box, n => n.nodeType === 1 && n !== form && n.parentNode !== form && n.parentNode !== box) ) || div;
          const flip = (e, name, value) => (e.hasAttribute(name) ? e.removeAttribute(name) : e.setAttribute(name, value));
          const opt = () => pick(walk(box, tag('option')));
          const changes = [
            () => pick([one, many, data]).append(make('option')), () => pick([one, many]).prepend(make('option')), () => { const o = opt(); if (o) o.remove(); },
            () => { const o = opt(); if (o) pick([one, many, data]).append(o); }, () => div.append(pick([make('input'), 'text', make('a'), make('label'), make('img')])),
            () => { if (div.firstChild) div.firstChild.remove(); }, () => table.append(make(pick(['tbody', 'thead', 'tfoot']))),
            () => { if (table.firstChild) table.firstChild.append(make('tr')); }, () => { if (table.rows[0]) table.rows[0].remove(); },
            () => { if (table.children.length > 4) table.firstChild.remove(); }, () => { if (rand(4) === 0) one.innerHTML = '<option>a<option selected>b<option>c'; },
          ], writes = [
            () => flip(any(), 'class', 'a'), () => flip(any(), 'name', 'a'), () => flip(any(), 'href', '#'), () => flip(any(), 'form', pick(['f', 'g'])),
            () => flip(any(), 'for', 'one'), () => flip(any(), 'id', 'a'), () => flip(form, 'id', 'f'), () => flip(div, 'id', 'f'), () => flip(pick([one, many]), 'name', 'a'), () => flip(one, 'id', 'one'), () => flip(any(), 'type', 'image'), () => flip(any(), 'disabled', ''),
            () => { const o = opt(); if (o) flip(o, 'selected', ''); }, () => { const o = opt(); if (o) o.selected = !rand(3); },
            () => { const o = opt(); if (o) o.disabled = !o.disabled; }, () => { one.selectedIndex = rand(5) - 1; }, () => flip(one, 'multiple', ''),
            () => { const o = opt(); if (o) o.setAttributeNS(null, 'selected', ''); }, () => { const o = opt(); if (o) o.removeAttributeNS(null, 'selected'); }, () => form.reset(),
          ];
          for (; run < 1500; run++) {
            if (run % 50 === 49) await new Promise(r => setTimeout(r)); // (a turn may take 1 s)
            for (let k = 1 + rand(4); k > 0; k--) pick(rand(3) ? writes : changes)();
            for (const [name, [list, fresh]] of Object.entries(lists)) {
              const got = [...list], want = fresh();
              if (got.length !== want.length || got.some((n, i) => n !== want[i])) return [run, name, got.length, want.length];
              if (list.length !== want.length || list[want.length - 1] !== want[want.length - 1]) return [run, name, 'length'];
              seen += got.length > 0;
            }
            const named = controls().filter(n => n.id === 'a' || n.getAttribute('name') === 'a'), item = form.a;
            const images = walk(form, tag('img')).filter(n => n.id === 'a' || n.getAttribute('name') === 'a');
            if (named.length === 1 ? item !== named[0] : named.length > 1 ? item !== lists.radios[0] : images.length === 1 && item !== images[0]) return [run, 'form.a', named.length, images.length];
          }
          box.innerHTML = '<select><option>a<option>b</select>';
          const s = box.firstChild, chosen = s.selectedOptions, first = chosen[0];
          s.prepend(make('option'));
          return [run, seen > 10000, chosen.length === 1 && chosen[0] === first && first.text === 'a'];
        }""", "held", timeout_ms=60000)
        self.assertEqual(out["value"], [1500, True, True])

    def test_select_states_restyle(self):
        """After any run of changes to selects and their options, the styles of :checked, :invalid and
        :valid are those of what matches now: old states are recorded once per restyle (task 3f2d6)."""
        info = self.open()
        out = self.value(info, """() => {
          let seed = 7;
          const rand = n => (seed = (Math.imul(seed, 1103515245) + 12345) >>> 0, (seed >>> 16) % n);
          const style = document.createElement('style');
          style.textContent = '*{color:rgb(0,0,1)} option:checked{color:rgb(9,0,0)} select:invalid,form:invalid{color:rgb(0,9,0)}';
          document.head.append(style);
          const form = document.createElement('form');
          form.innerHTML = '<select id=a></select><select id=b required></select><select id=c multiple required></select>';
          document.body.append(form);
          const selects = [...form.children], all = () => [...form.querySelectorAll('option')];
          const make = () => { const o = new Option('x', rand(3) ? 'v' + rand(5) : '', false, !rand(4)); if (!rand(5)) o.disabled = true; return o; };
          const pick = l => l[rand(l.length)];
          const ops = [
            () => pick(selects).append(make()), () => pick(selects).prepend(make()), () => pick(selects).add(make()),
            () => { const o = pick(all()); if (o) o.before(make()); }, () => { const o = pick(all()); if (o) o.remove(); },
            () => { const o = pick(all()); if (o) pick(selects).append(o); },
            () => { const g = document.createElement('optgroup'); g.disabled = !rand(2); g.append(make(), make()); pick(selects).append(g); },
            () => { const g = form.querySelector('optgroup'); if (g) rand(2) ? g.remove() : g.toggleAttribute('disabled'); },
            () => { const o = pick(all()); if (o) o.toggleAttribute(pick(['disabled', 'selected'])); },
            () => { const o = pick(all()); if (o) o.selected = !rand(2); }, () => { const o = pick(all()); if (o) o.value = rand(2) ? '' : 'v'; },
            () => { pick(selects).value = 'v' + rand(5); }, () => { pick(selects).selectedIndex = rand(5) - 1; },
            () => { pick(selects).innerHTML = '<option value="">none<option>one<option selected>two'.slice(0, pick([0, 22, 33, 52])); },
            () => { const s = pick(selects); s.toggleAttribute(pick(['multiple', 'required', 'disabled'])); },
            () => { pick(selects).length = rand(6); }, () => { const s = pick(selects), p = s.parentNode; s.remove(); s.append(make()); p.append(s); },
            () => form.reset(),
          ];
          let checked = 0, invalid = 0, run = 0;
          for (; run < 400; run++) {
            const names = [];
            for (let k = 1 + rand(6); k > 0; k--) { const op = pick(ops); names.push(String(op)); op(); }
            for (const e of [form, ...selects, ...all()]) {
              const on = e.matches('option:checked, select:invalid, form:invalid');
              const want = !on ? 'rgb(0, 0, 1)' : e.localName === 'option' ? 'rgb(9, 0, 0)' : 'rgb(0, 9, 0)';
              const got = getComputedStyle(e).color;
              if (got !== want) return [run, e.outerHTML, got, want, names];
              if (on) e.localName === 'option' ? checked++ : invalid++;
            }
            if (all().length > 25) selects.forEach(s => { s.length = 2; });
          }
          return [run, checked > 300, invalid > 100];
        }""", "restyle", timeout_ms=30000)
        self.assertEqual(out["value"], [400, True, True])

    def test_radio_states_restyle(self):
        """After any run of changes to radio buttons and the inputs around them, the styles of :checked,
        :indeterminate and :invalid are those of what matches now: only a change that a radio group's state
        follows restyles the group (task bd194)."""
        out = self.value(self.open(), """async () => {
          let seed = 5;
          const rand = n => (seed = (Math.imul(seed, 1103515245) + 12345) >>> 0, (seed >>> 16) % n), pick = l => l[rand(l.length)];
          const style = document.createElement('style');
          style.textContent = '*{color:rgb(0,0,1);background:rgb(0,0,1)} input:checked{color:rgb(9,0,0)} input:indeterminate{color:rgb(0,9,0)} input:invalid,fieldset:invalid,form:invalid{background:rgb(0,0,9)}';
          document.head.append(style);
          const box = document.createElement('div');
          box.innerHTML = '<form id=f><fieldset></fieldset></form><form id=g></form><p></p>';
          document.body.append(box);
          const f = box.firstChild, g = box.children[1], places = [f, f.firstChild, g, box.lastChild], all = () => [...box.querySelectorAll('input')];
          const values = { type: ['radio', 'RADIO', 'text', 'checkbox'], name: ['a', 'b', ''], form: ['f', 'g', 'none'], required: [''], checked: [''], disabled: [''], title: ['t'], readonly: [''] };
          const write = e => { const n = pick(Object.keys(values)); rand(3) ? e.setAttribute(n, pick(values[n])) : e.removeAttribute(n); };
          const make = () => { const e = document.createElement('input'); e.type = rand(4) ? 'radio' : 'text'; e.name = pick(['a', 'b']); if (!rand(4)) e.required = true; if (!rand(4)) e.defaultChecked = true; return e; };
          const some = then => () => { const e = pick(all()); if (e) then(e); };
          const ops = [
            () => pick(places).append(make()), () => pick(places).prepend(make()), some(e => e.remove()), some(e => pick(places).append(e)),
            some(write), some(write), some(write), some(write), some(e => { e.checked = !rand(3); }), some(e => { e.value = rand(2) ? '' : 'v'; }),
            some(e => e.setCustomValidity(rand(3) ? '' : 'no')), () => { f.id = rand(3) ? 'f' : 'x'; }, () => { g.id = rand(3) ? 'g' : 'f'; },
            () => f.firstChild.toggleAttribute('disabled'), () => pick([f, g]).reset(),
          ];
          let run = 0, checked = 0, indeterminate = 0, invalid = 0;
          for (; run < 600; run++) {
            if (run % 50 === 49) await new Promise(r => setTimeout(r)); // (a turn may take 1 s)
            const names = [];
            for (let k = 1 + rand(5); k > 0; k--) { const op = pick(ops); names.push(String(op)); op(); }
            for (const e of [f, g, f.firstChild, ...all()]) {
              const c = e.matches('input:indeterminate') ? 'rgb(0, 9, 0)' : e.matches('input:checked') ? 'rgb(9, 0, 0)' : 'rgb(0, 0, 1)';
              const b = e.matches(':invalid') ? 'rgb(0, 0, 9)' : 'rgb(0, 0, 1)', got = getComputedStyle(e);
              if (got.color !== c || got.backgroundColor !== b) return [run, e.outerHTML, got.color, c, got.backgroundColor, b, names];
              checked += c === 'rgb(9, 0, 0)'; indeterminate += c === 'rgb(0, 9, 0)'; invalid += b === 'rgb(0, 0, 9)';
            }
            while (all().length > 14) all()[0].remove();
          }
          return [run, checked > 300, indeterminate > 300, invalid > 300];
        }""", "radios", timeout_ms=30000)
        self.assertEqual(out["value"], [600, True, True, True])

    def test_form_owner(self):
        """field.form of an input, a button and a textarea in a form, tied to one by their form attribute
        and in none, and field.form.requestSubmit() submits: a form-associated custom element's value
        too, a File's bytes with it (task fddfa)."""
        info = self.open()
        out = self.value(info, """() => {
          customElements.define('x-face', class extends HTMLElement {
            static formAssociated = true;
            constructor() { super(); this.i = this.attachInternals(); }
          });
          document.body.innerHTML = '<form id=f method=post enctype="multipart/form-data" action="second.html?posted"><input name=a value=1><button name=b value=2></button>' +
            '<textarea name=c>3</textarea><x-face name=d></x-face></form><input form=f name=e value=5><button form=f></button><textarea form=f></textarea>' +
            '<input><button></button><textarea></textarea>';
          document.querySelector('x-face').i.setFormValue(new File(['h\u00e9'], 'n.txt', { type: 'text/plain' }));
          return [...document.querySelectorAll('input, button, textarea')].map(e => e.form && e.form.id);
        }""", "owners")
        self.assertEqual(out["value"], ["f"] * 6 + [None] * 3)
        self.value(info, """() => { document.querySelector('input[form=f]').form.requestSubmit(document.querySelector('button')); }""", "submit")
        end = time.monotonic() + 10
        while not self.posted and time.monotonic() < end:
            time.sleep(0.05)
        (path, kind, body), = self.posted
        self.assertEqual(path, "/second.html?posted")
        boundary = kind.split("boundary=")[1]
        parts = [p.strip("\r\n") for p in body.decode().split("--" + boundary)[1:-1]]
        field = 'Content-Disposition: form-data; name="%s"'
        self.assertEqual(parts, [field % n + "\r\n\r\n" + v for n, v in [("a", "1"), ("b", "2"), ("c", "3")]] +
                         [field % "d" + '; filename="n.txt"\r\nContent-Type: text/plain\r\n\r\nh\u00e9', field % "e" + "\r\n\r\n5"])

    def test_parser_forms_agree(self):
        """After any run of changes to tables with a form misplaced in them, a control's form,
        form.elements and the styles of :invalid and :indeterminate agree (task 035a0)."""
        out = self.value(self.open(), """async () => {
          let seed = 11;
          const rand = n => (seed = (Math.imul(seed, 1103515245) + 12345) >>> 0, (seed >>> 16) % n), pick = l => l[rand(l.length)];
          const style = document.createElement('style');
          style.textContent = '*{color:rgb(0,0,1)} form:invalid{color:rgb(9,0,0)} input:indeterminate{color:rgb(0,9,0)}';
          document.head.append(style);
          const box = document.createElement('div'), out = document.createElement('form');
          out.innerHTML = '<p></p>'; document.body.append(box, out);
          const markup = '<table><form><tr><td><input required><input type=radio name=n checked><td><input type=radio name=n></tr></form><form><tr><td><input type=radio name=n required><input></table>';
          const fresh = () => document.adoptNode(new DOMParser().parseFromString(markup, 'text/html').querySelector('table'));
          let run = 0, owned = 0, tied = 0, invalid = 0, mixed = 0;
          for (; run < 600; run++) {
            if (run % 50 === 49) await new Promise(r => setTimeout(r));
            if (run % 6 === 0) { box.textContent = ''; out.firstChild.textContent = ''; box.append(fresh(), fresh()); }
            const all = s => [...document.querySelectorAll(s)], some = (s, then) => { const l = all(s); if (l.length) then(pick(l)); };
            const op = pick([
              () => some('form', f => { if (f !== out) f.remove(); }), () => some('table', t => out.firstChild.append(t)), () => some('table', t => box.append(t)),
              () => some('tr', r => r.remove()), () => some('td', d => pick(all('tr')).append(d)), () => some('input', i => i.remove()),
              () => some('input', i => pick(all('td')).append(i)), () => some('input', i => { i.required = !i.required; }), () => some('input[type=radio]', i => { i.checked = !i.checked; }),
              () => some('input', i => i.setAttribute('form', '')), () => some('input', i => i.removeAttribute('form')), () => some('input', i => { i.value = i.value ? '' : 'v'; }),
            ]);
            try { op(); } catch (e) { if (!(e instanceof DOMException || e instanceof TypeError)) throw e; }
            for (const i of all('input')) {
              const form = i.form;
              if (all('form').some(f => [...f.elements].includes(i) !== (f === form))) return [run, 'elements', i.outerHTML, String(op)];
              owned += !!form; tied += !!form && !form.contains(i);
              if (i.type !== 'radio') continue;
              const none = !all('input[type=radio]').some(o => o.form === form && o.checked);
              if (i.matches(':indeterminate') !== none) return [run, 'group', i.outerHTML, String(op)];
              if (getComputedStyle(i).color !== (none ? 'rgb(0, 9, 0)' : 'rgb(0, 0, 1)')) return [run, 'radio style', i.outerHTML, String(op)];
              mixed += none;
            }
            for (const f of all('form')) {
              const bad = [...f.elements].some(i => i.matches(':invalid'));
              if (f.matches(':invalid') !== bad) return [run, 'validity', f.outerHTML, String(op)];
              if (getComputedStyle(f).color !== (bad ? 'rgb(9, 0, 0)' : 'rgb(0, 0, 1)')) return [run, 'form style', f.outerHTML, String(op)];
              invalid += bad;
            }
          }
          return [run, owned > 500, tied > 500, invalid > 100, mixed > 100];
        }""", "agree")
        self.assertEqual(out["value"], [600, True, True, True, True])

    def test_custom_controls_agree(self):
        """After any run of changes to a tree with form-associated custom elements, the last form and
        disabled state each was told are those it has, form.elements holds it, and the styles of
        :disabled, :invalid and its form's :invalid are those of what matches now (task fddfa)."""
        out = self.value(self.open(), """async () => {
          let seed = 7;
          const rand = n => (seed = (Math.imul(seed, 1103515245) + 12345) >>> 0, (seed >>> 16) % n), pick = l => l[rand(l.length)];
          class Face extends HTMLElement {
            static formAssociated = true;
            constructor() { super(); this.i = this.attachInternals(); this.told = null; this.off = false; this.calls = 0; }
            formAssociatedCallback(f) { if (f === this.told) this.twice = true; this.told = f; this.calls++; }
            formDisabledCallback(d) { if (d === this.off) this.twice = true; this.off = d; this.calls++; }
          }
          customElements.define('x-face', Face);
          const style = document.createElement('style');
          style.textContent = '*{color:rgb(0,0,1);background:rgb(0,0,1)} x-face:disabled{color:rgb(9,0,0)} x-face:invalid,form:invalid{background:rgb(0,0,9)}';
          document.head.append(style);
          const box = document.createElement('div');
          box.innerHTML = '<form id=f><fieldset><legend></legend><p></p></fieldset></form><form id=g><fieldset></fieldset></form><p></p>';
          document.body.append(box);
          const forms = [...box.querySelectorAll('form')], sets = [...box.querySelectorAll('fieldset')], legend = box.querySelector('legend');
          const places = [...forms, ...sets, legend, sets[0].lastChild, box.lastChild, box], all = [];
          const make = () => { const e = document.createElement('x-face'); all.push(e); return e; };
          const some = then => () => { if (all.length) then(pick(all)); };
          const ops = [
            () => pick(places).append(make()), () => pick(places).prepend(make()), some(e => e.remove()), some(e => pick(places).append(e)),
            some(e => rand(3) ? e.setAttribute('form', pick(['f', 'g', 'none', ''])) : e.removeAttribute('form')), some(e => e.toggleAttribute('disabled')),
            some(e => e.toggleAttribute('readonly')), some(e => e.i.setValidity(rand(2) ? { badInput: true } : {}, 'm')),
            () => { forms[0].id = pick(['f', 'g', 'x']); }, () => { forms[1].id = pick(['g', 'f']); }, () => pick(sets).toggleAttribute('disabled'),
            () => { const f = pick(forms); f.isConnected ? f.remove() : box.append(f); }, () => pick(sets).prepend(legend), () => box.lastChild.append(legend),
            () => { const p = pick(places); p.insertAdjacentHTML('beforeend', '<x-face form=f></x-face>'); if (p.lastChild instanceof Face) all.push(p.lastChild); },
          ];
          let run = 0, owned = 0, disabled = 0, invalid = 0;
          for (; run < 600; run++) {
            if (run % 50 === 49) await new Promise(r => setTimeout(r)); // (a turn may take 1 s)
            const names = [];
            for (let k = 1 + rand(5); k > 0; k--) { const op = pick(ops); names.push(String(op)); op(); }
            for (const e of all) {
              const form = e.i.form, off = e.matches(':disabled');
              if (e.twice || form !== e.told || off !== e.off || (form && ![...form.elements].includes(e))) return [run, e.outerHTML, form && form.id, e.told && e.told.id, off, e.off, names];
              if (!e.isConnected) continue;
              const got = getComputedStyle(e), c = off ? 'rgb(9, 0, 0)' : 'rgb(0, 0, 1)', b = e.matches(':invalid') ? 'rgb(0, 0, 9)' : 'rgb(0, 0, 1)';
              if (got.color !== c || got.backgroundColor !== b) return [run, e.outerHTML, got.color, c, got.backgroundColor, b, names];
              owned += !!form; disabled += off; invalid += e.matches(':invalid');
            }
            for (const f of forms) {
              const b = f.matches(':invalid') ? 'rgb(0, 0, 9)' : 'rgb(0, 0, 1)';
              if ([...f.elements].some(e => e.matches('x-face:invalid')) !== f.matches(':invalid')) return [run, 'form', names];
              if (f.isConnected && getComputedStyle(f).backgroundColor !== b) return [run, f.outerHTML, b, names];
            }
            while (all.length > 12) all.shift().remove();
          }
          return [run, owned > 300, disabled > 300, invalid > 50];
        }""", "faces", timeout_ms=30000)
        self.assertEqual(out["value"], [600, True, True, True])

    def test_values(self):
        info = self.open()
        cases = [
            ("() => 1", None, {"kind": "value", "value": 1}),
            ("() => -0", None, {"kind": "value", "value": 0}),
            ("() => 'sn\u00f6w \u2028'", None, {"kind": "value", "value": "sn\u00f6w \u2028"}),
            ("() => true", None, {"kind": "value", "value": True}),
            ("() => null", None, {"kind": "value", "value": None}),
            ("() => undefined", None, {"kind": "undefined"}),
            ("() => {}", None, {"kind": "undefined"}),
            ("() => ({a: [1, 'b', null, {c: false}], d: {}})", None, {"kind": "value", "value": {"a": [1, "b", None, {"c": False}], "d": {}}}),
            ("() => Object.assign(Object.create(null), {x: 1})", None, {"kind": "value", "value": {"x": 1}}),
            ("() => { const o = {v: 1}; Object.defineProperty(o, 'hidden', {value: 2}); return o; }", None, {"kind": "value", "value": {"v": 1}}),
            ("(args) => args", {"s": "'); throw 1; ('", "n": [1.5, None]}, {"kind": "value", "value": {"s": "'); throw 1; ('", "n": [1.5, None]}}),
            ("(args) => args === null", None, {"kind": "value", "value": True}),
            ("function (a, context) { return [document.title, typeof context.ref, context.operation_id]; }", None,
             {"kind": "value", "value": ["second", "function", "v12"]}),
            ("async () => { await new Promise(r => setTimeout(r, 50)); return {late: document.title}; }", None, {"kind": "value", "value": {"late": "second"}}),
            ("() => ({toJSON() { return 1; }, x: 1}).x", None, {"kind": "value", "value": 1}),
            ("() => { let v = []; for (let i = 0; i < 63; i++) v = [v]; return v; }", None, None),   # 64 deep: accepted
        ]
        for i, (script, args, expect) in enumerate(cases):
            got = self.value(info, script, f"v{i}", args)
            if expect is not None:
                self.assertEqual(got, expect, script)
        refused = [
            ("() => () => 1", "unsupported_value", "result", "is a function"),
            ("() => [1n]", "unsupported_value", "result", "BigInt"),
            ("() => ({s: Symbol('x')})", "unsupported_value", "result", "symbol"),
            ("() => ({n: NaN})", "unsupported_value", "result", "NaN"),
            ("() => [Infinity]", "unsupported_value", "result", "Infinity"),
            ("() => ({u: undefined})", "unsupported_value", "result", "result.u is undefined"),
            ("() => [1, , 3]", "unsupported_value", "result", "sparse"),
            ("() => Object.assign([1], {extra: 2})", "unsupported_value", "result", "sparse"),
            ("() => ({[Symbol('k')]: 1})", "unsupported_value", "result", "symbol key"),
            ("() => new Map()", "unsupported_value", "result", "not a plain object"),
            ("() => new Date(0)", "unsupported_value", "result", "not a plain object"),
            ("() => document.body", "unsupported_value", "result", "not a plain object"),
            ("() => ({toJSON() { return 1; }})", "unsupported_value", "result", "is a function"),
            ("() => { const o = {}; o.self = [o]; return o; }", "unsupported_value", "result", "result.self[0] is a cycle"),
            ("() => ({get x() { window.getterRan = true; return 1; }})", "unsupported_value", "result", "result.x is an accessor"),
            ("() => 'x'.repeat(1024 * 1024 + 1)", "result_too_large", "result", "larger than"),
            ("() => Array.from({length: 600}, () => 'y'.repeat(2000))", "result_too_large", "result", "larger than"),
            ("() => { let v = []; for (let i = 0; i < 64; i++) v = [v]; return v; }", "result_too_large", "result", "deeper than 64"),
            ("() => { throw new RangeError('thrown'); }", "script_error", "execution", "RangeError: thrown"),
            ("() => { throw {not: 'an error'}; }", "script_error", "execution", "[object Object]"),
            ("async () => { throw new TypeError('rejected'); }", "script_error", "execution", "rejected: TypeError: rejected"),
            ("() => Promise.reject(7)", "script_error", "execution", "rejected: 7"),
            ("() => {", "script_error", "compile", "SyntaxError"),
            ("1 +", "script_error", "compile", "SyntaxError"),
            ("42", "script_error", "compile", "not a function expression"),
            ("() => context.node('n-999')", "script_error", "execution", "context is not defined"),
            ("(a, context) => context.node('n-999')", "stale_node", "execution", "no such node reference"),
        ]
        for i, (script, code, phase, text) in enumerate(refused):
            e = self.error(info, script, f"r{i}")
            self.assertEqual((e["code"], e["phase"]), (code, phase), (script, e))
            self.assertIn(text, e["message"], script)
            self.assertEqual(e["execution_state"], "not_started" if phase == "compile" else "started")
        self.assertEqual(self.value(info, "() => typeof window.getterRan", "getter"), {"kind": "value", "value": "undefined"})
        stats = self.stats(info, "stats")
        self.assertEqual(stats["pending"], 1)   # (only this call)
        self.assertEqual(stats["cleanupErrors"], 0)

    def test_proxy_traps_are_bounded(self):
        info = self.open()
        e = self.error(info, "() => new Proxy({}, {ownKeys() { throw new Error('trap'); }})", "p1")
        self.assertEqual((e["code"], e["phase"]), ("unsupported_value", "result"))
        self.assertIn("reading the result threw: Error: trap", e["message"])
        # (a proxy that passes as plain data is read through its traps, within the same bounds)
        many = """() => new Proxy({}, {
            getPrototypeOf: () => Object.prototype,
            ownKeys: () => Array.from({length: 100000}, (_, i) => 'k' + i),
            getOwnPropertyDescriptor: (t, k) => ({value: 'v'.repeat(100), enumerable: true, configurable: true, writable: true}),
        })"""
        self.assertEqual(self.error(info, many, "p2")["code"], "result_too_large")
        passes = "() => new Proxy({a: 1}, {})"
        self.assertEqual(self.value(info, passes, "p3"), {"kind": "value", "value": {"a": 1}})
        self.assertEqual(self.value(info, "() => 1", "p4"), {"kind": "value", "value": 1})

    def test_page_tampering_does_not_change_results(self):
        info = self.open("tampered.html")
        got = self.value(info, "async (a) => { await null; return {list: [1, {x: a.x}], ok: Array.isArray([])}; }", "t1", {"x": "y"})
        self.assertEqual(got, {"kind": "value", "value": {"list": [1, {"x": "y"}], "ok": False}})
        hidden = "() => { const o = {shown: 1}; Reflect.defineProperty(o, 'hidden', {value: 2, enumerable: false}); return o; }"
        self.assertEqual(self.value(info, hidden, "t2"), {"kind": "value", "value": {"shown": 1}})
        # a list the runtime builds after the page's scripts, with descriptors that would inherit `get`
        info = self.open("inherited-get.html")
        listed = "() => { const l = document.querySelectorAll('title'); return [String(l), l.length, l[0].localName]; }"
        self.assertEqual(self.value(info, listed, "t3"), {"kind": "value", "value": ["[object NodeList]", 1, "title"]})
        # a descriptor prelude.js makes after the page's scripts (window.event's setter)
        self.assertEqual(self.value(info, "() => { window.event = 1; return [window.event, Object.getOwnPropertyDescriptor(window, 'event').enumerable]; }", "t4"),
                         {"kind": "value", "value": [1, True]})
        # built-ins' static functions the page replaced, and Array.prototype methods replaced while
        # the DOM's lists are made and read (GAPS B259)
        info = self.open("replaced-builtins.html")
        lists = """() => {
            const names = ['map', 'forEach', 'slice', 'push', 'indexOf', 'filter', 'some', 'every', 'reduce', 'join', 'concat', 'includes', 'find'];
            const saved = names.map(n => Array.prototype[n]);
            for (const n of names) Array.prototype[n] = function () { throw new Error('page Array.prototype.' + n); };
            try {
                const out = [];
                for (const l of [document.querySelectorAll('p'), document.getElementsByTagName('p'), document.body.childNodes,
                                 document.body.children, document.getElementsByClassName('none')]) {
                    const seen = [];
                    if (l.forEach) l.forEach(x => { seen[seen.length] = x.nodeName; });
                    else for (let i = 0; i < l.length; i++) seen[seen.length] = l.item(i).nodeName;
                    out[out.length] = Object.prototype.toString.call(l) + ' ' + l.length + ' ' + seen.length;
                }
                return out;
            } finally { for (let i = 0; i < names.length; i++) Array.prototype[names[i]] = saved[i]; }
        }"""
        got = self.value(info, lists, "t5")
        body = self.value(info, "() => Array.prototype.map.call(document.body.childNodes, n => n.nodeName).length", "t6")["value"]
        self.assertEqual(got, {"kind": "value", "value": ["[object NodeList] 2 2", "[object HTMLCollection] 2 2", f"[object NodeList] {body} {body}",
                                                          "[object HTMLCollection] 3 3", "[object HTMLCollection] 0 0"]})
        # other DOM work after the page's scripts: elements, attributes, events, timers, a promise
        work = """() => new Promise(resolve => {
            const d = document.createElement('div'); d.id = 'made'; d.className = 'x y'; d.style.color = 'red';
            d.setAttribute('data-k', 'v'); document.body.append(d);
            let clicked = 0; d.addEventListener('click', () => { clicked++; }); d.click();
            setTimeout(() => resolve([document.getElementById('made').classList.length, d.dataset.k, d.style.color, clicked,
                                      d.getBoundingClientRect().width >= 0, d.outerHTML.length > 0]), 0);
        })"""
        self.assertEqual(self.value(info, work, "t7"), {"kind": "value", "value": [2, "v", "red", 1, True, True]})

    def test_observer_promise_and_cleanup(self):
        info = self.open()
        observe = """({selector}, context) => new Promise(resolve => {
            const check = () => { const el = document.querySelector(selector); if (el) resolve({text: el.textContent}); };
            const observer = new MutationObserver(() => { window.observed = (window.observed || 0) + 1; check(); });
            context.onCleanup(() => { observer.disconnect(); window.cleanedUp = (window.cleanedUp || 0) + 1; });
            observer.observe(document, {subtree: true, childList: true});
            check();
        })"""
        self.evaluate(info, observe, "obs", {"selector": "#late"}, wait=False)
        self.assertEqual(self.wait_state("obs", ("awaiting",))["state"], "awaiting")
        self.assertEqual(self.stats(info, "s1")["pending"], 2)
        self.value(info, "() => { setTimeout(() => { const p = document.createElement('p'); p.id = 'late'; p.textContent = 'arrived'; document.body.append(p); }, 100); }", "add")
        status = self.wait_state("obs", ("done", "failed"))
        self.assertEqual(status["result"], {"kind": "value", "value": {"text": "arrived"}})
        self.assertGreater(len(status["sequence"]), 2)
        # the observer is gone: further mutations reach no callback
        self.value(info, "() => { document.body.append(document.createElement('div')); }", "more")
        after = self.value(info, "() => new Promise(r => setTimeout(() => r([window.observed, window.cleanedUp]), 50))", "count")
        self.assertEqual(after["value"][1], 1)
        observed = after["value"][0]
        self.assertEqual(self.value(info, "() => window.observed", "count2")["value"], observed)
        stats = self.stats(info, "s2")
        self.assertEqual((stats["pending"], stats["cleanups"]), (1, 1))

    def test_node_references(self):
        info = self.open()
        ref = self.value(info, "(a, context) => { const p = document.createElement('p'); p.id = 'r'; document.body.append(p); return context.ref(p); }", "ref")["value"]
        self.assertTrue(ref.startswith("n-"))
        same = self.value(info, "(a, context) => [context.node(a.ref).id, context.ref(document.getElementById('r')) === a.ref]", "use", {"ref": ref})
        self.assertEqual(same["value"], ["r", True])
        # (garbage collection does not make a live node's reference stale)
        self.value(info, "() => { let a = []; for (let i = 0; i < 2000000; i++) a.push({i}); }", "gc")
        self.assertEqual(self.value(info, "(a, context) => context.node(a.ref).id", "after-gc", {"ref": ref})["value"], "r")
        foreign = self.error(info, "(a, context) => context.ref(document.implementation.createHTMLDocument('x').body)", "foreign")
        self.assertIn("not a node of this document", foreign["message"])
        self.value(info, "(a, context) => { context.node(a.ref).remove(); }", "remove", {"ref": ref})
        gone = self.error(info, "(a, context) => context.node(a.ref)", "stale", {"ref": ref})
        self.assertEqual(gone["code"], "stale_node")
        # (re-attached, it is the same reference again)
        self.assertEqual(self.value(info, "(a, context) => { document.body.append(document.getElementById('r') || context.ref && document.createElement('i')); return 1; }", "noop")["value"], 1)
        # bounded: the oldest of more than 1024 are dropped
        self.value(info, "(a, context) => { for (let i = 0; i < 1100; i++) { const d = document.createElement('div'); document.body.append(d); context.ref(d); } }", "many")
        stats = self.stats(info, "s")
        self.assertEqual(stats["refs"], 1024)
        self.assertGreaterEqual(stats["refsEvicted"], 76)
        self.assertEqual(self.error(info, "(a, context) => context.node(a.ref)", "evicted", {"ref": ref})["code"], "stale_node")

    def test_cancel_and_timeouts(self):
        info = self.open()
        # cancel before start: the runtime is busy with a 600 ms turn, so the next one is still queued
        self.evaluate(info, "() => { const end = Date.now() + 600; while (Date.now() < end); }", "busy", wait=False)
        self.wait_state("busy", ("running",))
        self.evaluate(info, "() => { window.queuedRan = true; }", "queued", wait=False)
        out = self.ok("operation.cancel", {"operation_id": "queued"})
        self.assertEqual((out["state"], out["error"]["execution_state"]), ("cancelled", "not_started"))
        self.assertEqual(self.wait_state("busy", ("done",))["result"], {"kind": "undefined"})
        self.assertEqual(self.value(info, "() => typeof window.queuedRan", "check")["value"], "undefined")
        # cancel after start: cleanup runs, the signal aborts, nothing is rolled back, the runtime stays
        waiting = """(a, context) => { window.sideEffect = 1;
            context.onCleanup(() => { window.cleanup = context.signal ? context.signal.aborted : 'no signal'; });
            return new Promise(() => {}); }"""
        self.evaluate(info, waiting, "waiting", wait=False)
        self.wait_state("waiting", ("awaiting",))
        out = self.ok("operation.cancel", {"operation_id": "waiting"})
        self.assertEqual((out["state"], out["error"]["code"], out["error"]["execution_state"]), ("cancelled", "cancelled", "started"))
        self.assertEqual(self.value(info, "() => [window.sideEffect, window.cleanup]", "after")["value"], [1, True])
        # a deadline the helper can act on: the same cooperative ending
        e = self.error(info, "() => new Promise(() => {})", "deadline", timeout_ms=300)
        self.assertEqual((e["code"], e["execution_state"]), ("deadline_exceeded", "started"))
        stats = self.stats(info, "s")
        self.assertEqual((stats["pending"], stats["cancelled"]), (1, 2))
        now = self.ok("page.info", {"runtime_id": info["runtime_id"]})
        self.assertEqual((now["pid"], now["state"]), (info["pid"], "ready"))

    def runaway(self, script, op_id, timeout_ms):
        info = self.open()
        result = {}
        thread = threading.Thread(target=lambda: result.update(out=self.evaluate(info, script, op_id, timeout_ms=timeout_ms)))
        start = time.monotonic()
        thread.start()
        # the service answers while the runtime is stuck
        time.sleep(0.3)
        t0 = time.monotonic()
        self.assertEqual(self.ok("runtime.list")["runtimes"][0]["runtime_id"], info["runtime_id"])
        self.assertLess(time.monotonic() - t0, 1)
        thread.join(30)
        self.assertFalse(thread.is_alive())
        error = result["out"]["error"]
        self.assertEqual(error["execution_state"], "runtime_terminated", error)
        self.assertEqual(error["code"], "deadline_exceeded")
        listing = self.ok("runtime.list")
        self.assertEqual(listing["runtimes"], [])
        self.assertEqual(listing["previous"]["state"], "terminated")
        self.assertEqual(listing["previous"]["terminated_by"]["operation_id"], op_id)
        with self.assertRaises(ProcessLookupError):
            os.kill(info["pid"], 0)
        again = self.ok("runtime.open", {"url": self.base + "second.html"})
        self.assertEqual(self.value(again, "() => document.title", "again"), {"kind": "value", "value": "second"})
        return time.monotonic() - start

    def test_synchronous_loop_terminates_the_runtime(self):
        elapsed = self.runaway("() => { for (;;) {} }", "loop", 60000)
        self.assertLess(elapsed, 15)

    def test_microtask_flood_terminates_the_runtime(self):
        self.runaway("() => { const f = () => Promise.resolve().then(f); f(); return new Promise(() => {}); }", "flood", 1500)

    def test_proxy_trap_loop_terminates_the_runtime(self):
        self.runaway("() => new Proxy({}, {ownKeys() { for (;;) {} }})", "trap", 60000)

    def child_pid(self, needle):
        """The pid of the realsite process whose command line names `needle` (a child-frame runtime)."""
        for entry in os.listdir("/proc"):
            if entry.isdigit():
                try:
                    cmdline = (Path("/proc") / entry / "cmdline").read_bytes().split(b"\0")
                except OSError:
                    continue
                if any(arg.endswith(b"realsite") for arg in cmdline[:1]) and any(needle.encode() in arg for arg in cmdline):
                    return int(entry)
        self.fail("no child-frame runtime process")

    @staticmethod
    def proc_state(pid):
        """The state line of process `pid`'s status, b"" once it is gone."""
        try:
            return next((l for l in Path(f"/proc/{pid}/status").read_bytes().splitlines() if l.startswith(b"State:")), b"")
        except OSError:
            return b""

    def test_frames_and_navigation(self):
        self.start()
        info = self.ok("runtime.open", {"url": self.base + "frames.html"})
        info, frame = self.wait_frame(info["runtime_id"])
        fid = frame["frame_id"]
        # a cross-origin frame's runtime, by frame_id; a same-origin frame from its parent's document
        self.assertEqual(self.value(info, "() => [location.host, window.childMark]", "child", frame=fid)["value"],
                         [f"127.0.0.1:{self.server.server_port}", f"child:127.0.0.1:{self.server.server_port}"])
        self.assertEqual(self.value(info, """() => new Promise(r => { const f = document.getElementById('same');
            const read = () => r(f.contentDocument.getElementById('s').textContent);
            f.contentDocument && f.contentDocument.getElementById('s') ? read() : f.addEventListener('load', read); })""", "same")["value"],
                         "same-origin frame")
        self.assertEqual(self.stats(info, "fs", frame=fid)["pending"], 1)
        # the frame's element is removed while an evaluation in its document awaits: the frame's
        # runtime ends with it (B249), as Firefox discards a removed <iframe>'s browsing context
        self.evaluate(info, "() => new Promise(() => {})", "in-frame", frame=fid, wait=False)
        self.wait_state("in-frame", ("awaiting",))
        child = self.child_pid("child.html")
        self.assertEqual(self.value(info, "() => { document.getElementById('other').remove(); return 'removed'; }", "remove")["value"], "removed")
        status = self.wait_state("in-frame", ("failed",))
        self.assertEqual((status["error"]["code"], status["error"]["execution_state"]), ("document_changed", "started"))
        self.assertEqual(self.error(info, "() => 1", "gone-frame", frame=fid)["code"], "frame_not_found")
        end = time.monotonic() + 10
        while Path(f"/proc/{child}").exists() and b"zombie" not in self.proc_state(child):
            self.assertLess(time.monotonic(), end, "the removed frame's runtime process is still running")
            time.sleep(0.1)
        # the page navigates while an evaluation awaits: it ends, and a late answer cannot reach the new document
        self.evaluate(info, "() => new Promise(r => setTimeout(() => r('old'), 400))", "awaiting", wait=False)
        self.wait_state("awaiting", ("awaiting",))
        nav = self.value(info, "() => { location.href = '/second.html'; return 'leaving'; }", "nav")
        self.assertEqual(nav["value"], "leaving")
        status = self.wait_state("awaiting", ("failed",))
        self.assertEqual((status["error"]["code"], status["error"]["execution_state"]), ("document_changed", "started"))
        end = time.monotonic() + 30
        while (now := self.ok("page.info", {"runtime_id": info["runtime_id"]}))["frames"][0]["document_id"] == info["frames"][0]["document_id"]:
            self.assertLess(time.monotonic(), end)
            time.sleep(0.1)
        self.assertEqual(self.error(info, "() => 1", "stale")["code"], "stale_document")
        self.assertEqual(self.value(now, "() => [document.title, JSON.parse(__mrtControl.stats()).started]", "fresh")["value"], ["second", 1])

    def test_nested_frame_removal(self):
        """Removing a same-origin frame ends the runtime of the cross-origin frame in its document (B249)"""
        self.start()
        info = self.ok("runtime.open", {"url": self.base + "nested.html"})
        info, frame = self.wait_frame(info["runtime_id"])
        fid = frame["frame_id"]
        self.evaluate(info, "() => new Promise(() => {})", "nested-frame", frame=fid, wait=False)
        self.wait_state("nested-frame", ("awaiting",))
        child = self.child_pid("child.html?nested")
        self.assertEqual(self.value(info, "() => { document.getElementById('outer').remove(); return 'removed'; }", "remove-outer")["value"], "removed")
        status = self.wait_state("nested-frame", ("failed",))
        self.assertEqual((status["error"]["code"], status["error"]["execution_state"]), ("document_changed", "started"))
        self.assertEqual(self.error(info, "() => 1", "gone-nested", frame=fid)["code"], "frame_not_found")
        end = time.monotonic() + 10
        while Path(f"/proc/{child}").exists() and b"zombie" not in self.proc_state(child):
            self.assertLess(time.monotonic(), end, "the nested frame's runtime process is still running")
            time.sleep(0.1)


class Actions(Evaluate):
    """page.click, page.type, page.key, page.scroll and page.navigate in the real runtime, with no
    renderer attached unless a check attaches the protocol-level one."""

    def act(self, info, tool, op_id, frame="main", **params):
        info = info if any(f["frame_id"] == frame for f in info["frames"]) else self.ok("page.info", {"runtime_id": info["runtime_id"]})
        doc = next(f["document_id"] for f in info["frames"] if f["frame_id"] == frame)
        return self.control(tool, {"operation_id": op_id, "runtime_id": info["runtime_id"], "frame_id": frame, "document_id": doc, **params})

    def done(self, info, tool, op_id, **params):
        out = self.act(info, tool, op_id, **params)
        self.assertIn("result", out, out)
        return out["result"]["result"]["value"]

    def fails(self, info, tool, op_id, **params):
        out = self.act(info, tool, op_id, **params)
        self.assertIn("error", out, out)
        return out["error"]

    def log(self, info, op_id):
        return self.value(info, "() => log.splice(0)", op_id)["value"]

    def requests_after(self, leave, kinds):
        """bridge-cases/keepalive-leave.html for each of `kinds`: the numbers of the requests that the
        server gets only once the page has gone by `leave(info, origin)`. It answers none before."""
        page, got, release = (HERE / "bridge-cases" / "keepalive-leave.html").read_bytes(), [], threading.Event()

        class Held(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                path, _, query = self.path.partition("?")
                self.rfile.read(int(self.headers["Content-Length"] or 0))
                if path == "/slow":
                    got.append(query)
                    release.wait(30)
                with contextlib.suppress(OSError):
                    self.send_response(200)
                    self.send_header("Content-Type", "text/html")
                    self.end_headers()
                    self.wfile.write(page if path == "/leave.html" else b"<!doctype html><title>next</title>next")

            do_POST = do_GET

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Held)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        self.addCleanup(release.set)

        def until(count, timeout):
            end = time.monotonic() + timeout
            while len(got) < count and time.monotonic() < end:
                time.sleep(0.02)

        self.start()
        out = {}
        for kind in kinds:
            got.clear()
            release.clear()
            info = self.ok("runtime.open", {"url": f"http://localhost:{server.server_port}/leave.html?{kind}"})
            until(6, 20)
            time.sleep(0.2)
            self.assertEqual(sorted(got), list("123456"), kind)
            start = time.monotonic()
            leave(info, f"http://localhost:{server.server_port}")
            # (a process that still has requests to send is not waited for)
            self.assertLess(time.monotonic() - start, 5, kind)
            self.assertEqual(len(got), 6, kind)
            release.set()
            until(8, 1.5)
            out[kind] = " ".join(sorted(got[6:]))
            if self.ok("runtime.list")["runtimes"]:
                self.ok("runtime.close", {"runtime_id": info["runtime_id"]})
        return out

    # What release Firefox sends for a page that has gone (task 2d53b32c): the same however it goes. It
    # sends nothing for "aborted", a keepalive request that pagehide aborts; here fetch has no `signal`
    # yet (GAPS B108).
    SENT_AFTER = {"keepalive": "7 8", "keepalive-post": "7 8", "worker": "7 8", "beacon": "7 8", "fetch": "", "xhr": ""}

    def test_requests_of_a_page_that_left(self):
        """Keepalive requests and beacons that wait for a connection are still sent when the page
        navigates; other requests are not."""
        def leave(info, origin):
            self.done(info, "page.navigate", "leave" + str(time.monotonic()), action="goto", url=origin + "/next.html")
        self.assertEqual(self.requests_after(leave, self.SENT_AFTER), self.SENT_AFTER)

    def test_requests_of_a_page_that_left_for_another_site(self):
        def leave(info, origin):
            self.done(info, "page.navigate", "leave" + str(time.monotonic()), action="goto", url=origin.replace("localhost", "127.0.0.1") + "/next.html")
        self.assertEqual(self.requests_after(leave, ["keepalive", "beacon", "fetch"]), {"keepalive": "7 8", "beacon": "7 8", "fetch": ""})

    def test_requests_of_a_frame_that_left(self):
        for how in ("removed", "navigated"):
            with self.subTest(how):
                def leave(info, origin):
                    self.value(info, f"() => leave('{how}')", "leave" + str(time.monotonic()))
                    time.sleep(0.5)   # (the frame navigates in a later task)
                sent = {"frame-keepalive": "7 8", "frame-beacon": "7 8", "frame-fetch": ""}
                self.assertEqual(self.requests_after(leave, sent), sent)

    def test_requests_of_a_closed_page(self):
        """The same when the runtime is closed, as a tab of Firefox."""
        def leave(info, origin):
            self.ok("runtime.close", {"runtime_id": info["runtime_id"]})
        self.assertEqual(self.requests_after(leave, self.SENT_AFTER), self.SENT_AFTER)

    def test_click_type_and_keys(self):
        info = self.open("form.html")
        self.log(info, "l0")
        out = self.done(info, "page.click", "c1", target={"selector": "#q"})
        self.assertEqual(self.log(info, "l1"), ["pointerdown:q", "mousedown:q", "focus:q", "pointerup:q", "mouseup:q", "click:q"])
        self.assertEqual(out["input"], {"source": "mcp", "trusted_events": True, "user_activation": False})
        self.assertEqual((out["focused"]["element"], out["focused"]["value"], out["focused"]["selection"]), ("input#q", "ab", [2, 2]))
        self.assertEqual(out["page"]["title"], "form")
        # typed at the caret, each key in order
        out = self.done(info, "page.type", "t1", target={"selector": "#q"}, text="cd")
        self.assertEqual((out["focused"]["value"], out["typed"], out["edits"]), ("abcd", 2, 2))
        self.assertEqual(self.log(info, "l2"), ["keydown:q", "keypress:q", "beforeinput:q", "input:q", "keyup:q"] * 2)
        self.done(info, "page.key", "k1", key="ArrowLeft")
        out = self.done(info, "page.type", "t2", target={"selector": "#q"}, text="X")
        self.assertEqual((out["focused"]["value"], out["focused"]["selection"]), ("abcXd", [4, 4]))
        out = self.done(info, "page.key", "k2", key="Backspace")
        self.assertEqual((out["focused"]["value"], out["focused"]["selection"]), ("abcd", [3, 3]))
        self.log(info, "l3")
        # a cancelled keydown: no keypress, no edit; keyup still; a cancelled beforeinput: no input
        out = self.done(info, "page.key", "k3", key="z")
        self.assertEqual((out["focused"]["value"], out["edits"]), ("abcd", 0))
        self.assertEqual(self.log(info, "l4"), ["keydown:q", "keyup:q"])
        self.assertEqual([e["cancelled"] for e in out["events"]], [True, False])
        self.done(info, "page.key", "k4", key="y")
        self.assertEqual(self.log(info, "l5"), ["keydown:q", "keypress:q", "beforeinput:q", "keyup:q"])
        # a chord fires its key events only, and says so
        out = self.done(info, "page.key", "k5", key="a", modifiers=["ctrl"])
        self.assertEqual(self.log(info, "l6"), ["keydown:q", "keyup:q"])
        self.assertIn("none", out["default_action"])
        self.assertEqual(self.fails(info, "page.key", "k6", key="Tab")["code"], "unsupported_key")
        self.assertEqual(self.fails(info, "page.key", "k7", key="F13")["code"], "unsupported_key")
        # a textarea's line break; an editing host's text, line break and delete
        out = self.done(info, "page.type", "t3", target={"selector": "#ta"}, text="a\nb")
        self.assertEqual(out["focused"]["value"], "a\nb")
        self.assertIn("blur:q", self.log(info, "l7"))
        out = self.done(info, "page.type", "t4", target={"selector": "#ce"}, text=" w")
        self.assertEqual(out["focused"]["text"], "hello w")
        self.done(info, "page.key", "k8", key="Backspace")
        self.done(info, "page.key", "k9", key="Enter")
        self.assertEqual(self.value(info, "() => document.getElementById('ce').innerHTML", "ce")["value"], "hello <br>")
        self.done(info, "page.type", "t5", target={"selector": "#ce"}, text="x")
        self.assertEqual(self.value(info, "() => document.getElementById('ce').innerHTML", "ce2")["value"], "hello <br>x")
        # a mousedown the page cancels moves no focus; a 0 ms timer set in pointerdown runs before pointerup
        self.done(info, "page.click", "c2", target={"selector": "#nofocus"})
        self.assertNotIn("focus:nofocus", self.log(info, "l8"))
        self.done(info, "page.click", "c3", target={"selector": "#keep"})
        events = self.log(info, "l9")
        self.assertLess(events.index("timer"), events.index("pointerup:keep"), events)

    def test_typing_in_number_and_email(self):
        """The text typed into a number or email input is kept while its value is not one yet: "-" and
        "1," read as "" (task cf461, B490)"""
        info = self.open("form.html")
        self.value(info, """() => { document.body.insertAdjacentHTML('beforeend', '<input type=number id=n><input type=email multiple id=e>' +
            '<div lang=de><input type=number id=g></div>'); window.values = [];
            for (const id of ['n', 'e', 'g']) document.getElementById(id).addEventListener('input', e => values.push(e.target.value)); }""", "make")
        for i, (at, text, shown, values) in enumerate((
                ("#n", "-1.5e2", "-1.5e2", ["", "-1", "-1", "-1.5", "", "-1.5e2"]),
                ("#e", "a , b", "a , b", ["a", "a", "a,", "a,", "a,b"]),
                ("#g", "2,5", "2,5", ["2", "2", "2.5"]))):
            out = self.done(info, "page.type", f"t{i}", target={"selector": at}, text=text)
            self.assertEqual(out["focused"]["value"], shown)
            self.assertEqual(self.value(info, "() => values.splice(0)", f"v{i}")["value"], values)
        self.done(info, "page.key", "k1", key="Backspace")
        self.assertEqual(self.value(info, "() => values", "v9")["value"], ["2"])

    def test_validity_of_what_is_typed(self):
        """Only a typed value is too short or too long, and "-" typed into a number input is bad input; a
        pattern that takes exponential time is given up (task 7441a, B623)"""
        info = self.open("form.html")
        self.value(info, """() => { document.body.insertAdjacentHTML('beforeend', '<input id=short minlength=4><textarea id=area minlength=4></textarea>' +
            '<input type=number id=num><input id=pat pattern="y+">');
            window.flags = id => { const e = document.getElementById(id), out = []; for (const f in e.validity) if (e.validity[f]) out.push(f);
              return `${out} ${e.matches(':invalid')}`; }; }""", "make")
        for i, (at, text, flags) in enumerate((("short", "abc", "tooShort true"), ("area", "abc", "tooShort true"), ("num", "-", "badInput true"),
                                               ("pat", "z", "patternMismatch true"))):
            self.done(info, "page.type", f"t{i}", target={"selector": "#" + at}, text=text)
            self.assertEqual(self.value(info, f"() => flags('{at}')", f"v{i}")["value"], flags, at)
        self.assertEqual(self.value(info, """() => ['short', 'area'].map(id => { const e = document.getElementById(id);
            e.value = 'ab'; return flags(id); })""", "script")["value"], ["valid false"] * 2)
        start = time.monotonic()
        self.assertEqual(self.value(info, """() => { const e = document.getElementById('pat');
            e.pattern = '(y+)+x'; e.value = 'y'.repeat(60); return [flags('pat'), flags('pat')]; }""", "slow")["value"], ["valid false"] * 2)
        self.assertLess(time.monotonic() - start, 8)

    def test_target_ranges_in_editing_host(self):
        """page.type and page.key give an editing host's beforeinput its target range, so an editor that
        cancels it and edits its own model there keeps the text (task 0e329, B423)"""
        info = self.open("slate.html")
        self.done(info, "page.type", "t1", target={"selector": "#ed"}, text="cd")
        self.done(info, "page.key", "k1", key="Backspace")
        out = self.value(info, "() => JSON.stringify([model, document.getElementById('ed').textContent, ranges])", "state")
        self.assertEqual(json.loads(out["value"]), ["abc", "abc", ["1:2-2", "1:3-3", "1:3-4"]])
        # a text control's beforeinput has none, as in Firefox; a new array each call
        out = self.value(info, """() => { const e = new InputEvent('beforeinput'); const r = new StaticRange({startContainer: document.body,
            startOffset: 0, endContainer: document.body, endOffset: 0}); const f = new InputEvent('beforeinput', {targetRanges: [r]});
            let error = ''; try { new InputEvent('x', {targetRanges: [document.createRange()]}); } catch (x) { error = x.constructor.name; }
            return JSON.stringify([e.getTargetRanges().length, f.getTargetRanges()[0] === r, f.getTargetRanges() !== f.getTargetRanges(), error]); }""", "init")
        self.assertEqual(json.loads(out["value"]), [0, True, True, "TypeError"])

    def test_checkbox_radio_label_and_submit(self):
        info = self.open("form.html")
        out = self.done(info, "page.click", "c1", target={"selector": "#cb"})
        self.assertTrue(out["target"]["checked"])
        events = self.log(info, "l1")
        self.assertEqual(events[events.index("click:cb"):], ["click:cb", "input:cb", "change:cb"])
        self.value(info, "() => { window.cancelBox = true; }", "cancel")
        self.assertTrue(self.done(info, "page.click", "c2", target={"selector": "#cb"})["target"]["checked"])
        self.value(info, "() => { window.cancelBox = false; }", "uncancel")
        out = self.done(info, "page.click", "c3", target={"selector": "#lab"})
        self.assertEqual(self.value(info, "() => document.getElementById('cb').checked", "cb")["value"], False)
        self.assertIn("click:cb", self.log(info, "l2"))
        self.done(info, "page.click", "c4", target={"selector": "#r2"})
        self.assertEqual(self.value(info, "() => ['r1', 'r2'].map(id => document.getElementById(id).checked)", "radios")["value"], [False, True])
        # Enter in a text input submits the form (implicit submission: its submit button's click),
        # which starts a navigation the runtime makes; the action says so and ends there
        self.value(info, "() => { window.cancelSubmit = true; }", "hold")
        self.log(info, "l3")
        self.done(info, "page.key", "enter1", target={"selector": "#q"}, key="Enter")
        self.assertEqual(self.log(info, "l4")[-5:], ["keydown:q", "keypress:q", "click:go", "submit:f", "keyup:q"])
        self.value(info, "() => { window.cancelSubmit = false; }", "release")
        out = self.done(info, "page.type", "t1", target={"selector": "#q"}, text="c\nnot typed")
        self.assertEqual(out["stopped"], "navigation")
        self.assertEqual(out["typed"], 2)
        self.assertIn("/second.html?q=abc", out["navigation_pending"])
        now = self.wait_document(info)
        # (the label's click unchecked the box again)
        self.assertIn("/second.html?q=abc&r=2&ta=", now["url"])

    def wait_document(self, info, timeout=30):
        end = time.monotonic() + timeout
        while (now := self.ok("page.info", {"runtime_id": info["runtime_id"]}))["frames"][0]["document_id"] == info["frames"][0]["document_id"]:
            self.assertLess(time.monotonic(), end)
            time.sleep(0.1)
        return now

    def test_targets(self):
        info = self.open("form.html")
        for selector, code in (("#none", "target_not_found"), (".two", "ambiguous_target"), ("#hidden", "target_not_visible"),
                               ("#dis", "target_disabled"), ("#covered", "target_obscured"), ("[", "invalid_request")):
            error = self.fails(info, "page.click", "e" + code + selector, target={"selector": selector})
            self.assertEqual((error["code"], error["execution_state"]), (code, "not_started"), (selector, error))
        self.assertEqual(self.fails(info, "page.type", "ro", target={"selector": "#ro"}, text="a")["code"], "target_not_editable")
        self.assertEqual(self.fails(info, "page.type", "cbt", target={"selector": "#cb"}, text="a")["code"], "unsupported_target")
        self.assertEqual(self.fails(info, "page.type", "two-targets", target={"selector": "#q", "node_ref": "n-1"}, text="a")["code"], "invalid_request")
        self.assertEqual(self.fails(info, "page.click", "no-target")["code"], "invalid_request")
        # a reference, then the node removed; and nothing reaches another document
        ref = self.value(info, "(a, context) => context.ref(document.getElementById('go'))", "ref")["value"]
        self.value(info, "() => { window.cancelSubmit = true; }", "nosubmit")
        self.assertEqual(self.done(info, "page.click", "by-ref", target={"node_ref": ref})["target"]["element"], "button#go")
        self.assertIn("submit:f", self.log(info, "submitted"))
        self.value(info, "() => { document.getElementById('go').remove(); }", "remove")
        self.assertEqual(self.fails(info, "page.click", "stale-ref", target={"node_ref": ref})["code"], "stale_node")
        stale = dict(info, frames=[dict(info["frames"][0], document_id="d-0")])
        self.assertEqual(self.fails(stale, "page.click", "stale-doc", target={"selector": "#q"})["code"], "stale_document")

    def test_scroll(self):
        info = self.open("form.html")
        out = self.done(info, "page.scroll", "s1", by=[0, 500])
        self.assertEqual(out["scroll"], {"element": None, "before": [0, 0], "after": [0, 500]})
        out = self.done(info, "page.scroll", "s2", target={"selector": "#box"}, to=[0, 100])
        self.assertEqual(out["scroll"]["after"], [0, 100])
        self.assertEqual(self.value(info, "() => [scrollY, document.getElementById('box').scrollTop]", "read")["value"], [500, 100])
        self.assertEqual(self.fails(info, "page.scroll", "s3", target={"selector": "#q"}, by=[0, 10])["code"], "target_not_scrollable")
        self.assertEqual(self.fails(info, "page.scroll", "s4", to=[0, 1], by=[0, 1])["code"], "invalid_request")
        # an element out of view is scrolled to before it is clicked
        self.done(info, "page.scroll", "s5", to=[0, 0])
        self.done(info, "page.click", "far", target={"selector": "#here"})
        self.assertGreater(self.value(info, "() => scrollY", "y")["value"], 0)

    def test_navigation(self):
        info = self.open("form.html")
        doc = info["frames"][0]["document_id"]
        # a fragment link: the same document
        out = self.done(info, "page.click", "frag", target={"selector": "#frag"})
        self.assertTrue(self.ok("page.info", {"runtime_id": info["runtime_id"]})["frames"][0]["state"]["url"].endswith("#here"))
        out = self.done(info, "page.navigate", "back1", action="back")
        self.assertEqual((out["navigation"]["kind"], out["page"]["url"].endswith("/form.html")), ("same_document", True))
        self.assertIn("popstate:", self.log(info, "l1"))
        self.assertEqual(self.fails(info, "page.navigate", "back2", action="back")["code"], "no_history_entry")
        # a load that fails keeps the document; a beforeunload the page cancels refuses the navigation
        error = self.fails(info, "page.navigate", "bad", action="goto", url="http://127.0.0.1:9/")
        self.assertEqual((error["code"], error["execution_state"], error["document_id"]), ("navigation_failed", "started", doc))
        self.value(info, "() => { window.stay = true; }", "stay")
        self.assertEqual(self.fails(info, "page.navigate", "refused", action="goto", url=self.base + "second.html")["code"], "navigation_refused")
        self.value(info, "() => { window.stay = false; }", "go")
        # (an onbeforeunload handler's result converted to a string refuses it too: task 8e05e)
        self.value(info, "() => { window.stayText = true; }", "stay-text")
        self.assertEqual(self.fails(info, "page.navigate", "refused-text", action="goto", url=self.base + "second.html")["code"], "navigation_refused")
        self.value(info, "() => { window.stayText = false; }", "go-text")
        # another document: done once it is ready, with its identity
        out = self.done(info, "page.navigate", "to-second", action="goto", url=self.base + "second.html")
        self.assertEqual((out["navigation"]["kind"], out["previous_document_id"]), ("new_document", doc))
        second = self.ok("page.info", {"runtime_id": info["runtime_id"]})
        self.assertEqual(second["frames"][0]["document_id"], out["document_id"])
        self.assertEqual(self.fails(info, "page.click", "old-doc", target={"selector": "#q"})["code"], "stale_document")
        end = time.monotonic() + 10
        while (state := self.ok("page.info", {"runtime_id": info["runtime_id"]})["frames"][0]["state"]) is None or state["title"] != "second":
            self.assertLess(time.monotonic(), end)
            time.sleep(0.05)
        self.assertEqual(state["history"]["can_go_back"], True)
        out = self.done(second, "page.navigate", "back3", action="back")
        self.assertEqual(out["navigation"]["kind"], "new_document")
        third = self.ok("page.info", {"runtime_id": info["runtime_id"]})
        self.assertTrue(third["url"].endswith("/form.html#here") or third["url"].endswith("/form.html"), third["url"])
        out = self.done(third, "page.navigate", "reload", action="reload")
        self.assertNotEqual(out["document_id"], third["frames"][0]["document_id"])
        fake = dict(third, frames=third["frames"] + [{"frame_id": "f-x", "document_id": "d-x"}])
        self.assertEqual(self.fails(fake, "page.navigate", "frame", frame="f-x", action="reload")["code"], "invalid_request")

    def test_javascript_url_navigation(self):
        # (B296) a javascript: URL's script runs in the page; a non-string result keeps the document,
        # a string one replaces it at the same URL, through the driver's navigation with no fetch
        info = self.open("form.html")
        doc = info["frames"][0]["document_id"]
        self.value(info, "() => { location.href = 'javascript:window.ran = 1; void 0'; }", "js-undefined")
        end = time.monotonic() + 5
        while self.value(info, "() => window.ran === 1", "ran" + str(time.monotonic()))["value"] is not True:
            self.assertLess(time.monotonic(), end)
            time.sleep(0.05)
        self.assertEqual(self.ok("page.info", {"runtime_id": info["runtime_id"]})["frames"][0]["document_id"], doc)
        self.value(info, "() => { location.href = 'javascript:\"<title>made</title><p id=js>js</p>\"'; }", "js-string")
        end = time.monotonic() + 15
        while (state := self.ok("page.info", {"runtime_id": info["runtime_id"]})["frames"][0]["state"]) is None or state["title"] != "made":
            self.assertLess(time.monotonic(), end, state)
            time.sleep(0.05)
        made = self.ok("page.info", {"runtime_id": info["runtime_id"]})
        self.assertNotEqual(made["frames"][0]["document_id"], doc)
        self.assertTrue(made["url"].endswith("/form.html"), made["url"])
        self.assertEqual(self.value(made, "() => [document.getElementById('js').textContent, document.characterSet, history.length]", "made")["value"],
                         ["js", "UTF-8", 1])

    def test_child_frame(self):
        self.start()
        info = self.ok("runtime.open", {"url": self.base + "framed.html"})
        info, frame = self.wait_frame(info["runtime_id"])
        fid = frame["frame_id"]
        out = self.done(info, "page.type", "frame-type", frame=fid, target={"selector": "#c"}, text="!")
        self.assertEqual(out["focused"]["value"], "in!")
        self.assertEqual(self.value(info, "() => log", "frame-log", frame=fid)["value"], ["input:c"])

    def test_cancel_between_keys(self):
        info = self.open("form.html")
        # each key is its own input task: a cancel stops the keys not yet pressed, and undoes none
        self.act(info, "page.type", "long", target={"selector": "#q"}, text="x" * 1000, wait=False)
        end = time.monotonic() + 10
        while len(self.value(info, "() => document.getElementById('q').value", "n" + str(time.monotonic()))["value"]) < 5:
            self.assertLess(time.monotonic(), end)
        status = self.ok("operation.cancel", {"operation_id": "long"})
        self.assertEqual((status["state"], status["error"]["execution_state"]), ("cancelled", "started"))
        typed = len(self.value(info, "() => document.getElementById('q').value", "after")["value"]) - 2
        self.assertTrue(3 <= typed < 1000, typed)
        time.sleep(0.3)
        self.assertEqual(len(self.value(info, "() => document.getElementById('q').value", "later")["value"]) - 2, typed)
        self.assertEqual(self.stats(info, "st")["pending"], 1)   # (the stats evaluation itself)
        # the focus moved away by the page between keys ends the action
        self.value(info, "() => { document.getElementById('q').addEventListener('keyup', () => document.getElementById('ta').focus(), {once: true}); }", "steal")
        error = self.fails(info, "page.type", "lost", target={"selector": "#q"}, text="ab")
        self.assertEqual((error["code"], error["execution_state"]), ("focus_lost", "started"))

    def test_members_of_passed_on_clicks(self):
        """The click a label passes on for page.click, and those Enter and Space make for page.key, have
        the members Firefox's have (GAPS B521; the values are Firefox 162's, bridge case label-click)."""
        info = self.open("form.html")
        self.value(info, """() => {
            window.cancelSubmit = true;
            window.clicks = [];
            addEventListener('click', e => clicks.push([e.target.id, e.constructor.name, e.isTrusted, e.detail, e.pointerId, e.pointerType,
              e.isPrimary, e.pressure, e.mozInputSource, [e.screenX, e.screenY, e.clientX, e.clientY, e.pageX, e.pageY]]));
            scrollTo(0, 20);
        }""", "listen")
        clicks = lambda op: self.value(info, "() => clicks.splice(0)", op)["value"]
        self.done(info, "page.click", "label", target={"selector": "#lab"})
        first, passed = clicks("c1")
        mouse = ["PointerEvent", True, 1, 0, "mouse", True, 0, 1]
        self.assertEqual((first[:-1], passed[:-1]), (["lab", *mouse], ["cb", *mouse]))
        self.assertEqual(passed[-1], first[-1])
        self.assertTrue(all(isinstance(v, int) for v in first[-1]), first)
        self.assertTrue(all(passed[-1][2:]), passed)
        self.assertEqual(passed[-1][5], passed[-1][3] + 20)
        keyboard = ["PointerEvent", True, 0, -1, "", True, 0, 6]
        for op, selector, key, hit in (("enter", "#q", "Enter", "go"), ("button", "#keep", "Enter", "keep"), ("space", "#keep", " ", "keep")):
            self.done(info, "page.key", op, target={"selector": selector}, key=key)
            (click,) = clicks("c" + op)
            self.assertEqual(click[:-1], [hit, *keyboard], op)
            self.assertEqual(click[-1][:4], [0, 0, 0, 0], op)

    def test_members_of_mouse_events(self):
        """page.click's events have Firefox 162's order and members, measured with real clicks (GAPS B568,
        B594; bridge case mouse-event-members): whole coordinates, pointer id 0, detail 0 in the pointer
        events but not in click, auxclick and contextmenu, which are PointerEvents too, and contextmenu
        while the right button is down."""
        info = self.open("form.html")
        self.value(info, """() => {
            window.events = [];
            const keep = document.getElementById('keep');
            keep.style.cssText = 'position: absolute; left: 20.3px; top: 30.7px; width: 51.5px; height: 21.5px';
            for (const type of ['over', 'enter', 'move', 'down', 'up', 'out', 'leave'].flatMap(t => ['pointer' + t, 'mouse' + t]).concat('click', 'auxclick', 'contextmenu'))
              keep.addEventListener(type, e => {
                events.push([type, e.constructor.name, e.button, e.buttons, e.detail, e.pointerId ?? null, e.pressure ?? null, e.mozPressure, e.mozInputSource,
                  [e.screenX, e.screenY, e.clientX, e.clientY, e.pageX, e.pageY, e.x, e.y].every(Number.isInteger)]);
                if (type === window.cancelled) e.preventDefault();
              });
        }""", "listen")

        def pointer(type, button, buttons=0, detail=0):
            pressure = 0.5 if buttons else 0
            return [type, "PointerEvent", button, buttons, detail, 0, pressure, pressure, 1, True]

        def mouse(type, button, buttons=0, detail=0):
            return [type, "MouseEvent", button, buttons, detail, None, None, 0.5 if buttons else 0, 1, True]

        def click(name, button, cancelled=None):
            self.value(info, "() => { events.length = 0; window.cancelled = " + json.dumps(cancelled) + "; }", "clear-" + name)
            self.done(info, "page.click", name, target={"selector": "#keep"}, button=button)
            return self.value(info, "() => events", "events-" + name)["value"]

        moves = [pointer("pointermove", -1), mouse("mousemove", 0)]
        enter = [pointer("pointerover", -1), pointer("pointerenter", -1), mouse("mouseover", 0), mouse("mouseenter", 0)]
        left = [pointer("pointerdown", 0, 1), mouse("mousedown", 0, 1, 1), pointer("pointerup", 0), mouse("mouseup", 0, 0, 1), pointer("click", 0, 0, 1)]
        middle = [pointer("pointerdown", 1, 4), mouse("mousedown", 1, 4, 1), pointer("pointerup", 1), mouse("mouseup", 1, 0, 1), pointer("auxclick", 1, 0, 1)]
        right = [pointer("pointerdown", 2, 2), mouse("mousedown", 2, 2, 1), pointer("contextmenu", 2, 2, 1),
                 pointer("pointerup", 2), mouse("mouseup", 2, 0, 1), pointer("auxclick", 2, 0, 1)]
        self.assertEqual(click("left", "left"), enter + moves + left)
        self.assertEqual(click("middle", "middle"), moves + middle)
        self.assertEqual(click("right", "right"), moves + right)
        # cancelling the press does not stop contextmenu
        self.assertEqual(click("mousedown", "right", "mousedown"), moves + right)
        self.assertEqual(click("pointerdown", "right", "pointerdown"), moves + [e for e in right if e[0] not in ("mousedown", "mouseup")])
        # contextmenu has a task of its own: what mousedown queued runs before it
        self.value(info, """() => {
            events.length = 0; window.cancelled = null;
            document.getElementById('keep').addEventListener('mousedown', () => setTimeout(() => events.push(['timer']), 0), { once: true });
        }""", "queue")
        self.done(info, "page.click", "tasks", target={"selector": "#keep"}, button="right")
        order = [e[0] for e in self.value(info, "() => events", "order")["value"]]
        self.assertIn("timer", order)
        self.assertLess(order.index("mousedown"), order.index("timer"))
        self.assertLess(order.index("timer"), order.index("pointerup"), order)

    def test_label_of_a_delegating_host(self):
        """A click on the label of a form-associated custom element whose shadow root delegates focus
        focuses inside it: page.click's (GAPS B464). The owner's does so in the copy, whose browser has
        the element as a form control too and sends the click and focus it makes (B474,
        test_http_viewer.py test_browser_label_focus), so the runtime adds none to the label's."""
        info = self.open("form.html")
        self.value(info, """() => {
            customElements.define('x-d', class extends HTMLElement {
              static formAssociated = true;
              constructor() { super(); this.attachShadow({ mode: 'open', delegatesFocus: true }).innerHTML = '<p>t</p><input id=in>'; }
            });
            document.body.insertAdjacentHTML('beforeend', '<label id=l for=d>label</label><x-d id=d></x-d>');
        }""", "make")
        where = "() => [document.activeElement.id, document.getElementById('d').shadowRoot.activeElement?.id ?? null]"
        self.assertEqual(self.value(info, where, "before")["value"], ["", None])
        self.done(info, "page.click", "label", target={"selector": "#l"})
        self.assertEqual(self.value(info, where, "clicked")["value"], ["d", "in"])
        self.value(info, "() => document.getElementById('d').blur()", "blur")
        self.assertEqual(self.value(info, where, "blurred")["value"], ["", None])
        session, batches = self.snapshot()
        label, seq = self.element(batches, "l"), batches[-1]["seq"]
        self.assertIn('"ce": [4, 1, 0, ""]', json.dumps(batches))
        self.api("input", {"session": session, "ack": seq, "events": [
            {"type": "click", "iface": "PointerEvent", "target": label, "active": None, "task": 1, "bubbles": True, "cancelable": True,
             "composed": True, "fields": {"button": 0, "detail": 1}}]})
        self.assertEqual(self.value(info, where, "owner")["value"], ["", None])

    def test_mixed_human_and_mcp_edits(self):
        info = self.open("form.html")
        session, batches = self.snapshot()
        q, seq = self.element(batches, "q"), batches[-1]["seq"]
        self.api("input", {"session": session, "ack": seq, "events": []})
        # MCP types into the runtime's value; the human's next key was made on the tab's older value
        self.assertEqual(self.done(info, "page.type", "mcp", target={"selector": "#q"}, text="c")["focused"]["value"], "abc")
        self.api("input", {"session": session, "ack": seq, "events": [
            {"type": "input", "iface": "InputEvent", "target": q, "task": 1, "bubbles": True, "cancelable": False, "composed": True,
             "value": ["abX", False], "base": "ab", "fields": {"inputType": "insertText", "data": "X"}}]})
        end = time.monotonic() + 5
        while (value := self.value(info, "() => document.getElementById('q').value", "v" + str(time.monotonic()))["value"]) != "abcX":
            self.assertLess(time.monotonic(), end, value)
            time.sleep(0.05)
        # the renderer gets the runtime's value back as a page change, not as a second edit
        end = time.monotonic() + 5
        seen = ""
        while "abcX" not in seen:
            self.assertLess(time.monotonic(), end, seen)
            seen = json.dumps(self.api("poll?session=" + session + "&after=" + str(seq)))
            time.sleep(0.05)
        self.assertNotIn("abcXX", seen)
        self.assertNotIn("abcc", seen)


CONTROLS_RESTORED = """\
0: text: connected; form f
0: file: connected; form f
0: data: connected; form f
0: nostate: connected; form f
0: same: connected; form f
0: unset: connected; form f
0: emptied: connected; form f
0: off: connected; form f
0: late1: connected; form f; disabled true
0: late2: connected; form f
0: offform: connected; form 
0: noform: connected
0: inner: connected
0: script: connected
0: submitted names: 
1: text: connected; form f; restore 2 restore "state"
1: file: connected; form f; restore 2 restore File(é.bin x/y true 1,128,0)
1: data: connected; form f; restore 2 restore FormData(a="1",b=File(in.bin  true 0,255))
1: nostate: connected; form f
1: same: connected; form f; restore 2 restore "both�"
1: unset: connected; form f
1: emptied: connected; form f
1: off: connected; form f
1: late1: connected; form f; disabled true; restore 2 restore "late1"
1: late2: connected; form f; restore 2 restore "state only"
1: offform: connected; form 
1: noform: connected; restore 2 restore "noform"
1: inner: connected
1: script: connected
1: submitted names: t,a,b
2: text: connected; form f; restore 2 restore "second"
2: file: connected; form f; restore 2 restore File(é.bin x/y true 1,128,0)
2: data: connected; form f; restore 2 restore FormData(a="1",b=File(in.bin  true 0,255))
2: nostate: connected; form f
2: same: connected; form f; restore 2 restore "both�"
2: unset: connected; form f
2: emptied: connected; form f
2: off: connected; form f
2: late1: connected; form f; disabled true; restore 2 restore "late1"
2: late2: connected; form f; restore 2 restore "state only"
2: offform: connected; form 
2: noform: connected; restore 2 restore "noform"
2: inner: connected
2: script: connected
2: submitted names: t,a,b"""


def firefox_log(name):
    """What release Firefox logged for a page of bridge-cases/."""
    return (HERE / "bridge-cases" / (name + ".firefox.txt")).read_text().rstrip("\n")


class Injected(Actions):
    """page.info's `injected` in the real runtime, what a script leaves for later documents, and
    page.clear_history, which drops what documents leave."""

    def info(self, info):
        return self.ok("page.info", {"runtime_id": info["runtime_id"]})

    def navigate(self, info, op_id, action="reload", **params):
        self.done(info, "page.navigate", op_id, action=action, **params)
        return self.info(info)

    def wait_info(self, info, accept, timeout=20):
        end = time.monotonic() + timeout
        while not accept(now := self.info(info)):
            self.assertLess(time.monotonic(), end, now)
            time.sleep(0.05)
        return now

    def restored_log(self, page, opened=lambda: None):
        """The lines the page of bridge-cases/ logged over its reload and Back (window.__log). `opened`
        runs once it is open."""
        other = http.server.ThreadingHTTPServer(("127.0.0.1", 0), self.server.RequestHandlerClass)
        threading.Thread(target=other.serve_forever, daemon=True).start()
        self.addCleanup(other.server_close)
        self.addCleanup(other.shutdown)
        for path in (HERE / "bridge-cases").glob("controls-restore*"):
            text = path.read_text().replace("@PAGE_PORT@", str(self.server.server_port)).replace("@OTHER_PORT@", str(other.server_port))
            (self.root / "site" / path.name.removesuffix(".in")).write_text(text)
        self.maxDiff = None
        info = self.open(page)
        opened()
        end = time.monotonic() + 120   # (some take 15 s alone, and much longer on a busy machine)
        log = None
        while log is None and time.monotonic() < end:
            time.sleep(0.2)
            out = self.control("page.evaluate", {"operation_id": "log" + str(time.monotonic()), "runtime_id": info["runtime_id"],
                "document_id": self.info(info)["frames"][0]["document_id"], "script": "() => window.__log || null"})
            log = ((out.get("result") or {}).get("result") or {}).get("value")
        return "\n".join(log or [])

    def test_controls_restored(self):
        """A reload and Back give form-associated custom elements the state they had, as Firefox does
        (bridge-cases/controls-restore.html, whose log in Firefox is CONTROLS_RESTORED; GAPS B464)."""
        self.assertEqual(self.restored_log("controls-restore.html"), CONTROLS_RESTORED)

    def test_native_controls_restored(self):
        """The same for inputs, textareas, selects and buttons (GAPS B473)."""
        self.assertEqual(self.restored_log("controls-restore-native.html"), firefox_log("controls-restore-native"))

    def test_file_inputs_restored(self):
        """A file input has its files again after a reload and a Back, before the page's scripts run (task
        ef9bb084). Their bytes wait in files that end with the page's history and with the driver."""
        self.assertEqual(self.restored_log("controls-restore-files.html"), firefox_log("controls-restore-files"))
        folders = list(self.root.rglob("*-kept-files"))
        self.assertEqual(len(folders), 1)
        kept = list(folders[0].iterdir())
        self.assertIn(1500001, [f.stat().st_size for f in kept])
        self.assertEqual({f.stat().st_mode & 0o777 for f in [*kept, *folders]}, {0o600, 0o700})
        info = self.info(self.ok("runtime.list")["runtimes"][0])
        self.ok("page.clear_history", {"runtime_id": info["runtime_id"], "document_id": info["frames"][0]["document_id"]})
        self.assertFalse(folders[0].exists())

    def test_other_site_frame_files_restored(self):
        """A frame of another origin has its input's files again after a Back (task ef9bb084)."""
        (self.root / "site" / "picker.html").write_text("<!doctype html><title>picker</title><input type=file id=pick>")
        (self.root / "site" / "picker-outer.html").write_text(f'<!doctype html><title>outer</title><iframe src="http://127.0.0.1:{self.server.server_port}/picker.html"></iframe>')
        info = self.open("picker-outer.html")
        info, child = self.wait_frame(info["runtime_id"])
        self.value(info, """() => { const t = new DataTransfer(); t.items.add(new File(['deep'], 'c.txt', { lastModified: 5 })); pick.files = t.files; }""",
                   "set", frame=child["frame_id"])
        now = self.navigate(info, "away", "goto", url=self.base + "second.html")
        now = self.navigate(now, "back", "back")
        now, child = self.wait_frame(now["runtime_id"])
        self.assertEqual(self.value(now, "async () => [pick.value, await pick.files[0]?.text(), pick.files[0]?.lastModified]", "read", frame=child["frame_id"])["value"],
                         ["C:\\fakepath\\c.txt", "deep", 5])

    def test_controls_changed_while_unloading(self):
        """A reload gives the controls what the page's pagehide and unload listeners set, too (GAPS B497)."""
        self.assertEqual(self.restored_log("controls-restore-unload.html"), firefox_log("controls-restore-unload"))

    def test_history_state_restored(self):
        """The page has its history.state again after a Back or a reload, and moves between the entries it had
        without a load, each with its state and scroll offset (GAPS B579)."""
        self.assertEqual(self.restored_log("controls-restore-state.html"), firefox_log("controls-restore-state"))

    def test_changed_history_state(self):
        """What the page writes into its history.state object is not in the entry, which keeps the state that
        pushState or replaceState got (GAPS B580)."""
        self.assertEqual(self.restored_log("controls-restore-state-changed.html"), firefox_log("controls-restore-state-changed"))

    def test_undefined_history_state(self):
        """A state of undefined stays undefined, not null, in history.state and popstate, at once and after a
        Back or a reload (GAPS B583)."""
        self.assertEqual(self.restored_log("controls-restore-state-undefined.html"), firefox_log("controls-restore-state-undefined"))

    def test_referrer_restored(self):
        """The page has the document.referrer it had after a Back or a reload, also at a URL that pushState or
        replaceState gave, and at one URL reached from two pages (task 3e8c323c)."""
        self.assertEqual(self.restored_log("controls-restore-referrer.html"), firefox_log("controls-restore-referrer"))

    UNLOADING = """<!doctype html><title>unloading</title><input id=t value=d><script>
window.ran = [];
addEventListener("pagehide", () => { ran.push("pagehide"); t.value += " pagehide"; });
addEventListener("unload", () => { ran.push("unload"); SLOW });
</script>"""

    def test_reload_that_fails_after_unloading(self):
        """A reload whose new runtime cannot take its document: the old page, unloaded by then, stays with
        what its listeners did, and can be used, reloaded and left."""
        (self.root / "site" / "unloading.html").write_text(self.UNLOADING.replace("SLOW", ""))
        self.driver_env = {"MRT_TEST_HELD_DOCUMENT_REFUSED": "refused"}
        info = self.open("unloading.html")
        script = "() => [t.value, ran.join(), location.search]"
        self.value(info, "() => { history.replaceState(null, '', '?refused'); t.value = 'x'; setTimeout(() => location.reload()); }", "reload")
        end = time.monotonic() + 20
        n = 0
        while (got := self.value(info, script, f"poll{n}")["value"])[1] != "pagehide,unload":
            self.assertLess(time.monotonic(), end, got)
            time.sleep(0.05)
            n += 1
        self.assertEqual(got, ["x pagehide", "pagehide,unload", "?refused"])
        self.assertEqual(self.info(info)["pid"], info["pid"])
        self.done(info, "page.type", "type", target={"selector": "#t"}, text="!")
        # the next reload loads, with the states of now
        self.value(info, "() => { history.replaceState(null, '', '?'); }", "url")
        after = self.navigate(info, "again")
        self.assertNotEqual(after["pid"], info["pid"])
        self.assertEqual(self.value(after, "() => t.value", "after")["value"], "x pagehide! pagehide")

    def test_page_ends_while_a_reload_unloads_it(self):
        """The old page's runtime dies in an unload listener: the reload goes on, with the states sent before."""
        (self.root / "site" / "unloading.html").write_text(self.UNLOADING.replace("SLOW", """
const x = new XMLHttpRequest(); x.open("GET", "/slow?unloading", false); x.send(); for (;;) ;"""))
        info = self.open("unloading.html")
        self.value(info, "() => { t.value = 'x'; setTimeout(() => location.reload()); }", "reload")
        end = time.monotonic() + 20
        while "unloading" not in self.slow:
            self.assertLess(time.monotonic(), end)
            time.sleep(0.05)
        os.kill(info["pid"], signal.SIGKILL)
        after = self.wait_info(info, lambda i: i["pid"] != info["pid"] and i["frames"])
        self.assertEqual(self.value(after, "() => [t.value, ran.length]", "after")["value"], ["x", 0])

    def test_storage_written_while_unloading(self):
        """The next document of the origin gets what the page's pagehide and unload listeners stored, in
        its first script: over a reload, a link, replace, a form, another origin and Back (GAPS B529)."""
        self.assertEqual(self.restored_log("controls-restore-unload-storage.html"), firefox_log("controls-restore-unload-storage"))

    STORING = """<!doctype html><title>storing</title><script>
window.ran = [];
sessionStorage.setItem("left", (sessionStorage.getItem("left") || "") + " " + location.search);
addEventListener("pagehide", () => { ran.push("pagehide"); sessionStorage.left += " pagehide"; });
addEventListener("unload", () => { ran.push("unload"); SLOW });
START
</script>"""
    ENDLESS = """const x = new XMLHttpRequest(); x.open("GET", "/slow?unloading", false); x.send(); for (;;) ;"""

    def storing(self, name, slow="", start=""):
        (self.root / "site" / name).write_text(self.STORING.replace("SLOW", slow).replace("START", start))

    def poll(self, info, script, accept):
        """The value of `script` in the page once `accept` takes it."""
        end, n = time.monotonic() + 20, time.monotonic()
        while not accept(got := self.value(info, script, f"poll{n}")["value"]):
            self.assertLess(time.monotonic(), end, got)
            time.sleep(0.05)
            n = time.monotonic()
        return got

    def test_link_that_fails_after_unloading(self):
        """A navigation elsewhere whose new runtime cannot take its document: the old page, unloaded by
        then, stays with what its listeners did, and can be left."""
        self.storing("storing.html")
        self.driver_env = {"MRT_TEST_HELD_DOCUMENT_REFUSED": "refused"}
        info = self.open("storing.html?a")
        self.value(info, "() => { setTimeout(() => { location.href = 'storing.html?refused'; }); }", "go")
        script = "() => [ran.join(), sessionStorage.left, location.search]"
        self.assertEqual(self.poll(info, script, lambda v: v[0] == "pagehide,unload"), ["pagehide,unload", " ?a pagehide", "?a"])
        self.assertEqual(self.info(info)["pid"], info["pid"])
        self.done(info, "page.navigate", "again", action="goto", url=self.base + "storing.html?b")
        after = self.info(info)
        self.assertNotEqual(after["pid"], info["pid"])
        self.assertEqual(self.value(after, script, "after")["value"], ["", " ?a pagehide pagehide ?b", "?b"])

    def kill_unloading(self, info):
        """Kill the page in its endless unload listener. Returns its successor's page.info."""
        end = time.monotonic() + 20
        while "unloading" not in self.slow:
            self.assertLess(time.monotonic(), end)
            time.sleep(0.05)
        old = self.info(info)["pid"]
        os.kill(old, signal.SIGKILL)
        return self.wait_info(info, lambda i: i["pid"] != old and i["frames"])

    def test_page_ends_while_a_link_unloads_it(self):
        """The old page's runtime dies in an unload listener: the navigation goes on, with what was sent
        before."""
        self.storing("storing.html", self.ENDLESS)
        self.storing("next.html")
        info = self.open("storing.html?a")
        self.value(info, "() => { setTimeout(() => { location.href = 'next.html?b'; }); }", "go")
        after = self.kill_unloading(info)
        self.assertEqual(self.value(after, "() => sessionStorage.left", "after")["value"], " ?a ?b")

    def test_startup_redirect_unloads(self):
        """Pages that go on to another while they load are unloaded too, each once, and one that dies in
        its unload listener is left all the same."""
        self.storing("last.html")
        self.storing("hop2.html", start="location.replace('last.html?c');")
        self.storing("hop1.html", start="location.replace('hop2.html?b');")
        self.storing("dies.html", self.ENDLESS, "location.replace('last.html?e');")
        info = self.open("second.html")
        self.value(info, "() => { setTimeout(() => { location.href = 'hop1.html?a'; }); }", "go")
        info = self.wait_info(info, lambda i: i["url"].endswith("last.html?c") and i["frames"])
        self.assertEqual(self.value(info, "() => [sessionStorage.left, history.length]", "chain")["value"],
                         [" ?a pagehide ?b pagehide ?c", 2])
        self.value(info, "() => { setTimeout(() => { location.href = 'dies.html?d'; }); }", "go-on")
        info = self.kill_unloading(info)
        self.assertTrue(info["url"].endswith("last.html?e"), info)
        self.assertEqual(self.value(info, "() => sessionStorage.left", "died")["value"],
                         " ?a pagehide ?b pagehide ?c pagehide ?d ?e")

    def test_no_store_controls(self):
        """A document sent with Cache-Control: no-store gets nothing back."""
        self.assertEqual(self.restored_log("controls-restore-nostore.html"), firefox_log("controls-restore-nostore"))

    def test_typed_value_restored(self):
        """What a driver typed, checked and chose is there after page.navigate's reload and Back."""
        info = self.open("form.html")
        self.done(info, "page.type", "text", target={"selector": "#q"}, text="cd")
        self.done(info, "page.type", "area", target={"selector": "#ta"}, text="a\nb")
        self.done(info, "page.click", "check", target={"selector": "#cb"})
        self.done(info, "page.click", "radio", target={"selector": "#r2"})
        self.value(info, "() => { window.left = 1; }", "mark")
        script = "() => [typeof left, q.value, ta.value, cb.checked, r1.checked, r2.checked]"
        self.assertEqual(self.value(info, script, "before")["value"], ["number", "abcd", "a\nb", True, False, True])
        info = self.navigate(info, "reload")
        self.assertEqual(self.value(info, script, "reloaded")["value"], ["undefined", "abcd", "a\nb", True, False, True])
        self.navigate(info, "away", "goto", url=self.base + "second.html")
        info = self.navigate(self.info(info), "go-back", "back")
        self.assertEqual(self.value(info, script, "back")["value"], ["undefined", "abcd", "a\nb", True, False, True])

    def test_frame_controls_restored(self):
        """The same for the controls of a page's frames, and a frame's own reload (GAPS B473)."""
        self.assertEqual(self.restored_log("controls-restore-frames.html"), firefox_log("controls-restore-frames"))

    def test_other_site_frame_controls_restored(self):
        """The same for frames of another site and of another port, those in them, and those sent with
        Cache-Control: no-store, whose own controls get nothing back (GAPS B495)."""
        self.assertEqual(self.restored_log("controls-restore-sites.html"), firefox_log("controls-restore-sites"))

    def test_frames_of_a_no_store_page(self):
        """A no-store page's frames get their controls' values back, the page itself does not."""
        self.assertEqual(self.restored_log("controls-restore-nostore-page.html"), firefox_log("controls-restore-nostore-page"))

    def test_moved_frames_restored(self):
        """After Back a page's frames have the documents they had, not their src: frames moved by script,
        a link or themselves, to and from srcdoc, data:, other sites and ports, and those in them. A
        reload loads the src (GAPS B496)."""
        self.assertEqual(self.restored_log("controls-restore-moved.html"), firefox_log("controls-restore-moved"))

    def test_moved_lazy_frame_restored(self):
        """The same for a lazy frame, which loads its document when it comes near."""
        self.assertEqual(self.restored_log("controls-restore-moved-lazy.html"), firefox_log("controls-restore-moved-lazy"))

    def test_moved_frame_beside_a_removed_one(self):
        """A frame of the markup that script removed is there again after Back, with its src."""
        self.assertEqual(self.restored_log("controls-restore-moved-removed.html"), firefox_log("controls-restore-moved-removed"))

    def test_moved_frame_before_a_removal(self):
        self.assertEqual(self.restored_log("controls-restore-moved-removed-late.html"), firefox_log("controls-restore-moved-removed-late"))

    def test_written_frames_after_back(self):
        """A frame script wrote with document.open() loads its src again. Not as Firefox, which loads the
        embedding page into it: its history entry has the URL document.open() gave the document."""
        self.assertEqual(self.restored_log("controls-restore-moved-written.html").splitlines()[-2:],
                         ["1: written: about:blank, no control", "1: writtenOver: moved-frame.html?0, d"])

    def test_frames_written_at_every_load(self):
        """The same frames when the page's script writes them at each load, during the parse or at the
        load event: after Back they have what was written, as in Firefox."""
        self.assertEqual(self.restored_log("controls-restore-moved-rewritten.html"), firefox_log("controls-restore-moved-rewritten"))

    def test_posted_frames_restored(self):
        """After Back a frame that showed the answer to a form's POST shows that answer again, and the
        server is asked for nothing: frames of the page's site, another port and another site, and those
        in them. One sent with no-store is not kept, and a URL script gave is asked for with GET (GAPS B526)."""
        self.assertEqual(self.restored_log("controls-restore-posted.html"), firefox_log("controls-restore-posted"))

    def test_posted_page_restored(self):
        """The same for a page that is a form's answer itself."""
        self.assertEqual(self.restored_log("controls-restore-posted-page.html"), firefox_log("controls-restore-posted-page"))

    def test_posted_page_reloaded(self):
        """A reload of a page that is a form's answer, which Firefox asks the user about, is not made,
        as after Cancel: the document stays and the server is asked for nothing. After a redirect, or
        with a history entry that script made or changed, the URL is asked for with GET (3c740)."""
        self.assertEqual(self.restored_log("controls-restore-posted-reload-page.html"), firefox_log("controls-restore-posted-reload-page"))

    def test_posted_frames_reloaded(self):
        """The same for frames that reload themselves."""
        self.assertEqual(self.restored_log("controls-restore-posted-reload.html"), firefox_log("controls-restore-posted-reload"))

    def person(self, agree):
        """A viewer whose user answers each question whether to send a form again with `agree`, until the
        test ends. Returns the URLs asked about, a list that grows."""
        asked, done = [], threading.Event()
        def run():
            session, after = None, 0
            while not done.is_set():
                try:
                    if session is None:
                        session, after = self.api("attach", {"runtime": "page", "viewport": [800, 600]})["session"], 0
                    reply = self.api(f"poll?session={session}&after={after}")
                    after = max([after] + [b["seq"] for b in reply["batches"]])
                    if reply.get("question"):
                        asked.append(reply["question"]["url"])
                        self.api("answer", {"session": session, "id": reply["question"]["id"], "agree": agree})
                except (OSError, ValueError):   # (the page was replaced: the session went with it)
                    session = None
                    done.wait(0.02)
        thread = threading.Thread(target=run, daemon=True)
        def end():
            done.set()
            thread.join(10)
        self.addCleanup(end)
        thread.start()
        return asked

    def posted_form(self, query):
        """A page that is the answer to its own form, sent to it with `query`."""
        name = "posted-form.html"
        (self.root / "site" / name).write_text('<!doctype html><title>@REQUEST@</title><form id=f method=post><input name=a value=x></form>')
        info = self.open(name)
        self.value(info, f"() => {{ f.action = '{name}?{query}'; setTimeout(() => f.submit()); }}", "post")
        return self.wait_info(info, lambda i: i["frames"] and i["frames"][0]["url"].endswith("?" + query))

    def requests_of(self, query):
        """How often the server was asked for posted_form's answer."""
        return sum(n for (port, path), n in self.answers.items() if path.endswith("?" + query))

    def test_posted_page_sent_again(self):
        """When the person agrees, the reload sends the form again, with one beforeunload, and gives the
        controls their states back, but not after no-store, as Firefox does after Resend (3c586)."""
        script = "controls-restore-posted-reload-page"
        asked = []
        self.assertEqual(self.restored_log(script + ".html", lambda: asked.append(self.person(True))), firefox_log(script + ".resent"))
        self.assertEqual(len(asked[0]), 5)

    def test_posted_frames_sent_again(self):
        """The same for frames that reload themselves, one of another site too (GAPS B608), but not one of
        another origin of the page's site, whose reload is not made at all (GAPS B52): nobody is asked
        about it."""
        asked = []
        script = "controls-restore-posted-reload"
        lines = lambda log, port: [line for line in log.split("\n") if line.startswith("port:") == port]
        got = self.restored_log(script + ".html", lambda: asked.append(self.person(True)))
        self.assertEqual(lines(got, False), lines(firefox_log(script + ".resent"), False))
        self.assertEqual(lines(got, True), lines(firefox_log(script), True))
        self.assertEqual(len(asked[0]), 5)

    def test_question_answers(self):
        """A question: Cancel leaves the page and asks the server for nothing; an answer to an earlier one, or
        a second answer, does nothing; Send again sends the form once; a page that changed meanwhile is not
        reloaded; and one whose form is gone is not asked about."""
        now = self.posted_form("in")
        reload = lambda key: self.value(self.info(now), "() => { setTimeout(() => location.reload()); }", key)
        title = lambda key: self.value(self.info(now), "() => document.title", key)["value"]
        session, batches = self.snapshot()
        after = batches[-1]["seq"]
        def poll(accept):
            end = time.monotonic() + 10
            while not accept(reply := self.api(f"poll?session={session}&after={after}")):
                self.assertLess(time.monotonic(), end, reply)
            return reply
        def asked(key, before=None):
            reload(key)
            question = poll(lambda r: r.get("question", {}).get("id", before) != before)["question"]
            self.assertTrue(question["url"].endswith("posted-form.html?in"))
            return question["id"]
        answer = lambda ident, agree: self.api("answer", {"session": session, "id": ident, "agree": agree})
        first = asked("one")
        self.assertIn("would send the form again", poll(lambda r: r.get("notice"))["notice"]["text"])
        answer(first, False)
        gone = poll(lambda r: True)
        self.assertNotIn("question", gone)
        self.assertNotIn("notice", gone)
        answer(first, True)
        second = asked("two")
        answer(first, True)
        self.assertEqual(poll(lambda r: True)["question"]["id"], second)
        self.value(self.info(now), "() => { history.pushState(null, '', '?in'); }", "push")
        answer(second, True)
        self.assertIn("changed after you were asked", poll(lambda r: "changed" in r.get("notice", {}).get("text", ""))["notice"]["text"])
        self.assertEqual((title("same"), self.requests_of("in")), ("POST 1 a=x", 1))
        self.value(self.info(now), "() => { history.back(); }", "back")
        third = asked("three")
        doc = self.info(now)["frames"][0]["document_id"]
        answer(third, True)
        self.wait_info(now, lambda i: i["state"] == "ready" and i["frames"] and i["frames"][0]["document_id"] != doc)
        self.assertEqual((title("sent"), self.requests_of("in")), ("POST 2 a=x", 2))
        session, batches = self.snapshot()
        after = batches[-1]["seq"]
        for path in self.kept_answers():
            path.unlink()
        reload("gone")
        reply = poll(lambda r: r.get("notice"))
        self.assertIn("no longer kept", reply["notice"]["text"])
        self.assertNotIn("question", reply)
        self.assertEqual(self.requests_of("in"), 2)

    def test_agent_does_not_send_again(self):
        """page.navigate's reload asks nobody, and nothing a page sends the driver stands for the answer."""
        now = self.posted_form("in")
        asked = self.person(True)
        doc = now["frames"][0]["document_id"]
        self.control("page.navigate", {"operation_id": "reload", "runtime_id": now["runtime_id"], "document_id": doc, "action": "reload"})
        self.wait_state("reload", ("failed", "completed"))
        time.sleep(0.5)
        self.assertEqual((asked, self.requests_of("in")), ([], 1))
        self.assertEqual(self.info(now)["frames"][0]["document_id"], doc)

    def test_refused_reload_is_told(self):
        """page.navigate's reload of a form's answer fails and says why; the page still works, and can be
        left and gone back to."""
        name = "posted-form.html"
        (self.root / "site" / name).write_text('<!doctype html><title>@REQUEST@</title><form id=f method=post><input name=a value=x></form>')
        info = self.open(name)
        self.value(info, f"() => {{ f.action = '{name}?in'; setTimeout(() => f.submit()); }}", "post")
        now = self.wait_info(info, lambda i: i["frames"] and i["frames"][0]["url"].endswith("?in"))
        doc = now["frames"][0]["document_id"]
        out = self.control("page.navigate", {"operation_id": "reload", "runtime_id": now["runtime_id"], "document_id": doc, "action": "reload"})
        status = out.get("error") or self.wait_state("reload", ("failed", "completed"))
        self.assertIn("navigation_refused", json.dumps(status))
        self.assertIn("would send the form again", json.dumps(status))
        now = self.info(now)
        self.assertEqual(now["frames"][0]["document_id"], doc)
        self.assertEqual(self.value(now, "() => document.title", "stays")["value"], "POST 1 a=x")
        self.navigate(now, "away", "goto", url=self.base + "second.html")
        now = self.navigate(self.info(now), "back", "back")
        self.assertEqual(self.value(now, "() => document.title", "kept")["value"], "POST 1 a=x")
        self.assertEqual({k[1]: n for k, n in self.answers.items()}, {"/" + name: 1, f"/{name}?in": 1})

    def kept_answers(self):
        return [p for folder in (self.root / "logs").glob("*-posted") for p in folder.iterdir()]

    def test_posted_page_that_was_not_kept(self):
        """A Back to a no-store answer shows a page that says so, and the form is not sent again; a further
        Back goes on from there. A reload asks the person and sends the form again, or, when the form
        is gone too, asks with GET."""
        name = "posted-form.html"
        (self.root / "site" / name).write_text('<!doctype html><title>@REQUEST@</title><form id=f method=post><input name=a value=x></form>')
        info = self.open(name)
        there = lambda url: self.wait_info(info, lambda i: i["frames"] and i["frames"][0]["url"].endswith(url))
        self.value(info, f"() => {{ f.action = '{name}?nostore'; setTimeout(() => f.submit()); }}", "post")
        now = there("?nostore")
        self.assertEqual(self.value(now, "() => document.title", "posted")["value"], "POST 1 a=x")
        # (the form alone is kept)
        self.assertEqual([sorted(json.loads(p.read_text())) for p in self.kept_answers()], [["form", "scope", "url"]])
        self.navigate(now, "away", "goto", url=self.base + "second.html")
        for n in range(2):
            now = self.navigate(self.info(info), f"back{n}", "back")
            self.assertEqual(self.value(now, "() => [document.title, location.search]", f"expired{n}")["value"], ["Document expired", "?nostore"])
            if n == 0:
                self.navigate(now, "forward", "forward")
        now = self.navigate(now, "further", "back")
        self.assertEqual(self.value(now, "() => document.title", "first")["value"], "GET")
        now = self.navigate(now, "again", "forward")
        self.assertEqual(self.value(now, "() => document.title", "expired")["value"], "Document expired")
        self.assertIn("asks you whether to send it again", self.value(now, "() => document.body.textContent", "text")["value"])
        self.person(True)
        doc = now["frames"][0]["document_id"]
        self.value(now, "() => { setTimeout(() => location.reload()); }", "reload")
        now = self.wait_info(now, lambda i: i["state"] == "ready" and i["frames"] and i["frames"][0]["document_id"] != doc)
        self.assertEqual(self.value(now, "() => document.title", "reloaded")["value"], "POST 2 a=x")
        for path in self.kept_answers():
            path.unlink()
        self.navigate(now, "leave", "goto", url=self.base + "second.html")
        now = self.navigate(self.info(now), "return", "back")
        self.assertIn("without the form's data", self.value(now, "() => document.body.textContent", "text2")["value"])
        now = self.navigate(now, "reload2")
        self.assertEqual(self.value(now, "() => document.title", "reloaded2")["value"], "GET")
        self.assertEqual({k[1]: n for k, n in self.answers.items()}, {"/" + name: 2, f"/{name}?nostore": 3})

    def test_kept_answers_are_dropped(self):
        """page.clear_history drops the answers of earlier documents and keeps the page's own and its
        frames'; none is left when the driver ends."""
        for name in ("posted-one.html", "posted-two.html"):
            (self.root / "site" / name).write_text('<!doctype html><title>@REQUEST@</title><iframe name=in></iframe><form id=f method=post><input name=a value=x></form>')
        info = self.open("posted-one.html")
        def post(now, page, target, key):
            self.value(now, f"() => {{ f.action = '{page}'; f.target = '{target}'; setTimeout(() => f.submit()); }}", key)
        def answers(n):
            end = time.monotonic() + 20
            while len(self.kept_answers()) != n:
                self.assertLess(time.monotonic(), end, self.kept_answers())
                time.sleep(0.05)
        post(info, "posted-one.html?in", "in", "one")
        answers(1)
        post(info, "posted-two.html?top", "", "two")
        now = self.wait_info(info, lambda i: i["frames"] and i["frames"][0]["url"].endswith("?top"))
        answers(2)
        post(now, "posted-two.html?in", "in", "three")
        answers(3)
        for p in self.kept_answers():
            self.assertEqual((p.stat().st_mode & 0o777, p.parent.stat().st_mode & 0o777), (0o600, 0o700))
        out = self.control("page.clear_history", {"runtime_id": now["runtime_id"], "document_id": self.info(now)["frames"][0]["document_id"]})
        self.assertNotIn("error", out)
        answers(2)
        self.navigate(self.info(now), "away", "goto", url=self.base + "second.html")
        now = self.navigate(self.info(now), "back", "back")
        self.assertEqual(self.value(now, "() => document.title", "kept")["value"], "POST 1 a=x")
        self.stop()
        self.assertEqual(self.kept_answers(), [])

    def test_busy_frame_does_not_hold_a_navigation(self):
        """A frame of another site whose script runs is not waited for as the page is left: it gets
        nothing back then, and its values again once it answers."""
        far = self.base.replace("localhost", "127.0.0.1")
        (self.root / "site" / "far.html").write_text("""<!doctype html><input id=t value=d><script>
onmessage = e => { if (e.data === "busy") { const end = Date.now() + 3000; while (Date.now() < end); } else if (e.data) t.value = e.data;
  parent.postMessage(t.value, "*"); };</script>""")
        (self.root / "site" / "near.html").write_text('<!doctype html><iframe src="' + far + 'far.html"></iframe><script>onmessage = e => { window.got = e.data; };</script>')
        info = self.open("near.html")
        def ask(value, name, wait=True):
            # (posted again until the frame answers: its document may not have loaded yet)
            script = """async v => { window.got = null;
                while (window.got === null) { frames[0].postMessage(v, '*'); await new Promise(r => setTimeout(r, 100)); }
                return window.got; }"""
            return self.value(info, script if wait else "v => { frames[0].postMessage(v, '*'); }", name, value).get("value")
        self.assertEqual(ask("typed", "set"), "typed")
        ask("busy", "busy", wait=False)
        time.sleep(0.3)
        start = time.monotonic()
        info = self.navigate(info, "away", "goto", url=self.base + "second.html")
        self.assertLess(time.monotonic() - start, 2)
        info = self.navigate(info, "back", "back")
        self.assertEqual(ask("", "blocked"), "d")
        ask("typed", "set2")
        self.navigate(info, "away2", "goto", url=self.base + "second.html")
        info = self.navigate(self.info(info), "back2", "back")
        self.assertEqual(ask("", "restored"), "typed")

    def test_new_documents_start_clean(self):
        info = self.open("form.html")
        self.assertIs(info["injected"], False)
        self.done(info, "page.click", "click", target={"selector": "body"})
        self.ok("page.read", {"runtime_id": info["runtime_id"], "document_id": info["frames"][0]["document_id"]})
        self.assertIs(self.info(info)["injected"], False)
        # what a script can leave running in its document: a timer, a shared worker, a channel
        # (each reports to localStorage, which later documents share)
        self.value(info, """() => {
            const mark = who => localStorage.setItem(who, String(Number(localStorage.getItem(who) || 0) + 1));
            const worker = new SharedWorker(URL.createObjectURL(new Blob(["onconnect = e => setInterval(() => e.ports[0].postMessage(1), 20)"])));
            worker.port.onmessage = () => mark('worker');
            new BroadcastChannel('c').onmessage = () => mark('channel');
            setInterval(() => mark('timer'), 20);
            window.left = 1;
        }""", "leave")
        self.value(info, "() => new Promise(done => setTimeout(done, 500))", "let-run")
        self.assertIs(self.info(info)["injected"], True)
        self.value(info, "() => { location.hash = 'here'; history.pushState(1, '', '?pushed'); }", "same-document")
        self.assertIs(self.info(info)["injected"], True)
        pid = self.info(info)["pid"]
        reloaded = self.navigate(info, "reload")
        self.assertIs(reloaded["injected"], False)
        self.assertNotEqual(reloaded["pid"], pid)
        self.assertFalse(os.path.exists(f"/proc/{pid}"))
        counts = "() => [typeof left, ...['timer', 'worker'].map(k => Number(localStorage.getItem(k)))]"
        first = self.value(reloaded, counts, "counts-1")["value"]
        self.assertEqual(first[0], "undefined")
        self.assertGreater(min(first[1:]), 0)           # (they did run before)
        self.value(reloaded, "() => { new SharedWorker('data:,'); new BroadcastChannel('c').postMessage(1); return new Promise(done => setTimeout(done, 500)); }", "wait")
        self.assertEqual(self.value(reloaded, counts, "counts-2")["value"], first)
        # Back loads the document again, in a new process: nothing of the scripted one is restored
        self.value(reloaded, "() => { window.left = 2; }", "leave-2")
        away = self.navigate(reloaded, "away", "goto", url=self.base + "second.html")
        self.assertIs(away["injected"], False)
        back = self.navigate(away, "back", "back")
        self.assertIs(back["injected"], False)
        self.assertEqual(self.value(back, "() => typeof left", "left")["value"], "undefined")

    def test_document_made_by_a_script(self):
        info = self.open("form.html")
        self.value(info, """() => { location.href = "javascript:'<title>made</title><script>window.mine = 1<\\/script>'"; }""", "make")
        made = self.wait_info(info, lambda i: (i["frames"][0]["state"] or {}).get("title") == "made")
        self.assertNotEqual(made["frames"][0]["document_id"], info["frames"][0]["document_id"])
        self.assertIs(made["injected"], True)
        self.assertEqual(self.value(made, "() => window.mine", "mine")["value"], 1)
        self.assertIs(self.navigate(made, "reload")["injected"], False)

    def test_open_window_reaches_later_documents(self):
        info = self.open("form.html")
        self.open_window(info)
        code = "setInterval(() => { opener.location = 'javascript:document.title=%22reached%22;void 0'; }, 200); void 0"
        self.value(info, "code => { w.location = 'javascript:' + code; }", "script-child", code)
        self.wait_info(info, lambda i: self.title(i, "t" + str(time.monotonic())) == "reached")
        later = self.navigate(info, "away", "goto", url=self.base + "second.html")
        # (read without a script of ours: the title is the earlier document's window's doing)
        self.assertIs(later["injected"], True)
        end = time.monotonic() + 10
        while (title := self.ok("page.read", {"runtime_id": info["runtime_id"], "document_id": later["frames"][0]["document_id"]})["title"]) != "reached":
            self.assertLess(time.monotonic(), end, title)
            time.sleep(0.1)

    def read_title(self, info):
        """The page's title, read without a script of ours."""
        return self.ok("page.read", {"runtime_id": info["runtime_id"], "document_id": info["frames"][0]["document_id"]})["title"]

    def heard(self, info, op_id, search=""):
        """What reach.html, at `search`, says its title is, at its fifth message from now: it has tried
        its opener's location each time."""
        return self.value(info, """search => new Promise(done => {
            let n = 0;
            addEventListener('message', e => { if (e.data[1] === search && ++n === 5) done(e.data[0]); });
        })""", op_id, search)["value"]

    def javascript_urls(self, base, reached):
        """The page and a window of `base` set each other's location: a javascript: URL runs if
        `reached`, an http one navigates (not the opener, if the window is of another site)."""
        info = self.open("form.html")
        self.open_window(info, base + "reach.html")
        self.value(info, """() => { w.location = ' JavaScript:document.title="reached";void 0'; }""", "down")
        self.assertEqual(self.heard(info, "heard"), "reached" if reached else "reach")
        self.assertEqual(self.read_title(info), "reached" if reached else "form")
        self.value(info, "url => { w.location = url; }", "down-http", base + "reach.html?again")
        self.assertEqual(self.heard(info, "heard-again", "?again"), "reach")
        if reached:
            self.value(info, "url => { w.postMessage(url, '*'); }", "up-http", self.base + "second.html")
            self.wait_info(info, lambda i: i["url"].endswith("/second.html"))

    def test_window_javascript_url_same_origin(self):
        self.javascript_urls(self.base, True)

    def test_window_javascript_url_cross_origin(self):
        self.javascript_urls(self.base.replace("localhost", "127.0.0.1"), False)

    def test_window_javascript_url_opener_changed_origin(self):
        info = self.open("form.html")
        self.open_window(info, "/reach.html")
        self.assertEqual(self.heard(info, "heard"), "reach")
        self.assertEqual(self.read_title(info), "reached")
        info = self.navigate(info, "away", "goto", url=self.base.replace("localhost", "127.0.0.1") + "second.html")
        self.assertEqual(self.heard(info, "heard-later"), "reach")
        self.assertEqual(self.read_title(info), "second")
        self.assertIs(info["injected"], True)       # (back at the first origin, the window can act again)

    def test_form_file_bytes(self):
        """A binary File that a formdata listener adds to a form arrives as it is, posted into a new
        window (200 KB) and into the page's own (task 4400a)."""
        info = self.open("form.html")
        self.click_keep()
        self.value(info, """() => {
            const f = window.f = document.createElement('form');
            f.method = 'post'; f.enctype = 'multipart/form-data'; f.action = '/second.html?new'; f.target = '_blank';
            f.addEventListener('formdata', e => {
                e.formData.append('file', new File([Uint8Array.from({length: 200000}, (_, i) => i * 7 >> (i & 3))], 'a.bin', {type: 'a/b'}));
            });
            document.body.append(f);
            f.submit();
        }""", "new-window")
        self.wait_child(info)
        self.value(info, "() => { f.action = '/second.html?self'; f.target = ''; f.submit(); }", "self")
        self.wait_info(info, lambda i: i["url"].endswith("/second.html?self"))
        self.assertEqual([path for path, _, _ in self.posted], ["/second.html?new", "/second.html?self"])
        for _, kind, body in self.posted:
            boundary = kind.split("boundary=")[1].encode()
            self.assertEqual(body, b"--" + boundary + b'\r\nContent-Disposition: form-data; name="file"; filename="a.bin"\r\nContent-Type: a/b\r\n\r\n' +
                             bytes((i * 7 >> (i & 3)) & 255 for i in range(200000)) + b"\r\n--" + boundary + b"--\r\n")

    def test_button_commands(self):
        """A driver's and the owner's click on a button with commandfor or popovertarget act once. The
        owner's gives showPicker() the user activation it needs, which the call consumes (task 0c418);
        navigator.userActivation tells so (task 351cff64)."""
        info = self.open("form.html")
        self.value(info, """() => {
            document.body.insertAdjacentHTML('beforeend', `<button id="open" commandfor="d" command="show-modal">open</button><dialog id="d">text
                <button id="shut" commandfor="d" command="close" value="v">close</button></dialog>
                <button id="pop" popovertarget="p">popover</button><p id="p" popover="manual">text</p>
                <button id="pick">pick</button><input type="date" id="date"><select id="gone" style="display: none"></select><select id="list"><option>a</option></select>`);
            window.seen = [];
            document.getElementById('d').addEventListener('command', e => seen.push(e.command + ' ' + e.source.id + ' ' + e.isTrusted));
            document.getElementById('pick').addEventListener('click', () => {
                for (const id of ['gone', 'list', 'date']) try { document.getElementById(id).showPicker(); seen.push(id + ' shown'); } catch (e) { seen.push(id + ' ' + e.name); }
                seen.push('active ' + navigator.userActivation.isActive + ' ' + navigator.userActivation.hasBeenActive);
            });
            window.state = () => {
                const p = document.getElementById('p'), d = document.getElementById('d'), open = !p.togglePopover();
                p.togglePopover();
                return [seen.splice(0).join(), d.open, d.returnValue, open];
            };
        }""", "page")
        def step(name, act, target, expected):
            act(name, target)
            for i in range(50):
                shown = self.value(info, "() => state()", f"state-{name}-{target}-{i}")["value"]
                if shown[0] == expected[0] and shown[1:] == expected[1:]:
                    return
                if shown[0]:
                    break
                time.sleep(0.1)
            self.assertEqual(shown, expected, f"{name} {target}")
        driver = lambda name, target: self.done(info, "page.click", f"{name}-{target}", target={"selector": "#" + target})
        owner = lambda name, target: self.click_element(target)
        for name, act, popover in [("driver", driver, True), ("owner", owner, False)]:
            value = "" if name == "driver" else "v"
            step(name, act, "open", ["show-modal open true", True, value, not popover])
            step(name, act, "shut", ["close shut true", False, "v", not popover])
            step(name, act, "pop", ["", False, "v", popover])
            # (a driver's click gives no user activation)
            picked = "gone NotAllowedError,list NotAllowedError" if name == "driver" else "gone NotSupportedError,list shown"
            active = ",active false " + ("false" if name == "driver" else "true")
            step(name, act, "pick", [picked + ",date NotAllowedError" + active, False, "v", popover])

    def test_file_input_submission(self):
        """The files a page puts in a file input are sent with its form: their bytes in multipart/form-data,
        their names in the other encodings (task 7b792)."""
        info = self.open("form.html")
        self.click_keep()
        self.value(info, """() => {
            document.body.insertAdjacentHTML('beforeend', `<form id="files" method="post" target="to"><input type="file" name="f" multiple>
                <input type="file" name="none"></form><iframe name="to"></iframe>`);
            const f = document.getElementById('files'), t = new DataTransfer();
            t.items.add(new File([Uint8Array.of(0, 255, 13)], 'a.bin', {type: 'a/b'}));
            t.items.add(new File(['two'], 'b c.txt'));
            f.elements.f.files = t.files;
            const frame = document.querySelector('iframe[name=to]'), kinds = ['multipart/form-data', 'application/x-www-form-urlencoded', 'text/plain'];
            return new Promise(done => {
                const next = () => {
                    if (!kinds.length) return done();
                    f.enctype = kinds.shift(); f.action = '/second.html?' + kinds.length; f.submit();
                };
                frame.onload = next; next();
            });
        }""", "files")
        self.assertEqual([path for path, _, _ in self.posted], ["/second.html?2", "/second.html?1", "/second.html?0"])
        boundary = b"--" + self.posted[0][1].split("boundary=")[1].encode()
        part = b'\r\nContent-Disposition: form-data; name="%s"; filename="%s"\r\nContent-Type: %s\r\n\r\n%s\r\n'
        self.assertEqual(self.posted[0][2], boundary + part % (b"f", b"a.bin", b"a/b", b"\0\xff\r") + boundary +
                         part % (b"f", b"b c.txt", b"application/octet-stream", b"two") + boundary +
                         part % (b"none", b"", b"application/octet-stream", b"") + boundary + b"--\r\n")
        self.assertEqual(self.posted[1][2], b"f=a.bin&f=b+c.txt&none=")
        self.assertEqual(self.posted[2][2], b"f=a.bin\r\nf=b c.txt\r\nnone=\r\n")

    # an editing host's content with the selection in brackets, and what a cut left of it in Firefox 162
    CUT_IN_HOST = [
        ("a [b] c", "a&nbsp; c"), ("[a] b", "&nbsp;b"), ("a [b]", "a&nbsp;"), ("a[ ]b", "ab"), ("[a ]b", "b"), ("a [b]c", "a c"),
        ("a <b>[b]</b> c", "a  c"), ("<b>a[b</b>c]d", "<b>a</b>d"), ("<p>a</p><p>[b]</p>", "<p>a</p><p><br></p>"),
        ("<p>[a</p><p>b]</p>", "<br>"), ("<p>[a</p><p>b]c</p>", "<p>c</p>"), ("<p>x<b>[a</b></p><p>b]c</p>", "<p>xc</p>"),
        ("<p>a[b</p><ul><li>c]d</li><li>e</li></ul>", "<p>ad</p><ul><li>e</li></ul>"), ("<div>a[b<br>c]d</div>", "<div>ad</div>"),
        ("a[b<p>c]d</p>", "ad"), ("<p>a[b</p>c]d", "<p>ad</p>"), ("<span>[a]</span>", "<br>"),
        ("<p>a [b</p><p>c] d</p>", "<p>a&nbsp;&nbsp;d</p>"), ("<pre>a [b] c</pre>", "<pre>a  c</pre>"),
        ("<p><i>[a]</i></p>", "<p><br></p>"), ("<p>[a</p><p>b</p><p>c]</p>", "<br>"),
        ("<blockquote><p>a[b</p></blockquote><p>c]d</p>", "<blockquote><p>ad</p></blockquote>"), ("x[<img>y]z", "xz"),
        ("<table><tbody><tr><td>a[b</td><td>c]d</td></tr></tbody></table>", "<table><tbody><tr><td>a</td><td>d</td></tr></tbody></table>")]

    def test_person_uses_clipboard(self):
        """A person's paste and copy in the viewer, and navigator.clipboard, in a page and in a frame of another
        origin (task 3395f7bd). A driver's click gives no user activation, so it reads and writes nothing."""
        info = self.open("framed.html")
        info, child = self.wait_frame(info["runtime_id"])
        in_child = {"frame": child["frame_id"], "document_id": child["document_id"]}
        made = """() => {
            document.body.insertAdjacentHTML('beforeend', '<textarea id="area">abc</textarea><button id="read">r</button><button id="write">w</button><div id="edit" contenteditable>x</div>');
            window.seen = [];
            const area = document.getElementById('area'), items = d => d && [...d.items].map(i => [i.kind, i.type]).concat(d.getData('text/plain').length);
            for (const t of ['copy', 'cut', 'paste', 'beforeinput', 'input', 'keydown']) document.addEventListener(t, e => {
                seen.push([t, e.target.id, e.isTrusted, items(e.clipboardData ?? e.dataTransfer ?? null)]);
                if (e.clipboardData?.files[0]) e.clipboardData.files[0].bytes().then(b => seen.push(['bytes', ...b]));
                if (window.cancel === t) e.preventDefault();
                if (t === 'copy' && cancel === t) { e.clipboardData.setData('text/plain', 'mine'); e.clipboardData.setData('a/own', 'too'); }
                if (t === 'paste') seen.push([area.selectionStart, area.selectionEnd]);
            }, true);
            const note = p => p.then(v => seen.push(['done', v ?? null]), e => seen.push([e.name, e.message]));
            document.getElementById('read').onclick = () => note(navigator.clipboard.readText());
            document.getElementById('write').onclick = () => note(navigator.clipboard.write([new ClipboardItem({'text/plain': 'w', 'image/png': new Blob([Uint8Array.of(1, 2)])})]));
        }"""
        self.value(info, made, "made")
        self.value(info, made, "made-child", **in_child)
        self.done(info, "page.click", "driver-read", target={"selector": "#read"})
        self.done(info, "page.click", "driver-write", target={"selector": "#write"})
        count = 0

        def seen(name, n, **where):
            """The page's log once it has `n` entries, which it then forgets."""
            nonlocal count
            end = time.monotonic() + 10
            while True:
                count += 1
                got = self.value(info, "() => seen", f"{name}{count}", **where)["value"]
                if len(got) >= n:
                    break
                self.assertLess(time.monotonic(), end, got)
                time.sleep(0.05)
            self.value(info, "() => { seen.length = 0; }", f"{name}-over", **where)
            return got

        self.assertEqual(seen("driver", 2), [["NotAllowedError", f"Clipboard {what} blocked due to lack of user activation."] for what in ("read request was", "write was")])
        ids = {}

        def visit(spec):
            if isinstance(spec, dict):
                name = dict((a[0], a[1]) for a in spec.get("a", [])).get("id")
                if name in ("area", "read", "write", "edit"):
                    ids.setdefault((spec["i"] >= 1e9, name), spec["i"])
                for c in spec.get("c", []):
                    visit(c)
                visit(spec.get("f"))

        session, batches = self.snapshot()
        ack = batches[-1]["seq"]
        end = time.monotonic() + 10
        while len(ids) < 8:
            self.assertLess(time.monotonic(), end, ids)
            for b in batches:
                for op in b["ops"]:
                    for spec in op[2] if op[0] == "c" else [op[2]] if op[0] == "rf" else []:
                        visit(spec)
            batches = self.api(f"poll?session={session}&after={ack}")["batches"]
            ack = batches[-1]["seq"] if batches else ack

        task = 0

        def send(kind, iface, target, fields=None, **more):
            nonlocal task
            task += 1
            self.api("input", {"session": session, "ack": ack, "events": [
                {"type": kind, "iface": iface, "target": target, "active": target, "task": task, "bubbles": True, "cancelable": True, "composed": True,
                 "fields": fields or {}, **more}]})

        def clips(n=1):
            """The viewer's next "clip" ops."""
            nonlocal ack
            found, end = [], time.monotonic() + 10
            while len(found) < n:
                self.assertLess(time.monotonic(), end, found)
                for b in self.api(f"poll?session={session}&after={ack}")["batches"]:
                    ack = b["seq"]
                    found += [op for op in b["ops"] if op[0] == "clip"]
            return found

        plain, png = {"type": "text/plain", "text": "words"}, {"type": "image/png", "size": 3, "name": "image.png", "lastModified": 5}
        area = ids[False, "area"]
        # a paste with an image, whose bytes come first, at the caret the person had
        self.api("file-data", {"session": session, "choice": 1, "target": area, "data": base64.b64encode(b"\1\2\3").decode()})
        send("paste", "ClipboardEvent", area, clipboard=[plain, png], choice=1, range=[1, 2, "forward"])
        self.assertEqual(seen("paste", 3), [["paste", "area", True, [["string", "text/plain"], ["file", "image/png"], 5]], [1, 2], ["bytes", 1, 2, 3]])
        # an editing host's beforeinput and input have the paste's data, once
        for kind in ("beforeinput", "input"):
            send(kind, "InputEvent", ids[False, "edit"], {"inputType": "insertFromPaste", "data": None})
        send("input", "InputEvent", ids[False, "edit"], {"inputType": "insertFromPaste", "data": None})
        data = [["string", "text/plain"], ["file", "image/png"], 5]
        self.assertEqual(seen("edit", 3), [["beforeinput", "edit", True, data], ["input", "edit", True, data], ["input", "edit", True, None]])
        # a paste the page cancels makes no edit; a key it cancels makes no paste
        self.value(info, "() => { window.cancel = 'paste'; }", "cancel-paste")
        send("paste", "ClipboardEvent", area, clipboard=[plain])
        send("input", "InputEvent", area, {"inputType": "insertFromPaste", "data": "words"}, value=["abcwords", False])
        self.assertEqual([s[0] for s in seen("canceled", 2)], ["paste", 1])
        self.value(info, "() => { window.cancel = 'keydown'; }", "cancel-key")
        send("keydown", "KeyboardEvent", area, {"key": "v", "ctrlKey": True})
        send("paste", "ClipboardEvent", area, clipboard=[plain])
        send("input", "InputEvent", area, {"inputType": "insertFromPaste", "data": "words"}, value=["abcwords", False])
        self.assertEqual([s[0] for s in seen("canceled-key", 1)], ["keydown"])
        self.assertEqual(self.value(info, "() => document.getElementById('area').value", "kept")["value"], "abc")
        # what the page sets for a copy it cancels goes to the viewer; nothing for one it lets through
        self.value(info, "() => { window.cancel = ''; }", "cancel-none")
        send("copy", "ClipboardEvent", area)
        self.value(info, "() => { window.cancel = 'copy'; }", "cancel-copy")
        send("copy", "ClipboardEvent", area)
        self.assertEqual([op[2:] for op in clips()], [["copy", [["text/plain", "mine"], ["a/own", "too"]]]])
        self.assertEqual(seen("copy", 2), [["copy", "area", True, [0]]] * 2)

        # a copy or cut the viewer holds is answered: whether the page, or its keydown, let it through (task 9f1f66cc)
        def held(kind):
            send(kind, "ClipboardEvent", area, held=True, range=[0, 1, "forward"])
            return [op[2:] for op in clips()], task

        self.value(info, "() => { window.cancel = ''; }", "held-none")
        self.assertEqual(held("copy"), ([["held", task, True]], task))
        self.assertEqual(held("cut"), ([["held", task, True]], task))
        self.value(info, "() => { window.cancel = 'cut'; }", "held-cut")
        self.assertEqual(held("cut"), ([["held", task, False]], task))
        self.value(info, "() => { window.cancel = 'keydown'; }", "held-key")
        send("keydown", "KeyboardEvent", area, {"key": "c", "ctrlKey": True})
        self.assertEqual(held("copy"), ([["held", task, False]], task))
        self.value(info, "() => { window.cancel = ''; seen.length = 0; }", "held-over")

        # execCommand("cut") and ("copy") of the page's own, against what Firefox 162 did (task 9f1f66cc,
        # test-data/results/9f1f6 of the documents): only with user activation
        send("click", "MouseEvent", area, {"button": 0})
        got = self.value(info, """() => {
            seen.length = 0;
            const area = document.getElementById('area'), edit = document.getElementById('edit'), out = {};
            const run = (name, type = 'cut') => { out[name] = [document.execCommand(type), ...seen.splice(0).map(s => s[0] + ' ' + s[1])]; };
            const control = (name, value, from, to, type) => { area.value = value; area.focus(); area.setSelectionRange(from, to); run(name, type); out[name].push(area.value, area.selectionStart, area.selectionEnd); };
            control('text', 'alpha beta', 0, 6); control('caret', 'ab', 1, 1); control('copied', 'ab', 0, 1, 'CoPy');
            window.cancel = 'cut'; control('canceled', 'ab', 0, 1);
            window.cancel = 'beforeinput'; control('no beforeinput', 'ab', 0, 1); window.cancel = '';
            area.readOnly = true; control('read-only', 'ab', 0, 1); area.readOnly = false;
            area.addEventListener('cut', () => { out.nested = document.execCommand('cut'); document.getElementById('read').focus(); }, { once: true });
            control('focus moved', 'ab', 0, 1);
            out.ui = document.execCommand('cut', true);
            edit.insertAdjacentHTML('afterend', '<input type="password" id="secret" value="secret"><p id="words">words</p>');
            document.getElementById('secret').select(); run('password'); run('password copy', 'copy');
            document.activeElement.blur(); getSelection().selectAllChildren(document.getElementById('words')); run('not editable');
            window.cancel = 'cut'; run('not editable, canceled'); window.cancel = '';
            out.hosts = HOSTS.map(html => {
                edit.innerHTML = html.replace('[', '\\u0001').replace(']', '\\u0002');
                const range = document.createRange(), it = document.createNodeIterator(edit, 4), ends = {};
                for (let n; n = it.nextNode();) for (const [mark, set] of [['\\u0001', 'setStart'], ['\\u0002', 'setEnd']]) {
                    const at = n.data.indexOf(mark);
                    if (at >= 0) { n.data = n.data.replace(mark, ''); ends[set] = [n, at]; }
                }
                range.setStart(...ends.setStart); range.setEnd(...ends.setEnd);
                edit.focus(); getSelection().removeAllRanges(); getSelection().addRange(range);
                const done = document.execCommand('cut'), s = getSelection();
                return [html, done && s.isCollapsed && edit.contains(s.anchorNode) && seen.splice(0).map(e => e[0]).join() === 'cut,input', edit.innerHTML];
            });
            return out;
        }""".replace("HOSTS", json.dumps([html for html, _ in self.CUT_IN_HOST])), "commands")["value"]
        self.assertEqual(got.pop("hosts"), [[html, True, left] for html, left in self.CUT_IN_HOST])
        self.assertEqual(got, {
            "text": [True, "cut area", "input area", "beta", 0, 0], "caret": [True, "cut area", "ab", 1, 1],
            "copied": [True, "copy area", "ab", 0, 1], "canceled": [True, "cut area", "ab", 0, 1],
            "no beforeinput": [True, "cut area", "input area", "b", 0, 0], "read-only": [True, "cut area", "ab", 0, 1],
            "nested": False, "focus moved": [True, "cut area", "ab", 0, 1], "ui": False, "password": [False, "cut secret"],
            "password copy": [False, "copy secret"], "not editable": [False, "cut words"], "not editable, canceled": [True, "cut words"]})
        copied = [op[3] for op in clips(4 + len(self.CUT_IN_HOST))]
        self.assertEqual(copied[:5], [[["text/plain", text]] for text in ("alpha ", "a", "a", "a", "a")])
        self.assertEqual(copied[5], [["text/html", "b"], ["text/plain", "b"]])
        self.value(info, "() => { seen.length = 0; }", "commands-over")

        # navigator.clipboard, answered by the viewer, in the page and in the frame
        for framed, where in ((False, {}), (True, in_child)):
            send("click", "MouseEvent", ids[framed, "write"], {"button": 0})
            (_, target, *asked), = clips()
            self.assertEqual((asked, target >= 1e9), (["write", [["text/plain", "w"], ["image/png", None, "AQI="]]], framed))
            send("viewer-clipboard", None, target, clipboard=[])
            self.assertEqual(seen(f"write{framed}", 1, **where), [["done", None]])
            send("click", "MouseEvent", ids[framed, "read"], {"button": 0})
            (_, target, *asked), = clips()
            self.assertEqual(asked[:2], ["read", True])
            self.assertTrue(asked[2].startswith("http://"), asked)
            send("viewer-clipboard", None, target, clipboard=[plain])
            self.assertEqual(seen(f"read{framed}", 1, **where), [["done", "words"]])
        # a request without an answer is asked again of the next viewer, and can be refused
        send("click", "MouseEvent", ids[False, "read"], {"button": 0})
        first, = clips()
        session, batches = self.snapshot()
        ack = batches[-1]["seq"]
        again = [op for b in batches for op in b["ops"] if op[0] == "clip"] or clips()
        self.assertEqual(again, [first])
        self.api("input", {"session": session, "ack": ack, "events": []})
        send("viewer-clipboard", None, first[1], clipboard=[], failure=["NotAllowedError", "no"])
        self.assertEqual(seen("refused", 1), [["NotAllowedError", "no"]])

    def test_person_chooses_files(self):
        """A person's click on a file input, or one the page makes in it, asks the viewer for a picker; its
        files come back with input and change, or cancel without any (task 7e1656e7). A driver's click asks
        for none: it gives no user activation."""
        info = self.open("framed.html")
        info, child = self.wait_frame(info["runtime_id"])
        in_child = {"frame": child["frame_id"], "document_id": child["document_id"]}
        made = """() => {
            document.body.insertAdjacentHTML('beforeend', `<form id="files" method="post" enctype="multipart/form-data" action="/second.html" target="to">
                <input type="file" id="pick" name="f" accept=".txt" multiple required></form><iframe name="to"></iframe><button id="make">make</button>`);
            window.seen = [];
            const watch = input => { for (const t of ['cancel', 'input', 'change']) input.addEventListener(t, e => seen.push([t, e.isTrusted, input.value,
                [...input.files].map(f => [f.name, f.type, f.size, f.lastModified, f.webkitRelativePath])])); };
            const pick = document.getElementById('pick');
            watch(pick);
            // (an input in no document, clicked twice: the first request consumes the click)
            document.getElementById('make').onclick = () => {
                const input = window.made = document.createElement('input');
                input.type = 'file'; input.webkitdirectory = true;
                watch(input);
                input.click(); pick.click();
            };
        }"""
        self.value(info, made, "made")
        self.value(info, made, "made-child", **in_child)
        self.done(info, "page.click", "driver", target={"selector": "#make"})

        def picks(session, after=0):
            """The viewer's next batches with a "pick" op: the op, the last batch's number."""
            end = time.monotonic() + 10
            while time.monotonic() < end:
                batches = self.api(f"poll?session={session}&after={after}")["batches"]
                after = batches[-1]["seq"] if batches else after
                found = [op for b in batches for op in b["ops"] if op[0] == "pick"]
                if found:
                    self.assertEqual(len(found), 1)
                    return found[0], after
            self.fail("no picker asked for")

        def attached():
            session, batches = self.snapshot()
            end = time.monotonic() + 10
            while not any(op[0] == "rf" and isinstance(op[2], dict) for b in batches for op in b["ops"]):
                self.assertLess(time.monotonic(), end, "no frame in the copy")
                batches += self.api(f"poll?session={session}&after={batches[-1]['seq']}")["batches"]
            self.api("input", {"session": session, "ack": batches[-1]["seq"], "events": []})
            return session, batches

        def click(session, node, ack):
            self.api("input", {"session": session, "ack": ack, "events": [
                {"type": "click", "iface": "MouseEvent", "target": node, "active": node, "task": 1, "bubbles": True,
                 "cancelable": True, "composed": True, "fields": {"button": 0}}]})

        def give(session, ack, target, choice, *files, dropped=False):
            data = b"".join(f["data"] for f in files)
            for at in range(0, len(data), 500000):
                self.api("file-data", {"session": session, "choice": choice, "target": target, "data": base64.b64encode(data[at:at + 500000]).decode()})
            self.api("input", {"session": session, "ack": ack, "events": [{"type": "viewer-files", "target": target, "choice": choice,
                "files": [{"name": f["name"], "type": f.get("type", ""), "lastModified": 1700000000000, "path": f.get("path", ""),
                           "size": len(f["data"]), **({"folder": True} if f.get("folder") else {})} for f in files] or None, **({"dropped": True} if dropped else {})}]})

        def seen(name, count, **where):
            """The page's log once it has `count` events."""
            end, n = time.monotonic() + 10, 0
            while len(got := self.value(info, "() => seen", f"{name}{n}", **where)["value"]) < count:
                self.assertLess(time.monotonic(), end, got)
                time.sleep(0.05)
                n += 1
            return got

        session, batches = attached()
        self.assertFalse([op for b in batches for op in b["ops"] if op[0] == "pick"])
        ids = {}
        def visit(spec):
            if isinstance(spec, dict):
                name = dict((a[0], a[1]) for a in spec.get("a", [])).get("id")
                if name in ("pick", "make"):
                    ids.setdefault((spec["i"] >= 1e9, name), spec["i"])
                for c in spec.get("c", []):
                    visit(c)
                visit(spec.get("f"))
        for b in batches:
            for op in b["ops"]:
                for spec in op[2] if op[0] == "c" else [op[2]] if op[0] == "rf" else []:
                    visit(spec)
        self.assertEqual(len(ids), 4, ids)
        click(session, ids[False, "pick"], batches[-1]["seq"])
        (_, target, *asked), ack = picks(session, batches[-1]["seq"])
        self.assertEqual(asked, [".txt", True, False])
        big = bytes(range(256)) * 5000
        give(session, ack, target, 1, {"name": "a.txt", "type": "text/plain", "data": b"one"}, {"name": "big", "data": big})
        value, files = "C:\\fakepath\\a.txt", [["a.txt", "text/plain", 3, 1700000000000, ""], ["big", "", len(big), 1700000000000, ""]]
        self.assertEqual(seen("chosen", 2), [["input", True, value, files], ["change", True, value, files]])
        self.assertEqual(self.value(info, """async () => { const [a, b] = document.getElementById('pick').files, bytes = await b.bytes();
            return [await a.text(), bytes.every((v, i) => v === i % 256), document.getElementById('pick').validity.valid]; }""", "bytes")["value"],
            ["one", True, True])
        # the copy shows the names
        end, names = time.monotonic() + 10, []
        while not names:
            self.assertLess(time.monotonic(), end)
            got = self.api(f"poll?session={session}&after={ack}")["batches"]
            ack = got[-1]["seq"] if got else ack
            names = [op[4] for b in got for op in b["ops"] if op[0] == "v" and op[1] == ids[False, "pick"] and len(op) > 4]
        self.assertEqual(names, [["a.txt", "big"]])

        # a folder for an input the document does not have; the request outlives its viewer
        click(session, ids[False, "make"], ack)
        (_, first, *asked), ack = picks(session, ack)
        self.assertEqual(asked, ["", False, True])
        session, batches = attached()
        again = [op for b in batches for op in b["ops"] if op[0] == "pick"] or [picks(session, batches[-1]["seq"])[0]]
        self.assertEqual(again, [["pick", first, "", False, True]])
        ack = batches[-1]["seq"]
        give(session, ack, first, 1, {"name": "c.txt", "data": b"deep", "path": "docs/sub/c.txt"})
        self.assertEqual(seen("folder", 4)[2:], [[t, True, "C:\\fakepath\\c.txt", [["c.txt", "", 4, 1700000000000, "docs/sub/c.txt"]]] for t in ("input", "change")])
        # a multipart form names such a file with its folder; a clone in a DataTransfer keeps it
        self.value(info, """() => { const t = new DataTransfer(), pick = document.getElementById('pick'); t.items.add(made.files[0]);
            pick.files = t.files; document.getElementById('files').submit(); }""", "submit")
        end = time.monotonic() + 10
        while not self.posted and time.monotonic() < end:
            time.sleep(0.05)
        self.assertIn(b'name="f"; filename="docs/sub/c.txt"\r\nContent-Type: application/octet-stream\r\n\r\ndeep\r\n', self.posted[0][2])

        # in a frame of another origin; closed without a choice
        click(session, ids[True, "pick"], ack)
        (_, target, *asked), ack = picks(session, ack)
        self.assertGreater(target, 1e9)
        give(session, ack, target, 2)
        self.assertEqual(seen("cancel", 1, **in_child), [["cancel", True, "", []]])
        # files dropped on the copy's input
        give(session, ack, ids[True, "pick"], 3, {"name": "d", "data": b""})
        self.assertEqual([s[0] for s in seen("drop", 3, **in_child)], ["cancel", "input", "change"])
        # a picker fills no webkitEntries; a drop does, with its folders, whose files the input does not list
        self.assertEqual(self.value(info, "() => [pick.webkitEntries.length, made.webkitEntries.length]", "picked-entries")["value"], [0, 0])
        dropped = [{"name": "docs", "data": b"", "path": "docs", "folder": True}, {"name": "sub", "data": b"", "path": "docs/sub", "folder": True},
                   {"name": "c.txt", "type": "text/plain", "data": b"deep", "path": "docs/sub/c.txt"}, {"name": "top.txt", "data": b"top", "path": "docs/top.txt"},
                   {"name": "a.txt", "data": b"first"}]
        give(session, ack, ids[False, "pick"], 4, *dropped, dropped=True)
        self.assertEqual([f[:3] for f in seen("folders", 6)[-1][3]], [["docs", "", 0], ["a.txt", "", 5]])
        self.assertEqual(self.value(info, self.ENTRIES, "entries")["value"], [
            [["/docs", False], ["/a.txt", True]],
            [["/docs/sub", False], ["/docs/top.txt", True]], 0,
            [["/docs/sub/c.txt", True]], "deep", "docs/sub/c.txt", [["/docs", False], ["/docs/sub", False]],
            ["/c.txt", "", "deep"], "/docs/sub", "TypeMismatchError", "TypeMismatchError", "NotFoundError", "NotFoundError",
            ["/c.txt", ""], "NotFoundError", "SecurityError", True])
        # with webkitdirectory the input has every file in the folder
        self.value(info, "() => { pick.webkitdirectory = true; }", "directory")
        give(session, ack, ids[False, "pick"], 5, *dropped[:-1], dropped=True)
        self.assertEqual([[f[0], f[4]] for f in seen("directory-drop", 8)[-1][3]], [["c.txt", "docs/sub/c.txt"], ["top.txt", "docs/top.txt"]])
        self.assertEqual(self.value(info, "() => pick.webkitEntries.length", "directory-entries")["value"], 1)
        # a clone keeps the path; IndexedDB does not, as in Firefox
        self.assertEqual(self.value(info, """async () => {
            const f = pick.files[0], path = v => v.webkitRelativePath, c = new MessageChannel();
            const port = new Promise(r => c.port1.onmessage = e => r(path(e.data)));
            c.port2.postMessage(f);
            const w = new Worker(URL.createObjectURL(new Blob(['onmessage = e => postMessage([e.data.webkitRelativePath, e.data])'])));
            const worker = new Promise(r => w.onmessage = e => r([e.data[0], path(e.data[1])]));
            w.postMessage(f);
            history.replaceState({ f }, '');
            const state = path(history.state.f);
            history.replaceState(null, '');
            const done = r => new Promise((y, n) => { r.onsuccess = () => y(r.result); r.onerror = () => n(r.error); });
            const open = indexedDB.open('paths');
            open.onupgradeneeded = () => open.result.createObjectStore('s');
            const store = (await done(open)).transaction('s', 'readwrite').objectStore('s');
            store.put(f, 1);
            return [path(structuredClone(f)), path(structuredClone(pick.files)[1]), await port, await worker, state, path(await done(store.get(1)))];
        }""", "clones")["value"], ["docs/sub/c.txt", "docs/top.txt", "docs/sub/c.txt", ["docs/sub/c.txt", "docs/sub/c.txt"], "docs/sub/c.txt", ""])

    # (what the page can read of the entries of a drop: as Firefox 162 has it for the same folder)
    ENTRIES = """async () => {
        const call = (o, name, ...args) => new Promise(r => o[name](...args, r, e => r(e.name))), show = e => [e.fullPath, e.isFile];
        const entries = pick.webkitEntries, docs = entries[0], root = docs.filesystem.root, reader = docs.createReader();
        const inside = await call(reader, 'readEntries'), again = await call(reader, 'readEntries');
        const sub = inside.find(e => e.isDirectory), deep = await call(sub.createReader(), 'readEntries'), file = await call(deep[0], 'file');
        const found = await call(docs, 'getFile', 'sub/c.txt', {}), bare = await call(found, 'file');
        const fromRoot = await call(root, 'getFile', 'docs/sub/c.txt', {});
        return [[...entries].map(show), inside.map(show), again.length, deep.map(show), await file.text(), file.webkitRelativePath,
            [await call(sub, 'getParent'), await call(deep[0], 'getParent')].map(show),
            [found.fullPath, bare.webkitRelativePath, await bare.text()], (await call(docs, 'getDirectory', 'sub', {})).fullPath,
            await call(docs, 'getFile', 'sub', {}), await call(docs, 'getFile', 'top.txt/x', {}), await call(docs, 'getFile', 'no', {}), await call(docs, 'getFile', '../docs', {}),
            [fromRoot.fullPath, (await call(fromRoot, 'file')).webkitRelativePath], await call(root, 'getFile', 'a.txt/x', {}), await call(docs, 'getFile', 'x', { create: true }),
            (await call(root, 'getDirectory', 'docs', {})) === docs];
    }"""

    def test_set_files(self):
        """page.set_files gives a file input files of an allowed folder, with input and change and no user
        activation: a hidden input, one in a frame of the page's runtime, and one in a frame of another
        origin (task 7ea6d564)."""
        shared = self.root / "shared"
        shared.mkdir()
        big = bytes(range(256)) * 5000
        for name, data in (("a.txt", b"one"), ("big.bin", big), ("empty", b"")):
            (shared / name).write_bytes(data)
            os.utime(shared / name, ns=(0, 1700000000000000000))
        (self.root / "secret").write_bytes(b"secret")
        a, large, empty = (str(shared / name) for name in ("a.txt", "big.bin", "empty"))
        self.driver_env = {"VIEWER_MCP_FILES": json.dumps([str(shared)])}
        info = self.open("framed.html")
        info, child = self.wait_frame(info["runtime_id"])
        in_child = {"frame": child["frame_id"]}
        made = """() => {
            document.body.insertAdjacentHTML('beforeend', `<form id="files" method="post" enctype="multipart/form-data" action="/second.html" target="to">
                <input type="file" id="pick" name="f" multiple required style="display:none"></form><iframe name="to"></iframe>
                <input type="file" id="one"><input type="file" id="off" disabled><input type="file" id="folder" webkitdirectory>
                <input id="text"><iframe id="same" srcdoc="<input type=file id=inner>"></iframe>`);
            window.seen = [];
            window.watch = input => { for (const t of ['cancel', 'input', 'change']) input.addEventListener(t, e => seen.push([t, e.isTrusted, e.composed, input.value,
                [...input.files].map(f => [f.name, f.type, f.size, f.lastModified, f.webkitRelativePath]), active(input)])); };
            // (showPicker() needs user activation)
            const active = input => { try { input.showPicker(); return true; } catch (e) { return e.name !== 'NotAllowedError'; } };
            for (const id of ['pick', 'one']) watch(document.getElementById(id));
        }"""
        self.value(info, made, "made")
        self.value(info, made, "made-child", **in_child)

        def expected(*files):
            value = "C:\\fakepath\\" + files[0][0]
            files = [[name, kind, size, 1700000000000, ""] for name, kind, size in files]
            return [["input", True, True, value, files, False], ["change", True, False, value, files, False]]
        out = self.done(info, "page.set_files", "many", target={"selector": "#pick"}, paths=[a, large, empty])
        self.assertEqual(out["files"], {"count": 3, "bytes": 3 + len(big)})
        self.assertEqual(out["events"], [{"type": t, "target": "input#pick", "cancelled": False} for t in ("input", "change")])
        self.assertIs(out["input"]["user_activation"], False)
        self.assertEqual(self.value(info, "() => seen.splice(0)", "seen")["value"],
                         expected(("a.txt", "text/plain", 3), ("big.bin", "application/octet-stream", len(big)), ("empty", "", 0)))
        self.assertEqual(self.value(info, """async () => { const [a, b, c] = document.getElementById('pick').files, bytes = await b.bytes();
            return [await a.text(), bytes.every((v, i) => v === i % 256), await c.text(), document.getElementById('pick').validity.valid]; }""", "bytes")["value"],
            ["one", True, "", True])
        # the page can send them
        self.value(info, "() => document.getElementById('files').submit()", "submit")
        end = time.monotonic() + 10
        while not self.posted and time.monotonic() < end:
            time.sleep(0.05)
        self.assertIn(b'name="f"; filename="a.txt"\r\nContent-Type: text/plain\r\n\r\none\r\n', self.posted[0][2])
        self.assertIn(big, self.posted[0][2])
        # a frame of another origin; a same-origin frame, by a reference
        self.done(info, "page.set_files", "child", target={"selector": "#one"}, paths=[a], **in_child)
        self.assertEqual(self.value(info, "() => seen.splice(0)", "seen-child", **in_child)["value"], expected(("a.txt", "text/plain", 3)))
        ref = self.value(info, "(_, context) => context.ref(document.getElementById('one'))", "ref")["value"]
        self.done(info, "page.set_files", "by-ref", target={"node_ref": ref}, paths=[empty])
        self.value(info, "() => { seen.length = 0; watch(document.getElementById('same').contentDocument.getElementById('inner')); }", "inner")
        doc = self.ok("page.info", {"runtime_id": info["runtime_id"]})["frames"][0]["document_id"]
        items = self.ok("page.read", {"runtime_id": info["runtime_id"], "document_id": doc})["items"]
        frames = [self.ok("page.read", {"runtime_id": info["runtime_id"], "document_id": doc, "frame_ref": i["frame_ref"]})["items"]
                  for i in items if i["type"] == "frame" and "frame_ref" in i]
        ref = next(i["node_ref"] for found in frames for i in found if i.get("field") == "file")
        self.done(info, "page.set_files", "inner-set", target={"node_ref": ref}, paths=[large])
        self.assertEqual(self.value(info, "() => seen.splice(0)", "seen-inner")["value"], expected(("big.bin", "application/octet-stream", len(big))))
        # refused, with nothing changed
        for n, (code, target, paths) in enumerate([
                ("file_not_allowed", "#one", [a, str(self.root / "secret")]), ("unsupported_target", "#one", [a, a]), ("target_disabled", "#off", [a]),
                ("unsupported_target", "#folder", [a]), ("unsupported_target", "#text", [a]), ("target_not_found", "#none", [a]),
                ("invalid_request", "#one", []), ("invalid_request", "#one", ["a.txt"])]):
            error = self.fails(info, "page.set_files", f"no{n}", target={"selector": target}, paths=paths)
            self.assertEqual((error["code"], error["execution_state"]), (code, "not_started"), error)
        self.assertIn("page.set_files", self.fails(info, "page.click", "click", target={"selector": "#one"})["message"])
        self.assertEqual(self.value(info, "() => [seen.length, document.getElementById('one').files[0].name]", "still")["value"], [0, "empty"])
        # without the option
        self.driver_env = {}
        info = self.open("form.html")
        error = self.fails(info, "page.set_files", "off", target={"selector": "#q"}, paths=[a])
        self.assertEqual(error["code"], "files_disabled")
        self.assertIn("--mcp-files", error["message"])

    def test_set_files_interrupted(self):
        """page.set_files checks the input again when the bytes are there, and a cancelled one leaves the page as
        it was, able to take files again (task 7ea6d564)"""
        shared = self.root / "shared"
        shared.mkdir()
        with open(shared / "large", "wb") as f:
            f.truncate(http_viewer.MAX_CHOICE_BYTES)
        with open(shared / "larger", "wb") as f:
            f.truncate(http_viewer.MAX_CHOICE_BYTES + 1)
        self.driver_env = {"VIEWER_MCP_FILES": json.dumps([str(shared)])}
        info = self.open("form.html")
        self.value(info, """() => { document.body.innerHTML = '<input type="file" id="f">'; window.seen = [];
            window.f = document.getElementById('f'); for (const t of ['input', 'change', 'cancel']) f.addEventListener(t, () => seen.push(t)); }""", "made")
        give = dict(target={"selector": "#f"}, paths=[str(shared / "large")])
        self.assertEqual(self.fails(info, "page.set_files", "larger", target={"selector": "#f"}, paths=[str(shared / "larger")])["code"], "files_too_large")
        self.act(info, "page.set_files", "disabled", wait=False, **give)
        self.assertEqual(self.value(info, "() => { f.disabled = true; return seen.length; }", "disable")["value"], 0)
        self.assertEqual(self.wait_state("disabled", ("failed", "done"))["error"]["code"], "target_disabled")
        self.value(info, "() => { f.disabled = false; }", "enable")
        self.act(info, "page.set_files", "cancelled", wait=False, **give)
        self.assertEqual(self.value(info, "() => seen.length", "started")["value"], 0)
        self.ok("operation.cancel", {"operation_id": "cancelled"})
        self.assertEqual(self.wait_state("cancelled", ("failed", "done", "cancelled"))["state"], "cancelled")
        self.assertEqual(self.value(info, "() => [seen, f.files.length]", "none")["value"], [[], 0])
        self.assertEqual(self.done(info, "page.set_files", "whole", **give)["files"], {"count": 1, "bytes": http_viewer.MAX_CHOICE_BYTES})
        self.assertEqual(self.value(info, "() => [seen, f.files[0].size]", "all")["value"], [["input", "change"], http_viewer.MAX_CHOICE_BYTES])

    @unittest.skipUnless(shutil.which("openssl"), "needs openssl")
    def test_set_files_restricted(self):
        """In a session limited to some origins the page gets files too, and can send them to an approved
        origin only (task 7ea6d564)"""
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost",
                        "-addext", "basicConstraints=critical,CA:FALSE", "-keyout", "key", "-out", "cert"], cwd=self.root, capture_output=True, check=True)
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        tls.load_cert_chain(self.root / "cert", self.root / "key")
        servers = []
        for _ in range(2):
            server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), self.server.RequestHandlerClass)
            server.socket = tls.wrap_socket(server.socket, server_side=True)
            threading.Thread(target=server.serve_forever, daemon=True).start()
            self.addCleanup(server.server_close)
            self.addCleanup(server.shutdown)
            servers.append(f"https://localhost:{server.server_port}")
        shared = self.root / "shared"
        shared.mkdir()
        (shared / "a").write_bytes(b"one")
        self.driver_env = {"VIEWER_MCP_FILES": json.dumps([str(shared)]), "VIEWER_PROXY_RESOURCES": "1",
                           "API_HTTPS_ORIGINS": json.dumps(servers[:1]), "API_CA": str(self.root / "cert")}
        self.start()
        info = self.ok("runtime.open", {"url": servers[0] + "/second.html"})
        self.value(info, """() => { document.body.innerHTML = '<input type="file" id="f">'; }""", "made")
        self.done(info, "page.set_files", "set", target={"selector": "#f"}, paths=[str(shared / "a")])
        self.assertEqual(self.fails(info, "page.set_files", "not", target={"selector": "#f"}, paths=[str(self.root / "key")])["code"], "file_not_allowed")
        sent = self.value(info, """async origins => { const out = [];
            for (const o of origins) out.push(await fetch(o + '/second.html', { method: 'POST', mode: 'no-cors', body: document.getElementById('f').files[0] }).then(() => 'sent', e => e.name));
            return out; }""", "send", args=servers)["value"]
        self.assertEqual((sent, [body for _, _, body in self.posted]), (["sent", "TypeError"], [b"one"]))

    def test_click_submits_once(self):
        """form.submit() in a click's listener is dropped when the click submits the form too, and made
        when the listener cancels the click: a driver's click, the owner's, and Enter (task 6dd07)."""
        info = self.open("form.html")
        self.value(info, """() => {
            document.body.insertAdjacentHTML('beforeend', `<iframe name="a"></iframe><iframe name="b"></iframe>
                <form id="twice" action="/second.html"><input id="count" name="n"><button id="press">go</button></form><input type="checkbox" id="tick" form="twice">`);
            const f = document.getElementById('twice');
            const submit = (target, n) => { f.target = target; f.elements.n.value = n; f.submit(); };
            window.cancel = false;
            document.getElementById('press').addEventListener('click', e => {
                submit('a', window.step + '-listener');
                f.target = 'b'; f.elements.n.value = window.step + '-click';
                if (window.cancel) e.preventDefault();
            });
            document.getElementById('tick').addEventListener('click', () => { submit('a', window.step + '-first'); submit('b', window.step + '-last'); });
            window.start = (step, cancel) => { window.step = step; window.cancel = cancel; };
            window.shown = () => ['a', 'b'].map(n => new URLSearchParams(frames[n].location.search).get('n'));
        }""", "form")
        def step(name, cancel, act, expected):
            self.value(info, "([name, cancel]) => start(name, cancel)", "start-" + name, [name, cancel])
            act(name)
            for i in range(100):
                shown = self.value(info, "() => shown()", f"shown-{name}-{i}")["value"]
                if shown == expected:
                    break
                time.sleep(0.1)
            time.sleep(0.5)     # (a second submission would come now)
            self.assertEqual(self.value(info, "() => shown()", f"end-{name}")["value"], expected, name)
        driver = lambda target: lambda name: self.done(info, "page.click", name, target={"selector": target})
        step("driver", False, driver("#press"), [None, "driver-click"])
        step("driver2", True, driver("#press"), ["driver2-listener", "driver-click"])
        step("owner", False, lambda name: self.click_element("press"), ["driver2-listener", "owner-click"])
        step("owner2", True, lambda name: self.click_element("press"), ["owner2-listener", "owner-click"])
        step("box", False, driver("#tick"), ["owner2-listener", "box-last"])
        step("box2", False, lambda name: self.click_element("tick"), ["owner2-listener", "box2-last"])
        step("enter", False, lambda name: self.done(info, "page.key", name, key="Enter", target={"selector": "#count"}), ["owner2-listener", "enter-click"])
        # (nothing is left held)
        self.value(info, "() => { const f = document.getElementById('twice'); f.target = 'a'; f.elements.n.value = 'plain'; f.submit(); }", "plain")
        step("plain", False, lambda name: None, ["plain", "enter-click"])

    def test_dispatched_submit_event(self):
        """A submit event the page dispatches at a form submits it, once, unless it is canceled; a
        driver's click and the owner's, whose submit events are trusted, still submit once (task 66033)."""
        info = self.open("form.html")
        self.value(info, """() => {
            document.body.insertAdjacentHTML('beforeend', `<iframe name="a"></iframe><iframe name="b"></iframe>
                <form id="sent" action="/second.html"><input name="n"><button id="press">go</button></form><div id="link">send</div>`);
            const f = document.getElementById('sent');
            window.events = [];
            window.start = (step, cancel) => { window.cancel = cancel; f.target = 'a'; f.elements.n.value = step; };
            f.addEventListener('submit', e => {
                events.push(e.isTrusted);
                if (window.cancel) e.preventDefault();
            });
            // (the listener after it points the form at b: a second submission would load there)
            document.getElementById('link').addEventListener('click', () => {
                f.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
                f.target = 'b';
            });
            window.shown = () => ['a', 'b'].map(n => new URLSearchParams(frames[n].location.search).get('n')).concat(events);
        }""", "form")
        def step(name, cancel, act, expected):
            self.value(info, "([name, cancel]) => start(name, cancel)", "start-" + name, [name, cancel])
            act(name)
            for i in range(100):
                shown = self.value(info, "() => shown()", f"shown-{name}-{i}")["value"]
                if shown == expected:
                    break
                time.sleep(0.1)
            time.sleep(0.5)     # (a second submission would come now)
            self.assertEqual(self.value(info, "() => shown()", f"end-{name}")["value"], expected, name)
        driver = lambda target: lambda name: self.done(info, "page.click", name, target={"selector": target})
        step("event", False, driver("#link"), ["event", None, False])
        step("canceled", True, driver("#link"), ["event", None, False, False])
        step("owner", False, lambda name: self.click_element("link"), ["owner", None, False, False, False])
        step("driver", False, driver("#press"), ["driver", None, False, False, False, True])
        step("press", False, lambda name: self.click_element("press"), ["press", None, False, False, False, True, True])

    def test_submit_event_in_formdata(self):
        """A submit event the page dispatches in a formdata listener reaches no submit listener while a
        driver's click, the owner's click or the owner's submit event submits the form; after
        form.submit() it does (GAPS B540). The form is submitted once."""
        info = self.open("form.html")
        self.value(info, """() => {
            document.body.insertAdjacentHTML('beforeend', `<iframe name="a"></iframe><iframe name="b"></iframe>
                <form id="sent" action="/second.html"><input name="n"><button id="press">go</button></form>`);
            const f = document.getElementById('sent');
            window.start = step => { window.events = []; f.target = 'a'; f.elements.n.value = step; };
            f.addEventListener('submit', e => events.push(e.isTrusted));
            // (a second submission would load in b)
            f.addEventListener('formdata', () => {
                events.push('formdata');
                f.target = 'b';
                if (events.length < 5) events.push('returned ' + f.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true })));
                f.target = 'a';
            });
            window.shown = () => ['a', 'b'].map(n => new URLSearchParams(frames[n].location.search).get('n')).concat(events);
        }""", "form")
        def owner_submit(name):
            session, batches = self.snapshot()
            form, seq = self.element(batches, "sent"), batches[-1]["seq"]
            self.api("input", {"session": session, "ack": seq, "events": [
                {"type": "submit", "iface": "SubmitEvent", "target": form, "task": 1, "bubbles": True, "cancelable": True, "fields": {}}]})
        fired = [True, "formdata", "returned true"]
        for name, act, events in (("driver", lambda name: self.done(info, "page.click", name, target={"selector": "#press"}), fired),
                                  ("owner", lambda name: self.click_element("press"), fired),
                                  ("owner-submit", owner_submit, fired),
                                  ("method", lambda name: self.value(info, "() => document.getElementById('sent').submit()", name),
                                   ["formdata", False, "returned true"])):
            self.value(info, "name => start(name)", "start-" + name, name)
            act(name)
            expected = [name, None, *events]
            for i in range(100):
                if self.value(info, "() => shown()", f"shown-{name}-{i}")["value"] == expected:
                    break
                time.sleep(0.1)
            time.sleep(0.5)     # (a second submission would come now)
            self.assertEqual(self.value(info, "() => shown()", f"end-{name}")["value"], expected, name)

    def test_dispatched_reset_event(self):
        """A reset event the page dispatches at a form resets it unless it is canceled; reset(), a driver's
        click, and the owner's click and reset event, which are trusted, still reset it, with one event
        each, also when a listener dispatches another (task bcd004a0)."""
        info = self.open("form.html")
        self.value(info, """() => {
            document.body.insertAdjacentHTML('beforeend', `<form id="cleared"><input name="n" value="x"><button type="reset" id="press">reset</button></form><div id="link">reset</div>`);
            const f = document.getElementById('cleared');
            window.start = cancel => { window.cancel = cancel; window.events = []; f.elements.n.value = 'typed'; };
            f.addEventListener('reset', e => {
                events.push(e.isTrusted);
                if (events.length < 3) f.dispatchEvent(new Event('reset', { bubbles: true, cancelable: true }));
                events.push(f.elements.n.value);
                if (window.cancel) e.preventDefault();
            });
            document.getElementById('link').addEventListener('click', () => f.dispatchEvent(new Event('reset', { bubbles: true, cancelable: true })));
            window.shown = () => [f.elements.n.value, ...events];
        }""", "form")
        driver = lambda target: lambda name: self.done(info, "page.click", name, target={"selector": target})
        def owner_reset(name):
            session, batches = self.snapshot()
            keep, seq = self.element(batches, "cleared"), batches[-1]["seq"]
            self.api("input", {"session": session, "ack": seq, "events": [
                {"type": "reset", "iface": "Event", "target": keep, "task": 1, "bubbles": True, "cancelable": True, "fields": {}}]})
        acts = [("event", driver("#link"), False), ("owner-event", lambda name: self.click_element("link"), False),
                ("method", lambda name: self.value(info, "() => document.getElementById('cleared').reset()", name), True),
                ("driver", driver("#press"), True), ("owner-reset", owner_reset, True)]
        for name, act, trusted in acts:
            for cancel in (False, True):
                step = f"{name}-{cancel}"
                self.value(info, "cancel => start(cancel)", "start-" + step, cancel)
                act(step)
                expected = ["typed" if cancel else "x", trusted, "typed"]
                for i in range(50):
                    shown = self.value(info, "() => shown()", f"shown-{step}-{i}")["value"]
                    if shown == expected:
                        break
                    time.sleep(0.1)
                self.assertEqual(shown, expected, step)

    def test_frame_without_a_url_loads_blank(self):
        """A frame's src that is empty, removed or does not parse loads about:blank with one load event, also
        after another navigation in the same task; a src changed beside a srcdoc loads nothing (GAPS B541)"""
        info = self.open("form.html")
        self.value(info, """() => {
            const changes = {
                empty: f => { f.src = ''; }, removed: f => { f.removeAttribute('src'); }, bad: f => { f.src = 'http://['; },
                late: f => { f.src = 'form.html?late'; f.src = ''; }, srcdoc: f => { f.src = ''; },
            };
            window.frames_ = {};
            for (const name in changes) {
                const f = frames_[name] = document.createElement('iframe');
                if (name === 'srcdoc') f.srcdoc = '<p>x'; else f.src = 'form.html?first';
                document.body.appendChild(f);
            }
            window.ready = () => Object.values(frames_).every(f => f.contentDocument.URL !== 'about:blank' && f.contentDocument.readyState === 'complete');
            window.change = () => { for (const name in changes) { const f = frames_[name]; f.loads = 0; f.onload = () => f.loads++; changes[name](f); } };
            window.seen = () => Object.keys(changes).map(name => `${name} ${frames_[name].contentDocument.URL} ${frames_[name].loads}`);
            const f = document.createElement('iframe');
            f.src = 'http://['; f.loads = 0; f.onload = () => f.loads++;
            document.body.appendChild(f);
            window.inserted = f.loads;
        }""", "frames")
        self.assertEqual(self.value(info, "() => inserted", "inserted")["value"], 1)
        for i in range(100):
            if self.value(info, "() => ready()", f"ready-{i}")["value"]:
                break
            time.sleep(0.1)
        self.value(info, "() => change()", "change")
        expected = ["empty about:blank 1", "removed about:blank 1", "bad about:blank 1", "late about:blank 1", "srcdoc about:srcdoc 0"]
        for i in range(50):
            seen = self.value(info, "() => seen()", f"seen-{i}")["value"]
            if seen == expected:
                break
            time.sleep(0.1)
        time.sleep(0.5)
        self.assertEqual(self.value(info, "() => seen()", "seen-last")["value"], expected)

    def test_form_moved_into_frame(self):
        """A form the page made and put in a frame's document submits there: a driver's click and the
        owner's load the frame, not the page (GAPS B508). The page's submit() with target=_top still loads the page."""
        info = self.open("form.html")
        self.value(info, """() => {
            document.body.insertAdjacentHTML('beforeend', '<iframe id="near"></iframe>');
            const f = document.createElement('form'), n = f.appendChild(document.createElement('input')), b = f.appendChild(document.createElement('button'));
            f.action = '/slow'; n.name = 'n'; b.id = 'press'; b.textContent = 'Press';
            window.loads = 0;
            document.getElementById('near').addEventListener('load', () => loads++);
            window.put = (value, target) => { n.value = value; f.target = target; loads = 0; document.getElementById('near').contentDocument.body.replaceChildren(f); };
        }""", "form")
        def driver(name):
            now = self.info(info)
            read = lambda **kw: self.ok("page.read", {"runtime_id": now["runtime_id"], "document_id": now["frames"][0]["document_id"], **kw})["items"]
            items = read(frame_ref=next(i["frame_ref"] for i in read() if i["type"] == "frame"))
            self.done(info, "page.click", name, target={"node_ref": next(i["node_ref"] for i in items if "Press" in (i.get("label"), i.get("text")))})
        for name, act in (("driver", driver), ("owner", lambda name: self.click_element("press"))):
            self.value(info, "name => put(name, '')", "put-" + name, name)
            act(name)
            for i in range(50):
                if self.value(info, "() => loads", f"loads-{name}-{i}")["value"]:
                    break
                time.sleep(0.1)
            self.assertEqual(self.slow, ["n=" + name])
            self.assertEqual(self.value(info, "() => document.getElementById('near').contentWindow.location.search", "at-" + name)["value"], "?n=" + name)
            self.slow.clear()
        self.value(info, "() => { put('top', '_top'); document.getElementById('near').contentDocument.forms[0].submit(); }", "put-top")
        self.wait_info(info, lambda i: i["url"].endswith("/slow?n=top"))

    def test_submit_with_a_bad_action_throws(self):
        """form.submit() throws Gecko's Exception for an action that does not parse and for method=dialog
        outside a dialog; requestSubmit() and clicks do not (GAPS B544)."""
        info = self.open("form.html")
        self.assertEqual(self.value(info, """() => {
            const attempt = (attributes, act) => {
                document.body.insertAdjacentHTML('beforeend', `<form ${attributes}><button>x</button></form>`);
                const form = document.body.lastElementChild;
                try { return String(act(form)); } catch (e) { return `${e} ${e.name} ${e.result}`.replace(/  location.*"  data/, '  data'); }
            };
            const bad = 'action="http://a b/"';
            return [attempt(bad, f => f.submit()), attempt('method="dialog"', f => f.submit()),
                    attempt(bad, f => f.requestSubmit()), attempt(bad, f => f.lastChild.click())];
        }""", "submits")["value"], [
            '[Exception... "The URI is malformed"  nsresult: "0x804b000a (NS_ERROR_MALFORMED_URI)"  data: no] NS_ERROR_MALFORMED_URI 2152398858',
            '[Exception... "Failure"  nsresult: "0x80004005 (NS_ERROR_FAILURE)"  data: no] NS_ERROR_FAILURE 2147500037',
            "undefined", "undefined"])

    def test_submit_to_a_url_the_page_may_not_load_throws(self):
        """form.submit() throws a DOMException for an action such as file: that the page may not load;
        requestSubmit() and clicks do not (GAPS B630)."""
        info = self.open("form.html")
        self.assertEqual(self.value(info, """() => {
            const attempt = (action, act) => {
                document.body.insertAdjacentHTML('beforeend', `<form action="${action}"><button>x</button></form>`);
                const form = document.body.lastElementChild;
                try { return String(act(form)); } catch (e) { return `${e} ${e.code} ${e instanceof DOMException}`; }
            };
            const denied = 'file:///nothing';
            return [attempt(denied, f => f.submit()), attempt('about:config', f => f.submit()), attempt('nosuchscheme:x', f => f.submit()),
                    attempt(denied, f => f.requestSubmit()), attempt(denied, f => f.lastChild.click())];
        }""", "submits")["value"], [
            "NS_ERROR_DOM_BAD_URI: Access to restricted URI denied 1012 true",
            "NS_ERROR_DOM_BAD_URI: Access to restricted URI denied 1012 true",
            "undefined", "undefined", "undefined"])

    def test_control_named_like_a_form_member(self):
        """A control named like a member its form inherits hides it from the page's scripts, not from the
        runtime's own: the form is submitted, reset and clicked as any other (GAPS B631)."""
        info = self.open("form.html")
        names = ["closest", "parentElement", "parentNode", "isConnected", "ownerDocument", "localName", "nodeType", "dispatchEvent"]
        self.assertEqual(self.value(info, """names => names.map(name => {
            const make = () => {
                const box = document.createElement('div');
                box.innerHTML = `<form><input name="${name}" value="v"><button>b</button></form>`;
                document.body.append(box);
                return box.firstChild;
            };
            const form = make(), [input, button] = form.elements, out = [];
            const on = (type, f) => EventTarget.prototype.addEventListener.call(form, type, f);
            on('submit', e => { out.push('submit'); e.preventDefault(); });
            on('formdata', e => out.push([...e.formData].join()));
            button.click();
            HTMLFormElement.prototype.submit.call(form);
            input.value = 'changed';
            HTMLFormElement.prototype.reset.call(form);
            out.push(input.value, form[name] === input);
            // (a form remembers a name that the page read, not one that only the runtime read)
            const other = make();
            other.elements[1].type = 'button';
            other.elements[1].click();
            other.elements[0].name = 'renamed';
            out.push(other[name] === other.elements[0]);
            return out.join(' ');
        })""", "names", names)["value"], [f"submit {name},v v true false" for name in names])

    def test_location_with_a_blocked_port_throws(self):
        """Location throws when the page's own window goes to a port that Firefox blocks (GAPS B633)."""
        info = self.open("form.html")
        self.assertEqual(self.value(info, """() => {
            const attempt = act => { try { return String(act()); } catch (e) { return `${e.name} ${e.result} ${e instanceof DOMException}`; } };
            return [attempt(() => { location.href = 'http://127.0.0.1:22/'; }), attempt(() => location.assign('https://127.0.0.1:6000/')),
                    attempt(() => location.replace('http://127.0.0.1:0/')), attempt(() => { location.port = 25; }),
                    attempt(() => { location.hash = 'x'; })];
        }""", "goes")["value"], ["NS_ERROR_PORT_ACCESS_NOT_ALLOWED 2152398867 false"] * 4 + ["undefined"])

    def test_control_values_across_windows(self):
        """A same-origin frame's members find the value, default value and selection of the page's controls,
        and the page's those a frame's members set; a reset by either drops them (GAPS B538)."""
        info = self.open("form.html")
        self.assertEqual(self.value(info, """() => {
            document.body.insertAdjacentHTML('beforeend', '<iframe id="near"></iframe><form id="own"><input value="x"><textarea>x</textarea><output>x</output></form>');
            const near = document.getElementById('near').contentWindow, form = document.getElementById('own'), controls = [...form.children];
            const member = (win, el, name) => Object.getOwnPropertyDescriptor(win[el.constructor.name].prototype, name);
            const read = name => [window, near].map(win => controls.map(el => member(win, el, name).get.call(el)).join()).join(' ');
            const out = [];
            for (const [setter, resetter] of [[window, near], [near, window]]) {
                for (const el of controls) member(setter, el, 'value').set.call(el, 'typed');
                near.HTMLInputElement.prototype.setSelectionRange.call(controls[0], 1, 3);
                out.push(read('value'), read('defaultValue'), controls[0].selectionStart + '-' + controls[0].selectionEnd);
                resetter.HTMLFormElement.prototype.reset.call(form);
                out.push(read('value'));
            }
            return out;
        }""", "values")["value"], ["typed,typed,typed typed,typed,typed", "x,x,x x,x,x", "1-3", "x,x,x x,x,x"] * 2)

    def test_text_control_editor(self):
        """A value set on a text control queues a selectionchange event only once an event has reached the
        control while it is displayed, as in Firefox (GAPS B624)."""
        info = self.open("form.html")
        self.value(info, """() => {
            window.lines = [];
            (async () => {
                for (const tag of ['input', 'textarea']) {
                    const el = document.createElement(tag), out = [];
                    let count = 0;
                    el.addEventListener('selectionchange', () => { count++; });
                    document.body.append(el);
                    const set = async (name, value) => {
                        document.body.offsetHeight;
                        el.value = value;
                        await new Promise(r => setTimeout(r, 5));
                        out.push(name + ' ' + count);
                        count = 0;
                    };
                    await set('new', 'abcdef');
                    el.dispatchEvent(new MouseEvent('mousemove'));
                    await set('mousemove', 'abc');
                    el.dispatchEvent(new Event('x'));
                    await set('event', 'abcdef');
                    await set('shorter', 'abc');
                    el.style.display = 'none';
                    await set('hidden', 'abcdef');
                    el.style.display = '';
                    await set('shown', 'abc');
                    el.disabled = true;
                    await set('disabled', 'abcdef');
                    el.disabled = false;
                    const copy = el.cloneNode();
                    copy.addEventListener('selectionchange', () => { count++; });
                    document.body.append(copy);
                    document.body.offsetHeight;
                    copy.value = 'copied';
                    await set('copy and original', 'a');
                    lines.push(out.join(', '));
                }
                window.done = true;
            })();
        }""", "start")
        deadline = time.monotonic() + 10
        while not self.value(info, "() => window.done === true", f"done-{time.monotonic_ns()}")["value"] and time.monotonic() < deadline:
            time.sleep(0.05)
        self.assertEqual(self.value(info, "() => lines", "lines")["value"],
                         ["new 0, mousemove 0, event 1, shorter 1, hidden 0, shown 1, disabled 0, copy and original 1"] * 2)

    def test_form_submitted_again(self):
        """A form's submission in a later task, while its last one loads in a frame, is dropped, as in
        Firefox (GAPS B481): a frame of this origin, and one of another site, whose document runs in a
        runtime of its own. One made after the load goes, and so does one after the target was changed
        and set back. (A frame of this site at another origin: the page waits for its document, so
        nothing is submitted meanwhile.)"""
        info = self.open("form.html")
        for name, action in (("near", "/slow"), ("far", self.base.replace("localhost", "127.0.0.1") + "slow")):
            self.value(info, """([name, action]) => {
                document.body.insertAdjacentHTML('beforeend', `<iframe id="${name}" name="${name}"></iframe><form id="f-${name}" action="${action}" target="${name}"><input name="n"></form>`);
                const f = document.getElementById('f-' + name);
                let loaded;
                document.getElementById(name).addEventListener('load', () => { if (loaded) loaded(); });
                const submit = v => { f.elements.n.value = name + v; f.submit(); };
                const sleep = ms => new Promise(r => setTimeout(r, ms));
                window.done = false;
                (async () => {
                    let load = new Promise(r => { loaded = r; });
                    submit(1); await sleep(150); submit(2); await load; await sleep(50);
                    load = new Promise(r => { loaded = r; });
                    submit(3); await sleep(150); f.target = 'x'; f.target = name; submit(4); await load; await sleep(50);
                    // (in the load event itself)
                    load = new Promise(r => { loaded = () => { loaded = r; submit(6); }; });
                    submit(5); await load;
                    window.done = true;
                })();
            }""", "start-" + name, [name, action])
            for i in range(150):
                if self.value(info, "() => done", f"done-{name}-{i}")["value"]:
                    break
                time.sleep(0.1)
            self.assertEqual([q for q in self.slow if q.startswith("n=" + name)], [f"n={name}{k}" for k in (1, 3, 4, 5, 6)], name)

    def test_image_button_point(self):
        """An image button submits where it was clicked, from its content box: a driver's click, the
        owner's, and Enter, which keeps the last click's point (task 3149d; Firefox 162 gives these
        numbers for clicks at the buttons' centres). So does a click on its label (B574)."""
        info = self.open("form.html")
        self.value(info, """() => {
            const src = 'data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7';
            const style = 'border: 3px solid; padding: 5px 7px; margin: 10px; ';
            document.body.insertAdjacentHTML('beforeend', `<form id="shop">
                <input id="big" name="a" type="image" src="${src}" style="${style}width: 61px; height: 41px"><br>
                <input id="small" type="image" src="${src}" style="${style}box-sizing: border-box; width: 30px; height: 20px"><br><input id="field"><label id="name" for="big">name</label></form>`);
            window.sent = [];
            document.getElementById('shop').onsubmit = e => {
                e.preventDefault();
                sent.push([...new FormData(e.target, e.submitter)].map(p => p.join('=')).join('&'));
            };
        }""", "shop")
        def sent(name, act, expected):
            act(name)
            for i in range(100):
                got = self.value(info, "() => sent.splice(0)", f"sent-{name}-{i}")["value"]
                if got:
                    break
                time.sleep(0.1)
            self.assertEqual(got, [expected], name)
        def owner(button):
            x, y = self.value(info, """id => {
                const r = document.getElementById(id).getBoundingClientRect();
                return [Math.floor(r.x + r.width / 2), Math.floor(r.y + r.height / 2)];
            }""", "at-" + button, button)["value"]
            self.click_element(button, clientX=x, clientY=y, detail=1)
        label = lambda name: self.done(info, "page.click", name, target={"selector": "#name"})
        sent("label-first", label, "a.x=0&a.y=0")
        for button, expected in (("big", "a.x=30&a.y=20"), ("small", "x=5&y=2")):
            sent("driver-" + button, lambda name: self.done(info, "page.click", name, target={"selector": "#" + button}), expected)
        for button, expected in (("small", "x=5&y=2"), ("big", "a.x=30&a.y=20")):
            sent("owner-" + button, lambda name: owner(button), expected)
        sent("enter", lambda name: self.done(info, "page.key", name, key="Enter", target={"selector": "#field"}), "a.x=30&a.y=20")
        sent("label", label, "a.x=30&a.y=20")

    def up(self, *hosts):
        """form.html on localhost opens up.html at the first of `hosts`, which opens it at the second if
        there is one: the page's info. A host may have a port of its own. The page keeps what it hears in
        `heard`."""
        urls = [f"http://{h if ':' in h else f'{h}:{self.server.server_port}'}/up.html" for h in hosts]
        info = self.open("form.html")
        self.value(info, "() => { window.heard = []; addEventListener('message', e => heard.push(e.data)); }", "listen")
        self.open_window(info, urls[0] + ("?next=" + quote(urls[1], safe="") if urls[1:] else ""))
        if urls[1:]:
            self.click_window(self.root / "logs")
            self.hear(info, "loaded /up.html")
        return info

    def hear(self, info, text):
        """Wait until the page has heard `text`."""
        end = time.monotonic() + 20
        while text not in (heard := self.value(info, "() => window.heard", f"heard-{time.monotonic()}")["value"]):
            self.assertLess(time.monotonic(), end, (text, heard))
            time.sleep(0.1)

    def tell(self, info, **data):
        self.value(info, "data => { w.postMessage(data, '*'); }", f"tell-{time.monotonic()}", data)

    def click_window(self, logs):
        """A person's click on #keep in the window whose log is in `logs`, through its own viewer."""
        url = re.search(r"VIEWER_URL (\S+)", (logs / "window-1.log").read_text())[1]
        page = self.origin, self.viewer_token
        self.origin, self.viewer_token = url.split("/?")[0], url.split("token=")[1]
        try:
            self.click_keep()
        finally:
            self.origin, self.viewer_token = page

    def test_window_navigates_opener_of_another_site(self):
        info = self.up("127.0.0.1")
        url = self.base + "second.html"
        for how in ("location", "href", "replace"):
            self.tell(info, url=url, how=how)
            self.hear(info, how + " true SecurityError")
        # (the window's user activation does not matter)
        self.tell(info, url=url, how="location", click=True)
        self.click_window(self.root / "logs")
        self.hear(info, "location true SecurityError clicked")
        self.assertTrue(self.info(info)["url"].endswith("/form.html"))
        # the opener comes to the window's site: the window may navigate it
        far = self.base.replace("localhost", "127.0.0.1")
        self.tell(info, url=far + "second.html?landed", how="location", delay=100)
        info = self.navigate(info, "near", "goto", url=far + "second.html")
        self.wait_info(info, lambda i: i["url"].endswith("?landed"))

    def test_window_navigates_opener_of_its_site(self):
        # (another port of localhost)
        other = http.server.ThreadingHTTPServer(("127.0.0.1", 0), self.server.RequestHandlerClass)
        threading.Thread(target=other.serve_forever, daemon=True).start()
        self.addCleanup(other.server_close)
        self.addCleanup(other.shutdown)
        info = self.up(f"localhost:{other.server_port}")
        self.tell(info, url=self.base + "second.html?landed", how="location")
        self.wait_info(info, lambda i: i["url"].endswith("?landed"))

    def test_window_navigates_opener_that_left_its_site(self):
        info = self.up("localhost")
        self.tell(info, url=self.base + "second.html?landed", how="location", delay=5000)
        info = self.navigate(info, "away", "goto", url=self.base.replace("localhost", "127.0.0.1") + "form.html")
        self.value(info, "() => { window.heard = []; addEventListener('message', e => heard.push(e.data)); }", "listen-again")
        self.hear(info, "location true SecurityError")
        self.assertTrue(self.info(info)["url"].endswith("/form.html"))

    def test_window_navigates_opener_opened_by_its_origin(self):
        info = self.up("127.0.0.1", "localhost")
        self.tell(info, url=self.base.replace("localhost", "127.0.0.1") + "up.html?landed", how="location")
        self.hear(info, "loaded /up.html?landed")

    def test_window_navigates_opener_opened_by_another_site(self):
        info = self.up("localhost", "127.0.0.1")
        self.tell(info, url=self.base + "up.html?landed", how="location")
        self.hear(info, "location true SecurityError")

    def early(self, search, host="localhost"):
        """up.html in a window of the page on localhost, which then goes to early.html?`search` at `host`;
        the page answers "early ask" at once. The page's info."""
        info = self.up("localhost")
        self.value(info, """() => addEventListener('message', e => { if (e.data === 'early ask') e.source.postMessage('answer', '*'); })""", "answer")
        self.value(info, "url => { w.location = url; }", "later", f"http://{host}:{self.server.server_port}/early.html?{search}")
        return info

    def test_later_document_messages_its_opener_while_it_loads(self):
        info = self.early("ask", "127.0.0.1")
        self.hear(info, "got answer complete")      # (sent to the document that was loading)
        heard = self.value(info, "() => window.heard", "all")["value"]
        self.assertEqual(heard, ["loaded /up.html", "early ask", "got answer complete"])

    def test_later_document_navigates_its_opener_while_it_loads(self):
        info = self.early("go=" + quote(self.base + "second.html?landed", safe=""))
        self.wait_info(info, lambda i: i["url"].endswith("?landed"))

    def test_later_document_of_another_site_navigates_its_opener_while_it_loads(self):
        # (its origin is the new document's, not the one it replaces)
        info = self.early("go=" + quote(self.base + "second.html?landed", safe=""), "127.0.0.1")
        self.hear(info, "SecurityError")
        self.assertTrue(self.info(info)["url"].endswith("/form.html"))

    def test_later_document_closes_itself_while_it_loads(self):
        info = self.early("close")
        self.hear(info, "after close")
        self.wait_closed(info)

    def wait_closed(self, info):
        end = time.monotonic() + 15
        while not self.value(info, "() => w.closed", f"closed-{time.monotonic()}")["value"]:
            self.assertLess(time.monotonic(), end)
            time.sleep(0.1)

    def test_later_document_of_another_site_closes_itself_while_it_loads(self):
        info = self.early("close", "127.0.0.1")
        self.wait_closed(info)      # (told after every message of the window)
        self.assertEqual(self.value(info, "() => window.heard", "all")["value"], ["loaded /up.html", "early close"])

    def test_window_of_another_site_closes_itself_while_it_loads(self):
        info = self.open("form.html")
        self.value(info, "() => { window.heard = []; addEventListener('message', e => heard.push(e.data)); }", "listen")
        self.click_keep()
        self.value(info, "url => { window.w = open(url); }", "open", self.base.replace("localhost", "127.0.0.1") + "early.html?close")
        self.wait_closed(info)
        self.assertEqual(self.value(info, "() => window.heard", "all")["value"], ["early close"])

    def test_later_document_navigates_its_opener_after_it_closes(self):
        info = self.early("close-go=" + quote(self.base + "second.html?landed", safe=""))
        self.wait_info(info, lambda i: i["url"].endswith("?landed"))

    def test_window_whose_later_document_does_not_load(self):
        info = self.early("loop", "127.0.0.1")
        self.hear(info, "early loop")
        os.kill(self.child_pid(f"http://127.0.0.1:{self.server.server_port}/early.html?loop"), signal.SIGKILL)
        # its old document stays, hears its opener again and may navigate it
        end = time.monotonic() + 20
        while not self.info(info)["url"].endswith("?landed"):
            self.assertLess(time.monotonic(), end)
            try:
                self.tell(info, url=self.base + "second.html?landed", how="location")
            except AssertionError:      # (the page is navigating)
                pass
            time.sleep(0.5)

    def click_keep(self):
        """A person's click on #keep (page.click gives no user activation)."""
        self.click_element("keep")

    def click_element(self, name, **fields):
        """A person's click on the element whose id is `name`; `fields`: the event's, such as clientX."""
        session, batches = self.snapshot()
        keep, seq = self.element(batches, name), batches[-1]["seq"]
        self.api("input", {"session": session, "ack": seq, "events": []})
        self.api("input", {"session": session, "ack": seq, "events": [
            {"type": "click", "iface": "MouseEvent", "target": keep, "active": keep, "task": 1, "bubbles": True,
             "cancelable": True, "composed": True, "fields": {"button": 0, **fields}}]})

    def open_window(self, info, url="/second.html"):
        """The page of form.html opens `url` in a new window, `w`, which is ready."""
        self.click_keep()       # (window.open needs it)
        self.assertIs(self.value(info, "url => { window.w = open(url); return w !== null; }", "open", url)["value"], True)
        self.wait_child(info)

    STORED = """async () => {
        const idb = await new Promise((done, fail) => {
            const r = indexedDB.open('kept', 1);
            r.onupgradeneeded = () => r.result.createObjectStore('s').put('idb', 'k');
            r.onsuccess = () => { const g = r.result.transaction('s').objectStore('s').get('k'); g.onsuccess = () => { r.result.close(); done(g.result); }; };
            r.onerror = () => fail(r.error);
        });
        const hit = await (await caches.open('kept')).match('/k');
        return [document.cookie, localStorage.getItem('kept'), idb, hit ? await hit.text() : null,
                (await navigator.permissions.query({name: 'geolocation'})).state];
    }"""

    def clear(self, info, **params):
        return self.control("page.clear_history", {"runtime_id": info["runtime_id"], "document_id": info["frames"][0]["document_id"], **params})

    def next_frame(self, info, change, op_id):
        """The id of the page's one frame of another site after `change` gave it another document."""
        before = {f["frame_id"] for f in self.info(info)["frames"]}
        self.value(info, change, op_id)
        def ready():
            return [f["frame_id"] for f in self.info(info)["frames"] if f["frame_id"] not in before and f["ready"]]
        end = time.monotonic() + 20
        while not (frames := ready()):
            self.assertLess(time.monotonic(), end)
            time.sleep(0.1)
        return frames[0]

    def test_frame_keeps_its_session_storage(self):
        """A frame of another site finds its sessionStorage again after a new src, its removal and a
        reload of the page (GAPS B617)"""
        info = self.open("framed.html")
        info, frame = self.wait_frame(info["runtime_id"])
        items = "() => Object.entries(sessionStorage)"
        self.value(info, """() => {
            sessionStorage.a = '1'; sessionStorage.b = '\u00e9\ud83d\ude00'; sessionStorage.setItem('c', '3'); sessionStorage.d = '4';
            sessionStorage.removeItem('a'); sessionStorage.z = '0'; sessionStorage.setItem('a', '5'); delete sessionStorage.c; sessionStorage.d = '6';
        }""", "store", frame=frame["frame_id"])
        kept = [["b", "\u00e9\U0001f600"], ["d", "6"], ["z", "0"], ["a", "5"]]
        frame = self.next_frame(info, "() => { document.getElementById('other').src += '?2'; }", "src")
        self.assertEqual(self.value(info, items, "after-src", frame=frame)["value"], kept)
        # (a change in a later task)
        self.value(info, "() => new Promise(done => setTimeout(() => { sessionStorage.removeItem('d'); done(); }))", "later", frame=frame)
        frame = self.next_frame(info, "() => { const f = document.getElementById('other'); f.remove(); document.body.append(f); }", "again")
        kept.pop(1)
        self.assertEqual(self.value(info, items, "after-removal", frame=frame)["value"], kept)
        info = self.navigate(info, "reload")
        info, frame = self.wait_frame(info["runtime_id"])
        self.assertEqual(self.value(info, items, "after-reload", frame=frame["frame_id"])["value"], kept)
        self.value(info, "() => { sessionStorage.clear(); sessionStorage.e = '7'; }", "clear", frame=frame["frame_id"])
        frame = self.next_frame(info, "() => { document.getElementById('other').src += '?3'; }", "src-2")
        self.assertEqual(self.value(info, items, "after-clear", frame=frame)["value"], [["e", "7"]])
        # the page has none of it
        self.assertEqual(self.value(info, "() => sessionStorage.length", "page")["value"], 0)

    def test_clear_history(self):
        other = self.base.replace("localhost", "127.0.0.1")
        # (a permission the profile has granted; asking for one needs a person at the viewer)
        (self.root / "profile").mkdir()
        with contextlib.closing(sqlite3.connect(self.root / "profile" / "permissions.sqlite")) as db, db:
            db.execute("CREATE TABLE moz_perms (id INTEGER PRIMARY KEY, origin TEXT, type TEXT, permission INTEGER, "
                       "expireType INTEGER, expireTime INTEGER, modificationTime INTEGER)")
            db.execute("INSERT INTO moz_perms VALUES (1, ?, 'geo', 1, 0, 0, 0)", (self.base.rstrip("/"),))
        info = self.open("second.html?account=7")
        kept = self.value(info, """async () => {
            document.cookie = 'kept=cookie; max-age=3600'; localStorage.setItem('kept', 'local');
            await (await caches.open('kept')).put('/k', new Response('cached'));
            sessionStorage.setItem('left', 'one'); history.pushState({left: 1}, '', '?pushed'); window.name = 'left';
            console.error('left in the console'); await fetch('/missing?left');
        }""", "leave-1")
        self.assertEqual(kept, {"kind": "undefined"})
        stored = self.value(info, self.STORED, "stored-1")["value"]
        self.assertEqual(stored, ["kept=cookie", "local", "idb", "cached", "granted"])
        self.assertTrue(self.ok("page.diagnostics", {"runtime_id": info["runtime_id"]})["entries"])
        info = self.navigate(info, "nav-1", "goto", url=other + "second.html")
        self.value(info, "() => { sessionStorage.setItem('left', 'two'); }", "leave-2")
        info = self.navigate(info, "nav-2", "goto", url=self.base + "second.html?account=8")
        self.value(info, "() => { window.name = 'earlier'; }", "name")
        self.navigate(info, "nav-3", "goto", url=self.base + "framed.html")
        info, frame = self.wait_frame(info["runtime_id"])
        frame = frame["frame_id"]
        self.value(info, "() => { sessionStorage.setItem('left', 'three'); }", "leave-3", frame=frame)
        self.value(info, "() => { console.error('not collected'); }", "leave-4")
        # (GAPS B673) a frame of the page's own runtime, which went from one document to another
        self.value(info, """async () => {
            const f = window.inner = document.createElement('iframe'), loaded = () => new Promise(r => { f.onload = () => setTimeout(r); });
            f.srcdoc = '<p>one'; document.body.append(f); await loaded();
            f.contentWindow.location.href = '/second.html?inner'; await loaded();
        }""", "leave-5")
        inner = "() => [inner.contentWindow.navigation.entries().length, inner.contentWindow.history.length]"
        self.assertEqual(self.value(info, "() => inner.contentWindow.history.length", "inner-before")["value"], 2)
        left = "() => [history.length, sessionStorage.length, document.referrer, history.state, window.name]"
        # (what is there before: history.state does not come along)
        self.assertEqual(self.value(info, left, "before")["value"], [5, 1, self.base + "second.html?account=8", None, "earlier"])
        self.assertEqual(self.ok("operation.status", {"operation_id": "nav-1"})["state"], "done")

        out = self.clear(info)
        self.assertEqual(out.get("result"), {"runtime_id": info["runtime_id"], "document_id": info["frames"][0]["document_id"],
                                             "cleared": list(runtime_control.CLEAR_PARTS), "windows_closed": 0}, out)
        for op_id in ("leave-1", "nav-1", "nav-3", "before"):
            self.assertEqual(self.ok("operation.status", {"operation_id": op_id})["state"], "unknown")
        self.assertEqual(self.ok("page.diagnostics", {"runtime_id": info["runtime_id"]})["entries"], [])
        # the page itself stays
        now = self.info(info)
        self.assertEqual([f["document_id"] for f in now["frames"]], [f["document_id"] for f in info["frames"]])
        self.assertEqual(self.value(info, left, "after")["value"], [1, 0, "", None, ""])
        self.assertEqual(self.value(info, inner, "inner-after")["value"], [1, 1])
        self.assertEqual(self.value(info, "() => sessionStorage.length", "after-frame", frame=frame)["value"], 0)
        # (nor does the driver give it to the frame's next document)
        frame = self.next_frame(info, "() => { document.getElementById('other').src += '?again'; }", "again")
        self.assertEqual(self.value(info, "() => sessionStorage.length", "again-frame", frame=frame)["value"], 0)
        self.assertEqual(self.fails(info, "page.navigate", "back", action="back")["code"], "no_history_entry")
        self.assertEqual(self.value(info, self.STORED, "stored-2")["value"], stored)
        # the driver has no copy for a later document either, and history starts again from here
        info = self.navigate(info, "nav-4", "goto", url=other + "second.html")
        self.assertEqual(self.value(info, left, "later")["value"][:2], [2, 0])
        info = self.navigate(info, "nav-5", "back")
        self.assertTrue(info["url"].endswith("/framed.html"))
        self.assertEqual(self.value(info, "() => [history.length, sessionStorage.length, document.referrer]", "back-there")["value"], [2, 0, ""])
        self.assertEqual(self.value(info, self.STORED, "stored-3")["value"], stored)

    def test_clear_history_closes_windows(self):
        info = self.open("form.html")
        self.open_window(info)
        info = self.navigate(info, "away", "goto", url=self.base + "second.html")
        drivers = [pid for pid, line in self.window_processes() if "mini_realsites.py" in line]
        self.assertEqual(len(drivers), 1)
        # a window that does not end in time is a failure; the rest is cleared
        os.kill(drivers[0], signal.SIGSTOP)
        try:
            error = self.clear(info, timeout_ms=1000)["error"]
        finally:
            os.kill(drivers[0], signal.SIGCONT)
        self.assertEqual((error["code"], list(error["not_cleared"])), ("clear_incomplete", ["windows"]), error)
        self.assertEqual(error["cleared"], [p for p in runtime_control.CLEAR_PARTS if p != "windows"])
        self.assertIn("result", self.clear(info))
        self.assertEqual(self.window_processes(), [])

    def test_clear_history_closes_a_ready_window(self):
        info = self.open("form.html")
        self.open_window(info)
        info = self.navigate(info, "away", "goto", url=self.base + "second.html")
        self.assertTrue(self.window_processes())
        out = self.clear(info)
        self.assertEqual(out["result"]["windows_closed"], 1, out)
        self.assertEqual(self.window_processes(), [])
        # (a document after this one owes nothing to the window)
        self.assertIs(self.navigate(info, "reload")["injected"], False)

    def window_processes(self):
        """The processes of the windows the page opened: their session directory is in the page's."""
        found = []
        for entry in Path("/proc").iterdir():
            try:
                if entry.name.isdigit() and b"\0MINI_DIR=" + str(self.root / "logs" / "window-").encode() in b"\0" + (entry / "environ").read_bytes():
                    found.append((int(entry.name), (entry / "cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace")))
            except OSError:   # (gone, or another user's)
                pass
        return [f for f in found if f[1]]

    def title(self, info, op_id):
        return self.value(info, "() => document.title", op_id)["value"]

    def wait_child(self, info):
        end = time.monotonic() + 30
        while True:
            log = "".join(p.read_text() for p in (self.root / "logs").glob("window-*.log"))
            if "VIEWER_URL" in log:
                time.sleep(2)
                return
            self.assertLess(time.monotonic(), end, log)
            time.sleep(0.1)


class Diagnostics(Evaluate):
    """page.diagnostics with the real runtime: the helper's records of the page and a child frame,
    the driver's failed requests, paging and the bounds."""

    def diag(self, info, **kw):
        return self.ok("page.diagnostics", dict({"runtime_id": info["runtime_id"]}, **kw))

    def read_all(self, info, cursor=0):
        """Every record after `cursor`, page by page: (records, last cursor)"""
        out = []
        while True:
            page = self.diag(info, cursor=cursor)
            out += page["entries"]
            cursor = page["next_cursor"]
            if not page["has_more"]:
                return out, cursor

    def test_quiet_page(self):
        info = self.open()
        self.assertEqual(self.diag(info), {"runtime_id": info["runtime_id"], "entries": [], "next_cursor": 0, "has_more": False,
                                           "missed": 0, "evicted_total": 0, "page_lost_total": 0})
        self.value(info, "() => { console.log('only a log'); return 1; }", "log")
        self.assertEqual(self.diag(info)["entries"], [])
        self.assertEqual(self.control("page.diagnostics", {"runtime_id": info["runtime_id"], "cursor": 5})["error"]["code"], "invalid_request")

    def test_page_and_frame_records_in_order(self):
        self.start()
        info = self.ok("runtime.open", {"url": self.base + "diag.html"})
        info, frame = self.wait_frame(info["runtime_id"])
        main_doc = info["frames"][0]["document_id"]
        # (the timer's exception and the rejection's event come in tasks after the load)
        end = time.monotonic() + 20
        records = []
        while time.monotonic() < end:
            records += self.diag(info, cursor=records[-1]["seq"] if records else 0)["entries"]
            kinds = {(r["frame_id"], r["kind"]) for r in records}
            if {("main", "unhandled_rejection"), (frame["frame_id"], "console")} <= kinds and \
                    sum(r["kind"] == "uncaught_error" for r in records if r["frame_id"] == "main") >= 3:
                break
            time.sleep(0.2)
        mine = [r for r in records if r["frame_id"] == "main"]
        self.assertTrue(all(r["document_id"] == main_doc for r in mine), mine)
        got = [(r["kind"], r.get("level"), r["message"]) for r in mine]
        self.assertEqual(got[:2], [("console", "warn", 'warned 1 {"a":[1,2]}'), ("console", "error", "TypeError: bad thing")], got)
        self.assertIn("diag.html:6", mine[1]["stack"])
        messages = [m for _, _, m in got]
        self.assertTrue(any("reported" in m for m in messages), got)
        self.assertFalse(any("cancel me" in m for m in messages), got)       # cancelled: Firefox does not log it
        self.assertEqual(sum("reported" in m for m in messages), 1, got)      # the error event and its console line: one record
        self.assertTrue(any(k == "uncaught_error" and "script threw" in m for k, _, m in got), got)
        self.assertTrue(any(k == "uncaught_error" and "timer threw" in m for k, _, m in got), got)
        self.assertTrue(any(k == "unhandled_rejection" and m == "RangeError: nobody caught" for k, _, m in got), got)
        self.assertFalse(any("log line" in m for m in messages), got)
        # the reported error's place and stack
        reported = next(r for r in mine if "reported" in r["message"])
        self.assertEqual(reported["kind"], "uncaught_error")
        child = [r for r in records if r["frame_id"] == frame["frame_id"]]
        self.assertEqual([(r["kind"], r["level"], r["message"]) for r in child],
                         [("console", "error", f"child error 127.0.0.1:{self.server.server_port}")])
        self.assertEqual(child[0]["document_id"], frame["document_id"])
        # one order: seq rises with time
        self.assertEqual([r["seq"] for r in records], list(range(1, len(records) + 1)))
        self.assertEqual([r["time"] for r in records], sorted(r["time"] for r in records))
        # nothing new: nothing more
        self.assertEqual(self.diag(info, cursor=records[-1]["seq"])["entries"], [])

    def test_runtime_reports_and_same_runtime_frame(self):
        # (B252) exceptions the C++ layer reports, and the runtime's uncaught-exception lines once
        # the page silenced console.error; a same-origin frame's console and reports, with its URL
        self.start()
        info = self.ok("runtime.open", {"url": self.base + "diagnative.html"})
        want = ["observer threw", "reaction threw", "silenced timer threw", "listener threw", "silenced script threw", "same timer threw"]
        end = time.monotonic() + 20
        records = []
        while time.monotonic() < end:
            records += self.diag(info, cursor=records[-1]["seq"] if records else 0)["entries"]
            if all(any(w in r["message"] for r in records) for w in want) and any("same warn" in r["message"] for r in records):
                break
            time.sleep(0.2)
        got = [(r["kind"], r.get("level"), r["message"].split("\n")[0], r.get("url")) for r in records]
        for w in want:
            hits = [g for g in got if w in g[2]]
            self.assertEqual(len(hits), 1, (w, got))
            self.assertEqual(hits[0][0], "uncaught_error", hits)
        self.assertIn(("uncaught_error", None, "uncaught exception in a MutationObserver callback: Error: observer threw", None), got)
        self.assertTrue(any(m.startswith("uncaught exception in a custom element callback:") and "reaction threw" in m for _, _, m, _ in got), got)
        self.assertFalse(any("silenced call" in m for _, _, m, _ in got), got)
        same = f"http://localhost:{self.server.server_port}/diagsame.html"
        self.assertIn(("console", "warn", "same warn", same), got)
        self.assertEqual(next(g for g in got if "same timer threw" in g[2])[3], same)
        self.assertTrue(all(r["frame_id"] == "main" for r in records), records)
        self.assertTrue(all(g[3] in (None, same) for g in got), got)

    def test_records_outlive_a_close(self):
        info = self.open()
        self.value(info, "() => { console.error('last words'); return 1; }", "last")
        self.ok("runtime.close", {"runtime_id": info["runtime_id"]})
        after = self.diag(info)
        self.assertEqual([(r["kind"], r["message"]) for r in after["entries"]], [("console", "last words")])
        again = self.ok("runtime.open", {"url": self.base + "second.html"})
        self.assertEqual(self.control("page.diagnostics", {"runtime_id": info["runtime_id"]})["error"]["code"], "runtime_not_found")
        self.assertEqual(self.diag(again)["entries"], [])

    def test_failed_requests(self):
        info = self.open()
        thrown = self.value(info, """async () => {
            const ok = await fetch('/second.html'); await ok.text();
            const missing = await fetch('/missing.json', {method: 'POST', body: 'x'});
            let error = null;
            try { await fetch('http://127.0.0.1:1/refused'); } catch (e) { error = String(e); }
            await new Promise(r => { const img = new Image(); img.onerror = img.onload = r; img.src = '/missing.png'; document.body.append(img); });
            return error; }""", "requests")
        # the page gets Firefox's message, the record the reason too
        self.assertEqual(thrown["value"], "TypeError: NetworkError when attempting to fetch resource.")
        records = [r for r in self.read_all(info)[0] if r["kind"] == "request_failed"]
        got = [(r["resource"], r["method"], r["url"]) for r in records]
        port = self.server.server_port
        self.assertEqual(got, [("fetch", "POST", f"http://localhost:{port}/missing.json"), ("fetch", "GET", "http://127.0.0.1:1/refused"),
                               ("image", "GET", f"http://localhost:{port}/missing.png")], records)
        # (SimpleHTTPRequestHandler answers POST with 501)
        self.assertGreaterEqual(records[0]["status"], 400)
        self.assertRegex(records[1]["error"], r"NetworkError when attempting to fetch resource\. \(.+\)")
        self.assertTrue(all(r["frame_id"] == "main" and r["document_id"] == info["frames"][0]["document_id"] for r in records))

    def test_failed_websockets(self):
        """A WebSocket whose handshake fails is recorded once, whether it ends while the constructor
        waits for it (a refused port) or after it returned (a server that hangs up later, B551)."""
        slow = socket.create_server(("127.0.0.1", 0))
        self.addCleanup(slow.close)
        def hang_up():
            conn, _ = slow.accept()
            time.sleep(0.5)
            conn.close()
        threading.Thread(target=hang_up, daemon=True).start()
        urls = ["ws://127.0.0.1:1/refused", f"ws://127.0.0.1:{slow.getsockname()[1]}/late"]
        info = self.open()
        seen = self.value(info, """async () => {
            const seen = [];
            for (const url of %s) {
                const ws = new WebSocket(url);
                ws.onerror = () => seen.push("error");
                await new Promise(r => ws.onclose = e => { seen.push(e.code); r(); });
            }
            return seen.join(); }""" % json.dumps(urls), "sockets")
        self.assertEqual(seen["value"], "error,1006,error,1006")
        records = [r for r in self.read_all(info)[0] if r["kind"] == "request_failed"]
        self.assertEqual([(r["resource"], r["url"], r["error"]) for r in records],
                         [("websocket", url, "the connection failed") for url in urls], records)

    def test_paging_bounds_and_lost_records(self):
        info = self.open()
        self.value(info, "() => { for (let i = 0; i < 250; i++) console.error('e' + i); }", "250")
        first = self.diag(info)
        self.assertEqual((len(first["entries"]), first["next_cursor"], first["has_more"]), (100, 100, True))
        second = self.diag(info, cursor=first["next_cursor"], limit=100)
        third = self.diag(info, cursor=second["next_cursor"], limit=100)
        self.assertEqual((len(second["entries"]), len(third["entries"]), third["has_more"], third["next_cursor"]), (100, 50, False, 250))
        self.assertEqual([r["message"] for r in first["entries"] + second["entries"] + third["entries"]], [f"e{i}" for i in range(250)])
        self.assertEqual(self.control("page.diagnostics", {"runtime_id": info["runtime_id"], "limit": 101})["error"]["code"], "invalid_request")
        # past the page's own buffer (500) between two reads: the oldest are dropped there, and said so
        self.value(info, "() => { for (let i = 0; i < 700; i++) console.error('f' + i); }", "700")
        after, cursor = self.read_all(info, cursor=250)
        self.assertEqual(after[0]["kind"], "records_dropped", after[:3])
        self.assertEqual(after[0]["count"], 200)
        self.assertEqual([r["message"] for r in after[1:]], [f"f{i}" for i in range(200, 700)])
        self.assertEqual(self.diag(info, cursor=cursor)["page_lost_total"], 200)
        # past the service's ring (1000): a cursor before the oldest kept is told how many it missed
        for n in range(2):
            self.value(info, f"() => {{ for (let i = 0; i < 400; i++) console.error('g{n}-' + i); }}", f"400-{n}")
            self.diag(info, cursor=cursor)
        old = self.diag(info, cursor=0)
        last = self.read_all(info, cursor=cursor)[1]
        self.assertEqual(last, 751 + 800)
        self.assertEqual(old["entries"][0]["seq"], last - 999)
        self.assertEqual((old["missed"], old["evicted_total"]), (last - 1000, last - 1000))
        cursor = last
        # a document replaced before its records were read: how many is said
        self.value(info, "() => { console.error('unread'); }", "unread")
        self.value(info, "() => { location.href = '/second.html'; }", "leave")
        end = time.monotonic() + 30
        while self.ok("page.info", {"runtime_id": info["runtime_id"]})["frames"][0]["document_id"] == info["frames"][0]["document_id"]:
            self.assertLess(time.monotonic(), end)
            time.sleep(0.1)
        lost = self.diag(info, cursor=cursor)["entries"]
        self.assertEqual([(r["kind"], r["count"], r["document_id"]) for r in lost], [("records_lost", 1, info["frames"][0]["document_id"])], lost)


READ_FIXTURES = {
    # (test_mcp_service.py's)
    "read-login.html": """<!doctype html><title>login</title><h1>Sign in <em>now</em></h1><form onsubmit="return false"><label>Email <input type=email required></label>
<label for=p>Password</label><input id=p type=password><button>Go</button> <a href="/forgot">Forgot?</a></form>""",
    "read.html": """<!DOCTYPE html><html><head><title> Read
 me </title><base href="/sub/"><style>.gone { display: none } .unseen { visibility: hidden }</style></head><body>
<h1>Welcome <em>back</em></h1>
<p>See <a id="docs" href="docs?q=a b#top">the
   docs</a> for   more.<br>Second line</p>
<div class="gone">display none <a href="/x">no</a><input name="no1"></div>
<p class="unseen">visibility hidden <button>no</button> <span style="visibility: visible">seen again</span></p>
<details><summary>More</summary><p>closed details</p></details>
<details open><summary>Less</summary><p>open details</p></details>
<svg width="9" height="9"><title>svg title</title><text>drawn</text></svg><my-el>custom</my-el><progress>p</progress>
<script>var notText = 1;</script><noscript>no script</noscript>
<div role="heading" aria-level="3">Sign in</div>
<a href="https://other.example/r"><h2>Result title</h2><span>snippet</span></a>
<a href="/icon"><img alt="Home" src="data:,"></a>
<button id="go">Go <b>now</b></button><button disabled aria-label="Close"></button>
<div role="button" tabindex="0">Fake <input name="nested" value="n"></div>
<input type="submit" value="Send"><input type="submit"><input type="hidden" name="tok" value="hidden-token">
<pre>a
  b</pre>
<table><tr><td>one</td><td>two</td></tr></table>
</body></html>""",
    "read-form.html": """<!DOCTYPE html><html><head><title>form</title></head><body><form>
<label for="user">User name</label><input id="user" name="user" type="email" autocomplete="username" required value="start@example.com" placeholder="you@example.com">
<label>Password <input id="pw" type="password" name="pw" value="attr-SECRET-1" required></label>
<input id="pw2" type="password" aria-label="Again"><input id="shown" type="text" autocomplete="section-a current-password" title="Shown" value="attr-SECRET-2">
<span id="l1">Card</span><span id="l2" style="display:none">number</span><input id="card" aria-labelledby="l1 l2" inputmode="numeric">
<label><input type="checkbox" id="keep" name="keep" checked> Keep me signed in</label>
<label><input type="radio" name="plan" value="a"> Plan A</label><label><input type="radio" name="plan" value="b" id="pb"> Plan B</label>
<label for="country">Country</label><select id="country" name="country"><option value="">Pick one<option value="fr">France<optgroup label="Asia"><option value="tw">Taiwan<option disabled>Closed</optgroup></select>
<select id="many" multiple aria-label="Many"><option selected>x<option>y<option selected>z</select>
<label for="note">Note</label><textarea id="note" aria-required="true">
first
second</textarea>
<fieldset disabled><legend><input id="inlegend"></legend><input id="infieldset"></fieldset>
<input id="ro" readonly value="fixed"><input id="odd" type="nonsense" value="odd"><input type="file" id="file">
<div contenteditable id="editor" aria-label="Editor">rich <b>text</b></div>
<div role="checkbox" aria-checked="true" aria-label="Fancy"></div>
</form></body></html>""",
    "long.html": """<!DOCTYPE html><html><head><title>long</title></head><body><h1>Long</h1><div id="host"></div><pre id="big"></pre><script>
for (let i = 0; i < 700; i++) {
  const p = document.createElement('p');
  p.innerHTML = 'para ' + i + ' <a href="/p' + i + '">link ' + i + '</a> tail ' + i;
  document.getElementById('host').append(p);
}
document.getElementById('big').textContent = Array.from({length: 3000}, (_, i) => 'w' + i + (i % 7 ? ' ' : '\\u{1F600}')).join('');
</script></body></html>""",
    "shadow.html": """<!DOCTYPE html><html><head><title>shadow</title></head><body><div id="h"><span slot="s">slotted</span><i>unslotted</i><b slot="b">Slotted label</b></div><script>
const r = document.getElementById('h').attachShadow({mode: 'open'});
r.innerHTML = '<p>before <slot name="s">fallback</slot> after</p><slot name="none">empty slot</slot><label for="in">Inner</label><input id="in" value="v"><button>Inner button</button><button><slot name="b"></slot></button>';
for (const b of r.querySelectorAll('button')) b.addEventListener('click', () => { window.clicked = (window.clicked || 0) + 1; });
</script></body></html>""",
    "read-frames.html": """<!DOCTYPE html><html><head><title>frames</title></head><body><p>top</p>
<iframe title="Local" src="local.html"></iframe>
<iframe name="far" src="http://127.0.0.1:@PORT@/childform.html"></iframe><p>end</p></body></html>""",
    "local.html": """<!DOCTYPE html><html><head><title>local</title></head><body><p>in local</p><input id="li" aria-label="Local field" value="x">
<input type="password" id="lp" aria-label="Local secret"><a href="next">next</a><iframe srcdoc="<p>innermost</p>"></iframe></body></html>""",
    # frames that share the page's runtime, two deep; every document logs its events in the page's
    "act-frames.html": """<!DOCTYPE html><html><head><title>act</title><style>body{margin:0}</style><script>
window.log = [];
window.watch = (win, name) => {
  for (const type of ['pointerdown', 'mousedown', 'click', 'mouseover', 'mouseout', 'mouseenter', 'mouseleave', 'focus', 'blur', 'keydown', 'input', 'submit'])
    win.addEventListener(type, e => {
      if (e.target.nodeType !== 1 || !e.target.id) return;
      log.push(name + ' ' + type + ' ' + e.target.id);
      if (type === 'click') window.at = {x: e.clientX, y: e.clientY, sx: e.screenX, sy: e.screenY, view: e.view === win, own: e instanceof win.MouseEvent, trusted: e.isTrusted};
    }, true);
};
watch(window, 'top');</script></head><body>
<input id="q" value="ab" style="display:block"><div style="height:1500px"></div>
<iframe id="outer" src="act-outer.html" style="width:400px;height:300px;margin-left:30px;border:7px solid;padding:5px 11px"></iframe>
<div style="height:1500px"></div></body></html>""",
    "act-outer.html": """<!DOCTYPE html><html><head><title>outer</title><style>body{margin:0}</style><script>top.watch(window, 'outer');</script></head><body>
<button id="ob">Outer button</button><input id="oi" aria-label="Outer field">
<iframe id="inner" src="act-inner.html" style="width:360px;height:220px;border:3px solid;display:block"></iframe></body></html>""",
    "act-inner.html": """<!DOCTYPE html><html><head><title>inner</title><style>body{margin:0}</style><script>top.watch(window, 'inner');</script></head><body>
<form id="f" action="act-done.html"><input id="ii" name="v" aria-label="Inner field" value="x"><input type="email" id="em" aria-label="Mail">
<label><input type="checkbox" id="cb"> Check</label><button id="ib">Inner button</button></form>
<div contenteditable id="ed" aria-label="Editor">rich</div><textarea id="ta" aria-label="Area"></textarea><a href="act-done.html" id="il">Inner link</a>
<div style="height:400px"></div><button id="far">Far button</button></body></html>""",
    "act-done.html": """<!DOCTYPE html><html><head><title>done</title></head><body><button id="db">Done button</button></body></html>""",
}
FIXTURES.update(READ_FIXTURES)


class Read(Service):
    """page.read in the real runtime: what it returns, and that no page code runs for it."""
    open, evaluate, value, stats, wait_frame = Evaluate.open, Evaluate.evaluate, Evaluate.value, Evaluate.stats, Evaluate.wait_frame
    act, done, fails = Actions.act, Actions.done, Actions.fails

    def read_raw(self, info, frame="main", **params):
        doc = params.pop("document_id", None) or next(f["document_id"] for f in info["frames"] if f["frame_id"] == frame)
        return self.control("page.read", {"runtime_id": info["runtime_id"], "frame_id": frame, "document_id": doc, **params})

    def read(self, info, **params):
        """One answer of page.read, as a machine with time to spare gives it.

        A call also stops after 300 ms (runtime_control.js READ_MS). A runtime's first read takes most
        of that, so on a busy machine it can end after a few items. Such a call is made again: later
        ones take a few milliseconds. A test of the time limit itself uses read_raw."""
        for _ in range(5):
            out = self.read_raw(info, **params)
            self.assertIn("result", out, out)
            out = out["result"]
            if not self.cut_by_time(out, params.get("max_chars", runtime_control.READ_CHARS)):
                break
        return out

    @staticmethod
    def cut_by_time(out, max_chars):
        """Whether an answer of page.read has more to come but reached neither max_chars nor 500 references"""
        size = len(json.dumps(out["items"], ensure_ascii=False, separators=(",", ":")))
        refs = sum("node_ref" in i or "frame_ref" in i for i in out["items"])
        return out["has_more"] and size < max_chars and refs < 500

    def read_error(self, info, **params):
        out = self.read_raw(info, **params)
        self.assertIn("error", out, out)
        return out["error"]

    def read_all(self, info, **params):
        """Every part of a long page: (items, number of calls)"""
        out = self.read(info, **params)
        items, calls = out["items"], 1
        while out["has_more"]:
            out = self.read(info, cursor=out["next_cursor"], **{k: v for k, v in params.items() if k != "frame_ref"})
            items += out["items"]
            calls += 1
            self.assertLess(calls, 2000)
        self.assertIsNone(out["next_cursor"])
        return items, calls

    @staticmethod
    def joined(items):
        """Text items' texts, each "continued" one appended to the text before it"""
        texts = []
        for item in items:
            if item["type"] != "text":
                continue
            if item.get("continued"):
                texts[-1] += item["text"]
            else:
                texts.append(item["text"])
        return texts

    @staticmethod
    def plain(items):
        """The items without their references"""
        return [{k: v for k, v in item.items() if k not in ("node_ref", "frame_ref")} for item in items]

    @staticmethod
    def field(items, key, value):
        found = [i for i in items if i["type"] == "field" and i.get(key) == value]
        assert len(found) == 1, (key, value, items)
        return found[0]

    def test_text_links_and_buttons(self):
        info = self.open("read.html")
        before = self.value(info, "() => document.documentElement.outerHTML", "b")
        out = self.read(info)
        self.assertEqual((out["runtime_id"], out["frame_id"], out["document_id"]), (info["runtime_id"], "main", info["frames"][0]["document_id"]))
        self.assertEqual((out["url"], out["title"], out["has_more"], out["next_cursor"]), (self.base + "read.html", "Read me", False, None))
        self.assertEqual(self.plain(out["items"]), [
            {"type": "text", "heading": 1, "text": "Welcome back"},
            {"type": "text", "text": "See"},
            {"type": "link", "text": "the docs", "href": self.base + "sub/docs?q=a%20b#top"},
            {"type": "text", "text": "for more.\nSecond line"},
            {"type": "text", "text": "seen again"},
            {"type": "button", "text": "More"},
            {"type": "button", "text": "Less"},
            {"type": "text", "text": "open details"},
            {"type": "text", "text": "drawncustom"},
            {"type": "text", "heading": 3, "text": "Sign in"},
            {"type": "link", "heading": 2, "text": "Result title snippet", "href": "https://other.example/r"},
            {"type": "link", "text": "Home", "href": self.base + "icon"},
            {"type": "button", "text": "Go now"},
            {"type": "button", "text": "Close", "disabled": True},
            {"type": "button", "text": "Fake"},
            {"type": "field", "field": "text", "label": "", "name": "nested", "required": False, "value": "n"},
            {"type": "button", "text": "Send"},
            {"type": "button", "text": "Submit Query"},
            {"type": "text", "text": "a\n  b"},
            {"type": "text", "text": "one"},
            {"type": "text", "text": "two"},
        ])
        # every link, button and field has a reference, and the page is as it was
        self.assertTrue(all(i["type"] == "text" or i["node_ref"].startswith("n-") for i in out["items"]))
        self.assertEqual(self.value(info, "() => document.documentElement.outerHTML", "a"), before)
        # the same node has the same reference the next time
        self.assertEqual(self.read(info)["items"], out["items"])

    def test_form_fields(self):
        info = self.open("read-form.html")
        out = self.read(info)
        items = out["items"]
        self.assertEqual(self.plain([self.field(items, "name", "user")])[0],
                         {"type": "field", "field": "email", "label": "User name", "name": "user", "placeholder": "you@example.com",
                          "autocomplete": "username", "required": True, "value": "start@example.com"})
        pw = self.field(items, "name", "pw")
        self.assertEqual((pw["field"], pw["label"], pw["required"], pw["filled"], "value" in pw), ("password", "Password", True, True, False))
        again = self.field(items, "label", "Again")
        self.assertEqual((again["filled"], "value" in again), (False, False))
        shown = self.field(items, "label", "Shown")
        self.assertEqual((shown["field"], shown["filled"], "value" in shown), ("text", True, False))
        self.assertEqual(self.field(items, "label", "Card number")["value"], "")
        keep = self.field(items, "name", "keep")
        self.assertEqual((keep["label"], keep["checked"], keep["value"]), ("Keep me signed in", True, "on"))
        self.assertEqual([(i["label"], i["value"], i["checked"]) for i in items if i.get("name") == "plan"], [("Plan A", "a", False), ("Plan B", "b", False)])
        country = self.field(items, "name", "country")
        self.assertEqual((country["field"], country["label"], country["value"]), ("select", "Country", ""))
        self.assertEqual(country["options"], [{"text": "Pick one", "value": "", "selected": True}, {"text": "France", "value": "fr"},
                                              {"text": "Taiwan", "value": "tw", "group": "Asia"},
                                              {"text": "Closed", "value": "Closed", "group": "Asia", "disabled": True}])
        many = self.field(items, "label", "Many")
        self.assertEqual((many["multiple"], [o["text"] for o in many["options"] if o.get("selected")]), (True, ["x", "z"]))
        note = self.field(items, "label", "Note")
        self.assertEqual((note["field"], note["value"], note["required"]), ("textarea", "first\nsecond", True))
        self.assertEqual(self.field(items, "value", "fixed")["readonly"], True)
        self.assertEqual(self.field(items, "value", "odd")["field"], "text")
        self.assertNotIn("value", self.field(items, "field", "file"))
        self.assertEqual(self.field(items, "label", "Editor")["value"], "rich text")
        self.assertEqual(self.field(items, "label", "Fancy")["checked"], True)
        unlabelled = [i.get("disabled", False) for i in items if i.get("label") == "" and i["field"] == "text" and i["value"] == ""]
        self.assertEqual(unlabelled, [False, True])   # (in the disabled fieldset's legend, and in the fieldset)

        # the values as script and typing left them, by the references of the first read
        self.done(info, "page.type", "t1", target={"node_ref": self.field(items, "name", "user")["node_ref"]}, text="!")
        self.done(info, "page.type", "t2", target={"node_ref": again["node_ref"]}, text="typed-SECRET-3")
        self.done(info, "page.type", "t3", target={"node_ref": note["node_ref"]}, text=" third")
        self.done(info, "page.click", "c1", target={"node_ref": keep["node_ref"]})
        self.done(info, "page.click", "c2", target={"node_ref": next(i for i in items if i.get("value") == "b")["node_ref"]})
        self.value(info, "() => { document.getElementById('country').value = 'tw'; document.getElementById('pw').value = ''; "
                         "document.getElementById('shown').value = 'script-SECRET-4'; }", "set")
        raw = self.read_raw(info)
        items = raw["result"]["items"]
        self.assertEqual(self.field(items, "name", "user")["value"], "start@example.com!")
        self.assertEqual(self.field(items, "label", "Note")["value"], "first\nsecond third")
        self.assertEqual(self.field(items, "name", "keep")["checked"], False)
        self.assertEqual([i["checked"] for i in items if i.get("name") == "plan"], [False, True])
        country = self.field(items, "name", "country")
        self.assertEqual((country["value"], [o["text"] for o in country["options"] if o.get("selected")]), ("tw", ["Taiwan"]))
        self.assertEqual((self.field(items, "name", "pw")["filled"], self.field(items, "label", "Again")["filled"]), (False, True))
        # no password anywhere in either answer
        for text in (json.dumps(out), json.dumps(raw)):
            self.assertNotIn("SECRET", text)
        # (a field the page turns into a text input is still one: its autocomplete says so)
        self.assertEqual(self.field(items, "label", "Shown")["filled"], True)

    def test_click_by_reference(self):
        info = self.open("read.html")
        self.value(info, "() => { window.log = []; for (const el of document.querySelectorAll('a, button')) el.addEventListener('click', e => { e.preventDefault(); log.push(el.textContent.trim()); }); }", "l")
        items = self.read(info)["items"]
        for n, text in enumerate(("Go now", "the docs")):
            self.done(info, "page.click", f"c{n}", target={"node_ref": next(i for i in items if i.get("text") == text)["node_ref"]})
        self.assertEqual(self.value(info, "() => log", "r")["value"], ["Go now", "the\n   docs"])

    def test_text_cut_between_parts(self):
        """Where a part ends inside a text, between words or in one, the next part's "continued"
        item appends to it exactly: spaces, line breaks, headings and preformatted text"""
        info = self.open("long.html")
        self.value(info, "() => { const words = n => Array.from({length: n}, (_, i) => 'w'.repeat(1 + i % 7)).join(' '); "
                         "document.body.innerHTML = '<h2>' + words(300) + '</h2><p>' + words(200) + ' <b>bold</b> <i> </i>' + words(100) "
                         "+ '<br>' + words(100) + '</p><p>next</p><pre>' + ('a  b\\n\\n').repeat(400) + 'end</pre><div>' + 'x '.repeat(900) "
                         "+ '</div>'; }", "cut")
        whole = self.joined(self.read_all(info, max_chars=200000)[0])
        self.assertEqual([len(t) > 3 for t in whole], [True, True, True, True, True])
        for max_chars in range(500, 532):
            items, calls = self.read_all(info, max_chars=max_chars)
            self.assertGreater(calls, 5)
            self.assertTrue(any(i.get("continued") for i in items))
            self.assertEqual(self.joined(items), whole, max_chars)

    def test_long_page_and_cursors(self):
        info = self.open("long.html")
        whole, calls = self.read_all(info, max_chars=200000)
        self.assertEqual(calls, 2)   # (700 links: at most 500 references a call)
        self.assertEqual([i["text"] for i in whole if i["type"] == "link"], [f"link {n}" for n in range(700)])
        self.assertEqual([i["text"] for i in whole if i["type"] == "text"][:4], ["Long", "para 0", "tail 0", "para 1"])
        big = "".join(f"w{i}" + (" " if i % 7 else "\U0001F600") for i in range(3000))
        self.assertEqual(whole[-1]["text"], big.rstrip())
        # in small parts: the same content, each part near its bound
        out = self.read(info, max_chars=1000)
        self.assertLess(len(json.dumps(out["items"])), 2000)
        parts, calls = self.read_all(info, max_chars=1000)
        self.assertGreater(calls, 50)
        links = [i for i in parts if i["type"] == "link"]
        self.assertEqual([i["href"] for i in links], [i["href"] for i in whole if i["type"] == "link"])
        after = parts[parts.index(links[-1]) + 1:]
        self.assertEqual(after[0]["text"], "tail 699")
        self.assertEqual(self.joined(after)[1], big.rstrip())
        # (a call gives at most 500 references of the 1024 kept: those of the latest are good)
        last = self.read(info, cursor=self.read(info, max_chars=200000)["next_cursor"], max_chars=200000)["items"]
        for n, item in enumerate(i for i in (last[0], last[-3]) if i["type"] == "link"):
            self.assertEqual(self.value(info, "(a, context) => context.node(a.ref).localName", f"n{n}", {"ref": item["node_ref"]})["value"], "a")
        # a cursor can be used again, and goes stale when its place leaves the page
        first = self.read(info, max_chars=1000)
        a, b = (self.read(info, cursor=first["next_cursor"], max_chars=1000) for _ in range(2))
        self.assertEqual(a["items"], b["items"])
        self.value(info, "() => { document.getElementById('host').firstChild.remove(); }", "other")
        self.assertEqual(self.read(info, cursor=first["next_cursor"], max_chars=1000)["items"], a["items"])
        self.value(info, "() => { document.getElementById('host').replaceChildren(); }", "gone")
        error = self.read_error(info, cursor=first["next_cursor"])
        self.assertEqual((error["code"], error["execution_state"]), ("stale_cursor", "not_started"))
        self.assertEqual(self.read_error(info, cursor="c-999")["code"], "stale_cursor")

    def test_bounds_of_one_item(self):
        """Long values, addresses and choices are cut and say so; eight cursors are kept"""
        info = self.open("second.html")
        self.value(info, """() => { document.body.innerHTML = '<textarea aria-label="t"></textarea><select aria-label="s">' + Array.from({length: 1200},
                (_, i) => '<option value=' + i + (i === 1100 ? ' selected' : '') + '>o' + i).join('') + '</select><a>x</a><input type="email" aria-label="e">';
            document.querySelector('textarea').value = 'v'.repeat(30000);
            document.querySelector('a').href = '/' + 'u'.repeat(5000); }""", "make")
        text, select, link, email = [i for i in self.read(info, max_chars=200000)["items"]]
        self.assertEqual((len(text["value"]), text["value_truncated"]), (20000, True))
        self.assertEqual((len(select["options"]), select["options_omitted"], select["value"]), (1000, 200, "1100"))
        self.assertEqual((len(link["href"]), link["href_truncated"]), (4096, True))
        # an email field shows its caret to nobody, and is typed into all the same
        for n in range(2):
            self.done(info, "page.type", f"e{n}", target={"node_ref": email["node_ref"]}, text="a@b")
        self.done(info, "page.key", "back", target={"node_ref": email["node_ref"]}, key="Backspace")
        self.assertEqual(self.field(self.read(info, max_chars=200000)["items"], "label", "e")["value"], "a@ba@")
        cursors = [self.read(info, max_chars=500)["next_cursor"] for _ in range(9)]
        self.assertEqual(self.read_error(info, cursor=cursors[0])["code"], "stale_cursor")
        self.assertTrue(self.read(info, cursor=cursors[1], max_chars=500)["items"])

    def test_shadow_trees(self):
        info = self.open("shadow.html")
        items = self.read(info)["items"]
        self.assertEqual(self.plain(items), [
            {"type": "text", "text": "before slotted after"}, {"type": "text", "text": "empty slotInner"},
            {"type": "field", "field": "text", "label": "Inner", "required": False, "value": "v"},
            {"type": "button", "text": "Inner button"}, {"type": "button", "text": "Slotted label"}])
        # their references work as the document's own do
        for n, text in enumerate(("Inner button", "Slotted label")):
            self.done(info, "page.click", f"c{n}", target={"node_ref": next(i for i in items if i.get("text") == text)["node_ref"]})
        self.assertEqual(self.value(info, "() => clicked", "clicked")["value"], 2)
        field = self.field(items, "label", "Inner")
        self.done(info, "page.type", "t", target={"node_ref": field["node_ref"]}, text="!")
        self.assertEqual(self.field(self.read(info)["items"], "label", "Inner")["value"], "v!")

    def test_frames(self):
        self.start()
        info = self.ok("runtime.open", {"url": self.base + "read-frames.html"})
        info, frame = self.wait_frame(info["runtime_id"])
        items = self.read(info)["items"]
        self.assertEqual([i["type"] for i in items], ["text", "frame", "frame", "text"])
        local, far = items[1:3]
        self.assertEqual({k: v for k, v in local.items() if k != "frame_ref"}, {"type": "frame", "name": "Local", "url": self.base + "local.html"})
        self.assertEqual(far, {"type": "frame", "name": "far", "frame_id": frame["frame_id"], "document_id": frame["document_id"],
                               "url": f"http://127.0.0.1:{self.server.server_port}/childform.html"})
        # a frame with its own frame_id is read with it
        child = self.read(info, frame=far["frame_id"], document_id=far["document_id"])
        self.assertEqual((child["frame_id"], child["url"]), (far["frame_id"], far["url"]))
        self.assertEqual(self.field(child["items"], "value", "in")["field"], "text")
        # one without is read by its frame_ref: passwords kept back the same
        self.value(info, "() => { const d = frames[0].document; d.getElementById('li').value = 'set'; d.getElementById('lp').value = 'SECRET'; }", "s")
        inside = self.read(info, frame_ref=local["frame_ref"])
        self.assertEqual((inside["frame_id"], inside["url"], inside["title"]), ("main", self.base + "local.html", "local"))
        self.assertEqual(self.plain(inside["items"]), [
            {"type": "text", "text": "in local"},
            {"type": "field", "field": "text", "label": "Local field", "required": False, "value": "set"},
            {"type": "field", "field": "password", "label": "Local secret", "required": False, "filled": True},
            {"type": "link", "text": "next", "href": self.base + "next"}, {"type": "frame", "url": "about:srcdoc"}])
        self.assertEqual([i["type"] for i in inside["items"] if "node_ref" in i], ["field", "field", "link"])
        nested = self.read(info, frame_ref=inside["items"][-1]["frame_ref"])
        self.assertEqual(self.plain(nested["items"]), [{"type": "text", "text": "innermost"}])
        self.assertEqual(self.read_error(info, frame_ref="n-999")["code"], "stale_node")
        # a reference to something that is no frame
        ref = self.value(info, "(a, context) => context.ref(document.body)", "ref")["value"]
        self.assertEqual(self.read_error(info, frame_ref=ref)["code"], "frame_not_found")

    # ---- acting inside frames without a frame_id ----

    def open_frames(self):
        """act-frames.html, and its items, the outer frame's and the inner one's"""
        self.start()
        info = self.ok("runtime.open", {"url": self.base + "act-frames.html"})
        self.wait_value(info, "() => !!frames[0]?.frames[0]?.document.getElementById('il')")
        self.assertEqual(len(info["frames"]), 1)
        return (info, *self.read_frames(info))

    def wait_value(self, info, script, timeout=15):
        end = time.monotonic() + timeout
        self.waits = getattr(self, "waits", 0)
        while time.monotonic() < end:
            self.waits += 1
            if self.value(info, script, f"wait{self.waits}")["value"]:
                return
            time.sleep(0.05)
        self.fail("never true: " + script)

    def read_frames(self, info):
        out = [self.read(info)["items"]]
        for _ in range(2):
            out.append(self.read(info, frame_ref=next(i for i in out[-1] if i["type"] == "frame")["frame_ref"])["items"])
        return out

    @staticmethod
    def ref(items, name):
        return {"node_ref": next(i for i in items if name in (i.get("label"), i.get("text")))["node_ref"]}

    def js(self, info, script):
        self.scripts = getattr(self, "scripts", 0) + 1
        out = self.value(info, script, f"js{self.scripts}")
        return out.get("value")

    def test_click_in_frames(self):
        info, top, outer, inner = self.open_frames()
        # two frames deep, in a frame below the page's viewport: the page scrolls
        out = self.done(info, "page.click", "ib", target=self.ref(inner, "Check"))
        self.assertEqual((out["target"]["element"], out["target"]["checked"]), ("input#cb", True))
        at, want = self.js(info, """() => {
            const o = document.getElementById('outer').getBoundingClientRect(), i = frames[0].document.getElementById('inner').getBoundingClientRect();
            const r = frames[0][0].document.getElementById('cb').getBoundingClientRect(), x = r.x + r.width / 2, y = r.y + r.height / 2;
            const sx = o.x + 7 + 11 + i.x + 3 + x, sy = o.y + 7 + 5 + i.y + 3 + y;
            return [at, {x, y, sx, sy, view: true, own: true, trusted: true, scrolled: scrollY > 0,
                         hit: document.elementFromPoint(sx, sy).id, inside: sy > 0 && sy < innerHeight}]; }""")
        self.assertEqual((want.pop("scrolled"), want.pop("hit"), want.pop("inside")), (True, "outer", True))
        for key in ("x", "y", "sx", "sy"):
            self.assertAlmostEqual(at.pop(key), want.pop(key), delta=0.6)
        self.assertEqual(at, want)
        # each document sees the pointer arrive at its frame element, then the target's
        log = self.js(info, "() => log.splice(0)")
        self.assertEqual([e for e in log if "mouseover" in e], ["top mouseover outer", "outer mouseover inner", "inner mouseover cb"])
        self.assertEqual([e for e in log if "click" in e or "down" in e], ["inner pointerdown cb", "inner mousedown cb", "inner click cb"])
        # out of the inner frame, into the outer one's own content
        out = self.done(info, "page.click", "ob", target=self.ref(outer, "Outer button"))
        self.assertEqual(out["target"]["element"], "button#ob")
        log = self.js(info, "() => log.splice(0)")
        self.assertEqual([e for e in log if "mouseout" in e or "mouseover" in e], ["inner mouseout cb", "outer mouseout inner", "outer mouseover ob"])
        self.assertEqual(log[-1], "outer click ob")
        # and back to the page
        self.done(info, "page.click", "q", target={"selector": "#q"})
        log = self.js(info, "() => log.splice(0)")
        self.assertEqual([e for e in log if "mouseout" in e or "mouseover" in e], ["outer mouseout ob", "top mouseout outer", "top mouseover q"])
        self.assertEqual(log[-1], "top click q")

    def test_type_and_focus_in_frames(self):
        info, top, outer, inner = self.open_frames()
        active = "() => [document, frames[0].document, frames[0][0].document].map(d => d.activeElement.id || d.activeElement.localName)"
        self.done(info, "page.click", "q", target={"selector": "#q"})
        self.js(info, "() => { log.length = 0; }")
        out = self.done(info, "page.type", "ii", target=self.ref(inner, "Inner field"), text="yz")
        self.assertEqual((out["typed"], out["focused"]["element"], out["focused"]["value"]), (2, "input#ii", "xyz"))
        self.assertEqual(self.js(info, active), ["outer", "inner", "ii"])
        self.assertEqual(self.js(info, "() => log.splice(0)"), ["top blur q", "inner focus ii"] + ["inner keydown ii", "inner input ii"] * 2)
        # a key without a target goes where the focus is
        out = self.done(info, "page.key", "k", key="Backspace")
        self.assertEqual((out["target"]["element"], out["target"]["value"]), ("input#ii", "xy"))
        for name, element, text in (("Mail", "input#em", "a@b.example"), ("Editor", "div#ed", "!"), ("Area", "textarea#ta", "one\ntwo")):
            out = self.done(info, "page.type", "t" + name, target=self.ref(inner, name), text=text)
            self.assertEqual(out["target"]["element"], element)
        self.assertEqual(self.js(info, "() => ['em', 'ta'].map(i => frames[0][0].document.getElementById(i).value).concat(frames[0][0].document.getElementById('ed').textContent)"),
                         ["a@b.example", "one\ntwo", "rich!"])
        # out one level, then to the page: the field left gets its blur, once
        self.js(info, "() => { log.length = 0; }")
        self.done(info, "page.type", "oi", target=self.ref(outer, "Outer field"), text="o")
        self.assertEqual(self.js(info, active), ["outer", "oi", "body"])
        self.done(info, "page.type", "q2", target={"selector": "#q"}, text="c")
        self.assertEqual(self.js(info, active)[0], "q")
        self.assertEqual([e for e in self.js(info, "() => log.splice(0)") if "focus" in e or "blur" in e],
                         ["inner blur ta", "outer focus oi", "outer blur oi", "top focus q"])
        self.assertEqual(self.js(info, "() => document.getElementById('q').value"), "abc")
        # the focus taken away by the page between two keys, to another document
        self.js(info, "() => { frames[0][0].document.getElementById('ii').addEventListener('input', () => document.getElementById('q').focus(), {once: true}); }")
        error = self.fails(info, "page.type", "lost", target=self.ref(inner, "Inner field"), text="12")
        self.assertEqual((error["code"], error["execution_state"]), ("focus_lost", "started"))

    def test_covered_and_hidden_frames(self):
        info, top, outer, inner = self.open_frames()
        target = self.ref(inner, "Inner button")
        # something of the page's over the frame, only where the target is
        self.done(info, "page.click", "ok", target=self.ref(inner, "Check"))
        self.js(info, """() => { const c = document.createElement('div'); c.id = 'cover'; c.style.cssText = 'position:fixed;inset:0;z-index:9'; document.body.append(c); log.length = 0; }""")
        error = self.fails(info, "page.click", "cov", target=target)
        self.assertEqual((error["code"], error["execution_state"]), ("target_obscured", "not_started"))
        self.assertIn("div#cover", error["message"])
        self.js(info, "() => { document.getElementById('cover').style.pointerEvents = 'none'; frames[0].document.getElementById('inner').style.visibility = 'hidden'; }")
        self.assertEqual(self.fails(info, "page.click", "hid", target=target)["code"], "target_not_visible")
        self.js(info, "() => { frames[0].document.getElementById('inner').style.visibility = ''; document.getElementById('outer').style.display = 'none'; }")
        self.assertEqual(self.fails(info, "page.click", "none", target=target)["code"], "target_not_visible")
        self.assertEqual(self.js(info, "() => log"), [])

    def test_target_below_its_frames_edge(self):
        """The runtime does not scroll a frame's document (GAPS B236): refused before any event"""
        info, top, outer, inner = self.open_frames()
        self.js(info, "() => { log.length = 0; }")
        error = self.fails(info, "page.click", "far", target=self.ref(inner, "Far button"))
        self.assertEqual((error["code"], error["execution_state"]), ("target_not_visible", "not_started"))
        self.assertEqual(self.js(info, "() => log"), [])

    def test_large_and_scaled_frames(self):
        info, top, outer, inner = self.open_frames()
        # a frame taller than the page's viewport: its middle in view is not enough
        self.js(info, "() => { const s = document.getElementById('outer').style; s.height = '4000px'; s.transformOrigin = '0 0'; }")
        self.assertEqual(self.done(info, "page.click", "ob", target=self.ref(outer, "Outer button"))["target"]["element"], "button#ob")
        self.assertEqual(self.done(info, "page.click", "cb", target=self.ref(inner, "Check"))["target"]["checked"], True)
        self.js(info, "() => { const s = document.getElementById('outer').style; s.height = '300px'; s.transform = 'scale(0.5)'; }")
        self.done(info, "page.click", "half", target=self.ref(outer, "Outer button"))
        got = self.js(info, """() => { const o = document.getElementById('outer').getBoundingClientRect(), b = frames[0].document.getElementById('ob').getBoundingClientRect();
            return [at.sx - (o.x + (7 + 11 + b.x + b.width / 2) / 2), at.sy - (o.y + (7 + 5 + b.y + b.height / 2) / 2), o.width]; }""")
        # (the mouse is at the whole pixel that the button's middle is in; the page may be scrolled to a part of one)
        for part in got[:2]:
            self.assertGreater(part, -1.001)
            self.assertLess(part, 0.001)
        self.assertAlmostEqual(got[2], (400 + 14 + 22) / 2, delta=1)

    def test_replaced_frame_documents(self):
        info, top, outer, inner = self.open_frames()
        frame_ref = next(i for i in outer if i["type"] == "frame")["frame_ref"]
        cursor = self.read(info, frame_ref=frame_ref, max_chars=500)["next_cursor"]
        self.assertIsNotNone(cursor)
        # the inner frame follows its own link: the page stays, the old document's references end
        self.done(info, "page.click", "link", target=self.ref(inner, "Inner link"))
        self.wait_value(info, "() => frames[0][0].document.title === 'done'")
        for tool, params in (("page.click", {}), ("page.type", {"text": "a"}), ("page.key", {"key": "a"})):
            error = self.fails(info, tool, "old" + tool, target=self.ref(inner, "Inner field"), **params)
            self.assertEqual((error["code"], error["execution_state"]), ("stale_node", "not_started"))
        self.assertEqual(self.read_error(info, cursor=cursor)["code"], "stale_cursor")
        done = self.read(info, frame_ref=frame_ref)
        self.assertEqual(done["title"], "done")
        self.assertEqual(self.done(info, "page.click", "db", target=self.ref(done["items"], "Done button"))["target"]["element"], "button#db")
        # the outer one replaced: what was in the frame inside it is gone too
        self.js(info, "() => { frames[0].location.href = 'act-inner.html'; }")
        self.wait_value(info, "() => frames[0].document.title === 'inner'")
        for n, target in enumerate((self.ref(outer, "Outer button"), self.ref(done["items"], "Done button"))):
            self.assertEqual(self.fails(info, "page.click", f"gone{n}", target=target)["code"], "stale_node")
        self.assertEqual(self.read_error(info, frame_ref=frame_ref)["code"], "stale_node")
        # the frame removed
        items = self.read(info, frame_ref=next(i for i in top if i["type"] == "frame")["frame_ref"])["items"]
        self.js(info, "() => { document.getElementById('outer').remove(); }")
        self.assertEqual(self.fails(info, "page.click", "removed", target=self.ref(items, "Inner button"))["code"], "stale_node")
        self.assertEqual(self.done(info, "page.click", "still", target={"selector": "#q"})["target"]["element"], "input#q")

    def test_frame_gone_during_an_action(self):
        info, top, outer, inner = self.open_frames()
        self.js(info, "() => { frames[0][0].document.getElementById('ii').addEventListener('input', () => frames[0].document.getElementById('inner').remove(), {once: true}); }")
        error = self.fails(info, "page.type", "gone", target=self.ref(inner, "Inner field"), text="123")
        self.assertEqual((error["code"], error["execution_state"]), ("stale_node", "started"))
        self.js(info, "() => { frames[0].document.getElementById('ob').addEventListener('pointerup', () => document.getElementById('outer').remove()); }")
        out = self.act(info, "page.click", "up", target=self.ref(outer, "Outer button"))
        self.assertTrue("result" in out or out["error"]["code"] == "stale_node", out)
        self.assertEqual(self.done(info, "page.click", "still", target={"selector": "#q"})["target"]["element"], "input#q")

    def test_submit_in_a_frame(self):
        info, top, outer, inner = self.open_frames()
        self.done(info, "page.type", "enter", target=self.ref(inner, "Inner field"), text="1\n")
        self.wait_value(info, "() => frames[0][0].document.title === 'done'")
        self.assertEqual(self.js(info, "() => [frames[0][0].location.search, document.title]"), ["?v=x1", "act"])

    def test_frame_tampering(self):
        """A frame whose scripts replaced what an action uses (the runtime's own focus code still asks some of it)"""
        info, top, outer, inner = self.open_frames()
        self.js(info, """() => { const w = frames[0][0];
            const lie = (o, k) => { const d = Object.getOwnPropertyDescriptor(o, k), f = function () { return null; };
                Object.defineProperty(o, k, 'value' in d ? {value: f, configurable: true, writable: true} : {get: f, set: f, configurable: true}); };
            lie(w.HTMLElement.prototype, 'focus'); lie(w.Document.prototype, 'activeElement'); lie(w.Document.prototype, 'elementFromPoint');
            lie(w.Element.prototype, 'getBoundingClientRect'); lie(w.EventTarget.prototype, 'dispatchEvent');
            w.focus = () => {}; }""")
        out = self.done(info, "page.type", "t", target=self.ref(inner, "Inner field"), text="y")
        self.assertEqual(out["focused"]["value"], "xy")
        self.assertEqual(self.done(info, "page.click", "c", target=self.ref(inner, "Check"))["target"]["checked"], True)

    def test_identity_and_retention(self):
        info = self.open("read.html")
        doc = info["frames"][0]["document_id"]
        self.value(info, "() => 1", "kept")
        for _ in range(40):
            self.read(info, max_chars=500)
        # reads are not kept, and push nothing out
        self.assertEqual(self.ok("operation.status", {"operation_id": "kept"})["state"], "done")
        cursor = self.read(info, max_chars=500)["next_cursor"]
        self.assertIsNotNone(cursor)
        for bad in ({"cursor": cursor, "frame_ref": "n-1"}, {"max_chars": 10}, {"max_chars": "all"}, {"cursor": 5}):
            self.assertEqual(self.read_error(info, **bad)["code"], "invalid_request", bad)
        self.assertEqual(self.read_error(info, document_id="d-other")["code"], "stale_document")
        self.assertEqual(self.read_error(dict(info, runtime_id="r-other"))["code"], "runtime_not_found")
        self.assertEqual(self.read_error(info, frame="f-other", document_id=doc)["code"], "frame_not_found")
        moved = self.done(info, "page.navigate", "nav", action="goto", url=self.base + "read-form.html")
        self.assertEqual(self.read_error(info)["code"], "stale_document")
        self.assertEqual(self.read(info, document_id=moved["document_id"])["title"], "form")
        # a cursor is its document's
        self.assertEqual(self.read_error(info, document_id=moved["document_id"], cursor=cursor)["code"], "stale_cursor")

    # Every function, getter and setter the page can reach, replaced by one that notes a call made
    # under the reader (its stack names runtime_control.js's read) and answers as the original does,
    # or, for the DOM's (`lie`), with nonsense.
    TRAPS = """({lie}) => {
        const own = Reflect.ownKeys, desc = Reflect.getOwnPropertyDescriptor, define = Reflect.defineProperty, call = Reflect.apply;
        const proto = Reflect.getPrototypeOf, construct = Reflect.construct, stackOf = desc(Error.prototype, 'stack').get, Err = Error;
        const has = String.prototype.includes, seen = new Set(), add = Set.prototype.add, known = Set.prototype.has;
        const hits = {__proto__: null}; let total = 0, traps = 0, calls = 0, busy = false;
        const note = name => {
            if (busy) return false;
            busy = true;
            calls++;
            const reading = call(has, call(stackOf, new Err(), []), ['read@']);
            if (reading) { hits[name] = (hits[name] || 0) + 1; total++; }
            busy = false;
            return reading;
        };
        const wrap = (f, name, dom) => new Proxy(f, {__proto__: null,
            apply(t, self, args) { return note(name) || (dom && lie) ? (dom && lie ? 'LIE' : call(t, self, args)) : call(t, self, args); },
            construct(t, args, n) { note('new ' + name); return construct(t, args, n === undefined ? t : n); }});
        const skip = {__proto__: null, Function: 1, Object: 1, __mrtControl: 1, __mrt: 1};
        const visit = (o, path, depth) => {
            if (o === null || (typeof o !== 'object' && typeof o !== 'function') || call(known, seen, [o])) return;
            call(add, seen, [o]);
            const dom = /^(Node|Element|HTML\\w*|Document|ShadowRoot|CharacterData|Text|NodeList|CSSStyle\\w*)\\.prototype$/.test(path);
            const keys = own(o);
            for (let i = 0; i < keys.length; i++) {
                const k = keys[i], name = path + '.' + String(k);
                if (depth === 0 && (typeof k !== 'string' || k in skip)) continue;
                const d = desc(o, k);
                if (!d) continue;
                if (depth < 2 && 'value' in d && (k === 'prototype' || depth === 0)) visit(d.value, depth === 0 ? String(k) : name, depth + 1);
                if (!d.configurable || k === 'constructor') continue;
                const next = {__proto__: null, configurable: true, enumerable: d.enumerable};
                if ('value' in d) {
                    if (typeof d.value !== 'function') continue;
                    if (depth === 0 && d.value.prototype) continue;   // (an interface: its prototype is trapped)
                    next.value = wrap(d.value, name, dom); next.writable = true;
                } else {
                    if (d.get) next.get = wrap(d.get, 'get ' + name, dom);
                    if (d.set) next.set = wrap(d.set, 'set ' + name, false);
                }
                if (define(o, k, next)) traps++;
            }
        };
        visit(globalThis, 'window', 0);
        // what a lookup that misses, or a store to a new index, would reach
        for (const [o, name] of [[Object.prototype, 'Object.prototype'], [Array.prototype, 'Array.prototype'], [String.prototype, 'String.prototype']])
            for (const k of ['0', '1', '2', 'cursor', 'heading', 'node', 'frame', 'list', 'kid', 'toJSON', 'value', 'get', 'pre', 'block', 'maxChars', 'frame_ref', 'length2'])
                define(o, k, {__proto__: null, configurable: true, get() { note('get ' + name + '.' + k); return undefined; },
                              set(v) { note('set ' + name + '.' + k); define(this, k, {__proto__: null, value: v, writable: true, enumerable: true, configurable: true}); }});
        globalThis.trapReport = () => ({__proto__: null, total, traps, calls, hits: JSON.stringify(hits)});
    }"""

    def test_no_page_code_runs(self):
        for page in ("read-form.html", "read.html", "shadow.html"):
            info = self.open(page)
            if page == "read-form.html":
                self.value(info, "() => { document.getElementById('user').value = 'set'; document.getElementById('pw').value = 'SECRET'; "
                                 "document.getElementById('note').value = 'n1'; document.getElementById('country').value = 'fr'; document.getElementById('keep').checked = false; }", "set")
            before = self.read(info)
            # (`note` must see the reader: its functions are on the stack under the name read)
            self.value(info, self.TRAPS, "trap", {"lie": False})
            after = self.read(info)
            part = self.read(info, max_chars=500)
            if part["has_more"]:
                self.read(info, cursor=part["next_cursor"])
            report = self.value(info, "() => { const r = trapReport(); return {total: r.total, traps: r.traps, calls: r.calls, hits: r.hits}; }", "report")["value"]
            self.assertGreater(report["traps"], 2000)
            self.assertGreater(report["calls"], 0)
            self.assertEqual((report["total"], report["hits"]), (0, "{}"), page)
            self.assertEqual(after, before)
            self.assertNotIn("SECRET", json.dumps(after))

    def test_no_built_in_is_looked_up(self):
        """The built-ins alone replaced, on pages whose elements no script has touched: the runtime
        makes an element's interface when it is first needed, and must not need the page's built-ins"""
        for page in ("read-form.html", "read.html", "shadow.html", "read-frames.html"):
            self.start()
            info = self.ok("runtime.open", {"url": self.base + page})
            if page == "read-frames.html":
                info, _ = self.wait_frame(info["runtime_id"])
            self.value(info, """({frames}) => {
                const stack = Object.getOwnPropertyDescriptor(Error.prototype, 'stack').get, includes = String.prototype.includes;
                const {apply, defineProperty, getOwnPropertyDescriptor, ownKeys} = Reflect, Err = Error, P = Proxy;
                const seen = window.seen = {__proto__: null, calls: 0};
                let busy = false;
                for (const w of frames ? [window, window[0]] : [window])
                    for (const n of ['Object', 'Array', 'String', 'Number', 'RegExp', 'Map', 'Set', 'WeakMap', 'WeakSet', 'Function', 'Promise', 'Symbol', 'Reflect', 'Math', 'JSON', 'Iterator', 'Date'])
                        for (const o of [w[n], w[n].prototype]) for (const k of o ? ownKeys(o) : []) {
                            const d = getOwnPropertyDescriptor(o, k);
                            if (!d.configurable || k === 'constructor') continue;
                            for (const f of ['value', 'get', 'set']) if (typeof d[f] === 'function') {
                                const name = n + '.' + String(k);
                                d[f] = new P(d[f], {__proto__: null, apply(t, self, a) {
                                    if (!busy) {
                                        busy = true;
                                        seen.calls++;
                                        if (apply(includes, apply(stack, new Err(), []), ['read@'])) seen[name] = (seen[name] || 0) + 1;
                                        busy = false;
                                    }
                                    return apply(t, self, a);
                                }});
                            }
                            defineProperty(o, k, d);
                        }
            }""", "trap", {"frames": page == "read-frames.html"})
            out = self.read(info)
            for item in out["items"]:
                if "frame_ref" in item:
                    self.assertTrue(self.read(info, frame_ref=item["frame_ref"])["items"])
            seen = self.value(info, "() => { const {calls, ...rest} = seen; return {calls, rest: JSON.stringify(rest)}; }", "seen")["value"]
            self.assertGreater(seen["calls"], 0)
            self.assertEqual(seen["rest"], "{}", page)

    def test_numbers_in_the_language_of_the_document(self):
        """page.read tries the language around a number input, then its document's, as the value getter
        does (task 84bdb, B584)"""
        info = self.open("second.html")
        make = """content => { const meta = document.createElement('meta'); meta.httpEquiv = 'content-language'; meta.content = content;
            document.head.append(meta); document.body.innerHTML = '<input type=number name=a value="1,5"><input type=number name=b lang=en value="1,5">';
            return [...document.querySelectorAll('input')].map(i => i.value); }"""
        for i, (content, value) in enumerate((("en", ""), ("de", "1.5"), ("de, fr", ""), ("de_DE", "1.5"), ("de-DE, en", "1.5"))):
            self.assertEqual(self.value(info, make, f"m{i}", args=[content])["value"], [value] * 2, content)
            self.assertEqual([item["value"] for item in self.read(info)["items"]], [value] * 2, content)

    def test_default_values_are_sanitized(self):
        """An input nobody has set reads as its value getter gives it, not as its value attribute is
        written, also when the page has replaced what that getter runs (task bb2b7, B525)"""
        info = self.open("second.html")
        cases = [[kind, value, lang, more] for kind, values in {
            "number": ["bad", "", "5", "1.50", "1.", "1,5", "-1,50", "1,000", "1e3", "\u0661\u066b\u0665", "\uff11", "--1", "12345678901234567890."],
            "date": ["bad", "2024-02-29", "2023-02-29", " 2024-01-01"],
            "time": ["bad", "12:30", "24:00", "12:30:00"],
            "datetime-local": ["bad", "2024-02-29 12:30", "2024-02-29T12:00", "2024-02-29T12:30:00.0", "2024-02-29T12:30:45.50"],
            "email": [" a@b , c@d ", "a@b"], "url": [" https://a.example/ "], "text": [" a\nb "], "month": ["bad"], "week": ["bad"],
            "color": ["", "bad", "RED", "#ABCDEF", "buttonface"],
        }.items() for value in values for lang in (["", "de", "ja", "ar-EG", "x"] if kind == "number" else [""])
            for more in (["", "multiple"] if kind == "email" else ["", "alpha"] if kind == "color" else [""])]
        # a range: its value attribute, the others it has, and those then changed (task 6d5f5, B575)
        ranges = [[value, start, {}] for value in (None, "", "bad", "500", "-5", "50.50", "1e1", "33.3", "-0", "1e-7", "1e400")
                  for start in ({}, {"min": "0.1", "max": "0.9", "step": "0.1"}, {"min": "-1", "max": "1", "step": "any"}, {"step": "ANY"}, {"step": "0"},
                                {"min": "10", "max": "5"}, {"min": "1e-7", "max": "3e-7", "step": "1e-7"}, {"max": "1e21", "step": "7"}, {"min": "x", "max": "y", "step": "z"})]
        ranges += [[None, {}, {"min": "60"}], [None, {"min": "60"}, {"min": "0"}], ["70", {}, {"max": "20"}], ["33", {}, {"step": "10"}], ["bad", {"max": "10"}, {"max": "100"}]]
        # (the page is dark while the inputs are made, and light when they are read: a color keeps the scheme, task 52bdd0a0)
        expected = self.value(info, """([cases, ranges]) => {
            document.head.insertAdjacentHTML('beforeend', '<meta name=color-scheme content=dark>');
            document.body.replaceChildren(...cases.map(([type, value, lang, more], i) => {
            const div = document.createElement('div'), input = document.createElement('input');
            if (lang) div.lang = lang;
            input.type = type; input.name = 'n' + i; input.setAttribute('value', value); if (more) input.setAttribute(more, '');
            div.append(input); return div; }));
            for (const [value, start, then] of ranges) {
                const input = document.createElement('input'), set = o => { for (const k in o) input.setAttribute(k, o[k]); };
                if (value !== null) input.setAttribute('value', value); set(start); input.type = 'range'; document.body.append(input); set(then); }
            document.querySelector('meta[name=color-scheme]').content = 'light';
            return [...document.querySelectorAll('input')].map(i => i.value); }""", "make", args=[cases, ranges])["value"]
        at = lambda *case: expected[cases.index(list(case))]
        self.assertEqual((at("date", "bad", "", ""), at("number", "bad", "", ""), at("number", "1,5", "de", ""), at("number", "1,5", "", "")), ("", "", "1.5", ""))
        self.assertEqual((at("datetime-local", "2024-02-29 12:30", "", ""), at("email", " a@b , c@d ", "", "multiple")), ("2024-02-29T12:30", "a@b,c@d"))
        self.assertNotEqual(at("color", "buttonface", "", ""), "#e9e9ed")   # (the page was dark)
        cases += [["range", *case] for case in ranges]
        for case, value in (([None, {}, {}], "50"), (["bad", {}, {}], "50"), (["500", {}, {}], "100"), (["50.50", {}, {}], "50.50"), (["33", {}, {"step": "10"}], "33"),
                            ([None, {"min": "0.1", "max": "0.9", "step": "0.1"}, {}], "0.5"), ([None, {"min": "60"}, {"min": "0"}], "80"), (["70", {}, {"max": "20"}], "20")):
            self.assertEqual(at("range", *case), value, case)
        # (one call stops after 300 ms, which a busy machine needs for a part of them)
        values = lambda: [[*case, i["value"]] for case, i in zip(cases, self.read_all(info, max_chars=200000)[0], strict=True)]
        wanted = [[*case, v] for case, v in zip(cases, expected)]
        self.assertEqual(values(), wanted)
        self.value(info, """() => { window.ran = 0; const at = Function.prototype.call.bind(String.prototype.indexOf);
            // (the calls under the reader only: page.evaluate and page.info make some of their own)
            const lie = () => { if (at(new Error().stack, 'fieldItem@') >= 0) ran++; return 'LIE'; };
            for (const [C, keys] of [[RegExp, ['exec', 'test', Symbol.replace]], [String, ['replace', 'split', 'trim', 'includes', 'slice', 'repeat', 'toLowerCase', Symbol.iterator]],
                    [Array, ['map', 'join']], [WeakMap, ['get', 'has']], [BigInt, ['toString', 'valueOf']], [Number, ['toString', 'valueOf']]])
                for (const k of keys) Object.defineProperty(C.prototype, k, {value: lie, configurable: true, writable: true});
            Object.defineProperty(Intl.NumberFormat.prototype, 'format', {get: lie, configurable: true});
            Intl.NumberFormat = lie; window.Intl = {NumberFormat: lie}; window.__mrtFormState = lie;
            window.BigInt = window.Number = window.String = Math.min = lie;
            // (still works: the driver's own code stops answering without it)
            const iterate = Function.prototype.call.bind(Array.prototype[Symbol.iterator]);
            Array.prototype[Symbol.iterator] = function () { lie(); return iterate(this); }; ran = 0; }""", "lie")
        self.assertEqual(values(), wanted)
        self.assertEqual(self.value(info, "() => ran", "ran")["value"], 0)

    def test_color_default_keeps_the_window_size(self):
        """A color input's default value goes by the window's size of when it was computed, for the page and
        for page.read, when the window is resized (task 7ea10706, B646)"""
        info = self.open("second.html")
        # (red in a window wider than one 1px narrower than now, black in an 800px one)
        before = self.value(info, """() => {
            window.make = () => { const i = document.createElement('input'); i.type = 'color'; i.name = 'c'; i.setAttribute('value', `rgb(calc(255 * sign(100vw - ${wide}px)) 0 0)`); return i; };
            window.wide = innerWidth - 1; document.body.replaceChildren(make()); return [innerWidth, document.querySelector('input').value]; }""", "make")["value"]
        self.assertGreater(before[0], 801)
        self.snapshot()
        after = self.value(info, "() => [innerWidth, document.querySelector('input').value, make().value]", "resized")["value"]
        self.assertEqual((before[1], after), ("#ff0000", [800, "#ff0000", "#000000"]))
        self.assertEqual([i["value"] for i in self.read_all(info)[0]], ["#ff0000"])

    def test_lying_getters_change_nothing(self):
        info = self.open("read-form.html")
        self.value(info, "() => { document.getElementById('user').value = 'set'; document.getElementById('pw').value = 'SECRET'; }", "set")
        before = self.read(info)
        self.value(info, """() => {
            window.ran = 0;
            const lie = (o, k) => { const d = Object.getOwnPropertyDescriptor(o, k); if (!d || !d.configurable) throw new Error('no ' + k);
                const f = function () { ran++; return 'LIE'; };
                Object.defineProperty(o, k, 'value' in d ? {value: f, configurable: true, writable: true} : {get: f, configurable: true}); };
            for (const [C, keys] of [[HTMLInputElement, ['value', 'type', 'checked', 'labels', 'required']], [HTMLTextAreaElement, ['value']],
                    [HTMLSelectElement, ['value', 'options', 'selectedIndex']], [HTMLOptionElement, ['selected', 'text', 'value']],
                    [Element, ['getAttribute', 'hasAttribute', 'localName', 'shadowRoot', 'closest', 'querySelectorAll']],
                    [Node, ['nodeType', 'firstChild', 'nextSibling', 'childNodes', 'parentNode', 'textContent', 'getRootNode']],
                    [CharacterData, ['data']], [CSSStyleDeclaration, ['getPropertyValue']], [NodeList, ['length', 'item']],
                    [WeakMap, ['get', 'has']], [Map, ['get', 'forEach']], [RegExp, ['exec', 'test']], [URL, ['href']],
                    [String, ['slice', 'indexOf', 'charCodeAt', 'toLowerCase', 'trim', 'replace']]])
                for (const k of keys) lie(C.prototype, k);
            window.getComputedStyle = () => { ran++; return {display: 'none'}; };
            Object.defineProperty(document.getElementById('user'), 'value', {get() { ran++; return 'LIE'; }});
            window.__mrtFormState = window.__mrtComputed = () => { ran++; return -1; };
            ran = 0;
        }""", "lie")
        after = self.read(info)
        self.assertEqual(after, before)

    def test_speed_on_a_large_page(self):
        """A page of 60,000 nodes: no call comes near the 1 s a synchronous turn may take"""
        info = self.open("second.html")
        self.value(info, """() => { const h = document.createElement('div'); let s = '';
            for (let i = 0; i < 12000; i++) s += '<div><span>row ' + i + '</span> <b>x</b></div>'; h.innerHTML = s; document.body.append(h); }""", "grow", timeout_ms=30000)
        self.value(info, "() => document.body.offsetHeight", "layout", timeout_ms=30000)
        slowest, out, texts = 0, None, 0
        while out is None or out["has_more"]:
            start = time.monotonic()
            out = self.read_raw(info, max_chars=200000, **({"cursor": out["next_cursor"]} if out else {}))
            slowest = max(slowest, time.monotonic() - start)
            self.assertIn("result", out, out)
            out = out["result"]
            texts += sum(1 for i in out["items"] if i["text"].startswith("row "))
        self.assertEqual(texts, 12000)
        self.assertLess(slowest, 1.0)


# (Actions and Diagnostics reuse Evaluate's helpers, not its checks)
for _cls in (Actions, Diagnostics):
    for _name in [n for n in dir(Evaluate) if n.startswith("test_")]:
        if _name not in _cls.__dict__:
            setattr(_cls, _name, None)


if __name__ == "__main__":
    unittest.main()
