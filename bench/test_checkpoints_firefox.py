"""Persistent checkpoints on the Firefox bridge drivers (task 5f15f): from firefox-hibernate,
  MOZ_HEADLESS=1 FIREFOX_BIN=/path/to/firefox ./mach python /path/to/tabbraid/bench/test_checkpoints_firefox.py

Build realsite first (mrt-js: cargo build --release --bin realsite). From an agent's shell unset
WAYLAND_DISPLAY, MOZ_ENABLE_WAYLAND and GDK_BACKEND (TESTING-GUIDE, compare_bridge.py).

The page, of localhost, has two frames of 127.0.0.1, on two ports: another site, so the first runs in
a frame runtime of its own, and the second, of that site but another origin, runs there as a root
window (DESIGN G3), as Firefox runs both in 127.0.0.1's process. The page asks both every 150 ms;
each counts the asks and answers with its count, and the first answers over a MessageChannel port too.
The driver (bench/mini_realsites.py) saves the page and the frame runtime together (CHECKPOINT_SAVE),
then a new run starts both from the images (CHECKPOINT_RESTORE), with a new bridge tab:

- in the merged loop (the stepped driver, no INTERACTIVE), and on the real clock (INTERACTIVE=1 with
  MRT_FRAME_REAL_CLOCK=1 and the background driver's lean tab, MRT_NO_MIRROR=1);
- after the restore each frame's count and the page's asks go on from the save, each once and in
  order; the answers' source is the frame's WindowProxy; reading the first frame's document is still
  a SecurityError; the port's messages go on;
- a root window holding a BroadcastChannel refuses: nothing is published, both runtimes go on.
"""
import functools
import http.server
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
PROFILE = "checkpoint-firefox-test"

