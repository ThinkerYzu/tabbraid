"""The HTTP viewer in WebKit, the engine of Safari and of every browser on an iPad:

    VIEWER_BROWSER=1 python3 bench/test_viewer_webkit.py

It drives WebKitGTK's MiniBrowser with WebKitWebDriver on an X server of its own (Xvfb), so nothing shows
on the screen. No Firefox and no runtime: each test publishes the page's nodes itself. The tests are
skipped where one of the programs is missing. WEBKIT_MINIBROWSER names another MiniBrowser.
"""
import base64
import collections
import contextlib
import glob
import http.server
import json
import os
import shutil
import socket
import subprocess
import threading
import time
import unittest
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.parse import urlencode
from urllib.request import Request, urlopen

import http_viewer
from http_viewer import NotFound, Service, Viewer

MINIBROWSER = os.environ.get("WEBKIT_MINIBROWSER") or next(iter(sorted(glob.glob("/usr/lib/*/webkit2gtk-4.1/MiniBrowser"))), None)
MISSING = [what for what, found in (
    ("WebKitWebDriver (Ubuntu: webkitgtk-webdriver)", shutil.which("WebKitWebDriver")),
    ("WebKitGTK's MiniBrowser (Ubuntu: libwebkit2gtk-4.1-0)", MINIBROWSER),
    ("Xvfb (Ubuntu: xvfb)", shutil.which("Xvfb"))) if not found]


class WebKit:
    """A WebKitGTK browser, driven over WebDriver"""

    def __init__(self):
        self.processes = []
        try:
            self._start()
        except BaseException:
            self._end()
            raise

    def _start(self):
        read, write = os.pipe()
        self.processes.append(subprocess.Popen(["Xvfb", "-displayfd", str(write), "-screen", "0", "1200x900x24", "-nolisten", "tcp"],
                                               pass_fds=[write], stderr=subprocess.DEVNULL))
        os.close(write)
        with os.fdopen(read) as pipe:
            display = pipe.readline().strip()
        env = {k: v for k, v in os.environ.items() if k != "WAYLAND_DISPLAY"}
        env.update(DISPLAY=":" + display, GDK_BACKEND="x11", LIBGL_ALWAYS_SOFTWARE="1", WEBKIT_DISABLE_DMABUF_RENDERER="1",
                   DBUS_SESSION_BUS_ADDRESS="disabled:", NO_AT_BRIDGE="1")  # (GTK would start a bus and leave it running)
        with socket.socket() as free:
            free.bind(("127.0.0.1", 0))
            port = free.getsockname()[1]
        self.processes.append(subprocess.Popen(["WebKitWebDriver", f"--port={port}"], env=env))
        self.base = f"http://127.0.0.1:{port}"
        end = time.monotonic() + 10
        while True:
            try:
                self.call("GET", "/status")
                break
            except OSError:
                if time.monotonic() > end:
                    raise
                time.sleep(0.05)
        options = {"binary": MINIBROWSER, "args": ["--automation"]}
        reply = self.call("POST", "/session", {"capabilities": {"alwaysMatch": {"webkitgtk:browserOptions": options}}})
        self.version = reply["capabilities"].get("browserVersion")
        self.base += "/session/" + reply["sessionId"]

    def _end(self):
        for process in reversed(self.processes):
            process.terminate()
            process.wait()

    def close(self):
        with contextlib.suppress(OSError, RuntimeError):
            self.call("DELETE", "")
        self._end()

    def call(self, method, path, body=None):
        data = None if body is None else json.dumps(body).encode()
        try:
            with urlopen(Request(self.base + path, method=method, data=data, headers={"Content-Type": "application/json"}), timeout=30) as reply:
                return json.load(reply)["value"]
        except HTTPError as error:
            with error:
                raise RuntimeError(error.read().decode()[:1000]) from None

    def navigate(self, url):
        self.call("POST", "/url", {"url": url})

    def script(self, source, *args):
        return self.call("POST", "/execute/sync", {"script": source, "args": list(args)})

    def frame(self, number):
        """Go into a frame of the current document, or back to the top one with None"""
        self.call("POST", "/frame", {"id": number})

    def click(self, at, pointer="mouse"):
        self.call("POST", "/actions", {"actions": [{"type": "pointer", "id": pointer, "parameters": {"pointerType": pointer}, "actions": [
            {"type": "pointerMove", "x": int(at[0]), "y": int(at[1]), "duration": 0}, {"type": "pointerDown", "button": 0}, {"type": "pointerUp", "button": 0}]}]})

    def key(self, key):
        self.call("POST", "/actions", {"actions": [{"type": "key", "id": "keys", "actions": [{"type": "keyDown", "value": key}, {"type": "keyUp", "value": key}]}]})

    def wheel(self, at, down):
        self.call("POST", "/actions", {"actions": [{"type": "wheel", "id": "wheel", "actions": [
            {"type": "scroll", "x": int(at[0]), "y": int(at[1]), "deltaX": 0, "deltaY": down, "duration": 0}]}]})

    def pixels(self, points):
        """The colors on the screen at points of the current window, as [red, green, blue]"""
        shot = self.call("GET", "/screenshot")
        return self.call("POST", "/execute/async", {"script": """const [shot, points, done] = arguments;
            const bytes = Uint8Array.from(atob(shot), c => c.charCodeAt(0));
            createImageBitmap(new Blob([bytes], {type: "image/png"})).then(image => {
              const canvas = new OffscreenCanvas(image.width, image.height), ctx = canvas.getContext("2d");
              ctx.drawImage(image, 0, 0);
              const scale = image.width / innerWidth;
              done(points.map(([x, y]) => Array.from(ctx.getImageData(Math.floor(x * scale), Math.floor(y * scale), 1, 1).data).slice(0, 3)));
            }, error => done(String(error)));""", "args": [shot, points]})


