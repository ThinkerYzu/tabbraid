"""A page script that never returns, and a runtime whose viewer or driver ends (GAPS B448). Build
realsite and mrt-api first, then:

    python3 bench/test_slow_script.py

Each case starts its own driver on http-viewer/slow-script.html; no browser, display or network. The
runtime's limit is 2 s here (Firefox's 10 s by default). With VIEWER_BROWSER=1, FIREFOX_BIN and the
Marionette Python, test_browser_button also drives the viewer page in Firefox.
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
                self.send_response(200 if url.path in ("/log", "/page") else 404)
                self.send_header("Content-Type", "text/html; charset=utf-8")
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
        self.after, self.slow = 0, None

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
        self.slow = reply.get("slowScript")
        return self.slow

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
    def each(self, cases, check):
        """check(case) for each case, four at a time: each is its own driver, mostly waiting."""
        def one(case):
            try:
                check(case)
            except Exception as e:
                return f"{case}: {e!r}"
        with ThreadPoolExecutor(4) as pool:
            self.assertEqual([e for e in pool.map(one, cases) if e], [])

    def test_viewer_stops_script(self):
        """With a viewer attached the script goes on past the limit until its user says stop; then
        only that script ends and the page works on, wherever the script ran."""
        def check(at):
            s = Session(self, f"at={at}&child=@CHILD@")
            s.attach()
            end = time.monotonic() + 15
            while not s.poll():
                assert time.monotonic() < end, f"not asked: {s.log}"
            assert s.slow["seconds"] >= LIMIT_S, s.slow
            # (longer than a script with no viewer gets: an attached one is only ever asked)
            waited = time.monotonic() + UNATTENDED_S
            while time.monotonic() < waited:
                assert s.poll(), "ended by itself"
            # (a frame of another site has a runtime of its own: the page beside it works on)
            nth = 1 if at == "crossframe" else 0
            assert not s.logged("after", 0, nth=nth), f"the page went on: {s.log}"
            t = time.monotonic()
            s.call("stop-script", {"session": s.session, "id": s.slow["id"]})
            got = s.logged("after parse" if at == "parse" else "after", 5, poll=True, nth=nth)
            assert got, f"the page did not go on: {s.log}"
            assert got[0] - t < 3, f"{got[0] - t:.1f} s"
            assert got[1] == ("after parse true" if at == "parse" else "after event script job none finished=no"), got
            end = time.monotonic() + 5
            while s.poll():
                assert time.monotonic() < end, "still asked"
            t = time.monotonic()
            s.call("stop", {})
            assert s.proc.wait(timeout=10) == 0, (s.root / "driver.log").read_text()
            assert "error" not in s.report(), s.report()
            if at not in ("crossframe", "worker"):
                assert "Script terminated by timeout at:" in s.console(), s.console()
        self.each(["timer", "listener", "dispatch", "finally", "promise", "frame", "observer", "script", "module", "parse",
                   "worker", "crossframe"], check)

    def test_unattended(self):
        """With no viewer the script is ended after UNATTENDED_S; one that returns by itself before
        that is left alone, and with a viewer however long it runs."""
        def check(case):
            at, attached = case
            s = Session(self, f"at={at}&ms={(LIMIT_S + (UNATTENDED_S if attached else 1)) * 1000}")
            if attached:
                s.attach()
            began = s.logged("looping", 10)
            got = s.logged("after", UNATTENDED_S + 6, poll=attached)
            assert began and got, s.log
            assert got[1].endswith("finished=" + ("no" if at == "timer" else "yes")), got
            if at == "timer":
                assert UNATTENDED_S - 1 <= got[0] - began[0] <= UNATTENDED_S + 3, got[0] - began[0]
            s.call("stop", {})
            assert s.proc.wait(timeout=10) == 0
            assert ("Script terminated" in s.console()) == (at == "timer")
        self.each([("timer", False), ("long", False), ("long", True)], check)

    def test_processes_end(self):
        """The driver told to stop (the viewer's stop, SIGTERM) or killed while a page script loops:
        every process it started is gone within seconds, the page's or a frame's runtime alike. A
        script still under the limit asks nothing, so its runtime is killed after the stop's grace."""
        def check(case):
            at, how, limit = case
            s = Session(self, f"at={at}&child=@CHILD@", unattended=600, limit=limit)
            assert s.logged("looping", 10), "no loop"
            time.sleep(1.5 if at == "crossframe" else 0.5)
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


if __name__ == "__main__":
    unittest.main()
