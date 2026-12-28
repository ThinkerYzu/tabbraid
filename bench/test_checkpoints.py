"""Persistent checkpoints through the embedder (task 64af4): python3 -S bench/test_checkpoints.py

Build realsite first (mrt-js: cargo build --release --bin realsite). The tests play the driver
themselves: they answer the runtime's requests on its stdin, as bench/mini_realsites.py does on the
real clock (realsite --interactive), with the environment of mrt-js/tests/checkpoint/env.json.

- A page run interactively with --checkpoint-profile and --checkpoint-partition is saved when a
  wait's answer carries `checkpoint`; it reports `checkpointSaved` and goes on.
- A runtime started with --restore IMAGE makes its page from the image and goes on where the source
  stopped; an image of another profile is refused (exit status 4) before the runtime asks anything.
- (task 5f15f) A runtime of the merged loop (no --interactive, the Firefox bridge driver's) is saved
  when a step's answer carries `checkpoint`, asks the step again, and is made from its image there.

Driver: the real driver (bench/mini_realsites.py) with the HTTP viewer and no Firefox (build mrt-api
too), on a page whose cross-site frame runs in a runtime of its own; CHECKPOINT_SAVE saves both
together and CHECKPOINT_RESTORE starts both from the images.
"""
import functools
import http.server
import threading
import json
import os
import shutil
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
import unittest.mock

import ws_echo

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

# (task 3180d) A page whose ticks go through arguments objects closures hold: a sloppy wrapper
# without parameters (debounce's `args = arguments`), a strict function's, and testharness.js's form,
# an outer function with a parameter whose call never names `arguments`.
ARGUMENTS = """<!doctype html><p id=p>0</p><script>
var later = (function (scope) {
  var held = null;
  return function () { var context = this, args = arguments; held = function () { return context.base + args[0] + args.length; }; return held; };
})(self);
var strictArgs = (function () { "use strict"; const args = arguments; return () => args; })("s", 2);
var n = 0, step = later.call({ base: 100 }, 1, "x");
function tick() { n++; const a = strictArgs();
  console.log('ARGS ' + n + ' ' + step() + ' ' + Object.prototype.toString.call(a) + ' ' + a[0] + a[1] + ' ' + a.length);
  if (n < 5000) setTimeout(tick, 20); }
setTimeout(tick, 20);
</script>"""

