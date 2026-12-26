"""ApiProcesses (mini_realsites.py): one request at a time per API process, and only per process;
and Runtime.close releases every descriptor of a runtime whose child died.

    python3 bench/test_api_processes.py

The class is taken out of mini_realsites.py without importing it (the module runs a session), and
its processes are a stand-in for mrt-api that answers each JSON line, after `sleep` seconds when
the request asks. Task 1e33a: with one lock for every process, Yahoo's page waited for its
document.cookie behind its ad frames' media loads.
"""
import ast
import atexit
import contextlib
import errno
import json
import os
from pathlib import Path
import select
import subprocess
import sys
import tempfile
import threading
import time
import unittest

HERE = Path(__file__).resolve().parent

# The stand-in mrt-api: one reply line per request line, {"ok": [site, op]}, `sleep` seconds late (1 s
# for a URL with "slow" in it); a job (a request with `call`) is pending that long after its start,
# then {"ok": {"status": 200, "id": <job>}}. After a request with `finishing`, it has requests to finish for
# that long once its input ends.
FAKE_API = r'''
import json, sys, time
jobs, finishing = {}, None
for line in sys.stdin:
    req = json.loads(line)
    sleep = 1.0 if "slow" in req.get("url", "") else req.get("sleep", 0)
    if req.get("call") == "start":
        jobs[str(len(jobs))] = (time.monotonic() + sleep, req.get("origin"), req.get("ancestor"))
        print(json.dumps({"ok": {"job": str(len(jobs) - 1), "pending": True}}), flush=True)
        continue
    if req.get("call") == "poll":
        due, origin, ancestor = jobs[req["id"]]
        done = time.monotonic() >= due and (origin, ancestor) == (req.get("origin"), req.get("ancestor"))
        print(json.dumps({"ok": {"status": 200, "id": req["id"]} if done else {"job": req["id"], "pending": True}}), flush=True)
        continue
    time.sleep(sleep)
    finishing = finishing or req.get("finishing")
    print(json.dumps({"ok": [req["site"], req["op"]]}), flush=True)
if finishing:
    print(json.dumps({"finishing": 1}), flush=True)
    time.sleep(finishing)
'''


def load_class(name, api_bin, out_dir, also=()):
    """Class (or function) `name` of mini_realsites.py, with the globals ApiProcesses, Runtime and
    media_job read; `also`: the other definitions it calls, in its namespace."""
    tree = ast.parse((HERE / "mini_realsites.py").read_text())
    nodes = [n for n in tree.body if isinstance(n, (ast.ClassDef, ast.FunctionDef)) and n.name in (name, *also)]
    namespace = {"atexit": atexit, "select": select, "contextlib": contextlib, "json": json, "os": os, "queue": __import__("queue"), "sys": sys, "shutil": __import__("shutil"),
                 "subprocess": subprocess, "threading": threading, "time": time,
                 "API_BIN": api_bin, "OUT_DIR": out_dir, "PROFILE": out_dir, "VIEWER_STORE": None,
                 "API_ROUTED": set(), "API_ENV_CHECK": False, "API_SLOW_MS": 0,
                 # (task b89f0's direct channel off: the stand-in mrt-api has no fetch socket)
                 "DIRECT_FETCH": False, "tempfile": tempfile}
    exec(compile(ast.Module(body=nodes, type_ignores=[]), "mini_realsites.py", "exec"), namespace)
    return namespace[name]


