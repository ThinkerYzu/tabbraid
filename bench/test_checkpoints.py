"""Persistent checkpoints through the embedder (task 64af4): python3 -S bench/test_checkpoints.py

Build realsite first (mrt-js: cargo build --release --bin realsite). The tests play the driver
themselves: they answer the runtime's requests on its stdin, as bench/mini_realsites.py does on the
real clock (realsite --interactive), with the environment of mrt-js/tests/checkpoint/env.json.

- A page run interactively with --checkpoint-profile and --checkpoint-partition is saved when a
  wait's answer carries `checkpoint`; it reports `checkpointSaved` and goes on.
- A runtime started with --restore IMAGE makes its page from the image and goes on where the source
  stopped; an image of another profile is refused (exit status 4) before the runtime asks anything.
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
REALSITE = os.environ.get("REALSITE_BIN", str(ROOT / "mrt-js" / "target" / "release" / "realsite"))
ENV = json.loads((ROOT / "mrt-js" / "tests" / "checkpoint" / "env.json").read_text())
PROFILE = "checkpoint-embedder-test"
PARTITION = "https://example.test^https://example.test"
URL = "https://example.test/page.html"
# A page counting on a 20 ms timer; each tick logs its count, its origin and its held state.
COUNTER = """<!doctype html><p id=p>0</p><script>
var n = 0; const held = { made: 'source' };
function tick() { n++; document.getElementById('p').textContent = n;
  console.log('TICK ' + n + ' ' + location.origin + ' ' + held.made); if (n < 5000) setTimeout(tick, 20); }
setTimeout(tick, 20);
</script>"""


# A frame runtime's page (realsite --frame): it holds its embedder's proxy, answers each message
# from it with the count of messages so far, and logs each with whether its source is that proxy.
FRAME = """<!doctype html><p>frame</p><script>
const up = parent; const got = [];
addEventListener('message', e => { got.push(e.data.ask); up.postMessage({ count: got.length }, '*');
  console.log('GOT ' + e.data.ask + ' ' + (e.source === up) + ' ' + (up === parent) + ' ' + (top === up) + ' ' + got.length); });