# A frame runtime's page (realsite --frame): it holds its embedder's proxy, answers each message
# from it with the count of messages so far, and logs each with whether its source is that proxy. It also
# holds the proxy of a sibling in another runtime (parent[1]), and logs whether that is still parent[1].
FRAME = """<!doctype html><p>frame</p><script>
const up = parent, sibling = up[1]; const got = [];
addEventListener('message', e => { got.push(e.data.ask); up.postMessage({ count: got.length }, '*');
  console.log('GOT ' + e.data.ask + ' ' + (e.source === up) + ' ' + (up === parent) + ' ' + (top === up) + ' ' +
    (sibling === up[1] && sibling.parent === up && up.length === 2) + ' ' + got.length); });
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
        self.fetched, self.left = [], []    # the frame documents it asked for and its navigations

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
                elif op == "step":
                    # (the merged loop: a step's answer is a turn, its messages, or finish)
                    waits += 1
                    reply = self.plan(waits, request) or {"ok": {"go": True, "messages": []}}
                elif op == "checkpointSaved":
                    self.saved.append(request)
                elif op == "frameMessage":
                    self.posted.append(request)
                elif op == "frameSiblings":
                    # (the embedder's frames: this one, which runs here, and another one, which does not)
                    reply = {"ok": [[3, 1, True, "", "sibling:3"], [5, None, False, "", "sibling:5"]]}
                elif op == "fetch" and request.get("frame"):
                    self.fetched.append(request)
                    reply = {"ok": {"status": 200, "url": request["url"], "headers": [["content-type", "text/html"]], "body": "<p>answer",
                                    "referrer": "", "postedAnswer": request.get("postedAnswer")}}
                elif op == "navigate":
                    self.left.append(request)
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

    def test_arguments_objects(self):
        """(task 3180d) Arguments objects that closures hold survive a save and a restore: the
        restored page's ticks read the same values, and the strict one is still an Arguments object."""
        (self.root / "page.html").write_text(ARGUMENTS)
        image = self.root / "page.ckpt"
        source = Runtime(self.args(), stop_after(30, save=20, path=image)).run()
        self.assertEqual(source.code, 0, source.stderr[-2000:])
        self.assertNotIn("error", source.saved[0], source.saved[0])
        restored = Runtime(self.args() + ["--restore", str(image)], stop_after(20)).run()
        self.assertEqual(restored.code, 0, restored.stderr[-2000:])
        self.assertIn("realsite: restored from", restored.stderr)
        lines = [line.split("ARGS ", 1)[1].split(" ", 1)[1] for line in restored.stderr.splitlines() if "ARGS " in line]
        self.assertTrue(lines, restored.stderr[-2000:])
        self.assertEqual(set(lines), {"103 [object Arguments] s2 2"})

    def test_page_gone_back_to(self):
        """(task 06cc7) A page gone back to, whose frame has the srcdoc document it had when the page was
        left, not its attribute's: saved and restored, the document, its text and its history.state (B527)
        survive."""
        (self.root / "page.html").write_text("""<!doctype html><iframe id=f srcdoc="<p>first"></iframe><iframe id=g srcdoc="<p>other"></iframe><script>
let n = 0; const tick = () => { console.log("TICK " + n++ + " " + f.contentDocument.body.textContent.trim() + " " + f.contentWindow.history.state.n); setTimeout(tick, 20); };
onload = () => setTimeout(tick, 20);
</script>""")
        image = self.root / "page.ckpt"
        kept = {"url": "about:srcdoc", "state": ["o", 0, {"n": 7}], "referrer": "", "srcdoc": "<p>second", "controls": {}}
        env = dict(ENV, navigation={"type": 2, "controls": {"=frame>0": kept, "=frame>1": dict(kept, srcdoc="<p>other")}})
        with unittest.mock.patch.dict(globals(), ENV=env):
            source = Runtime(self.args(), stop_after(40, save=30, path=image)).run()
        self.assertEqual(source.code, 0, source.stderr[-2000:])
        self.assertNotIn("error", source.saved[0], source.saved[0])
        self.assertEqual({t.split(" ", 1)[1] for t in source.ticks()}, {"second 7"})
        restored = Runtime(self.args() + ["--restore", str(image)], stop_after(20)).run()
        self.assertEqual(restored.code, 0, restored.stderr[-2000:])
        self.assertEqual({t.split(" ", 1)[1] for t in restored.ticks()}, {"second 7"})

    def test_page_with_its_history_entries(self):
        """(task d66028a3) A page gone back to, which has the entries its document had, with their states:
        saved and restored, it still has them, and names them when it is left."""
        (self.root / "page.html").write_text("""<!doctype html><script>
let n = 0; const tick = () => { console.log("TICK " + n++ + " " + history.length); if (n === 45) history.back(); setTimeout(tick, 20); };
onload = () => setTimeout(tick, 20);
onpopstate = e => { console.log("TICK popped " + e.state.n + " " + location.search); location.href = "away.html"; };
</script>""")
        image, url = self.root / "page.ckpt", "https://example.test/page.html"
        history = {"entries": [url + "?first", url, "https://example.test/later.html"], "index": 1, "own": [True, True, False],
                   "states": [["o", 0, {"n": 7}], ["o", 0, {"n": 8}], None], "scrolls": [[0, 0], None, None]}
        with unittest.mock.patch.dict(globals(), ENV=dict(ENV, httpViewer=True, navigation={"type": 2, "history": history})):
            source = Runtime(self.args(), stop_after(40, save=30, path=image)).run()
        self.assertEqual(source.code, 0, source.stderr[-2000:])
        self.assertNotIn("error", source.saved[0], source.saved[0])
        with unittest.mock.patch.dict(globals(), ENV=dict(ENV, httpViewer=True)):
            restored = Runtime(self.args() + ["--restore", str(image)], stop_after(60)).run()
        self.assertEqual(restored.code, 0, restored.stderr[-2000:])
        self.assertIn("popped 7 ?first", restored.ticks())
        left = restored.left[0]["history"]
        self.assertEqual((left["index"], left["own"], left["states"]), (0, history["own"], history["states"]))

    def test_frame_with_entries_of_its_earlier_documents(self):
        """(task b7b43553) A frame that went from one document to another: saved and restored, it still has
        the first one's entry, and goes back to it, with its history.state and what was typed there."""
        (self.root / "page.html").write_text("""<!doctype html><iframe id=f srcdoc="<p>first</p><input>"></iframe><script>
let n = 0; const w = () => f.contentWindow, tick = () => {
  console.log("TICK " + n++ + " " + [w().document.body.textContent.trim(), w().navigation.entries().length, w().navigation.currentEntry.index, JSON.stringify(w().history.state),
    w().document.querySelector("input")?.value]);
  if (n === 45) w().navigation.back(); setTimeout(tick, 20); };
onload = () => setTimeout(() => {
  w().history.replaceState({ n: 7 }, ""); w().document.querySelector("input").value = "typed"; w().location.href = "https://example.test/next.html";
  f.onload = () => setTimeout(tick, 20);
}, 20);
</script>""")
        image = self.root / "page.ckpt"
        source = Runtime(self.args(), stop_after(45, save=35, path=image)).run()
        self.assertEqual(source.code, 0, source.stderr[-2000:])
        self.assertNotIn("error", source.saved[0], source.saved[0])
        self.assertEqual({t.split(" ", 1)[1] for t in source.ticks()}, {"answer,2,1,null,"})
        restored = Runtime(self.args() + ["--restore", str(image)], stop_after(80)).run()
        self.assertEqual(restored.code, 0, restored.stderr[-2000:])
        lines = [t.split(" ", 1)[1] for t in restored.ticks()]
        self.assertEqual((lines[0], lines[-1]), ("answer,2,1,null,", 'first,2,0,{"n":7},typed'), restored.stderr[-2000:])

    def test_page_with_an_undefined_history_state(self):
        """(task 2c1db8c4) A page whose history.state is undefined, not null: so it is after a restore, for
        the current entry, whose state was read before the save, and for the one before it."""
        (self.root / "page.html").write_text("""<!doctype html><script>
history.replaceState(undefined, ""); history.pushState(undefined, "", "?two");
let n = 0; const tick = () => { console.log("TICK " + n++ + " " + history.state); if (n === 45) history.back(); setTimeout(tick, 20); };
onload = () => setTimeout(tick, 20);
onpopstate = e => console.log("TICK popped " + e.state + " " + location.search);
</script>""")
        image = self.root / "page.ckpt"
        with unittest.mock.patch.dict(globals(), ENV=dict(ENV, httpViewer=True)):
            source = Runtime(self.args(), stop_after(40, save=30, path=image)).run()
            self.assertEqual(source.code, 0, source.stderr[-2000:])
            self.assertNotIn("error", source.saved[0], source.saved[0])
            restored = Runtime(self.args() + ["--restore", str(image)], stop_after(60)).run()
        self.assertEqual(restored.code, 0, restored.stderr[-2000:])
        self.assertIn("popped undefined ", restored.ticks())
        self.assertEqual({t.split(" ", 1)[1].strip() for t in restored.ticks()}, {"undefined"})

    def test_page_with_a_forms_answer(self):
        """(task b2333) A page gone back to, whose frame shows the kept answer to a form: saved and
        restored, the frame still names that answer when the page is left."""
        (self.root / "page.html").write_text("""<!doctype html><iframe id=f src="first.html"></iframe><script>
let n = 0; const tick = () => { console.log("TICK " + n++ + " " + f.contentDocument.body.textContent.trim());
  if (n === 45) location.href = "away.html"; setTimeout(tick, 20); };
onload = () => setTimeout(tick, 20);
</script>""")
        image, answer = self.root / "page.ckpt", "ab" * 16
        kept = {"url": "https://example.test/post", "referrer": "", "controls": {}, "answer": answer}
        env = dict(ENV, httpViewer=True, navigation={"type": 2, "controls": {"=frame>0": kept}})
        with unittest.mock.patch.dict(globals(), ENV=env):
            source = Runtime(self.args(), stop_after(40, save=30, path=image)).run()
        self.assertEqual(source.code, 0, source.stderr[-2000:])
        self.assertNotIn("error", source.saved[0], source.saved[0])
        self.assertEqual([(r["url"], r["method"], r.get("postedAnswer")) for r in source.fetched], [(kept["url"], "GET", answer)])
        with unittest.mock.patch.dict(globals(), ENV=dict(ENV, httpViewer=True)):
            restored = Runtime(self.args() + ["--restore", str(image)], stop_after(60)).run()
        self.assertEqual(restored.code, 0, restored.stderr[-2000:])
        self.assertEqual({t.split(" ", 1)[1] for t in restored.ticks()}, {"answer"})
        self.assertEqual([r["controls"]["=frame>0"].get("answer") for r in restored.left], [answer])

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
        self.assertEqual(got, ["r3 true true true true 3"], restored.stderr[-2000:])
        self.assertEqual([(p["to"], p["targetOrigin"]) for p in restored.posted], [("parent", "*")])
        self.assertEqual(restored.posted[0]["data"], {"d": ["o", 0, {"count": 3}], "t": []})

    def test_frame_runtime_in_the_merged_loop(self):
        """(task 5f15f) A frame runtime of the stepped merged loop (no --interactive, as the Firefox
        bridge driver runs one): saved at a step whose answer asks for it, which it asks again; made
        from the image in the same loop, its count goes on and its embedder's proxy keeps its identity."""
        (self.root / "frame.html").write_text(FRAME)
        args = [str(self.root / "frame.html"), "https://far.test/frame.html", "--console", "--frame", "0",
                "--checkpoint-profile", PROFILE, "--checkpoint-partition", "https://far.test^https://top.test"]
        image = self.root / "frame.ckpt"
        steps = []

        def source_plan(n, request):
            steps.append(n)
            if n in (5, 8):
                return {"ok": {"go": True, "messages": [dict(from_parent(f"s{n}"), time=0)]}}
            if n == 15:
                return {"ok": {"checkpoint": str(image)}}
            if n == 18:
                return {"ok": {"finish": True}}
            return None
        source = Runtime(args, source_plan).run()
        self.assertEqual(source.code, 0, source.stderr[-2000:])
        self.assertEqual(len(source.saved), 1, source.stderr[-2000:])
        self.assertNotIn("error", source.saved[0], source.saved[0])
        # (the step was asked again after the save: the loop went on to the finish)
        self.assertEqual(max(steps), 18)
        self.assertEqual([p["to"] for p in source.posted], ["parent", "parent"])

        def restored_plan(n, request):
            if n == 3:
                return {"ok": {"go": True, "messages": [dict(from_parent("r3"), time=0)]}}
            if n == 8:
                return {"ok": {"finish": True}}
            return None
        restored = Runtime(args + ["--restore", str(image)], restored_plan).run()
        self.assertEqual(restored.code, 0, restored.stderr[-2000:])
        self.assertIn("realsite: restored from", restored.stderr)
        got = [line.split("GOT ", 1)[1] for line in restored.stderr.splitlines() if "GOT " in line]
        self.assertEqual(got, ["r3 true true true true 3"], restored.stderr[-2000:])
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


