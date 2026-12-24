"""A page script that never returns, what a stopped page still runs, and a runtime whose viewer or
driver ends (GAPS B448, B460). Build
realsite and mrt-api first, then:

    python3 bench/test_slow_script.py

Each case starts its own driver on http-viewer/slow-script.html; no browser, display or network. The
runtime's limit is 2 s here (Firefox's 10 s by default). With VIEWER_BROWSER=1, FIREFOX_BIN and the
Marionette Python, test_browser_button and test_browser_reload also drive the viewer page in Firefox.
"""
from concurrent.futures import ThreadPoolExecutor
import http.server
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from urllib.parse import parse_qs, quote, unquote, urlsplit
from urllib.request import Request, urlopen

HERE = Path(__file__).resolve().parent
LIMIT_S, UNATTENDED_S = 2, 4
# what slow-script.html's LATER logs, and a new document's custom element
LATER = {"timeout", "interval", "string", "frame", "idle", "job", "rejected", "async", "generator", "thenable", "microtask", "fetch",
         "text", "message", "postMessage", "object", "bound", "mutation", "resize", "intersection", "task", "image", "worker",
         "external", "module", "import", "wasm", "element"}


def running(pid):
    """Whether process `pid` is there and no zombie."""
    try:
        return Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[0] != "Z"
    except OSError:
        return False