</script>"""


def from_parent(ask):
    """A message of the frame's embedder, as the driver hands it over in a wait's answer."""
    return {"from": "parent", "origin": "https://top.test", "data": {"d": ["o", 0, {"ask": ask}], "t": []}}


class Runtime:
    """A realsite on the interactive path, driven here: `plan(waits, request)` answers its waits
    (None: an empty answer once the time it waits for comes, at most 50 ms on)."""

    def __init__(self, args, plan):
        self.args, self.plan = args, plan
        self.saved, self.posted, self.code, self.stderr = [], [], None, ""

    def run(self):
        with subprocess.Popen([REALSITE] + self.args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                              text=True, env=dict(os.environ, VIEWER_HTTP="1")) as p:
            self._drive(p)
        return self

    def _drive(self, p):
        waits = 0
        try:
            for line in p.stdout:
                request = json.loads(line)
                op = request.get("op")
                reply = {"ok": None}
                if op == "env":
                    reply = {"ok": ENV}
                elif op == "wait":
                    waits += 1
                    reply = self.plan(waits, request)
                    if reply is None:
                        until, now = request.get("until"), request.get("now")
                        if until is not None and now is not None and until > now:
                            time.sleep(min(0.05, (until - now) / 1000))
                        reply = {"ok": {}}
                elif op == "checkpointSaved":
                    self.saved.append(request)
                elif op == "frameMessage":
                    self.posted.append(request)
                p.stdin.write(json.dumps(reply) + "\n")
                p.stdin.flush()
        finally:
            self.stderr = p.stderr.read()
            self.code = p.wait(timeout=60)

    def ticks(self):
        return [line.split("TICK ", 1)[1] for line in self.stderr.splitlines() if "TICK " in line]


def stop_after(waits, save=None, path=None):
    """A plan: save to `path` at wait `save`, stop at wait `waits`."""
    def plan(n, request):
        if n == save:
            return {"ok": {"checkpoint": str(path)}}
        if n == waits:
            return {"ok": {"stop": True}}
        return None
    return plan


class Checkpoints(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="mrt-checkpoints-")
        self.root = Path(self.tmp.name)
        (self.root / "page.html").write_text(COUNTER)

    def tearDown(self):
        self.tmp.cleanup()

    def args(self, profile=PROFILE):
        return [str(self.root / "page.html"), URL, "--interactive", "--console",
                "--checkpoint-profile", profile, "--checkpoint-partition", PARTITION]

    def test_save_at_a_wait_and_restore(self):
        image = self.root / "page.ckpt"
        source = Runtime(self.args(), stop_after(40, save=30, path=image)).run()
        self.assertEqual(source.code, 0, source.stderr[-2000:])
        self.assertEqual(len(source.saved), 1)
        self.assertNotIn("error", source.saved[0], source.saved[0])
        self.assertGreater(source.saved[0]["records"], 0)
        # the source went on after its save
        at_save = source.ticks()
        self.assertTrue(image.exists())
        restored = Runtime(self.args() + ["--restore", str(image)], stop_after(20)).run()
        self.assertEqual(restored.code, 0, restored.stderr[-2000:])
        self.assertIn("realsite: restored from", restored.stderr)
        ticks = restored.ticks()
        self.assertTrue(ticks, restored.stderr[-2000:])
        # the count goes on from the save: the first tick after the restore follows one the source
        # logged, with the page's origin and the object it held
        first = int(ticks[0].split()[0])
        self.assertIn(f"{first - 1} https://example.test source", at_save)
        self.assertTrue(all(t.endswith("https://example.test source") for t in ticks))
        # and it can be saved again
        again = self.root / "again.ckpt"
        restored = Runtime(self.args() + ["--restore", str(image)], stop_after(20, save=10, path=again)).run()
        self.assertEqual(restored.code, 0, restored.stderr[-2000:])
        self.assertNotIn("error", restored.saved[0], restored.saved[0])

    def test_frame_runtime(self):
        """A frame runtime (--frame) saved and restored: its embedder's proxy keeps its identity and
        its messages go on to the embedder, its count from the source's."""
        (self.root / "frame.html").write_text(FRAME)
        args = [str(self.root / "frame.html"), "https://far.test/frame.html", "--interactive", "--console", "--frame", "0",
                "--checkpoint-profile", PROFILE, "--checkpoint-partition", "https://far.test^https://top.test"]
        image = self.root / "frame.ckpt"

        def source_plan(n, request):
            if n in (5, 8):
                return {"ok": {"messages": [from_parent(f"s{n}")]}}
            if n == 15:
                return {"ok": {"checkpoint": str(image)}}
            if n == 18:
                return {"ok": {"stop": True}}
            return None
        source = Runtime(args, source_plan).run()
        self.assertEqual(source.code, 0, source.stderr[-2000:])
        self.assertNotIn("error", source.saved[0], source.saved[0])
        self.assertEqual([p["to"] for p in source.posted], ["parent", "parent"])

        def restored_plan(n, request):
            if n == 3:
                return {"ok": {"messages": [from_parent("r3")]}}
            if n == 8:
                return {"ok": {"stop": True}}
            return None
        restored = Runtime(args + ["--restore", str(image)], restored_plan).run()
        self.assertEqual(restored.code, 0, restored.stderr[-2000:])
        got = [line.split("GOT ", 1)[1] for line in restored.stderr.splitlines() if "GOT " in line]
        self.assertEqual(got, ["r3 true true true 3"], restored.stderr[-2000:])
        self.assertEqual([(p["to"], p["targetOrigin"]) for p in restored.posted], [("parent", "*")])
        self.assertEqual(restored.posted[0]["data"], {"d": ["o", 0, {"count": 3}], "t": []})

    def test_refused_image(self):
        image = self.root / "page.ckpt"
        Runtime(self.args(), stop_after(20, save=10, path=image)).run()
        other = Runtime(self.args("another-profile") + ["--restore", str(image)], stop_after(5)).run()
        self.assertEqual(other.code, 4, other.stderr[-2000:])
        self.assertIn("realsite: checkpoint refused: other profile", other.stderr)

    def test_save_without_preparation(self):
        args = [str(self.root / "page.html"), URL, "--interactive", "--console"]
        source = Runtime(args, stop_after(20, save=10, path=self.root / "page.ckpt")).run()
        self.assertEqual(source.code, 0, source.stderr[-2000:])
        self.assertEqual(source.saved[0].get("error"), "not prepared for checkpoints")
        self.assertFalse((self.root / "page.ckpt").exists())


if __name__ == "__main__":
    unittest.main()