class Nodes:
    """Specs of the page's nodes, as the runtime's mirror sends them"""

    def __init__(self):
        self.last = 0
        self.ids = {}

    def id(self):
        self.last += 1
        return self.last

    def text(self, text):
        return {"i": self.id(), "t": text}

    def el(self, name, attributes=(), children=(), **more):
        node = {"i": self.id(), "n": name, "a": [list(a) for a in attributes], "c": list(children), **more}
        self.ids.update({value: node["i"] for key, value in node["a"] if key == "id"})
        return node

    def document(self, *body):
        return self.el("html", (), [self.el("head"), self.el("body", [("style", "height:3000px")], body)])

    def frame(self, name, *body, quirks=False):
        """An <iframe> whose document is in the page's runtime"""
        return self.el("iframe", [("id", name)], f={"i": self.id(), "u": "https://example.test/" + name, "q": 2 if quirks else 0, "c": [self.document(*body)]})


# In the viewer's window: the copy, or the frame at the end of `path` inside it, and where its corner is
FIND = """
let el = document.getElementById("page"), x = 0, y = 0;
const enter = () => { const r = el.getBoundingClientRect(); x += r.x + el.clientLeft; y += r.y + el.clientTop; };
enter();
for (const id of arguments[0]) { el = el.contentDocument.getElementById(id); enter(); }
const doc = el.contentDocument;
"""