# The driver's fixture (task 64af4): a page of localhost whose frame is of 127.0.0.1 (another site,
# so a runtime of its own). The page asks the frame every 150 ms; the frame counts the asks and answers
# each with its count. Each side logs what it got.
TOP = """<!doctype html><p>top</p><iframe id=f src="http://127.0.0.1:{port}/frame.html"></iframe><script>
let sent = 0; const f = document.getElementById('f');
addEventListener('load', () => setTimeout(() => history.pushState(1, '')));
addEventListener('message', e => console.log('TOP got ' + e.data.count + ' ask ' + e.data.ask + ' ' + (e.source === f.contentWindow)));
// a channel whose second port goes to the frame once it loaded: the frame answers over it too
const ch = new MessageChannel();
ch.port1.onmessage = e => console.log('TOP port ' + e.data.count);
f.addEventListener('load', () => f.contentWindow.postMessage('port', '*', [ch.port2]));
setInterval(() => { sent++; f.contentWindow.postMessage({ ask: sent }, '*'); }, 150);
</script>"""
FRAME_PAGE = """<!doctype html><p>frame</p><script>
let n = 0, port = null;{hold}
addEventListener('message', e => {
  if (e.ports.length) { port = e.ports[0]; return; }
  n++; console.log('FRAME n ' + n + ' ask ' + e.data.ask); parent.postMessage({ count: n, ask: e.data.ask }, '*');
  console.log('FRAME history ' + history.length);
  if (port) port.postMessage({ count: n });
});
</script>"""