class ApiProcessLocks(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="mrt-api-processes-")
        root = Path(self.tmp.name)
        fake = root / "fake_api.py"
        fake.write_text(FAKE_API)
        launcher = root / "fake-api"
        launcher.write_text(f"#!/bin/sh\nexec {sys.executable} -I {fake}\n")
        launcher.chmod(0o755)
        self.api = load_class("ApiProcesses", str(launcher), str(root))("t")
        self.addCleanup(self.tmp.cleanup)
        self.addCleanup(self.api.close)

    def slow_call(self, site, seconds, out):
        """Starts a request to `site` that takes `seconds`; its reply goes to `out`."""
        t = threading.Thread(target=lambda: out.append(self.api.call(site, site, {"op": "slow", "sleep": seconds})))
        t.start()
        time.sleep(0.3)  # (the request is in the process by then)
        return t

    def test_other_site_does_not_wait(self):
        self.api.call("https://b.test", "https://a.test", {"op": "warm"})
        out = []
        t = self.slow_call("https://a.test", 2.0, out)
        start = time.monotonic()
        reply = self.api.call("https://b.test", "https://a.test", {"op": "cookie"})
        took = time.monotonic() - start
        t.join()
        self.assertEqual(reply, {"ok": ["https://b.test", "cookie"]})
        self.assertLess(took, 1.0, "a request to another site's process waited for the slow one")
        self.assertEqual(out, [{"ok": ["https://a.test", "slow"]}])

    def test_same_site_waits_its_turn(self):
        out = []
        t = self.slow_call("https://a.test", 1.0, out)
        start = time.monotonic()
        reply = self.api.call("https://a.test", "https://a.test", {"op": "cookie"})
        took = time.monotonic() - start
        t.join()
        self.assertEqual(reply, {"ok": ["https://a.test", "cookie"]})
        self.assertGreater(took, 0.5, "two requests shared one process's pipe at once")
        self.assertEqual(self.api.calls, {"slow": 1, "cookie": 1})

    def test_media_job_leaves_the_site_free(self):
        # (B367) the viewer's load for its copy is a job in the page site's process: while the
        # server takes its time, the page's own requests to that process are answered at once
        media_job = load_class("media_job", "", "", also=("api_job",))
        out = []
        entry = {"site": "https://a.test", "top": "https://a.test", "url": "https://pixel.test/slow.gif", "kind": "image", "origin": "https://a.test"}
        t = threading.Thread(target=lambda: out.append(media_job(self.api, entry, None)))
        t.start()
        time.sleep(0.3)
        start = time.monotonic()
        reply = self.api.call("https://a.test", "https://a.test", {"op": "cookie"})
        took = time.monotonic() - start
        t.join()
        self.assertEqual(reply, {"ok": ["https://a.test", "cookie"]})
        self.assertLess(took, 0.5, "a request to the site's process waited for the copy's load")
        # (polled with its origin until its answer)
        self.assertEqual(out, [{"ok": {"status": 200, "id": "0"}}])
        self.assertGreater(time.monotonic() - start, 0.5)

    def test_frame_document_job_polls_as_its_owner(self):
        # (B367) a frame's document is a job too; its polls carry the start's origin and ancestor bit
        api_job = load_class("api_job", "", "")
        req = {"op": "fetch", "navigate": True, "frame": True, "url": "https://sync.test/slow", "origin": "https://a.test", "ancestor": True}
        reply = api_job(self.api, "https://a.test", "https://top.test", req)
        self.assertEqual(reply, {"ok": {"status": 200, "id": "0"}})

    def test_close_leaves_a_process_that_finishes_requests(self):
        """Task 2d53b32c: close() waits for a process, but not for one with keepalive requests to send,
        which ends later."""
        self.api.call("https://a.test", "https://a.test", {"op": "x", "finishing": 1.5})
        self.api.call("https://b.test", "https://a.test", {"op": "x"})
        finishing, other = self.api.procs["https://a.test"], self.api.procs["https://b.test"]
        start = time.monotonic()
        self.api.close()
        self.assertLess(time.monotonic() - start, 1)
        self.assertEqual((finishing.poll(), other.poll()), (None, 0))
        self.assertEqual(self.api.procs, {})
        end = time.monotonic() + 10
        while finishing.returncode is None and time.monotonic() < end:
            time.sleep(0.05)
        self.assertEqual(finishing.returncode, 0)   # (set by the thread that waits for it)

    def test_drop_waits_for_requests_in_flight(self):
        out = []
        t = self.slow_call("https://a.test", 1.0, out)
        self.api.drop()
        t.join()
        self.assertEqual(out, [{"ok": ["https://a.test", "slow"]}], "drop() killed a process during its request")
        self.assertEqual(self.api.procs, {})
        self.assertEqual(self.api.dropped, 1)
        # the next call starts the site's process again
        self.assertEqual(self.api.call("https://a.test", "https://a.test", {"op": "cookie"}), {"ok": ["https://a.test", "cookie"]})
        self.assertEqual(self.api.started, 2)

    def test_process_start_out_of_descriptors(self):
        """B365: an API process that cannot start (EMFILE) fails that call, keeps neither its log's
        descriptor nor a record of the site, and the next call starts the process."""
        names = type(self.api)._call.__globals__
        real = names["subprocess"]

        class NoDescriptors:
            PIPE = real.PIPE

            @staticmethod
            def Popen(*args, **kwargs):
                raise OSError(errno.EMFILE, "Too many open files")

        names["subprocess"] = NoDescriptors
        try:
            before = len(os.listdir("/proc/self/fd"))
            with self.assertRaises(OSError):
                self.api.call("https://a.test", "https://a.test", {"op": "cookie"})
            self.assertEqual(len(os.listdir("/proc/self/fd")), before)
        finally:
            names["subprocess"] = real
        self.assertEqual((self.api.procs, self.api.sites, self.api.started), ({}, [], 0))
        self.assertEqual(self.api.call("https://a.test", "https://a.test", {"op": "cookie"}), {"ok": ["https://a.test", "cookie"]})
        self.assertEqual(self.api.started, 1)