# Every way found in which content can run script. `ran(name)` is the text of a script that reports it
# to the viewer's window, which a document of any origin can do. A name with "copy" navigates the copy.
FORMS = """
const win = doc.defaultView, SVG = "http://www.w3.org/2000/svg", XLINK = "http://www.w3.org/1999/xlink";
const ran = name => "top.postMessage({ran: " + JSON.stringify(name) + "}, '*');";
const html = name => "<!doctype html><script>" + ran(name) + "<\\/script>";
const add = (name, attributes = {}, text = "", at = doc.body, ns = null) => {
  const el = ns ? at.ownerDocument.createElementNS(ns, name) : at.ownerDocument.createElement(name);
  for (const [k, v] of Object.entries(attributes)) k.startsWith("xlink:") ? el.setAttributeNS(XLINK, k, v) : el.setAttribute(k, v);
  el.textContent = text;
  at.append(el);
  return el;
};
const click = el => el.dispatchEvent(new win.MouseEvent("click", {bubbles: true, cancelable: true}));
const dataURL = (type, text) => "data:" + type + "," + encodeURIComponent(text);
// (a blob: document has the CSP of the window that made the URL)
const blobURL = (type, text) => win.URL.createObjectURL(new win.Blob([text], {type}));
const quoted = text => '"' + text.replaceAll("&", "&amp;").replaceAll('"', "&quot;") + '"';
const other = document.implementation.createHTMLDocument("");
const forms = {
  "inline script": n => add("script", {}, ran(n)),
  "inline module": n => add("script", {type: "module"}, ran(n)),
  "data: script": n => add("script", {src: dataURL("text/javascript", ran(n))}),
  "blob: script": n => add("script", {src: blobURL("text/javascript", ran(n))}),
  "adopted script": n => { const el = other.createElement("script"); el.textContent = ran(n); doc.body.append(el); },
  "imported script": n => { const el = other.createElement("script"); el.textContent = ran(n); doc.body.append(doc.importNode(el, true)); },
  "cloned script": n => { const el = doc.createElement("script"); el.textContent = ran(n); doc.body.append(el.cloneNode(true)); },
  "script in a fragment": n => doc.body.append(doc.createRange().createContextualFragment("<script>" + ran(n) + "<\\/script>")),
  "script in a shadow tree": n => { const el = doc.createElement("script"); el.textContent = ran(n); add("div").attachShadow({mode: "open"}).append(el); },
  "onclick": n => click(add("button", {onclick: ran(n)})),
  "adopted onclick": n => { const el = add("button", {onclick: ran(n)}, "", other.body); doc.body.append(el); click(el); },
  "imported onclick": n => { const el = doc.importNode(add("button", {onclick: ran(n)}, "", other.body), true); doc.body.append(el); click(el); },
  "cloned onclick": n => { const el = add("button", {onclick: ran(n)}).cloneNode(true); doc.body.append(el); click(el); },
  "innerHTML onerror": n => { add("div").innerHTML = "<img src='data:,' onerror=" + quoted(ran(n)) + ">"; },
  "onload of a style": n => add("style", {onload: ran(n)}, "b{}"),
  "onclick of the body": n => { doc.body.setAttribute("onclick", ran(n)); click(doc.body); doc.body.removeAttribute("onclick"); },
  "javascript: link": n => add("a", {href: "javascript:" + ran(n)}, "x").click(),
  "javascript: frame": n => add("iframe", {src: "javascript:" + ran(n)}),
  "javascript: link to a frame": n => { add("iframe", {name: "target-frame"}); add("a", {href: "javascript:" + ran(n), target: "target-frame"}).click(); },
  "javascript: SVG link": n => click(add("a", {"xlink:href": "javascript:" + ran(n)}, "", add("svg", {}, "", doc.body, SVG), SVG)),
  "animated javascript: link": n => { const a = add("a", {}, "", add("svg", {}, "", doc.body, SVG), SVG);
    add("set", {attributeName: "href", to: "javascript:" + ran(n)}, "", a, SVG); setTimeout(() => click(a), 300); },
  "srcdoc frame": n => add("iframe", {srcdoc: html(n)}),
  "srcdoc frame onload": n => add("iframe", {srcdoc: "<body onload=" + quoted(ran(n)) + ">"}),
  "srcdoc frame in a srcdoc frame": n => add("iframe", {srcdoc: "<iframe srcdoc=" + quoted(html(n)) + "></iframe>"}),
  "srcdoc frame with a sandbox": n => add("iframe", {srcdoc: html(n), sandbox: "allow-scripts allow-same-origin"}),
  "about:blank frame": n => { const inner = add("iframe").contentDocument; add("script", {}, ran(n), inner.body); },
  "about:blank frame onclick": n => { const inner = add("iframe").contentDocument, el = add("button", {onclick: ran(n)}, "", inner.body); el.click(); },
  "written about:blank frame": n => { const inner = add("iframe").contentDocument; inner.open(); inner.write(html(n)); inner.close(); },
  "blob: frame": n => add("iframe", {src: blobURL("text/html", html(n))}),
  "data: frame": n => add("iframe", {src: dataURL("text/html", html(n))}),
  "object": n => add("object", {data: blobURL("text/html", html(n)), type: "text/html"}),
  "embed": n => add("embed", {src: blobURL("text/html", html(n)), type: "text/html"}),
  "SVG script": n => add("script", {}, ran(n), add("svg", {}, "", doc.body, SVG), SVG),
  "SVG data: script": n => add("script", {href: dataURL("text/javascript", ran(n))}, "", add("svg", {}, "", doc.body, SVG), SVG),
  "SVG onclick": n => click(add("rect", {onclick: ran(n)}, "", add("svg", {}, "", doc.body, SVG), SVG)),
  "SVG frame": n => add("iframe", {src: blobURL("image/svg+xml", "<svg xmlns='" + SVG + "'><script>" + ran(n) + "<\\/script></svg>")}),
  "SVG animation onbegin": n => add("set", {attributeName: "x", to: "1", onbegin: ran(n)}, "", add("svg", {}, "", doc.body, SVG), SVG),
  "meta refresh": n => add("iframe", {srcdoc: "<meta http-equiv=refresh content=\\"0;url=" + blobURL("text/html", html(n)) + "\\">"}),
};
"""