class Driver(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="mrt-checkpoints-driver-")
        self.root = Path(self.tmp.name)
        site = self.root / "site"
        site.mkdir()
        handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=str(site))
        handler.log_message = lambda *args: None
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        port = self.server.server_port
        (site / "top.html").write_text(TOP.replace("{port}", str(port)))
        # (a frame holding a BroadcastChannel, which a checkpoint refuses for good: the rollback test)
        hold = " const held = new BroadcastChannel('kept');" if self._testMethodName == "test_rollback_when_a_runtime_refuses" else ""
        (site / "frame.html").write_text(FRAME_PAGE.replace("{hold}", hold))
        self.url = f"http://localhost:{port}/top.html"

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        if os.environ.get("CHECKPOINT_KEEP"):
            shutil.copytree(self.root, os.environ["CHECKPOINT_KEEP"], dirs_exist_ok=True)
        self.tmp.cleanup()

    def drive(self, run, **extra):
        """Run the driver until it ends (CHECKPOINT_EXIT) or `extra`'s RUN_SECONDS pass; returns its
        stdout and the page's and the frame's console lines."""
        logs = self.root / run
        env = {k: v for k, v in os.environ.items() if not k.startswith(("MRT_", "API_", "REALSITE", "REPLAY", "BRIDGE_", "MINI_", "CHECKPOINT_"))
               and k not in ("VIEWER_HTTP", "NO_FIREFOX", "INTERACTIVE", "INTERACTIVE_S", "RENDER", "DISPLAY", "WAYLAND_DISPLAY")}
        for key in ("REALSITE_BIN", "API_BIN"):
            if os.environ.get(key):
                env[key] = os.environ[key]
        seconds = float(extra.pop("RUN_SECONDS", 30))
        env.update(VIEWER_HTTP="127.0.0.1:0", FIREFOX_BIN="/nonexistent/firefox", ONLY="demo",
                   EXTRA_SITES=json.dumps({"demo": self.url}), REALSITES_PROFILE=str(self.root / "empty-profile"),
                   MINI_OUT=str(logs / "result.json"), MINI_DIR=str(logs), REALSITE_ARGS="--console",
                   CHECKPOINT_PROFILE=PROFILE, **extra)
        with subprocess.Popen([sys.executable, "-S", str(HERE / "mini_realsites.py")], env=env, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, text=True) as proc:
            timer = threading.Timer(seconds, proc.kill)
            timer.start()
            try:
                out = proc.stdout.read()
            finally:
                timer.cancel()
                proc.kill()
        (logs / "driver.out").write_text(out)
        lines = lambda path: [l.split("console: ", 1)[1] for l in path.read_text(errors="replace").splitlines() if "console: " in l] if path.exists() else []
        return out, lines(logs / "demo.log"), lines(logs / "demo-frame1.log")

    def test_save_and_restore_across_runtimes(self):
        saved = self.root / "saved"
        out, top, frame = self.drive("source", CHECKPOINT_SAVE=str(saved), CHECKPOINT_SAVE_AFTER="3", CHECKPOINT_EXIT="1")
        result = [json.loads(l.split(" ", 1)[1]) for l in out.splitlines() if l.startswith("CHECKPOINT ")]
        self.assertEqual(len(result), 1, out[-3000:])
        self.assertIn("published", result[0], result[0])
        self.assertEqual(sorted(r["frame"] for r in result[0]["runtimes"] if r["frame"] is not None), [1], result[0])
        manifest = json.loads((saved / "manifest.json").read_text())
        self.assertEqual([f["id"] for f in manifest["frames"]], [1])
        self.assertTrue((saved / "page.ckpt").exists() and (saved / "frame1.ckpt").exists())
        self.assertFalse(Path(str(saved) + ".saving").exists())
        counts = [int(l.split()[2]) for l in frame if l.startswith("FRAME n ")]
        self.assertTrue(counts, frame[-5:])
        self.assertNotIn(" refused: ", out)

        out, top2, frame2 = self.drive("restored", CHECKPOINT_RESTORE=str(saved), RUN_SECONDS="6")
        got = [l.split() for l in frame2 if l.startswith("FRAME n ")]
        self.assertTrue(got, (out[-3000:], frame2[-10:]))
        # the frame's count and the page's asks go on from the save, each ask once, in order
        first_n, first_ask = int(got[0][2]), int(got[0][4])
        self.assertGreater(first_n, 1)
        self.assertIn(f"FRAME n {first_n - 1} ask {first_ask - 1}", frame)
        self.assertEqual([int(g[2]) for g in got], list(range(first_n, first_n + len(got))))
        self.assertEqual([int(g[4]) for g in got], list(range(first_ask, first_ask + len(got))))
        # (GAPS B616) the frame sees the length of the tab's history, which the page's runtime keeps
        for lines in (frame, frame2):
            self.assertEqual([l for l in lines if l.startswith("FRAME history ")][-1:], ["FRAME history 2"], lines[-10:])
        # the page gets the answers, each from its frame's WindowProxy
        answers = [l.split() for l in top2 if l.startswith("TOP got ")]
        self.assertTrue(answers and all(a[-1] == "true" for a in answers), top2[-5:])
        self.assertEqual([int(a[2]) for a in answers], list(range(int(answers[0][2]), int(answers[0][2]) + len(answers))))
        # and over the channel's port, whose ends are in the two runtimes: the counts go on, each once
        ported = [int(l.split()[2]) for l in top2 if l.startswith("TOP port ")]
        self.assertTrue(ported, top2[-5:])
        self.assertEqual(ported, list(range(ported[0], ported[0] + len(ported))))
        self.assertIn(f"TOP port {ported[0] - 1}", top)
        self.assertTrue(manifest["framePorts"], manifest)
        # (task 19e0d) the launcher refused none of the runtimes' requests, saved or restored
        self.assertIn("contextOwners", manifest)
        self.assertNotIn(" refused: ", out)

    def test_websocket_reconnect_after_retirement(self):
        peer = ws_echo.Server(("127.0.0.1", 0), ws_echo.Handler)
        self.addCleanup(peer.server_close)
        self.addCleanup(peer.shutdown)
        threading.Thread(target=peer.serve_forever, daemon=True).start()
        endpoint = f"ws://127.0.0.1:{peer.server_address[1]}/echo?tag=checkpoint-reconnect"
        (self.root / "site" / "top.html").write_text("""<!doctype html><script>
          const socket = new WebSocket(ENDPOINT);
          socket.onopen = () => console.log("socket open");
          socket.onclose = event => {
            console.log("socket close " + event.code + " " + event.wasClean + " " + event.isTrusted
                        + " " + socket.readyState);
            const replacement = new WebSocket(socket.url);
            replacement.onmessage = event => console.log("socket echo " + event.data);
            replacement.onopen = () => replacement.send("after restore");
          };
        </script>""".replace("ENDPOINT", json.dumps(endpoint)))
        saved = self.root / "saved"
        output, source, _ = self.drive("source", CHECKPOINT_SAVE=str(saved),
                                      CHECKPOINT_SAVE_AFTER="2", CHECKPOINT_EXIT="1")
        self.assertTrue((saved / "manifest.json").exists(), output[-3000:])
        self.assertIn("socket open", source)
        self.assertFalse(any(line.startswith("socket close") for line in source), source)
        with ws_echo.WSLOG_LOCK:
            source_connections = [entry for entry in ws_echo.WSLOG if entry["tag"] == "checkpoint-reconnect"]
            self.assertEqual([entry.get("closeCode") for entry in source_connections], [1001])
        output, restored, _ = self.drive("restored", CHECKPOINT_RESTORE=str(saved), RUN_SECONDS="4")
        self.assertEqual([line for line in restored if line.startswith("socket close")],
                         ["socket close 1001 false true 3"], (output[-3000:], restored))
        self.assertIn("socket echo after restore", restored)
        with ws_echo.WSLOG_LOCK:
            self.assertEqual(sum(entry["tag"] == "checkpoint-reconnect" for entry in ws_echo.WSLOG), 2)

    def test_pending_import(self):
        """B555: a page is not saved while a module of an import() is being fetched, as with any request
        in flight; once the import has settled it is, and the restored page has the module"""
        self.pending_module("""onload = () => import("./graph.js").then(m => { value = m.next(); console.log("import " + value); });""", refusal="module, preload or request still loading")

    def test_pending_parsed_module(self):
        """B558: the same for a module script in the page's HTML, which holds DOMContentLoaded and load"""
        self.pending_module("", """<script type=module>import {next} from "./graph.js"; value = next();</script>
          <script type=module>console.log("import " + value);</script>""")

    def test_pending_parsed_script(self):
        """B560: the same for a classic script in the page's HTML, at which the parser waits; what comes after it
        is parsed once it has loaded"""
        self.pending_module("", """<script src=leaf.js></script><script>console.log("import " + value);</script>""",
                            leaf="value = 42;", refusal="parser-active")

    def test_pending_parsed_sheet(self):
        """B561: the same for a stylesheet in the page's HTML that a script waits for, and for one after the scripts"""
        for html, refusal in (("<link rel=stylesheet href=leaf.css><script>value = parseInt(getComputedStyle(document.documentElement).width); console.log('import ' + value);</script>", "parser-active"),
                              ("<body><link rel=stylesheet href=leaf.css onload=\"value = parseInt(getComputedStyle(document.documentElement).width); console.log('import ' + value)\">", "(document|script or stylesheet) still loading")):
            with self.subTest(refusal):
                shutil.rmtree(self.root / "saved", ignore_errors=True)
                self.pending_module("", html, leaf="html { width: 42px }", refusal=refusal, name="leaf.css")

    def test_rules_of_another_origins_sheet(self):
        """Task d0ebc401: the page may not read them after a restore either, through a CSSStyleSheet it had before
        the save or one it asks for only then"""
        (self.root / "site" / "sheet.css").write_text("p { width: 42px }")
        other = f"http://127.0.0.1:{self.server.server_port}/sheet.css"
        (self.root / "site" / "top.html").write_text(f"""<!doctype html><link id=own rel=stylesheet href=sheet.css>
          <link id=held rel=stylesheet href="{other}?held"><link id=late rel=stylesheet href="{other}?late"><p id=p>text</p><script>
          let n = 0;
          const links = {{ own, held, late }}; // (a link that the page does not hold may lose its sheet: GAPS B411)
          const read = id => {{ try {{ return links[id].sheet.cssRules.length; }} catch (e) {{ return e.name; }} }};
          setInterval(() => console.log("rules " + ++n + " " + read("own") + " " + read("held") + " " +
            (n > 60 ? read("late") : "unread") + " " + getComputedStyle(p).width), 100);
        </script>""")
        saved = self.root / "saved"
        out, top, _ = self.drive("source", CHECKPOINT_SAVE=str(saved), CHECKPOINT_SAVE_AFTER="2", CHECKPOINT_EXIT="1")
        self.assertTrue((saved / "manifest.json").exists(), out[-3000:])
        self.assertIn("rules 5 1 SecurityError unread 42px", top)
        self.assertNotIn("rules 61 ", "\n".join(top))
        out, top, _ = self.drive("restored", CHECKPOINT_RESTORE=str(saved), RUN_SECONDS="10")
        self.assertGreater(int(top[0].split()[1]), 5, top[:5])
        self.assertIn(" 1 SecurityError unread 42px", top[0])
        self.assertIn("rules 61 1 SecurityError SecurityError 42px", top)

    def test_location_of_a_frame(self):
        """Task c12f87a6: a Location that the page holds is the same object after two restores, and navigates its
        frame, also if the frame has shown another document since: of another site (O) or the page's own (S).
        One of a removed frame does not navigate a frame that is added after the restore"""
        port = self.server.server_port
        for name in ("one", "two", "three"):
            (self.root / "site" / f"{name}.html").write_text(f"<!doctype html><script>parent.postMessage('{name}', '*')</script>")
        # a frame of another site that holds the Location of its parent
        (self.root / "site" / "child.html").write_text("""<!doctype html><script>const held = parent.location; let n = 0;
          setInterval(() => { let error; try { held.href; } catch (e) { error = e.name; }
            console.log("child " + ++n + " " + (held === parent.location) + " " + error); }, 100);</script>""")
        (self.root / "site" / "top.html").write_text(f"""<!doctype html><body><script>
          const url = (site, page) => "http://" + (site === "O" ? "127.0.0.1" : "localhost") + ":{port}/" + page + ".html";
          const add = src => {{ const el = document.createElement("iframe"); el.src = src; document.body.append(el); return el; }};
          const child = add(url("O", "child")), frames = {{ OO: 0, OS: 0, SO: 0, SS: 0, "O-": 0, removed: 0 }}, held = {{}};
          for (const kind in frames) frames[kind] = add(url(kind === "removed" ? "O" : kind[0], "one"));
          let n = 0, late;
          onmessage = e => {{ if (e.data !== "three") return; // (which frame loaded it)
            for (const kind in frames) if (frames[kind].contentWindow === e.source) console.log("loaded " + kind);
            if (late && late.contentWindow === e.source) console.log("loaded late"); }};
          onload = () => {{
            for (const kind in frames) {{
              held[kind] = frames[kind].contentWindow.location;
              if (kind === "removed") frames[kind].remove();
              else if (kind[1] !== "-") frames[kind].src = url(kind[1], "two");
            }}
            setInterval(() => {{
              if (++n === 80) late = add(url("O", "two"));
              if (n === 90) {{ console.log("same " + (held["O-"] === frames["O-"].contentWindow.location)); for (const kind in held) held[kind].href = url("O", "three"); }}
              if (n % 10 === 0) console.log("tick " + n);
            }}, 100);
          }};
        </script>""")
        first, second = self.root / "first", self.root / "second"
        logs = []
        for run, saved, extra in (("source", first, {}), ("again", second, {"CHECKPOINT_RESTORE": str(first)})):
            out, top, _ = self.drive(run, CHECKPOINT_SAVE=str(saved), CHECKPOINT_SAVE_AFTER="2", CHECKPOINT_EXIT="1", **extra)
            self.assertTrue((saved / "manifest.json").exists(), out[-3000:])
            logs += top
        self.assertNotIn("tick 80", logs)
        out, top, child = self.drive("restored", CHECKPOINT_RESTORE=str(second), RUN_SECONDS="12")
        self.assertIn("same true", top, out[-3000:])
        self.assertEqual(sorted(l for l in top if l.startswith("loaded ")), ["loaded O-", "loaded OO", "loaded OS", "loaded SO", "loaded SS"], (top, out[-3000:]))
        self.assertEqual({l.split(" ", 2)[2] for l in child if l.startswith("child ")}, {"true SecurityError"}, child[:5])

    def test_pending_worker_import(self):
        """B556: the same for a script that a worker's importScripts waits for"""
        self.pending_module("""const code = `importScripts("${location.origin}/leaf.js"); postMessage(leaf);`;
          const worker = new Worker(URL.createObjectURL(new Blob([code])));
          worker.onmessage = e => { value = e.data; console.log("import " + value); };""", leaf="self.leaf = 42;")

    def pending_module(self, script, html="", leaf="export const base = 41;", refusal="in-flight network request", name="leaf.js"):
        held, asked = threading.Event(), threading.Event()

        class Handler(http.server.SimpleHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                if self.path == "/" + name:
                    asked.set()
                    held.wait(20)
                super().do_GET()

        slow = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Handler, directory=str(self.root / "site")))
        slow.daemon_threads = True
        threading.Thread(target=slow.serve_forever, daemon=True).start()
        self.addCleanup(slow.server_close)
        self.addCleanup(slow.shutdown)
        self.addCleanup(held.set)
        self.url = f"http://localhost:{slow.server_port}/top.html"
        (self.root / "site" / "top.html").write_text("""<!doctype html><script>
          let n = 0, value = "none";
          %s
          setInterval(() => console.log("tick " + ++n + " " + value), 100);
        </script>%s""" % (script, html))
        (self.root / "site" / "graph.js").write_text("import {base} from './leaf.js'; let count = base; export const next = () => ++count;")
        (self.root / "site" / name).write_text(leaf)
        saved = self.root / "saved"
        save = {"CHECKPOINT_SAVE": str(saved), "CHECKPOINT_SAVE_AFTER": "2", "CHECKPOINT_EXIT": "1"}
        out, top, _ = self.drive("pending", RUN_SECONDS="5", **save)
        self.assertTrue(asked.is_set(), out[-3000:])
        result = [json.loads(l.split(" ", 1)[1]) for l in out.splitlines() if l.startswith("CHECKPOINT ")]
        self.assertEqual(len(result), 1, out[-3000:])
        # (a pattern: of two reasons that hold at once, the save names the one its walk of bridge.js's scopes meets first)
        self.assertRegex(result[0].get("error", ""), refusal, result[0])
        self.assertFalse(saved.exists())
        self.assertIn("tick 10 none", top)
        held.set()
        out, top, _ = self.drive("settled", **save)
        self.assertIn("import 42", top)
        self.assertTrue((saved / "manifest.json").exists(), out[-3000:])
        out, top, _ = self.drive("restored", CHECKPOINT_RESTORE=str(saved), RUN_SECONDS="4")
        self.assertTrue(top and all(line.endswith(" 42") for line in top), (out[-3000:], top[:5]))

    def test_rollback_when_a_runtime_refuses(self):
        """A frame runtime that cannot be saved: nothing is published, the page's image is not kept, and
        both runtimes go on exchanging messages."""
        saved = self.root / "saved"
        out, top, frame = self.drive("source", CHECKPOINT_SAVE=str(saved), CHECKPOINT_SAVE_AFTER="3", CHECKPOINT_EXIT="1", RUN_SECONDS="8")
        result = [json.loads(l.split(" ", 1)[1]) for l in out.splitlines() if l.startswith("CHECKPOINT ")]
        self.assertEqual(len(result), 1, out[-3000:])
        self.assertIn("BroadcastChannel", result[0].get("error", ""), result[0])
        reports = {r["frame"]: r for r in result[0]["runtimes"]}
        self.assertNotIn("error", reports[None], reports)
        self.assertIn("error", reports[1], reports)
        self.assertFalse(saved.exists())
        self.assertFalse(Path(str(saved) + ".saving").exists())
        # (about 20 asks by the attempt at 3 s, about 50 by the end)
        counts = [int(l.split()[2]) for l in frame if l.startswith("FRAME n ")]
        self.assertGreaterEqual(max(counts), 30, frame[-5:])
        self.assertEqual(counts, list(range(1, len(counts) + 1)))


if __name__ == "__main__":
    unittest.main()