class Session:
    """A driver on slow-script.html?`query`, its page's log and its viewer API."""

    def __init__(self, test, query, unattended=UNATTENDED_S, limit=LIMIT_S):
        self.log, self.arrived = [], threading.Condition()
        session = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                url = urlsplit(self.path)
                body = b""
                if url.path == "/log":
                    with session.arrived:
                        session.log.append((time.monotonic(), unquote(url.query)))
                        session.arrived.notify_all()
                elif url.path == "/page":
                    body = (HERE / "http-viewer/slow-script.html").read_bytes()
                elif url.path == "/plain":
                    body = b"<p>another document</p><script>setTimeout(() => fetch('/log?plain timer'), 1000); fetch('/log?plain script')</script>"
                elif url.path == "/later.js":
                    body = b"log('later import')" if url.query else b"log('later external')"
                self.send_response(200 if url.path in ("/log", "/page", "/plain", "/later.js") else 404)
                self.send_header("Content-Type", "text/javascript" if url.path == "/later.js" else "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *args):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        port = self.server.server_port
        self.tmp = tempfile.TemporaryDirectory(prefix="mrt-slow-script-")
        self.root = Path(self.tmp.name)
        (self.root / "seed").mkdir()
        query = query.replace("@CHILD@", quote(f"http://127.0.0.1:{port}/page?at=timer", safe=""))
        env = {k: v for k, v in os.environ.items() if not k.startswith(("MRT_", "VIEWER_", "MINI_", "API_", "REALSITE", "INTERACTIVE"))}
        env.update(VIEWER_HTTP="127.0.0.1:0", NO_FIREFOX="1", API_PROCESS="all", REALSITES_PROFILE=str(self.root / "seed"),
                   MRT_VIEWER_STORE=str(self.root / "store"), MRT_CONSOLE_DIR=str(self.root / "console"),
                   MINI_DIR=str(self.root / "out"), MINI_OUT=str(self.root / "report.json"), ONLY="page",
                   EXTRA_SITES=json.dumps({"page": f"http://localhost:{port}/page?{query}"}),
                   MRT_SLOW_SCRIPT_MS=str(limit * 1000), VIEWER_UNATTENDED_SCRIPT_S=str(unattended))
        self.stderr = open(self.root / "driver.log", "w")
        self.proc = subprocess.Popen([sys.executable, "-S", str(HERE / "mini_realsites.py")], env=env,
                                     stdout=subprocess.PIPE, stderr=self.stderr, text=True)
        test.addCleanup(self.close)
        line = self.proc.stdout.readline()
        assert line.startswith("VIEWER_URL "), line + (self.root / "driver.log").read_text()
        self.viewer_url = line.split()[1]
        parsed = urlsplit(self.viewer_url)
        self.origin, self.token = f"{parsed.scheme}://{parsed.netloc}", parse_qs(parsed.query)["token"][0]
        threading.Thread(target=self.proc.stdout.read, daemon=True).start()
        self.pid = self.call("runtimes")[0]["pid"]
        self.after, self.slow, self.notice, self.batches = 0, None, None, []

    def call(self, path, body=None):
        req = Request(f"{self.origin}/api/{path}", data=None if body is None else json.dumps(body).encode(),
                      headers={"X-Viewer-Token": self.token, "Content-Type": "application/json"})
        with urlopen(req, timeout=10) as response:
            return json.load(response)

    def attach(self):
        self.session = self.call("attach", {"runtime": "page", "viewport": [800, 600]})["session"]

    def poll(self):
        """One poll, as the viewer page makes them; what it says of a slow script."""
        reply = self.call(f"poll?session={self.session}&after={self.after}")
        for batch in reply["batches"]:
            self.after = batch["seq"]
            self.batches.append(batch)
        if reply["batches"]:
            self.call("input", {"session": self.session, "ack": self.after, "events": []})
        self.notice = reply.get("notice", {}).get("text")
        self.slow = reply.get("slowScript")
        return self.slow

    def poll_for(self, seconds):
        """Polls for `seconds`: whether a script was past the limit meanwhile."""
        end, asked = time.monotonic() + seconds, False
        while time.monotonic() < end:
            asked = bool(self.poll()) or asked
        return asked

    def node(self, name):
        """The copy's id of the element with id `name`, in the batches so far; None if it has none."""
        found = []
        def walk(v):
            if isinstance(v, dict):
                if ["id", name] in v.get("a", []):
                    found.append(v["i"])
                v = list(v.values())
            if isinstance(v, list):
                for x in v:
                    walk(x)
        walk([b["ops"] for b in self.batches])
        return found[-1] if found else None

    def click(self, name):
        self.call("input", {"session": self.session, "ack": self.after, "events": [{
            "type": "click", "iface": "MouseEvent", "target": self.node(name), "active": None, "task": 1, "bubbles": True,
            "cancelable": True, "composed": True, "fields": {"button": 0}}]})

    def later(self, who, since=0):
        """The kinds of script that logged "later", in the document `who`, after `since`."""
        with self.arrived:
            return {line[len(who + "later "):] for at, line in self.log if at > since and line.startswith(who + "later ")}

    def logged(self, start, timeout, poll=False, nth=0):
        """When the page logged its line `nth` that starts with `start`, and the line; None after `timeout` s."""
        end = time.monotonic() + timeout
        while True:
            with self.arrived:
                got = ([entry for entry in self.log if entry[1].startswith(start)] + [None] * (nth + 1))[nth]
                if got or time.monotonic() > end:
                    return got
                if not poll:
                    self.arrived.wait(0.1)
            if poll:
                self.poll()

    def replaced(self):
        """Waits until another runtime is the page. (Its scripts run, and log, before it is.)"""
        end = time.monotonic() + 10
        while self.call("runtimes")[0]["pid"] == self.pid:
            assert time.monotonic() < end, "the same runtime"
            time.sleep(0.05)

    def descendants(self):
        """The pids below the driver now: its runtimes and API processes."""
        out, todo = [], [self.proc.pid]
        while todo:
            pid = todo.pop()
            for task in Path(f"/proc/{pid}/task").glob("*/children"):
                kids = [int(p) for p in task.read_text().split()]
                out += kids
                todo += kids
        return out

    def report(self):
        return json.loads((self.root / "report.json").read_text())["page"]

    def console(self):
        return "\n".join(p.read_text() for p in (self.root / "console").glob("*.json"))

    def close(self):
        if self.proc.poll() is None:
            left = self.descendants()
            self.proc.kill()
            self.proc.wait()
            for pid in left:
                if running(pid):
                    os.kill(pid, signal.SIGKILL)
        self.stderr.close()
        self.server.shutdown()
        self.server.server_close()
        self.tmp.cleanup()


@unittest.skipUnless(sys.platform == "linux", "reads /proc")
class SlowScript(unittest.TestCase):
    maxDiff = None
    def each(self, cases, check):
        """check(case) for each case, four at a time: each is its own driver, mostly waiting."""
        def one(case):
            try:
                check(case)
            except Exception as e:
                return f"{case}: {e!r}"
        with ThreadPoolExecutor(4) as pool:
            self.assertEqual([e for e in pool.map(one, cases) if e], [])

    def stop(self, s):
        """Waits until the viewer of `s` is asked about a script, and stops it. When that was."""
        end = time.monotonic() + 15
        while not s.poll():
            assert time.monotonic() < end, f"not asked: {s.log}"
        assert s.slow["seconds"] >= LIMIT_S, s.slow
        # (longer than a script with no viewer gets: an attached one is only ever asked)
        waited = time.monotonic() + UNATTENDED_S
        while time.monotonic() < waited:
            assert s.poll(), "ended by itself"
        t = time.monotonic()
        s.call("stop-script", {"session": s.session, "id": s.slow["id"]})
        while s.poll():
            assert time.monotonic() < t + 5, "still asked"
        return t

    def test_viewer_stops_script(self):
        """With a viewer attached the script goes on past the limit until its user says stop. Then no
        other script of that page runs, wherever the stopped one ran, and nothing is asked again; the
        page's document is there and its link works, and the next document's scripts run."""
        def check(at):
            s = Session(self, f"at={at}")
            s.attach()
            t = self.stop(s)
            assert not s.poll_for(LIMIT_S + 2), f"asked again: {s.log}"
            assert not s.later("", t), f"ran after the stop: {s.later('', t)}"
            assert not s.logged("after", 0), s.log
            assert s.notice and "scripts of this page were stopped" in s.notice, s.notice
            assert s.node("rest"), "the document is not whole"
            s.click("link")
            # (the session ends with the document: the viewer attaches again)
            assert s.logged("next looping", 10), s.log
            assert s.logged("next after event script job none finished=no", 10), s.log
            time.sleep(1)
            assert s.later("next ") == LATER, LATER ^ s.later("next ")
            assert not s.later("", t), f"ran after the stop: {s.later('', t)}"
            s.call("stop", {})
            assert s.proc.wait(timeout=10) == 0, (s.root / "driver.log").read_text()
            assert "error" not in s.report(), s.report()
        self.each(["timer", "interval", "listener", "dispatch", "finally", "promise", "frame", "observer", "script", "module",
                   "parse"], check)

    def test_reload_runs_scripts_again(self):
        """The toolbar's Reload on a stopped page, as the viewer sends it: the same URL in a new
        runtime, whose scripts run."""
        s = Session(self, "at=timer")
        s.attach()
        t = self.stop(s)
        self.assertFalse(s.poll_for(1))
        s.call("input", {"session": s.session, "ack": s.after, "events": [{"type": "viewer-history", "delta": 0, "task": 1}]})
        self.assertTrue(s.logged("looping", 10, nth=1), s.log)
        self.assertGreater(s.logged("looping", 0, nth=1)[0], t)
        s.replaced()
        # (the new document loops too: stopped again, it is as the first one was)
        s.attach()
        s.after = 0
        self.stop(s)
        self.assertFalse(s.poll_for(LIMIT_S + 1), s.log)

    def test_reload_with_an_endless_unload(self):
        """An unload listener that never returns holds up a reload until the viewer's user stops it: then the
        new document loads. The driver told to stop meanwhile ends in time."""
        s = Session(self, "at=unload")
        s.attach()
        self.stop(s)
        s.replaced()
        self.assertTrue(s.logged("looping", 10, nth=1), s.log)
        t = time.monotonic()
        time.sleep(0.5)
        pids = s.descendants()
        s.call("stop", {})
        s.proc.wait(timeout=12)
        self.assertLess(time.monotonic() - t, 10)
        self.assertEqual([p for p in pids if running(p)], [])

    def test_stop_is_one_windows(self):
        """A stop blocks the scripts of the script's own window: with a frame, of either site, or a
        worker in the loop, the page beside it goes on. The frame's next document runs its scripts."""
        def check(at):
            s = Session(self, f"at={at}&child=@CHILD@%26who=child")
            s.attach()
            t = self.stop(s)
            assert s.logged("after event script job none finished=no", 5, poll=True), s.log
            assert not s.poll_for(LIMIT_S + 2), f"asked again: {s.log}"
            assert LATER - s.later("") <= {"element"}, LATER - s.later("")
            assert not s.later("child ", t) and not s.logged("child after", 0), s.log
            assert not s.later("in worker") and "in worker" not in s.later(""), s.log
            says = {"worker": "A worker of this page was stopped"}.get(at, "scripts of ")
            assert s.notice and says in s.notice, s.notice
            if at == "sameframe":
                assert s.logged("plain script", 15, poll=True) and s.logged("plain timer", 5, poll=True), s.log
                # (the frame's window is kept for its next document, B379: the stopped one's observers
                # and listeners could run again, but its timers are gone, and the loop with them)
                assert not s.logged("child after", 0) and not s.logged("child looping", 0, nth=1), s.log
            s.call("stop", {})
            assert s.proc.wait(timeout=10) == 0, (s.root / "driver.log").read_text()
            assert "error" not in s.report(), s.report()
        self.each(["sameframe", "crossframe", "worker"], check)

    def test_unattended(self):
        """With no viewer the script is ended after UNATTENDED_S, once, and a viewer that attaches later
        is told; one that returns by itself before that is left alone, and with a viewer however long
        it runs."""
        def check(case):
            at, attached = case
            s = Session(self, f"at={at}&ms={(LIMIT_S + (UNATTENDED_S if attached else 1)) * 1000}")
            if attached:
                s.attach()
            began = s.logged("looping", 10)
            assert began, s.log
            if at == "interval":
                time.sleep(UNATTENDED_S + 2)
                s.attach()
                assert not s.poll_for(LIMIT_S + 2), "still runs, or again"
                assert s.notice and "scripts of this page were stopped" in s.notice, s.notice
                assert s.node("rest") and not s.logged("after", 0), s.log
            else:
                got = s.logged("after", UNATTENDED_S + 6, poll=attached)
                assert got and got[1].endswith("finished=yes"), s.log
            s.call("stop", {})
            assert s.proc.wait(timeout=10) == 0
            assert s.console().count("Script terminated by timeout at:") == (at == "interval"), s.console()
        self.each([("interval", False), ("long", False), ("long", True)], check)

    def test_processes_end(self):
        """The driver told to stop (the viewer's stop, SIGTERM) or killed while a page script loops:
        every process it started is gone within seconds, the page's or a frame's runtime alike. A
        script still under the limit asks nothing, so its runtime is killed after the stop's grace."""
        def check(case):
            at, how, limit = case
            s = Session(self, f"at={at}&child=@CHILD@%26who=child", unattended=600, limit=limit)
            assert s.logged("child looping" if at == "crossframe" else "looping", 10), "no loop"
            time.sleep(0.5)
            pids = s.descendants()
            assert s.pid in pids, pids
            t = time.monotonic()
            if how == "stop":
                s.call("stop", {})
            else:
                s.proc.send_signal(how)
            s.proc.wait(timeout=12)
            while any(map(running, pids)):
                assert time.monotonic() - t < 12, [p for p in pids if running(p)]
                time.sleep(0.05)
            took = time.monotonic() - t
            assert took < (4 if how == signal.SIGKILL else 9), f"{took:.1f} s"
            if at == "timer" and how != signal.SIGKILL:
                assert ("did not end within 5 s" in s.report().get("error", "")) == (limit == 600), s.report()
            print(f"  {at}, {how}, limit {limit} s: {len(pids)} processes gone after {took:.1f} s", flush=True)
        self.each([(at, how, LIMIT_S) for at in ("timer", "worker", "crossframe", "none") for how in ("stop", signal.SIGTERM, signal.SIGKILL)] +
                  [(at, how, 600) for at in ("timer", "worker", "crossframe") for how in ("stop", signal.SIGTERM)], check)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_button(self):
        """The viewer page offers Stop script while the script runs, before its first copy too, and
        shows the page once it ended."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        s = Session(self, "at=parse", unattended=600)
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], headless=True)
        browser.start_session()
        try:
            browser.navigate(s.viewer_url)
            state = lambda: browser.execute_script(
                'return [document.getElementById("stop-script").hidden, document.getElementById("status").textContent];')
            seen = [state()]
            def until(test, timeout=10):
                end = time.monotonic() + timeout
                while not test(seen[-1]):
                    self.assertLess(time.monotonic(), end, seen)
                    time.sleep(0.1)
                    got = state()
                    if got != seen[-1]:
                        seen.append(got)
            until(lambda now: not now[0])
            self.assertRegex(seen[-1][1], r"^A script on this page has been running for \d+ s$")
            browser.find_element("id", "stop-script").click()
            until(lambda now: now[0] and now[1].startswith("Connected"))
            self.assertTrue(browser.execute_script(
                'return !!document.getElementById("page").contentDocument.getElementById("rest");'))
            print("  " + " -> ".join(map(str, seen)), flush=True)
        finally:
            firefox_exit.close(browser)

    @unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Firefox")
    def test_browser_reload(self):
        """After Stop script the viewer's Reload button loads the page again, and its scripts run."""
        from marionette_driver.marionette import Marionette
        import firefox_exit
        s = Session(self, "at=timer", unattended=600)
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], headless=True)
        browser.start_session()
        try:
            browser.navigate(s.viewer_url)
            shown = lambda: browser.execute_script("""return {status: document.getElementById("status").textContent,
                stop: !document.getElementById("stop-script").hidden, reload: !document.getElementById("reload").disabled};""")
            def until(test, timeout=15):
                end = time.monotonic() + timeout
                while not test(shown()):
                    self.assertLess(time.monotonic(), end, (shown(), s.log))
                    time.sleep(0.1)
            until(lambda now: now["stop"])
            browser.find_element("id", "stop-script").click()
            until(lambda now: not now["stop"] and now["reload"] and "scripts of this page were stopped" in now["status"])
            stopped = time.monotonic()
            time.sleep(1)
            self.assertIsNone(s.logged("looping", 0, nth=1), s.log)
            self.assertEqual(s.later("", stopped), set())
            browser.find_element("id", "reload").click()
            self.assertTrue(s.logged("looping", 10, nth=1), s.log)
            s.replaced()
            # (the new document's loop is asked about in its turn, and the old notice is gone)
            until(lambda now: now["stop"])
            browser.find_element("id", "stop-script").click()
            until(lambda now: not now["stop"] and now["reload"] and now["status"].startswith("Connected"))
        finally:
            firefox_exit.close(browser)


if __name__ == "__main__":
    unittest.main()