class Base(unittest.TestCase):
    Browser = WebKit

    def setUp(self):
        self.viewer = Viewer("demo", "https://example.test/", [800, 600])
        self.service = Service("127.0.0.1:0", self.viewer).start()
        self.addCleanup(self.service.close)
        self.browser = self.Browser()
        self.addCleanup(self.browser.close)
        self.prefix = []
        self.events = []

    def until(self, check, what, seconds=15):
        end = time.monotonic() + seconds
        while not (value := check()):
            if time.monotonic() > end:
                self.fail(what() if callable(what) else what)
            time.sleep(0.03)
        return value

    def status(self):
        return self.browser.script('return document.getElementById("status").textContent')

    def show(self, html, quirks=False, more=()):
        """Publish the page's document to the viewer that attaches, and wait until it takes input"""
        old = getattr(self, "session", None)
        self.session = self.until(lambda: self.viewer.session != old and self.viewer.session, "the viewer did not attach")
        self.viewer.wait({"now": 0, "busy": True})
        self.viewer.publish([["mode", 2 if quirks else 0], ["c", 0, [html]], *more], self.session)
        self.until(lambda: self.status().startswith("Connected"), lambda: "not connected: " + self.status())

    def middle(self, name, *path):
        """The middle of an element of the copy, or of the frame at `path` in it, in the viewer's window"""
        return self.browser.script(FIND + """const r = doc.getElementById(arguments[1]).getBoundingClientRect();
            return [x + r.x + r.width / 2, y + r.y + r.height / 2];""", list(path), name)

    def got(self, *want):
        """Wait until the runtime got each (type, node id) of `want`; returns all events since the last call"""
        events = []

        def check():
            events.extend(self.viewer.wait({"now": 0, "busy": True})["ok"].get("events", []))
            return set(want) <= {(e["type"], e.get("target")) for e in events}
        self.until(check, lambda: f"wanted {want}, the runtime got {[(e['type'], e.get('target')) for e in events]}", 5)
        return events