TOP = """<!doctype html><p>top</p>
<iframe id=a name=a src="http://127.0.0.1:{port}/child.html?a"></iframe>
<iframe id=b name=b src="http://127.0.0.1:{other}/child.html?b"></iframe><script>
let sent = 0, inner = null; const a = document.getElementById('a'), b = document.getElementById('b');
addEventListener('message', e => {
  const f = e.data.who === 'a' ? a : b;
  console.log('TOP got ' + e.data.who + ' ' + e.data.count + ' ask ' + e.data.ask + ' ' + (e.source === f.contentWindow));
});
const ch = new MessageChannel();
ch.port1.onmessage = e => console.log('TOP port ' + e.data.count);
let loaded = 0;
const go = () => { if (++loaded < 2) return;
  a.contentWindow.postMessage('port', '*', [ch.port2]);
  setInterval(() => {
    sent++;
    a.contentWindow.postMessage({ ask: sent }, '*');
    b.contentWindow.postMessage({ ask: sent }, '*');
    if (sent % 10 === 0) {
      let doc; try { doc = a.contentWindow.document ? 'readable' : 'none'; } catch (e) { doc = e.name; }
      // (task b99e8b26) the frame in the first one, by its index and name there
      const child = a.contentWindow;
      inner ??= child[0];
      console.log('TOP check ' + sent + ' ' + doc + ' ' + (frames[1] === b.contentWindow) + ' ' +
        (child.length === 1 && inner === child[0] && inner === child.inner && inner.parent === child));
    }
  }, 150); };
a.addEventListener('load', go); b.addEventListener('load', go);
</script>"""
CHILD = """<!doctype html><p>child</p><script>
const who = location.search.slice(1); let n = 0, port = null, other = null;{hold}
if (who === 'a') { const f = document.createElement('iframe'); f.name = 'inner'; document.body.append(f); }
addEventListener('message', e => {
  if (e.ports.length) { port = e.ports[0]; return; }
  n++; console.log('FRAME ' + who + ' n ' + n + ' ask ' + e.data.ask + ' ' + location.origin);
  parent.postMessage({ who, count: n, ask: e.data.ask }, '*');
  if (port) port.postMessage({ count: n });
  // (task 7f4cfbed) the other frame, by its index and name in the page, whose parent is this frame's
  const now = parent[who === 'a' ? 1 : 0];
  other ??= now;
  if (n % 10 === 0) console.log('FRAME ' + who + ' other ' + (other === now && now === parent[who === 'a' ? 'b' : 'a'] && other.parent === parent && parent.length === 2));
});
</script>"""


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def serve(directory):
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=str(directory))
    handler.log_message = lambda *args: None
    server = http.server.ThreadingHTTPServer(("0.0.0.0", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


class FirefoxCheckpoints(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="mrt-checkpoints-firefox-")
        self.root = Path(self.tmp.name)
        site = self.root / "site"
        site.mkdir()
        self.servers = [serve(site), serve(site)]
        port, other = (s.server_port for s in self.servers)
        (site / "top.html").write_text(TOP.replace("{port}", str(port)).replace("{other}", str(other)))
        hold = " const held = new BroadcastChannel('kept');" if self._testMethodName.startswith("test_rollback") else ""
        (site / "child.html").write_text(CHILD.replace("{hold}", hold))
        self.url = f"http://localhost:{port}/top.html"

    def tearDown(self):
        for server in self.servers:
            server.shutdown()
            server.server_close()
        if os.environ.get("CHECKPOINT_KEEP"):
            shutil.copytree(self.root, os.environ["CHECKPOINT_KEEP"], dirs_exist_ok=True)
        self.tmp.cleanup()

    def drive(self, run, seconds, **extra):
        """Run the driver with Firefox until it ends or `seconds` pass; returns its stdout and the
        page's and the frame runtime's console lines (the root window's are the frame runtime's)."""
        logs = self.root / run
        env = {k: v for k, v in os.environ.items() if not k.startswith(("MRT_", "API_", "REALSITE", "REPLAY", "BRIDGE_", "MINI_", "CHECKPOINT_"))
               and k not in ("VIEWER_HTTP", "NO_FIREFOX", "INTERACTIVE", "INTERACTIVE_S", "RENDER", "WAYLAND_DISPLAY", "MOZ_ENABLE_WAYLAND", "GDK_BACKEND")}
        if os.environ.get("REALSITE_BIN"):
            env["REALSITE_BIN"] = os.environ["REALSITE_BIN"]
        profile = self.root / f"profile-{run}"
        profile.mkdir()
        env.update(MOZ_HEADLESS="1", HEADLESS="1", MOZ_REMOTE_ALLOW_SYSTEM_ACCESS="1", ONLY="demo",
                   MARIONETTE_PORT=str(free_port()), EXTRA_SITES=json.dumps({"demo": self.url}), REALSITES_PROFILE=str(profile),
                   MINI_OUT=str(logs / "result.json"), MINI_DIR=str(logs), REALSITE_ARGS="--console", WALL_LIMIT=str(int(seconds)),
                   CHECKPOINT_PROFILE=PROFILE, MRT_CONSOLE_DIR=str(logs / "console"), MISSING_LOG="0", **extra)
        with subprocess.Popen([sys.executable, str(HERE / "mini_realsites.py")], env=env, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, text=True, start_new_session=True) as proc:
            timer = threading.Timer(seconds + 60, lambda: os.killpg(proc.pid, 9))
            timer.start()
            try:
                out = proc.stdout.read()
            finally:
                timer.cancel()
                proc.wait()
        logs.mkdir(exist_ok=True)
        (logs / "driver.out").write_text(out)
        lines = lambda path: [l.split("console: ", 1)[1] for l in path.read_text(errors="replace").splitlines() if "console: " in l] if path.exists() else []
        return out, lines(logs / "demo.log"), lines(logs / "demo-frame1.log")

    def checkpoint_result(self, out):
        result = [json.loads(l.split(" ", 1)[1]) for l in out.splitlines() if l.startswith("CHECKPOINT ")]
        self.assertEqual(len(result), 1, out[-4000:])
        return result[0]

    def save_and_restore(self, **mode):
        saved = self.root / "saved"
        out, top, frame = self.drive("source", 60, CHECKPOINT_SAVE=str(saved), CHECKPOINT_SAVE_AFTER="4", CHECKPOINT_EXIT="1", **mode)
        result = self.checkpoint_result(out)
        self.assertIn("published", result, result)
        # (task 19e0d) the launcher refused none of the runtimes' requests, a root window's included
        self.assertNotIn(" refused: ", out)
        self.assertEqual(sorted(r["frame"] for r in result["runtimes"] if r["frame"] is not None), [1], result)
        manifest = json.loads((saved / "manifest.json").read_text())
        self.assertEqual([f["id"] for f in manifest["frames"]], [1])
        # the second frame is a root window of the first one's runtime, embedded by the page
        roots = [f for f in manifest["frameTable"] if f["id"] != f["host"]]
        self.assertEqual([(f["id"], f["host"], f["parent"]) for f in roots], [(2, 1, None)], manifest["frameTable"])
        self.assertFalse(Path(str(saved) + ".saving").exists())
        for who in "ab":
            self.assertTrue([l for l in frame if l.startswith(f"FRAME {who} n ")], (who, frame[-10:], out[-3000:]))

        out, top2, frame2 = self.drive("restored", 25, CHECKPOINT_RESTORE=str(saved), **mode)
        self.assertIn("frames made again in the bridge tab", out, out[-3000:])
        self.assertNotIn(" refused: ", out)
        for who in "ab":
            got = [l.split() for l in frame2 if l.startswith(f"FRAME {who} n ")]
            self.assertTrue(got, (who, out[-3000:], frame2[-10:]))
            # its count and the page's asks go on from the save, each ask once, in order, at its origin
            first_n, first_ask = int(got[0][3]), int(got[0][5])
            self.assertGreater(first_n, 1)
            self.assertIn(f"FRAME {who} n {first_n - 1} ask {first_ask - 1} {got[0][6]}", frame)
            self.assertEqual([int(g[3]) for g in got], list(range(first_n, first_n + len(got))))
            self.assertEqual([int(g[5]) for g in got], list(range(first_ask, first_ask + len(got))))
            self.assertEqual({g[6] for g in got}, {g[6] for g in (l.split() for l in frame if l.startswith(f"FRAME {who} n "))})
            others = [l for l in frame2 if l.startswith(f"FRAME {who} other ")]
            self.assertEqual(set(others), {f"FRAME {who} other true"}, frame2[-10:])
            # the page gets the answers, each from its frame's WindowProxy
            answers = [l.split() for l in top2 if l.startswith(f"TOP got {who} ")]
            self.assertTrue(answers and all(a[-1] == "true" for a in answers), (who, top2[-5:]))
            counts = [int(a[3]) for a in answers]
            self.assertEqual(counts, list(range(counts[0], counts[0] + len(counts))))
        # another origin's document is still out of reach, frames[1] is the second frame's proxy,
        # and the proxy of the frame inside the first one is still that frame's
        checks = [l.split() for l in top2 if l.startswith("TOP check ")]
        self.assertTrue(checks and all(c[3:] == ["SecurityError", "true", "true"] for c in checks), top2[-5:])
        # the port whose ends are in the two runtimes: its counts go on, each once
        ported = [int(l.split()[2]) for l in top2 if l.startswith("TOP port ")]
        self.assertTrue(ported, top2[-5:])
        self.assertEqual(ported, list(range(ported[0], ported[0] + len(ported))))
        self.assertIn(f"TOP port {ported[0] - 1}", top)

    def rollback(self, **mode):
        saved = self.root / "saved"
        out, top, frame = self.drive("source", 30, CHECKPOINT_SAVE=str(saved), CHECKPOINT_SAVE_AFTER="4", CHECKPOINT_EXIT="1", **mode)
        result = self.checkpoint_result(out)
        self.assertIn("BroadcastChannel", result.get("error", ""), result)
        reports = {r["frame"]: r for r in result["runtimes"]}
        self.assertNotIn("error", reports[None], reports)
        self.assertIn("error", reports[1], reports)
        self.assertFalse(saved.exists())
        self.assertFalse(Path(str(saved) + ".saving").exists())
        # both go on: the asks after the attempt at 4 s are answered, in order, each once
        for who in "ab":
            counts = [int(l.split()[3]) for l in frame if l.startswith(f"FRAME {who} n ")]
            self.assertEqual(counts, list(range(1, len(counts) + 1)))
            self.assertGreaterEqual(len(counts), 40, (who, frame[-5:]))

    def test_merged_loop(self):
        self.save_and_restore()

    # (the real clock as the background driver runs it: a lean bridge tab, MRT_NO_MIRROR=1; a page
    # mirrored into the tab is refused, `mirror.on`)
    def test_real_clock(self):
        self.save_and_restore(INTERACTIVE="1", MRT_FRAME_REAL_CLOCK="1", INTERACTIVE_S="20", MRT_NO_MIRROR="1")

    def test_rollback_merged_loop(self):
        self.rollback()

    def test_rollback_real_clock(self):
        self.rollback(INTERACTIVE="1", MRT_FRAME_REAL_CLOCK="1", INTERACTIVE_S="10", MRT_NO_MIRROR="1")


if __name__ == "__main__":
    unittest.main()
