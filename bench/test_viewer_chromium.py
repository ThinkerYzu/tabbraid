"""The HTTP viewer in Chromium, which shows a 2d canvas in a way of its own (canvas2d.js, picture):

    VIEWER_BROWSER=1 python3 bench/test_viewer_chromium.py

It drives a headless Chromium with the DevTools protocol over a pipe, so nothing shows on the screen. No
Firefox and no runtime: each test publishes the page's nodes itself. CHROMIUM_BIN names the browser, a
Chromium, a Chrome or a chrome-headless-shell; without one the tests are skipped.
"""
import base64
import contextlib
import glob
import http.server
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest

from test_viewer_webkit import FIND, Base, CanvasChecks, Nodes

CHROMIUM = (os.environ.get("CHROMIUM_BIN") or shutil.which("google-chrome") or shutil.which("chromium")
            or next(iter(sorted(glob.glob(os.path.expanduser("~/.cache/ms-playwright/chromium_headless_shell-*/*/chrome-headless-shell")), reverse=True)), None))


class Chromium:
    """A headless Chromium with the calls of test_viewer_webkit.WebKit that the canvas tests use"""

    def __init__(self):
        self.last, self.session, self.frames = 0, None, None
        self.profile = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        theirs_in, self.to = os.pipe()
        self.replies, theirs_out = os.pipe()
        # The browser reads commands from descriptor 3 and writes to 4
        launch = ("import os, sys; r, w = os.dup(int(sys.argv[1])), os.dup(int(sys.argv[2])); "
                  "os.dup2(r, 13); os.dup2(w, 14); os.dup2(13, 3); os.dup2(14, 4); os.execv(sys.argv[3], sys.argv[3:])")
        self.process = subprocess.Popen(
            [sys.executable, "-c", launch, str(theirs_in), str(theirs_out), CHROMIUM, "--headless", "--no-sandbox", "--disable-gpu", "--no-first-run",
             "--remote-debugging-pipe", "--user-data-dir=" + self.profile.name, "--window-size=1200,900", "about:blank"],
            pass_fds=[theirs_in, theirs_out], stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        os.close(theirs_in)
        os.close(theirs_out)
        self.replies = os.fdopen(self.replies, "rb")
        self.rest = b""
        try:
            page = next(t for t in self.call("Target.getTargets")["targetInfos"] if t["type"] == "page")
            self.session = self.call("Target.attachToTarget", targetId=page["targetId"], flatten=True)["sessionId"]
            self.call("Page.enable")
        except BaseException:
            self.close()
            raise

    def close(self):
        self.session = None
        with contextlib.suppress(OSError, EOFError, RuntimeError):
            self.call("Browser.close")
        with contextlib.suppress(OSError):
            os.close(self.to)
        try:
            self.process.wait(10)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
        self.replies.close()
        self.profile.cleanup()

    def send(self, method, **params):
        self.last += 1
        message = {"id": self.last, "method": method, "params": params, **({"sessionId": self.session} if self.session else {})}
        os.write(self.to, json.dumps(message).encode() + b"\0")
        return self.last

    def call(self, method, **params):
        ident = self.send(method, **params)
        while True:
            while b"\0" not in self.rest:
                data = self.replies.read1(1 << 20)
                if not data:
                    raise EOFError("Chromium ended")
                self.rest += data
            message, _, self.rest = self.rest.partition(b"\0")
            message = json.loads(message)
            if message.get("method") == "Page.screencastFrame":
                self.frames.append(message["params"]["data"])
                self.send("Page.screencastFrameAck", sessionId=message["params"]["sessionId"])
            if message.get("id") == ident:
                if "error" in message:
                    raise RuntimeError(f"{method}: {message['error']}")
                return message["result"]

    def navigate(self, url):
        self.call("Page.navigate", url=url)
        while self.script("return document.readyState") != "complete":
            time.sleep(0.02)

    def script(self, source, *args):
        result = self.call("Runtime.evaluate", expression=f"(function() {{{source}\n}})(...{json.dumps(args)})", returnByValue=True, awaitPromise=True)
        if "exceptionDetails" in result:
            raise RuntimeError(json.dumps(result["exceptionDetails"])[:1000])
        return result["result"].get("value")

    def pixels(self, points, shot=None):
        """The colors at points of the current window, as [red, green, blue]; `shot`: of this picture of it"""
        return self.script("""const [shot, points] = arguments;
            return createImageBitmap(new Blob([Uint8Array.from(atob(shot), c => c.charCodeAt(0))], {type: "image/png"})).then(image => {
              const ctx = new OffscreenCanvas(image.width, image.height).getContext("2d"), scale = image.width / innerWidth;
              ctx.drawImage(image, 0, 0);
              return points.map(([x, y]) => Array.from(ctx.getImageData(Math.floor(x * scale), Math.floor(y * scale), 1, 1).data).slice(0, 3));
            });""", shot or self.call("Page.captureScreenshot", format="png")["data"], points)

    @contextlib.contextmanager
    def filmed(self):
        """Collect every frame that the browser shows, as `frames`"""
        self.frames = []
        self.call("Page.startScreencast", format="png", everyNthFrame=1)
        yield
        self.call("Page.stopScreencast")


@unittest.skipUnless(CHROMIUM, "missing: a Chromium (CHROMIUM_BIN)")
@unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive Chromium")
class Canvas2D(CanvasChecks, Base):
    Browser = Chromium

    def stats(self):
        return self.browser.script("return mrtCanvas2DStats()")

    def one(self, width=80, height=40):
        """Show a page with one canvas, "top", red and green"""
        nodes = Nodes()
        html = nodes.document(nodes.el("canvas", [("id", "top"), ("width", str(width)), ("height", str(height))], [nodes.text("no canvas")]))
        self.browser.navigate(self.service.url)
        self.show(html, more=[["c2d", [[nodes.ids["top"], self.fill("#f00", "#0f0", width, height)]]]])
        self.shows([self.RED, self.GREEN], "top")
        return nodes.ids["top"]

    def test_browser_copy_has_no_scripts(self):
        """The copy's sandbox stays without allow-scripts"""
        self.one()
        self.assertEqual(self.browser.script("return document.getElementById('page').getAttribute('sandbox')"), "allow-same-origin")

    def test_browser_canvas_in_a_shadow_tree(self):
        """A canvas in a shadow tree, one that moves out of it, and one drawn before it is in the page"""
        nodes = Nodes()
        canvas = lambda name: nodes.el("canvas", [("id", name), ("width", "80"), ("height", "40")], [nodes.text("no canvas")])
        root, inner = nodes.id(), canvas("inner")
        html = nodes.document(nodes.el("div", [("id", "line")]), nodes.el("div", [("id", "host")], r={"i": root, "c": [inner]}))
        self.browser.navigate(self.service.url)
        self.show(html, more=[["c2d", [[nodes.ids["inner"], self.fill("#f00", "#0f0")]]]])
        points = self.browser.script(FIND + """const r = doc.getElementById("host").shadowRoot.getElementById("inner").getBoundingClientRect();
            return [[x + r.x + 20, y + r.y + 20], [x + r.x + 60, y + r.y + 20]];""", [])
        self.until(lambda: self.browser.pixels(points) == [self.RED, self.GREEN], lambda: f"in the shadow tree: {self.browser.pixels(points)}")
        self.viewer.publish([["c", nodes.ids["line"], [nodes.ids["inner"]]]])
        self.until(lambda: self.browser.script(FIND + "return !!doc.getElementById('inner')", []), "not moved")
        self.shows([self.RED, self.GREEN], "inner")
        late = canvas("late")
        self.viewer.publish([["c2d", [[late["i"], self.fill("#00f", "#f00")]]]])
        self.until(lambda: self.stats()["canvases"] == 2, "not drawn")
        self.viewer.publish([["c", nodes.ids["line"], [nodes.ids["inner"], late]]])
        self.until(lambda: self.browser.script(FIND + "return !!doc.getElementById('late')", []), "not added")
        self.shows([self.BLUE, self.RED], "late")

    def test_browser_canvas_images_of_another_site(self):
        """An image whose site allows CORS is drawn; without that it is left out and the rest is shown"""
        class Site(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200)
                self.send_header("Content-Type", "image/png")
                if self.path == "/open":
                    self.send_header("Access-Control-Allow-Origin", "*")
                self.end_headers()
                self.wfile.write(base64.b64decode(CanvasChecks.IMAGE))

            def log_message(self, *args):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        canvas = self.one()
        for name, left in (("closed", self.RED), ("open", [255, 255, 0])):
            self.viewer.publish([["c2di", name, {"url": f"http://127.0.0.1:{server.server_port}/{name}", "cors": None}],
                                 ["c2d", [[canvas, self.fill("#f00", "#00f") + [["drawImage", {"$i": name}, 0, 0, 40, 40]]]]]])
            self.shows([left, self.BLUE], "top")
        self.assertEqual((self.stats()["imageErrors"], self.stats()["pictureErrors"]), (1, 0))

    def test_browser_canvas_animation(self):
        """A canvas drawn again and again is never blank in between, and ends with its last drawing"""
        # (large enough that a picture takes longer to make, and to decode, than a frame lasts)
        size = 750, 550
        canvas = self.one(*size)
        middle = self.browser.script(FIND + """const r = doc.getElementById("top").getBoundingClientRect(); return [x + r.x + 20, y + r.y + 20];""", [])
        with self.browser.filmed():
            for turn in range(100):
                color = "#00f" if turn % 2 else "#f00"
                self.viewer.publish([["c2d", [[canvas, self.fill(color, color, *size)]]]])
                self.browser.script("return 0")   # (takes in the frames)
                time.sleep(0.02)
            self.shows([self.BLUE, self.BLUE], "top")
        colors = [tuple(self.browser.pixels([middle], shot)[0]) for shot in self.browser.frames]
        self.assertGreater(len(colors), 10)
        self.assertEqual(set(colors), {tuple(self.RED), tuple(self.BLUE)}, colors)


if __name__ == "__main__":
    unittest.main()