@unittest.skipIf(MISSING, "missing: " + ", ".join(MISSING))
@unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive WebKitGTK")
class Input(Base):
    def page(self):
        nodes = Nodes()
        button = lambda name: nodes.el("button", [("id", name)], [nodes.text(name)])
        html = nodes.document(nodes.el("input", [("id", "field")]), button("press"),
                              nodes.frame("standards", button("in-standards")), nodes.frame("quirks", button("in-quirks"), quirks=True))
        return nodes.ids, html

    def check_input(self, ids, corner=(0, 0)):
        """Mouse, touch and keyboard input in the page and in its frames. `corner`: of the viewer's window"""
        browser = self.browser
        at = lambda *where: [a + b for a, b in zip(self.middle(*where), corner)]
        press = lambda name: [(kind, ids[name]) for kind in ("pointerdown", "mousedown", "pointerup", "mouseup", "click")]
        browser.click(at("field"))
        self.got(*press("field"), ("focus", ids["field"]))
        browser.key("a")
        events = self.got(*[(kind, ids["field"]) for kind in ("keydown", "keypress", "beforeinput", "input", "keyup")])
        self.assertEqual([e["value"][0] for e in events if e["type"] == "input"], ["a"])
        browser.click(at("press"))
        self.got(*press("press"), ("change", ids["field"]))
        browser.click(at("press"), "touch")
        self.got(("click", ids["press"]))
        for frame in ("standards", "quirks"):
            self.until(lambda: self.browser.script(FIND + "return !!doc?.getElementById(arguments[1])", [frame], "in-" + frame), frame + " was not shown")
            browser.click(at("in-" + frame, frame))
            self.got(*press("in-" + frame))

    def test_browser_input(self):
        """Input reaches the runtime in a standards and in a quirks page, and after the page's mode changes"""
        for quirks in (False, True):
            with self.subTest(quirks=quirks):
                ids, html = self.page()
                self.browser.navigate(self.service.url)
                self.show(html, quirks)
                self.assertEqual(self.browser.script(FIND + "return doc.compatMode", []), "BackCompat" if quirks else "CSS1Compat")
                self.check_input(ids)

    def test_browser_wheel(self):
        """The wheel and the scroll it makes reach the runtime"""
        # (once only: WebKitWebDriver 2.52.6 gives a page the first wheel action of a session and no other)
        ids, html = self.page()
        self.browser.navigate(self.service.url)
        self.show(html)
        self.browser.wheel(self.middle("press"), 200)
        events = self.got(("wheel", ids["press"]), ("scroll", 0))
        self.assertGreater([e for e in events if e["type"] == "scroll"][-1]["scroll"][1], 0)

    def test_browser_input_in_another_origin(self):
        """The viewer in a page of another origin, which passes its calls on (transport=parent)"""
        service = self.service

        class Parent(http.server.BaseHTTPRequestHandler):
            def reply(self, kind, body):
                self.send_response(200)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                url = service.origin + "/?" + urlencode({"transport": "parent", "parentOrigin": parent})
                self.reply("text/html", f"""<!doctype html><body style="margin:20px"><script>
                    addEventListener("message", ({{data, origin, ports: [port]}}) => {{
                      if (origin !== {json.dumps(service.origin)} || data?.type !== "tabbraid-viewer:connect") return;
                      port.onmessage = async e => port.postMessage(await (await fetch("/relay", {{method: "POST", body: e.data}})).text());
                      port.postMessage({{type: "ready"}});
                    }});</script><iframe src="{url.replace("&", "&amp;")}" style="width:800px;height:600px;border:0"></iframe>""".encode())

            def do_POST(self):
                call = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                try:
                    answer = {"ok": service.call(call["op"], call["body"])}
                except (NotFound, ValueError, KeyError, TypeError) as error:
                    answer = {"error": str(error)}
                self.reply("application/json", json.dumps({"id": call["id"], **answer}).encode())

            def log_message(self, *args):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Parent)
        server.daemon_threads = True
        parent = f"http://127.0.0.1:{server.server_port}"
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        service.parent_origin = parent
        ids, html = self.page()
        self.browser.navigate(parent)
        self.browser.frame(0)
        self.show(html)
        self.check_input(ids, (20, 20))