class RuntimeClose(unittest.TestCase):
    def test_dead_child_with_unread_input(self):
        """A frame runtime that died with a reply still buffered for it: closing its stdin raises
        BrokenPipeError, and its stdout pipe and request log must be closed all the same."""
        with tempfile.TemporaryDirectory(prefix="mrt-runtime-close-") as tmp:
            Runtime = load_class("Runtime", "/nonexistent", tmp)
            proc = subprocess.Popen([sys.executable, "-I", "-c", "pass"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, bufsize=-1)
            proc.wait()
            proc.stdin.write("x" * 100000)  # (buffered: the pipe's reader is gone)
            fetches = open(Path(tmp) / "requests.jsonl", "w")
            rt = Runtime(proc, 1, "https://a.test", fetches, None)
            rt.close()
            self.assertTrue(proc.stdout.closed)
            self.assertTrue(fetches.closed)


class FrameCloses(unittest.TestCase):
    def test_close_does_not_wait_for_the_frame_state(self):
        # (B367) Frames.close_later took `serving`, which the frame runtimes' threads hold, at every
        # close: Yahoo's page waited 175-460 ms for each ad frame it removed
        Frames = load_class("Frames", "", "")
        frames = object.__new__(Frames)
        frames.serving = threading.RLock()
        frames.closes, frames.closes_lock = None, threading.Lock()
        done = []
        frames.close_frame = lambda rt, req: done.append(req["to"])
        held, release = threading.Event(), threading.Event()
        def hold():
            with frames.serving:
                held.set()
                release.wait(5)
        holder = threading.Thread(target=hold)
        holder.start()
        held.wait(5)
        try:
            start = time.monotonic()
            replies = [frames.close_later(None, {"op": "frameClose", "to": n}) for n in (1, 2, 3)]
            took = time.monotonic() - start
        finally:
            release.set()
            holder.join()
        self.assertEqual(replies, [{"ok": None}] * 3)
        self.assertLess(took, 0.5, "a frame close waited for the frame state's lock")
        frames.closes.put(None)
        frames.closes_thread.join(5)
        self.assertEqual(done, [1, 2, 3])


if __name__ == "__main__":
    unittest.main()