class CanvasChecks:
    """The page's 2d canvases (canvas2d.js), judged from what is on the screen, in any browser"""

    RED, GREEN, BLUE, WHITE = [255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]

    def colors(self, name, *path, at=((0.25, 0.5), (0.75, 0.5))):
        """The colors on the screen at places in an element, given as parts of its width and height"""
        points = self.browser.script(FIND + """const r = doc.getElementById(arguments[1]).getBoundingClientRect();
            return arguments[2].map(([a, b]) => [x + r.x + r.width * a, y + r.y + r.height * b]);""", list(path), name, at)
        return self.browser.pixels(points)

    def shows(self, want, name, *path, **more):
        seen = []

        def check():
            seen[:] = self.colors(name, *path, **more)
            return seen == want
        self.until(check, lambda: f"{name} shows {seen}, not {want}; the viewer: {self.status()}", 5)

    def page(self):
        nodes = Nodes()
        canvas = lambda name: nodes.el("canvas", [("id", name), ("width", "80"), ("height", "40")], [nodes.text("no canvas")])
        html = nodes.document(canvas("top"), canvas("plain"), nodes.frame("standards", canvas("in-standards")), nodes.frame("quirks", canvas("in-quirks"), quirks=True))
        return nodes.ids, html

    @staticmethod
    def fill(left, right, width=80, height=40):
        """Commands that start a canvas anew and fill its two halves"""
        return [["$r", width, height, None], ["=", "fillStyle", left], ["fillRect", 0, 0, width / 2, height],
                ["=", "fillStyle", right], ["fillRect", width / 2, 0, width / 2, height]]

    # one yellow pixel
    IMAGE = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4/5/hPwAH/QL+ppTFtAAAAABJRU5ErkJggg=="

    def test_browser_canvas_image(self):
        """An image that comes with the page is drawn, also when the browser has it from the visit before"""
        # (WebKit then says that it is complete before its load event)
        for turn in range(3):
            with self.subTest(turn=turn):
                ids, html = self.page()
                self.browser.navigate(self.service.url)
                self.show(html, more=[["c2di", "image", {"b64": self.IMAGE, "type": "image/png"}],
                                      ["c2d", [[ids["top"], self.fill("#f00", "#0f0") + [["drawImage", {"$i": "image"}, 0, 0, 40, 40]]]]]])
                self.shows([[255, 255, 0], self.GREEN], "top")

    def site(self):
        """Another site with IMAGE at any path: with CORS at /open, not for other origins (CORP) at /kept.
        `fetched`: what the service, which gives all but /refused, loaded instead"""
        class Site(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200)
                self.send_header("Content-Type", "image/png")
                if self.path == "/open":
                    self.send_header("Access-Control-Allow-Origin", "*")
                if self.path == "/kept":
                    self.send_header("Cross-Origin-Resource-Policy", "same-origin")
                self.end_headers()
                self.wfile.write(base64.b64decode(CanvasChecks.IMAGE))

            def log_message(self, *args):
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.fetched = []

        def fetch(entry, _):
            self.fetched.append(entry["url"])
            if entry["url"].endswith("/refused"):
                return {"err": "TypeError: NetworkError"}
            return {"ok": {"status": 200, "headers": [["content-type", "image/png"]], "bodyBase64": self.IMAGE}}
        self.viewer.media_fetch = fetch
        return f"http://127.0.0.1:{server.server_port}/"

    def image(self, site, name, service=True):
        """The definition of a site's image, as the runtime sends it; `service`: with the service's URL for it"""
        image = {"url": site + name, "cors": None}
        if service:
            context = self.viewer.media_resource({"kind": "context", "origin": "https://example.test"}, {})["ok"]["url"]
            image["service"] = http_viewer.proxy_url(context, site + name, "image")
        return image

    def test_browser_canvas_image_kept_from_other_origins(self):
        """An image that its site keeps from the viewer's origin, but not from the page's, is drawn"""
        site = self.site()
        ids, html = self.page()
        self.browser.navigate(self.service.url)
        self.show(html, more=[["c2di", "image", self.image(site, "kept")],
                              ["c2d", [[ids["top"], self.fill("#f00", "#0f0") + [["drawImage", {"$i": "image"}, 0, 0, 40, 40]]]]]])
        self.shows([[255, 255, 0], self.GREEN], "top")
        self.assertEqual(self.fetched, [site + "kept"])

    def test_browser_canvas(self):
        """Canvases of the page and of its frames: drawn with the page, live, after a resize and in a new viewer"""
        ids, html = self.page()
        names = {"top": (), "in-standards": ("standards",), "in-quirks": ("quirks",)}
        for turn in range(2):
            with self.subTest(turn=turn):
                self.browser.navigate(self.service.url)
                self.show(html, more=[["c2d", [[ids[name], self.fill("#f00", "#0f0")] for name in names]]])
                for name, path in names.items():
                    self.until(lambda: self.browser.script(FIND + "return !!doc?.getElementById(arguments[1])", list(path), name), name + " was not shown")
                    self.shows([self.RED, self.GREEN], name, *path)
                self.shows([self.WHITE, self.WHITE], "plain")
                # drawn on top of what is there, from another canvas that is not in the page
                self.viewer.publish([["c2d", [[9000, self.fill("#00f", "#00f", 40, 40)], *([ids[name], [["drawImage", {"$c": 9000}, 40, 0]]] for name in names)]]])
                for name, path in names.items():
                    self.shows([self.RED, self.BLUE], name, *path)
                # another width, which clears the copy's canvas, first without a new picture
                wide = [["id", "top"], ["width", "160"], ["height", "40"]]
                self.viewer.publish([["a", ids["top"], wide]])
                self.until(lambda: self.browser.script(FIND + "return doc.getElementById('top').getBoundingClientRect().width", []) == 160, "not resized")
                self.shows([self.RED, self.BLUE], "top")
                self.viewer.publish([["c2d", [[ids["top"], self.fill("#0f0", "#f00", 160, 40)]]]])
                self.shows([self.GREEN, self.RED], "top")
                self.assertTrue(self.status().startswith("Connected"), self.status())


@unittest.skipIf(MISSING, "missing: " + ", ".join(MISSING))
@unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive WebKitGTK")
class Canvas2D(CanvasChecks, Base):
    pass


@unittest.skipIf(MISSING, "missing: " + ", ".join(MISSING))
@unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 to drive WebKitGTK")
class NoScript(Base):
    """In WebKit the copy's sandbox has allow-scripts, so the CSP alone keeps content from running script"""

    def setUp(self):
        super().setUp()
        self.headers = self.service.response_headers

    def open(self, html, proxy=False, csp=True):
        self.viewer.proxy_resources = proxy
        without = lambda *args: [h for h in self.headers(*args) if args[0] != "/frame" or h[0] != "Content-Security-Policy"]
        self.service.response_headers = self.headers if csp else without
        self.browser.navigate(self.service.url)
        self.browser.script("window.ran = []; addEventListener('message', e => { if (e.data?.ran) ran.push(e.data.ran); });")
        self.show(html)
        self.assertEqual(self.browser.script("return document.getElementById('page').getAttribute('sandbox')"), "allow-same-origin allow-scripts")

    def ran(self):
        return set(self.browser.script("return ran"))

    def frames(self):
        nodes = Nodes()
        return nodes.document(nodes.frame("standards", nodes.text("s"), nodes.frame("inner", nodes.text("i"))), nodes.frame("quirks", nodes.text("q"), quirks=True))

    PLACES = {"copy": [], "standards frame": ["standards"], "frame in a frame": ["standards", "inner"], "quirks frame": ["quirks"]}

    def put(self, place):
        """Put every form into a document of the copy, as if the viewer let it through; returns their names"""
        self.until(lambda: self.browser.script(FIND + "return doc?.body?.textContent.length > 0", self.PLACES[place]) or place == "copy", place + " was not shown")
        return set(self.browser.script(FIND + FORMS + """
            const names = [];
            for (const [form, put] of Object.entries(forms)) {
              const name = arguments[1] + ": " + form;
              try { put(name); } catch (e) { names.push(name + " threw " + e); continue; }
              names.push(name);
            }
            return names;""", self.PLACES[place], place))

    def test_browser_forms_in_the_copy(self):
        """No form runs in any document of the copy, with either CSP; without a CSP they do"""
        self.open(self.frames(), csp=False)
        names = set().union(*(self.put(place) for place in self.PLACES))
        self.until(lambda: names <= self.ran(), lambda: f"did not run without a CSP, so they show nothing: {names - self.ran()}")
        for proxy in (False, True):
            with self.subTest(proxy=proxy):
                self.open(self.frames(), proxy)
                self.assertEqual(set().union(*(self.put(place) for place in self.PLACES)), names)
                time.sleep(3)
                self.assertEqual(self.ran(), set())

    def test_browser_forms_through_the_viewer(self):
        """A page that has script in its nodes and attributes: none runs, and clicks leave the copy where it is"""
        nodes = Nodes()
        ran = lambda name: "top.postMessage({ran: " + json.dumps(name) + "}, '*');"
        document = lambda name: "<!doctype html><script>" + ran(name) + "</script>"
        SVG = "http://www.w3.org/2000/svg"
        clicked = {"onclick": ("button", lambda n: [("onclick", ran(n))]), "link": ("a", lambda n: [("href", "javascript:" + ran(n))]),
                   "spaced-link": ("a", lambda n: [("href", " \tjava\nscript:" + ran(n))]), "data-link": ("a", lambda n: [("href", "data:text/html," + document(n))]),
                   "service-link": ("a", lambda n: [("href", self.service.origin + "/frame?opened")])}

        def content(place):
            say = lambda form: f"{place}: {form}"
            svg = lambda *children, attributes=(): nodes.el("svg", attributes, children, s=SVG)
            return [*(nodes.el(name, [("id", form), *attributes(say(form))], [nodes.text(form)]) for form, (name, attributes) in clicked.items()),
                    nodes.el("form", [("action", "javascript:" + ran(say("form")))], [nodes.el("button", [("id", "submit")], [nodes.text("submit")])]),
                    nodes.el("script", (), [nodes.text(ran(say("script")))]),
                    nodes.el("script", [("type", "module")], [nodes.text(ran(say("module")))]),
                    nodes.el("script", [("src", "data:text/javascript," + ran(say("script src")))]),
                    nodes.el("img", [("src", "data:,"), ("onerror", ran(say("onerror")))]),
                    nodes.el("style", [("onload", ran(say("onload")))], [nodes.text("b{}")]),
                    nodes.el("meta", [("http-equiv", "refresh"), ("content", "0;url=data:text/html," + document(say("refresh")))]),
                    nodes.el("iframe", [("srcdoc", document(say("srcdoc"))), ("sandbox", "allow-scripts")]),
                    nodes.el("iframe", [("src", "javascript:" + ran(say("frame src")))]),
                    nodes.el("iframe", [("src", "data:text/html," + document(say("data: frame")))]),
                    nodes.el("object", [("data", "data:text/html," + document(say("object")))]),
                    nodes.el("embed", [("src", "data:text/html," + document(say("embed")))]),
                    svg(nodes.el("script", (), [nodes.text(ran(say("SVG script")))], s=SVG), attributes=[("onload", ran(say("SVG onload")))]),
                    svg(nodes.el("set", [("attributeName", "x"), ("to", "1"), ("onbegin", ran(say("SVG onbegin")))], s=SVG))]

        html = nodes.document(nodes.frame("standards", *content("standards")), nodes.frame("quirks", *content("quirks"), quirks=True), *content("copy"))
        for proxy in (False, True):
            with self.subTest(proxy=proxy):
                self.open(html, proxy)
                for path in ([], ["standards"], ["quirks"]):
                    self.until(lambda: self.browser.script(FIND + "return !!doc?.getElementById('submit')", path), f"{path} was not shown")
                    for name in (*clicked, "submit"):
                        self.browser.script(FIND + "doc.getElementById(arguments[1]).scrollIntoView({block: 'center'})", path, name)
                        self.browser.click(self.middle(name, *path))
                time.sleep(2)
                self.assertEqual(self.ran(), set())
                self.assertEqual(self.browser.script("return document.getElementById('page').contentWindow.location.pathname"), "/frame")
                self.assertTrue(self.browser.script(FIND + "return !!doc.getElementById('submit')", ["quirks"]))

    def test_browser_media_documents(self):
        """A site's resource opened as a document at the service's address runs no script there"""
        script = "top.postMessage({ran: 'media'}, '*')"
        reply = self.service._media_reply
        kinds = {"text/html": f"<!doctype html><script>{script}</script>", "image/svg+xml": f"<svg xmlns='http://www.w3.org/2000/svg'><script>{script}</script></svg>"}

        def without(*args, **more):
            code, headers = next(parts := reply(*args, **more))
            yield code, [h for h in headers if h[0] != "Content-Security-Policy"]
            yield from parts
        for kind, text in kinds.items():
            for csp in (False, True):
                with self.subTest(kind=kind, csp=csp):
                    self.service._media_reply = reply if csp else without
                    self.open(Nodes().document())
                    self.viewer.resources["test"] = {"url": "https://example.test/x", "kind": "image", "type": kind, "data": text.encode()}
                    self.browser.script("""const page = document.getElementById("page");
                        page.addEventListener("load", () => { window.opened = true; }); page.src = "/media/test";""")
                    self.until(lambda: self.browser.script("return !!window.opened"), "not opened")
                    if not csp:
                        self.until(lambda: self.ran() == {"media"}, "did not run without the CSP, so this shows nothing")
                    else:
                        time.sleep(1)
                        self.assertEqual(self.ran(), set())


if __name__ == "__main__":
    unittest.main()
