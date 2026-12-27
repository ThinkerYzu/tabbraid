"""Integration checks for NO_FIREFOX=1. Build realsite and mrt-api first, then:

    python3 bench/test_no_firefox.py

Runs with Python -S (no Marionette/site packages), no display, a nonexistent Firefox
binary, no environment recording and an empty profile. All traffic goes to a local HTTP server.
"""
import functools
import http.server
import json
import re
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
import urllib.parse

import ws_echo

HERE = Path(__file__).resolve().parent

# bridge-cases/base-href-loads.html's log in Firefox 162 (bench/compare_bridge.py base-href-loads)
BASE_HREF_LOADS = [
    "ran before 1", "ran classic 1", "ran deferred 1", "ran dep 1", "ran module 1", "ran inline-dep 1", "ran inline-module 1",
    "ran dynamic 1", "ran inserted 1", "event sheet load", "event preload load", "event image load", "event inserted script load",
    "event inserted sheet load", "event inserted image load", "image true style 414px 37px", "fetch 200", "changed base load true"]


class NoFirefox(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory(prefix="mrt-no-firefox-")
        cls.root = Path(cls.tmp.name)
        # A deliberately small environment fixture, not a browser compatibility claim.
        entry = {"navigator": {"userAgent": "mrt-test", "languages": ["en-US"], "platform": "Linux"},
                 "names": {k: [] for k in ("window", "Document", "HTMLElement", "Element", "Node", "Navigator")},
                 "screen": {"width": 800, "height": 600}}
        cls.recording = cls.root / "env.json"
        cls.recording.write_text(json.dumps({"viewport": [800, 600], "entries": {"secure=1,isolated=0": entry}}))
        environment = """<!doctype html><script src="request-info.js"></script><script>
console.log("ENVIRONMENT " + JSON.stringify({ua: navigator.userAgent, language: navigator.language,
  languages: navigator.languages, request: window.requestIdentity, viewport: [innerWidth, innerHeight],
  screen: [screen.width, screen.height], touch: "ontouchstart" in document.documentElement,
  secure: isSecureContext, isolated: crossOriginIsolated}));
</script>"""
        cls.root.joinpath("environment.html").write_text(environment)
        cls.root.joinpath("environment-isolated.html").write_text(environment)
        cls.root.joinpath("network.html").write_text('''<!doctype html><script src="source.js"></script>
<script>
(async () => {
  document.cookie = "test=api; Path=/";
  const body = await (await fetch("source.js")).text();
  const xhr = new XMLHttpRequest();
  const states = ["UNSENT", "OPENED", "HEADERS_RECEIVED", "LOADING", "DONE"];
  const constants = states.every((name, value) =>
    xhr[name] === value && !Object.hasOwn(xhr, name) &&
    [XMLHttpRequest, XMLHttpRequest.prototype].every(target => {
      const d = Object.getOwnPropertyDescriptor(target, name);
      return d && d.value === value && d.enumerable && !d.writable && !d.configurable;
    }));
  xhr.open("GET", "source.js");
  xhr.onload = () => console.log("NETWORK " + JSON.stringify([
    window.externalScript, body.includes("externalScript"), xhr.status,
    document.cookie.includes("test=api"), constants,
    xhr.readyState === xhr.DONE && xhr.status >= 200 && xhr.status < 300]));
  xhr.send();
})();
</script>''')
        cls.root.joinpath("source.js").write_text('window.externalScript = "loaded";')
        cls.root.joinpath("webgl.html").write_text('''<!doctype html><script>
const gl = document.createElement("canvas").getContext("webgl");
const s = gl.createShader(gl.FRAGMENT_SHADER);
gl.shaderSource(s, "precision mediump float; void main() { gl_FragColor = vec4(1.0); }");
gl.compileShader(s);
gl.clearColor(1, 0, 0, 1);
gl.clear(gl.COLOR_BUFFER_BIT);
const px = new Uint8Array(4);
gl.readPixels(0, 0, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, px);
console.log("WEBGL " + JSON.stringify([Array.from(px), gl.getShaderParameter(s, gl.COMPILE_STATUS), gl.getParameter(gl.VERSION), gl.getError()]));
</script>''')
        # Serve the established storage/crypto cases alongside the network fixture.
        for name in ("storage", "crypto", "websocket", "images", "images-api", "permissions-storage", "media-types", "idb", "idb-native", "idb-queue", "idb-release", "fetch-bytes", "document-input", "frame-transfers", "secondary-sheets", "rule-style", "idle-deadline", "link-preload", "stylesheet-list", "worker-timer-dispatch"):
            cls.root.joinpath(name + ".html").write_bytes((HERE / "bridge-cases" / (name + ".html")).read_bytes())
        for name in ("stylesheet-list.css", "link-preload.css", "link-preload.js", "images-a.png", "images-b.png", "images-bad.png",
                     "images-api.png", "images-api.jpg", "images-api.gif", "images-api.webp",
                     "images-api.bmp", "images-api.ico", "images-api-rotated.jpg"):
            cls.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())

        cls.root.joinpath("idb-queue.js").write_bytes((HERE / "bridge-cases/idb-queue.js").read_bytes())
        cls.root.joinpath("idb-native-worker.js").write_bytes((HERE / "bridge-cases/idb-native-worker.js").read_bytes())
        cls.root.joinpath("permissions-storage-worker.js").write_bytes((HERE / "bridge-cases/permissions-storage-worker.js").read_bytes())

        class Quiet(http.server.SimpleHTTPRequestHandler):
            def do_POST(self):
                if self.path == "/post-origin":
                    body = json.dumps([self.headers.get("Origin"), self.headers.get("Referer")]).encode()
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                    return
                if self.path != "/session/start":
                    return self.send_error(404)
                if "sid=old" not in self.headers.get("Cookie", "").split("; "):
                    return self.send_error(401)
                self.send_response(302)
                self.send_header("Location", "/session/landing")
                self.send_header("Set-Cookie", "sid=fresh; Path=/session; HttpOnly; SameSite=Lax")
                self.end_headers()

            def do_GET(self):
                if self.path in ("/session/landing", "/session/accounts"):
                    cookies = self.headers.get("Cookie", "").split("; ")
                    if "sid=fresh" not in cookies or "sid=old" in cookies:
                        return self.send_error(401)
                    self.send_response(200)
                    self.end_headers()
                    return
                redirect = {
                    "/fragment-redirect.html": "/fragment-hop#result=sample",
                    "/fragment-hop": "/fragment-final.html",
                }.get(self.path)
                if redirect is not None:
                    self.send_response(302)
                    self.send_header("Location", redirect)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                elif self.path == "/request-info.js":
                    body = ("window.requestIdentity = " + json.dumps({
                        "ua": self.headers.get("User-Agent"), "language": self.headers.get("Accept-Language")}) + ";").encode()
                    self.send_response(200)
                    self.send_header("Content-Type", "text/javascript")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                else:
                    super().do_GET()

            def end_headers(self):
                if self.path == "/environment-isolated.html":
                    self.send_header("Cross-Origin-Opener-Policy", "same-origin")
                    self.send_header("Cross-Origin-Embedder-Policy", "require-corp")
                super().end_headers()

            def log_message(self, *args):
                pass

        cls.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(cls.root)))
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()
        cls.ws = ws_echo.Server(("127.0.0.1", 0), ws_echo.Handler)
        cls.ws_thread = threading.Thread(target=cls.ws.serve_forever, daemon=True)
        cls.ws_thread.start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()
        cls.thread.join()
        cls.ws.shutdown()
        cls.ws.server_close()
        cls.ws_thread.join()
        if getattr(cls, "server2", None) is not None:
            cls.server2.shutdown()
            cls.server2.server_close()
        cls.tmp.cleanup()

    def run_page(self, case, **overrides):
        url = f"http://localhost:{self.server.server_port}/{case}.html"
        if case in ("websocket", "images-api", "fetch-bytes"):
            url += f"?ws={self.ws.server_address[1]}"
        if case == "storage-edges":
            url += f"?other={self.other_server().server_address[1]}"
        out = self.root / (case + "-result.json")
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(("MRT_", "API_", "REALSITE", "REPLAY", "BRIDGE_", "MINI_"))
               and k not in ("INTERACTIVE", "INTERACTIVE_S", "RENDER", "HEAP_SCAN", "DISPLAY", "WAYLAND_DISPLAY")}
        # Acceptance can select SDK-built/relocated binaries while all page/profile state stays isolated.
        for key in ("REALSITE_BIN", "API_BIN"):
            if os.environ.get(key):
                env[key] = os.environ[key]
        env.update(NO_FIREFOX="1", FIREFOX_BIN="/nonexistent/firefox",
                   REALSITES_PROFILE=str(self.root / "empty-profile"), ONLY=case,
                   EXTRA_SITES=json.dumps({case: url}), MINI_OUT=str(out), MINI_DIR=str(self.root / "logs"),
                   REALSITE_ARGS="--console", WALL_LIMIT="30")
        after = self.root / "after.js"
        after.write_text('console.log("CASELOG " + JSON.stringify(window.__log));')
        env["MRT_EVAL_AFTER"] = str(after)
        env.update(overrides)
        result = subprocess.run([sys.executable, "-S", str(HERE / "mini_realsites.py")],
                                env=env, capture_output=True, text=True, timeout=60)
        data = json.loads(out.read_text())[case] if out.exists() else {}
        return result, data

    def other_server(self):
        """A second server on another port: another origin of the page's site (localhost), for the
        storage-edges case's frame of another origin."""
        cls = type(self)
        if getattr(cls, "server2", None) is None:
            for name in ("storage-edges.html", "storage-edges-child.html"):
                cls.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
            class Quiet(http.server.SimpleHTTPRequestHandler):
                def log_message(self, *args):
                    pass
            cls.server2 = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(cls.root)))
            threading.Thread(target=cls.server2.serve_forever, daemon=True).start()
        return cls.server2

    def assert_standalone(self, result, data):
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertNotIn("error", data, data)
        self.assertEqual(data["exit"], 0)
        self.assertEqual(data["js_errors"], 0)
        self.assertFalse(data["firefox_started"])
        self.assertEqual(data["bridge_tab"], {"made": False})
        self.assertEqual(data["tab_ops"], {})
        self.assertEqual(data["unsupported_ops"], {})

    def test_storage_and_crypto(self):
        for case, count in (("storage", 29), ("crypto", 100)):
            with self.subTest(case=case):
                result, data = self.run_page(case)
                self.assert_standalone(result, data)
                log = (self.root / "logs" / (case + ".log")).read_text()
                lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
                self.assertEqual(len(lines), count)
                self.assertEqual(lines[-1], "done")
                self.assertGreater(data["api_process"]["calls"].get("storage" if case == "storage" else "crypto", 0), 0)

    def test_crypto_routes(self):
        """Task 4ea38: the crypto case on the direct channel (MRT_DIRECT_FETCH=1, which headless runs
        opt in to) logs what it logs through the launcher, keys imported again after forget included;
        on the direct route no operation reaches the launcher's pipe to the API process."""
        logs = {}
        for route, overrides in (("driver", {}), ("direct", {"MRT_DIRECT_FETCH": "1"})):
            with self.subTest(route=route):
                result, data = self.run_page("crypto", MRT_FETCH_TRACE="1", **overrides)
                self.assert_standalone(result, data)
                text = (self.root / "logs" / "crypto.log").read_text()
                logs[route] = next(json.loads(line.split("CASELOG ", 1)[1]) for line in text.splitlines() if "CASELOG " in line)
                self.assertEqual(len(logs[route]), 100)
                self.assertEqual(logs[route][-1], "done")
                # (each operation and key reimport, traced with its route)
                traced = re.findall(r"mrt-crypto-rtt (\w+) ", text)
                self.assertGreaterEqual(len(traced), 85)
                self.assertEqual(set(traced), {route})
                if route == "direct":
                    self.assertEqual(data["requests"]["crypto"], len(traced))
                    self.assertEqual(data["api_process"]["calls"].get("crypto", 0), 0)
                else:
                    self.assertEqual(data["api_process"]["calls"]["crypto"], len(traced))
        # (random output is logged by its length or by a round trip: the lines are the same)
        self.assertEqual(logs["direct"], logs["driver"])

    def test_storage_routes(self):
        """Task fe183: the storage and storage-edges cases on the direct channel (MRT_DIRECT_FETCH=1,
        which headless runs opt in to) log what they log through the launcher: get, set, remove and
        clear, key order, the quota, lone surrogates in keys and values, and the storage events
        between the page and its same-origin frame, in order, none to another origin's frame. On the
        direct route no localStorage call reaches the launcher's pipe."""
        for case in ("storage", "storage-edges"):
            logs = {}
            for route, overrides in (("driver", {}), ("direct", {"MRT_DIRECT_FETCH": "1"})):
                with self.subTest(case=case, route=route):
                    result, data = self.run_page(case, MRT_FETCH_TRACE="1", **overrides)
                    self.assert_standalone(result, data)
                    text = (self.root / "logs" / (case + ".log")).read_text()
                    logs[route] = next(json.loads(line.split("CASELOG ", 1)[1]) for line in text.splitlines() if "CASELOG " in line)
                    self.assertEqual(logs[route][-1], "done")
                    traced = re.findall(r"mrt-storage-rtt (\w+) (\w+) ", text)
                    self.assertGreaterEqual(len(traced), 10)
                    self.assertEqual({r for r, _ in traced}, {route})
                    if route == "direct":
                        self.assertEqual(data["requests"]["storage"], len(traced))
                        self.assertEqual(data["api_process"]["calls"].get("storage", 0), 0)
                    else:
                        self.assertEqual(data["api_process"]["calls"]["storage"], len(traced))
            with self.subTest(case=case):
                self.assertEqual(logs["direct"], logs["driver"])

    def test_fetch_xhr_script_and_cookie(self):
        result, data = self.run_page("network")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "network.log").read_text()
        self.assertIn('NETWORK ["loaded",true,200,true,true,true]', log)
        self.assertGreaterEqual(data["api_process"]["calls"]["fetch"], 4)

    def test_fetch_preserves_response_bytes(self):
        result, data = self.run_page("fetch-bytes")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "fetch-bytes.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(len(lines), 36, lines)
        self.assertEqual(lines[-1], "done")
        self.assertTrue(all(line.endswith(" true") for line in lines[:-1]), lines)

    def test_cross_window_transfers(self):
        result, data = self.run_page("frame-transfers")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "frame-transfers.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(len(lines), 14, lines)
        self.assertEqual(lines[-1], "done")
        self.assertTrue(all(line.endswith(" true") for line in lines[:-1]), lines)

    def test_worker_timer_dispatch(self):
        result, data = self.run_page("worker-timer-dispatch")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "worker-timer-dispatch.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(lines, ["delay true", "prompt true", "pending true", "fired", "done"])

    def test_stylesheet_list_liveness(self):
        result, data = self.run_page("stylesheet-list", MRT_HIBERNATE_CHECK="1")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "stylesheet-list.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(lines, ["scan 2250", "same true", "foreign 0", "brand TypeError", "edit true 2",
                                 "remove 29", "append 30", "disabled 30", "shadow 30",
                                 "loaded 31 true", "unlinked 30", "done"])

    def test_rule_style_declarations(self):
        result, data = self.run_page("rule-style", MRT_HIBERNATE_CHECK="1")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "rule-style.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertIn("shifted true true 29px 29px", lines)
        self.assertIn("adopted 0.7 0.7", lines)
        self.assertEqual(lines[-1], "done")
        self.assertFalse(data["hibernate_check"]["differ"], data["hibernate_check"])

    def test_secondary_document_stylesheets(self):
        result, data = self.run_page("secondary-sheets")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "secondary-sheets.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(lines, ["secondary detached true", "secondary sheet true true true true",
                                "secondary rule 1 true .preview { color: red; }",
                                "secondary removed true 1", "secondary reinserted true 0"])

    def test_link_preload_events(self):
        # be4f6: a script-inserted <link rel=preload> fires load or error (Firefox's outcomes), so a
        # React commit that waits for a stylesheet's preload goes through (yahoo.com's article links)
        result, data = self.run_page("link-preload")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "link-preload.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(lines, ["sync 0", "STYLE-case load", "fetch load", "font load", "image load", "image-bad error",
                                 "script load", "script-404 error", "style load", "style-404 error",
                                 "committed true", "done"])

    def test_idle_deadline_counts_down(self):
        # B225: Google Search's idle diagnostics loop while timeRemaining() > 5
        result, data = self.run_page("idle-deadline")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "idle-deadline.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(len(lines), 10, lines)
        self.assertEqual(lines[-1], "done")
        self.assertTrue(all(line.endswith(" true") for line in lines[:-1]), lines)

    def test_document_input_handlers(self):
        result, data = self.run_page("document-input")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "document-input.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(len(lines), 16, lines)
        self.assertEqual(lines[-1], "done")
        self.assertTrue(all(line.endswith(" true") for line in lines[:-1]), lines)

    def test_webgl_in_the_api_process(self):
        # WebGL runs on mrt-api's own contexts (GAPS B169): real pixels and shader state, no Firefox
        result, data = self.run_page("webgl")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "webgl.log").read_text()
        self.assertIn('WEBGL [[255,0,0,255],true,"WebGL 1.0",0]', log)
        self.assertGreater(data["api_process"]["calls"]["webgl"], 0)

    def test_images(self):
        result, data = self.run_page("images")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "images.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(lines[-1], "done")
        self.assertTrue(any(line.startswith("bad error ") for line in lines))
        self.assertTrue(any(line.startswith("blob load ") for line in lines))
        self.assertTrue(any(line.startswith("data load ") for line in lines))
        self.assertGreater(data["api_process"]["calls"]["image"], 0)

    def test_native_image_formats_and_network(self):
        result, data = self.run_page("images-api")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "images-api.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        for ext in ("png", "jpg", "gif", "webp", "bmp", "ico"):
            self.assertIn(ext + " load 7 3", lines)
        for expected in ("rotated load 3 7", "svg-default load 300 150", "svg-zero load 0 7",
                         "anonymous-reject error 0 0", "credentialed-reject error 0 0",
                         "corp-reject error 0 0", "404-valid-image load 7 3", "opaque-fetch opaque 0 0"):
            self.assertIn(expected, lines)
        self.assertEqual(lines[-1], "done")

    def test_permissions_and_storage(self):
        result, data = self.run_page("permissions-storage")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "permissions-storage.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(lines[-1], "done")
        self.assertFalse(any(line.startswith("uncaught") for line in lines), lines)
        self.assertGreater(data["api_process"]["calls"]["permissions"], 0)

    def test_permissions_routes(self):
        """Task 6a3e0: the permissions-storage case on the direct channel (MRT_DIRECT_FETCH=1, which
        headless runs opt in to) logs what it logs through the launcher: query() of every name, the
        descriptor's conversion and errors, Notification's permission, estimate(), persisted() and
        persist(), the order of the answers against the page's tasks, and the same in a dedicated
        worker. On the direct route no permissions call reaches the launcher's pipe."""
        logs = {}
        for route, overrides in (("driver", {}), ("direct", {"MRT_DIRECT_FETCH": "1"})):
            with self.subTest(route=route):
                result, data = self.run_page("permissions-storage", MRT_FETCH_TRACE="1", **overrides)
                self.assert_standalone(result, data)
                text = (self.root / "logs" / "permissions-storage.log").read_text()
                logs[route] = next(json.loads(line.split("CASELOG ", 1)[1]) for line in text.splitlines() if "CASELOG " in line)
                self.assertEqual(logs[route][-1], "done")
                traced = re.findall(r"mrt-permissions-rtt (\w+) (\w+) ", text)
                self.assertGreaterEqual(len(traced), 20)
                self.assertEqual({r for r, _ in traced}, {route})
                if route == "direct":
                    self.assertEqual(data["requests"]["permissions"], len(traced))
                    self.assertEqual(data["api_process"]["calls"].get("permissions", 0), 0)
                else:
                    self.assertEqual(data["api_process"]["calls"]["permissions"], len(traced))
        self.assertEqual(logs["direct"], logs["driver"])

    def test_media_types_without_playback_backend(self):
        result, data = self.run_page("media-types")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "media-types.log").read_text()
        lines = next(json.loads(line.split("MEDIA_TYPES ", 1)[1]) for line in log.splitlines() if "MEDIA_TYPES " in line)
        self.assertGreater(len(lines), 30)
        for line in lines:
            media_type, mse, video, audio = json.loads(line)
            self.assertEqual([mse, video, audio], [False, "", ""], media_type)
        self.assertGreater(data["api_process"]["calls"]["mediaType"], 0)

    def test_indexeddb(self):
        for case in ("idb", "idb-native", "idb-queue"):
            with self.subTest(case=case):
                result, data = self.run_page(case)
                self.assert_standalone(result, data)
                log = (self.root / "logs" / (case + ".log")).read_text()
                lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
                self.assertIn(lines[-1], ("done", '\"done\"'))
                self.assertFalse(any("uncaught" in line or "main threw" in line for line in lines), lines)
                self.assertGreater(data["api_process"]["calls"]["idb"], 0)

    def test_idb_routes(self):
        """Task 9a797: the idb and idb-native cases on the direct channel (MRT_DIRECT_FETCH=1, which
        headless runs opt in to) log what they log through the launcher: upgrades, transactions and
        their order, aborts, cursors, indexes, structured clones, the errors, versionchange and
        blocked between connections, and a worker's connection beside the page's. On the direct
        route no IndexedDB call reaches the launcher's pipe."""
        for case in ("idb", "idb-native", "idb-queue"):
            logs = {}
            for route, overrides in (("driver", {}), ("direct", {"MRT_DIRECT_FETCH": "1"})):
                with self.subTest(case=case, route=route):
                    result, data = self.run_page(case, MRT_FETCH_TRACE="1", **overrides)
                    self.assert_standalone(result, data)
                    text = (self.root / "logs" / (case + ".log")).read_text()
                    logs[route] = next(json.loads(line.split("CASELOG ", 1)[1]) for line in text.splitlines() if "CASELOG " in line)
                    self.assertIn(logs[route][-1], ("done", '"done"'))
                    traced = re.findall(r"mrt-idb-rtt (\w+) (\w+) ", text)
                    self.assertGreaterEqual(len(traced), 10)
                    self.assertEqual({r for r, _ in traced}, {route})
                    if route == "direct":
                        self.assertEqual(data["requests"]["idb"], len(traced))
                        self.assertEqual(data["api_process"]["calls"].get("idb", 0), 0)
                    else:
                        self.assertEqual(data["api_process"]["calls"]["idb"], len(traced))
            with self.subTest(case=case):
                self.assertEqual(logs["direct"], logs["driver"])

    def test_idb_released_with_window(self):
        """Task 9a797: a removed frame's IndexedDB connection and its busy write transaction go with
        its window (Gecko's FreeInnerObjects, IDBDatabase::DisconnectFromOwner): the page's upgrade
        goes on without a blocked event and the frame's write is not kept, on both routes."""
        for route, overrides in (("driver", {}), ("direct", {"MRT_DIRECT_FETCH": "1"})):
            with self.subTest(route=route):
                result, data = self.run_page("idb-release", MRT_FETCH_TRACE="1", **overrides)
                self.assert_standalone(result, data)
                text = (self.root / "logs" / "idb-release.log").read_text()
                lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in text.splitlines() if "CASELOG " in line)
                self.assertEqual(lines, ["message frame open", "upgradeneeded 1", "success 2", "frame write 0", "done"])
                self.assertEqual(re.findall(r"mrt-idb-rtt (\w+) release ", text), [route])

    def test_websocket(self):
        result, data = self.run_page("websocket")
        self.assert_standalone(result, data)
        self.assertGreater(data["api_process"]["calls"]["ws"], 0)
        log = (self.root / "logs" / "websocket.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertIn("done", lines)

    def test_websocket_routes(self):
        """Task 8b043: the websocket case on the direct channel (MRT_DIRECT_FETCH=1, which headless
        runs opt in to) logs what it logs through the launcher: the constructor's checks, events in
        order, messages both ways, closes from either side, a refused handshake and a close while
        connecting. On the direct route no WebSocket call reaches the launcher's pipe."""
        logs = {}
        for route, overrides in (("driver", {}), ("direct", {"MRT_DIRECT_FETCH": "1"})):
            with self.subTest(route=route):
                result, data = self.run_page("websocket", MRT_FETCH_TRACE="1", **overrides)
                self.assert_standalone(result, data)
                text = (self.root / "logs" / "websocket.log").read_text()
                logs[route] = next(json.loads(line.split("CASELOG ", 1)[1]) for line in text.splitlines() if "CASELOG " in line)
                self.assertIn("done", logs[route])
                traced = re.findall(r"mrt-ws-rtt (\w+) (\w+) ", text)
                self.assertEqual({r for r, _ in traced}, {route})
                self.assertTrue({"open", "poll", "send", "close"} <= {c for _, c in traced}, traced)
                if route == "direct":
                    self.assertEqual(data["requests"]["ws"], len(traced))
                    self.assertEqual(data["api_process"]["calls"].get("ws", 0), 0)
                else:
                    self.assertEqual(data["api_process"]["calls"]["ws"], len(traced))
        self.assertEqual(logs["direct"], logs["driver"])

    def environment_output(self, case, **overrides):
        result, data = self.run_page(case, **overrides)
        self.assert_standalone(result, data)
        log = (self.root / "logs" / (case + ".log")).read_text()
        return next(json.loads(line.split("ENVIRONMENT ", 1)[1]) for line in log.splitlines() if "ENVIRONMENT " in line)

    def test_default_environment_without_recording(self):
        for host, case, secure, isolated in (("localhost", "environment", True, False),
                                             ("127.0.0.1", "environment", True, False),
                                             ("localhost", "environment-isolated", True, True)):
            with self.subTest(secure=secure, isolated=isolated):
                url = f"http://{host}:{self.server.server_port}/{case}.html"
                env = self.environment_output(case, EXTRA_SITES=json.dumps({case: url}))
                self.assertIn("MiniRuntime/", env["ua"])
                self.assertEqual(env["request"], {"ua": env["ua"], "language": "en-US,en;q=0.9"})
                self.assertEqual(env["language"], "en-US")
                self.assertEqual(env["languages"], ["en-US", "en"])
                self.assertEqual(env["viewport"], [1280, 720])
                self.assertEqual(env["screen"], [1280, 720])
                self.assertFalse(env["touch"])
                self.assertEqual(env["secure"], secure)
                self.assertEqual(env["isolated"], isolated)

    def test_base_href_is_the_base_url(self):
        """Task 986ac: a document's <base href> is the base URL of its links' href and URL parts, its
        URL attributes and Node.baseURI, read again when the <base> changes or goes (Gecko's
        Document::GetDocBaseURI); another document (createHTMLDocument's, DOMParser's) has its URL.
        The expected lines are Firefox Nightly 162's for the same page. Google's onboarding page
        (gds.google.com/web/landing) has <base href="https://gds.google.com/"> and routes to
        "./web/<card>": resolved against the page's URL instead, that is /web/web/<card>, which
        matches none of its routes, and the page stayed blank. (Gecko keeps a link's parsed URL for
        its URL parts until its href changes, so they are read before the <base> changes.)"""
        self.root.joinpath("base-href.html").write_text('''<!doctype html><head><base href="/app/"></head><script>
window.__log = [];
const log = (...a) => __log.push(a.join(" ")), o = location.origin, rel = u => u.replace(o, "");
const a = document.createElement("a"), img = document.createElement("img");
a.setAttribute("href", "./web/card?i=0");
img.setAttribute("src", "p.png");
const show = () => log(rel(document.baseURI), rel(a.href), a.pathname, rel(img.src));
show();
const parsed = new DOMParser().parseFromString("<p>", "text/html");
log(document.documentElement.baseURI === document.baseURI, document.implementation.createHTMLDocument("").baseURI, rel(parsed.baseURI));
const b = document.createElement("a");
b.setAttribute("href", "y?i=1");
b.pathname = "/x";
log(rel(b.getAttribute("href")));
const base = document.querySelector("base");
base.setAttribute("href", "https://example.org/b/c");
log(a.href, img.src);
base.remove();
log(rel(document.baseURI), rel(a.href), rel(img.src));
</script>''')
        result, data = self.run_page("base-href")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "base-href.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(lines, [
            "/app/ /app/web/card?i=0 /app/web/card /app/p.png",
            "true about:blank /base-href.html",
            "/x?i=1",
            "https://example.org/b/web/card?i=0 https://example.org/b/p.png",
            "/base-href.html /web/card?i=0 /p.png",
        ])

    def test_base_href_is_where_loads_go(self):
        """Task c6e96 (B440): scripts, module scripts, import(), stylesheets, preloads and images are
        fetched against the document's <base href>, not its URL. Fidelity's portfolio page, whose <base>
        is another directory than the page's, fetched every script of its application from the wrong
        directory (401) and stayed empty after sign-in. test_base_href_is_the_base_url checks what the
        page reads; this one, what is requested."""
        self.root.joinpath("base-href-loads.html").write_bytes((HERE / "bridge-cases/base-href-loads.html").read_bytes())
        shutil.copytree(HERE / "bridge-cases/base-href-loads", self.root / "base-href-loads", dirs_exist_ok=True)
        result, data = self.run_page("base-href-loads")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "base-href-loads.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        self.assertEqual(lines[-1], BASE_HREF_LOADS)

    def test_image_layout(self):
        """Task af346 (B459), Fidelity's misplaced cards: layout gives a loaded, loading or broken image the
        size Firefox 162 gives it (image-layout.firefox.json, the log of compare_bridge.py image-layout).
        The heights of boxes with a line of text around the image depend on the machine's font: compared
        there only."""
        for name in ("image-layout.html", "images-size.png", "images-bad.png", "images-b.png"):
            self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("image-layout")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "image-layout.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        steady = lambda log: [re.sub(r" (box|seen|host) \S+", "", line) for line in log]
        want = json.loads((HERE / "bridge-cases/image-layout.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(steady(lines[-1]), steady(want))
        # (these boxes hold no text)
        boxes = lambda log: [line for line in log if re.match(r"(block|flex\w*|grow|grid\w*|float|abs) load ", line)]
        self.assertGreater(len(boxes(want)), 7)
        self.assertEqual(boxes(lines[-1]), boxes(want))

    def test_image_input(self):
        """Task 57fa2 (B486): an image button has the size of its image, and its loads and events, as in Firefox
        162 (image-input.firefox.json, the log of compare_bridge.py image-input)."""
        for name in ("image-input.html", "images-size.png", "images-bad.png", "images-b.png"):
            self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("image-input")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "image-input.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/image-input.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(lines[-1], want)

    def test_image_attributes(self):
        """Task 97dcb30b (B519): align, border, hspace and vspace style an image, and the elements that share
        them, as in Firefox 162 (image-attributes.firefox.json, the log of compare_bridge.py image-attributes)."""
        for name in ("image-attributes.html", "images-size.png"):
            self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("image-attributes")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "image-attributes.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/image-attributes.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(lines[-1], want)

    def test_dimension_attributes(self):
        """Tasks 656d923b and 4144a7b4 (B563, B591): width and height by HTML's dimension rules, align on hr, caption
        and table, and size, color and noshade on hr, as in Firefox 162 (dimension-attributes.firefox.json, the
        log of compare_bridge.py dimension-attributes)."""
        name = "dimension-attributes.html"
        self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("dimension-attributes")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "dimension-attributes.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/dimension-attributes.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(lines[-1], want)

    def test_moz_available(self):
        """Task b562b6c0 (B592): the boxes of a <marquee> and of what a page gives -moz-available, as in Firefox 162
        (moz-available.firefox.json, the log of compare_bridge.py moz-available)."""
        name = "moz-available.html"
        self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("moz-available")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "moz-available.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/moz-available.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(lines[-1], want)

    def test_undisplayed_style_changes(self):
        """Task 5c3a8720 (B601): getComputedStyle after attribute changes in a display: none subtree, as in Firefox 162
        (undisplayed-style-changes.firefox.json, the log of compare_bridge.py undisplayed-style-changes)."""
        name = "undisplayed-style-changes.html"
        self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("undisplayed-style-changes")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "undisplayed-style-changes.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/undisplayed-style-changes.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(lines[-1], want)

    def test_text_spacing(self):
        """Task 24ffe52d (B610): letter-spacing, word-spacing and tab-size, as in Firefox 162 with release's
        layout.css.letter-spacing.model (text-spacing.firefox.json, the log of compare_bridge.py text-spacing)."""
        name = "text-spacing.html"
        self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("text-spacing")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "text-spacing.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/text-spacing.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(lines[-1], want)

    def test_font_attributes(self):
        """Task 3d6b0e14 (B609): the face, size and color of a <font>, as in Firefox 162
        (font-attributes.firefox.json, the log of compare_bridge.py font-attributes)."""
        name = "font-attributes.html"
        self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("font-attributes")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "font-attributes.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/font-attributes.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(lines[-1], want)

    def test_font_family_names(self):
        """Task 26a7de81 (B619): which font family names have quotes when serialized, as in Firefox 162
        (font-family-names.firefox.json, the log of compare_bridge.py font-family-names)."""
        name = "font-family-names.html"
        self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("font-family-names")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "font-family-names.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/font-family-names.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(lines[-1], want)

    def test_font_attributes_quirks(self):
        """Task 3d6b0e14 (B609): the size and color of a <font> in quirks mode, as in Firefox 162
        (font-attributes-quirks.firefox.json, the log of compare_bridge.py font-attributes-quirks)."""
        name = "font-attributes-quirks.html"
        self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("font-attributes-quirks")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "font-attributes-quirks.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/font-attributes-quirks.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(lines[-1], want)

    def test_table_color_quirks(self):
        """Task 543efb5d (B620): in quirks mode a table takes its color from the body, as in Firefox 162
        (table-color-quirks.firefox.json, the log of compare_bridge.py table-color-quirks)."""
        name = "table-color-quirks.html"
        self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("table-color-quirks")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "table-color-quirks.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/table-color-quirks.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(lines[-1], want)

    def test_keyframes_rule(self):
        """Task 74779114 (B621): the rules of @keyframes changed by script, and what the running animations then
        show, as in Firefox 162 (keyframes-rule.firefox.json, the log of compare_bridge.py keyframes-rule)."""
        name = "keyframes-rule.html"
        self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("keyframes-rule")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "keyframes-rule.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/keyframes-rule.firefox.json").read_text())
        self.assertEqual(want[-1], "done")
        self.assertEqual(lines[-1], want)

    def test_obsolete_attributes(self):
        """Task b0290005 (B547): the plain reflected attributes of body, table, hr, marquee and others, as in
        Firefox 162 (obsolete-attributes.firefox.json, the log of compare_bridge.py obsolete-attributes)."""
        name = "obsolete-attributes.html"
        self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("obsolete-attributes")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "obsolete-attributes.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/obsolete-attributes.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(lines[-1], want)

    def test_enumerated_attributes(self):
        """Task 0a4853b5 (B635): dir, referrerPolicy, crossOrigin, link.as and loading, as in Firefox 162
        (enumerated-attributes.firefox.json, the log of compare_bridge.py enumerated-attributes)."""
        name = "enumerated-attributes.html"
        self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("enumerated-attributes")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "enumerated-attributes.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/enumerated-attributes.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(lines[-1], want)

    def test_html_members(self):
        """Task 0fd656e0 (B638): the media constants, map.areas, iframe.getSVGDocument, a script's own innerText
        and textContent and selectedcontent, as in Firefox 162 (html-members.firefox.json, the log of
        compare_bridge.py html-members)."""
        name = "html-members.html"
        self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("html-members")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "html-members.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/html-members.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(lines[-1], want)

    def test_cell_nowrap_quirks(self):
        """Task 4144a7b4 (B591): nowrap on a cell with a width, in quirks mode, as in Firefox 162
        (cell-nowrap-quirks.firefox.json, the log of compare_bridge.py cell-nowrap-quirks)."""
        name = "cell-nowrap-quirks.html"
        self.root.joinpath(name).write_bytes((HERE / "bridge-cases" / name).read_bytes())
        result, data = self.run_page("cell-nowrap-quirks")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "cell-nowrap-quirks.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        want = json.loads((HERE / "bridge-cases/cell-nowrap-quirks.firefox.json").read_text())
        self.assertEqual(want[-1], "end")
        self.assertEqual(lines[-1], want)

    def test_reaction_order(self):
        """Task e61f1 (B465): the order of custom element reactions, and the mutation records, when innerHTML
        and its neighbours replace custom elements, as in release Firefox (reaction-order.firefox.json, the
        log of compare_bridge.py reaction-order)."""
        self.root.joinpath("reaction-order.html").write_bytes((HERE / "bridge-cases/reaction-order.html").read_bytes())
        result, data = self.run_page("reaction-order")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "reaction-order.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        self.assertEqual(lines[-1], json.loads((HERE / "bridge-cases/reaction-order.firefox.json").read_text()))

    def test_text_reuse(self):
        """Task 6279b (B477): which setters of <style>, <script>, <title>, <textarea> and <output> keep the
        text node, and the mutation records of each; task 15475 (B503): which getters leave out the text of
        child elements, and document.title. As in release Firefox (text-reuse.firefox.json, the log of
        compare_bridge.py text-reuse)."""
        self.root.joinpath("text-reuse.html").write_bytes((HERE / "bridge-cases/text-reuse.html").read_bytes())
        result, data = self.run_page("text-reuse")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "text-reuse.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        self.assertEqual(lines[-1], json.loads((HERE / "bridge-cases/text-reuse.firefox.json").read_text()))

    def test_svg_geometry(self):
        """Task 12c1f (B456), Fidelity's empty Balance chart: getBBox, the SVG text lengths, SVG's font
        attributes and font-size rounding, as Firefox 162 gives them (svg-geometry.firefox.json, the log of
        compare_bridge.py svg-geometry). Lines that depend on the machine's fonts are compared there only;
        here their text must measure as a chart's axis needs."""
        self.root.joinpath("svg-geometry.html").write_bytes((HERE / "bridge-cases/svg-geometry.html").read_bytes())
        result, data = self.run_page("svg-geometry")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "svg-geometry.log").read_text()
        lines = [json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG [" in line]
        self.assertTrue(lines, log[-2000:])
        fonts = re.compile(r"(t-|ts-|len |sub (part|clipped|across)|a-|font |g-text|g-inner|root |attached text|retexted|restyled|reanchored|axis )")
        want = json.loads((HERE / "bridge-cases/svg-geometry.firefox.json").read_text())
        steady = lambda log: [line for line in log if not fonts.match(line)]
        self.assertGreater(len(steady(want)), 80)
        self.assertEqual(steady(lines[-1]), steady(want))
        self.assertEqual([line.split()[:3] for line in lines[-1] if line.startswith("axis ")], [["axis", "true", "true"]])

    def test_site_navigator_intervention(self):
        """Task c2f24 (B442): Firefox's webcompat intervention for bugs 1280834/1899933 gives page
        scripts of a top document on *.bankofamerica.com (and *.ml.com), on Linux and Mac, a Chrome
        navigator.userAgent and vendor "Google Inc." (use_chrome_useragent.js, use_chrome_vendor.js,
        Firefox 154's Chrome/148). The request header keeps the runtime's UA, a same-origin frame keeps
        the profile's navigator (the scripts are not registered for all frames), and another host's
        page reads the defaults. The hosts are served by a local HTTP proxy (API_PROXY)."""
        page = b'''<!doctype html><script src="/request-info.js"></script><script>
window.__log = [];
const nav = n => [n.userAgent, n.vendor, n.appVersion, n.platform];
const d = Object.getOwnPropertyDescriptor(Navigator.prototype, "userAgent");
__log.push(JSON.stringify({top: nav(navigator), header: window.requestIdentity.ua, own: Object.getOwnPropertyNames(navigator),
  getter: [typeof d.get, d.enumerable, d.configurable, "set" in d && d.set === undefined]}));
</script><iframe src="/frame.html" onload="__log.push(JSON.stringify({frame: nav(this.contentWindow.navigator)}))"></iframe>'''
        frame = b"<!doctype html><p>frame</p>"

        # (ureq sends plain http through a CONNECT tunnel too: the tunnel's requests are answered here,
        # for the host it was opened to)
        class Proxy(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"
            tunnel = None

            def do_CONNECT(self):
                self.tunnel = self.path.rsplit(":", 1)[0]
                self.send_response(200)
                self.end_headers()

            def do_GET(self):
                url = urllib.parse.urlsplit(self.path if self.tunnel is None else f"http://{self.tunnel}{self.path}")
                if url.hostname not in ("www.bankofamerica.com", "www.example.com"):
                    self.send_error(404)
                    return
                if url.path == "/request-info.js":
                    body = ("window.requestIdentity = " + json.dumps({"ua": self.headers.get("User-Agent")}) + ";").encode()
                    kind = "text/javascript"
                else:
                    body, kind = {"/ua.html": (page, "text/html"), "/frame.html": (frame, "text/html")}.get(url.path, (b"", "text/plain"))
                self.send_response(200)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *args):
                pass

        proxy = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Proxy)
        thread = threading.Thread(target=proxy.serve_forever, daemon=True)
        thread.start()
        try:
            results = {}
            for case, host in (("site-intervention", "www.bankofamerica.com"), ("site-intervention-other", "www.example.com")):
                result, data = self.run_page(case, EXTRA_SITES=json.dumps({case: f"http://{host}/ua.html"}),
                                             API_PROXY=f"http://127.0.0.1:{proxy.server_port}")
                self.assert_standalone(result, data)
                log = (self.root / "logs" / (case + ".log")).read_text()
                lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
                results[host] = [json.loads(line) for line in lines]
        finally:
            proxy.shutdown()
            proxy.server_close()
            thread.join()
        chrome = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/148.0.0.0 Safari/537.36"
        bofa, other = results["www.bankofamerica.com"], results["www.example.com"]
        default = other[0]["top"]
        self.assertIn("MiniRuntime/", default[0])
        self.assertEqual(default[1], "")
        self.assertEqual(bofa[0]["top"], [chrome, "Google Inc.", default[2], default[3]])
        self.assertEqual(bofa[0]["header"], default[0])
        self.assertEqual(other[0]["header"], default[0])
        for r in (bofa, other):
            self.assertEqual(r[0]["own"], [])
            self.assertEqual(r[0]["getter"], ["function", True, True, True])
            self.assertEqual(r[1], {"frame": default})

    def test_relative_network_urls_use_document_base(self):
        for folder, content in (("app", "first base"), ("changed", "second base")):
            directory = self.root / folder
            directory.mkdir(exist_ok=True)
            (directory / "code.txt").write_text(content)
        (self.root / "request-base.html").write_text('''<!doctype html>
<base href="/app/"><script>
window.__log = [];
const request = new Request("code.txt");
const xhr = new XMLHttpRequest();
xhr.open("GET", "code.txt");
document.querySelector("base").setAttribute("href", "/changed/");
xhr.onload = () => __log.push(["xhr", xhr.status, xhr.responseText]);
xhr.send();
fetch("code.txt").then(async response => {
  __log.push(["fetch", response.status, await response.text()]);
});
__log.push(["request", new URL(request.url).pathname, new URL(new Request("code.txt").url).pathname]);
</script>''')
        result, data = self.run_page("request-base")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "request-base.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertCountEqual(lines, [
            ["request", "/app/code.txt", "/changed/code.txt"],
            ["xhr", 200, "first base"],
            ["fetch", 200, "second base"],
        ])

    def test_same_origin_post_without_referrer(self):
        # Firefox 162 sends Origin for a CORS-mode POST even on the same origin.
        (self.root / "post-origin.html").write_text('''<!doctype html><script>
window.__log = [];
(async () => {
  for (const mode of ["cors", "same-origin", "no-cors"]) {
    const response = await fetch("/post-origin", {method: "POST", mode, referrerPolicy: "no-referrer"});
    __log.push(await response.json());
  }
})();
</script>''')
        result, data = self.run_page("post-origin")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "post-origin.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(lines, [[f"http://localhost:{self.server.server_port}", None], ["null", None], ["null", None]])

    def test_session_cookie_on_post_redirect_and_followup(self):
        (self.root / "session-check.html").write_text('''<!doctype html><script>
window.__log = [];
document.cookie = "sid=old; Path=/session";
fetch("/session/start", {method: "POST"}).then(async response => {
  __log.push(response.redirected, new URL(response.url).pathname, response.status);
  __log.push((await fetch("/session/accounts")).status);
});
</script>''')
        result, data = self.run_page("session-check")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "session-check.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(lines, [True, "/session/landing", 200, 200])

    def test_navigation_preserves_redirect_fragment(self):
        (self.root / "fragment-final.html").write_text('''<!doctype html><script>
window.__log = [location.hash];
fetch("/fragment-redirect.html").then(response => {
  __log.push(new URL(response.url).hash);
});
</script>''')
        result, data = self.run_page("fragment-redirect")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "fragment-redirect.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(lines, ["#result=sample", ""])

    def test_font_face(self):
        # Outlook's boot (task 4881e) makes FontFaces for its icon fonts, adds them to document.fonts
        # and loads them. Expected: Firefox 153 running the same script (font.ttf a real font).
        font = next((p for p in (Path("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
                                 Path("/System/Library/Fonts/Supplemental/Arial.ttf")) if p.exists()), None)
        if font is None:
            self.skipTest("no system font to load from data")
        (self.root / "font.ttf").write_bytes(font.read_bytes())
        (self.root / "font-face.html").write_text("<!doctype html><script>\n" + '''(async () => {
const log = window.__log = [];
const desc = f => [f.family, f.style, f.weight, f.stretch, f.unicodeRange, f.variant, f.featureSettings, f.variationSettings, f.display, f.ascentOverride, f.descentOverride, f.lineGapOverride, f.sizeAdjust].join("|");
const err = e => e && (e.name + ": " + e.message);
log.push(["typeof", typeof FontFace, FontFace.length, String(Object.prototype.toString.call(FontFace.prototype))]);
try { FontFace("a", "url(x)"); } catch (e) { log.push(["call", e.constructor.name]); }
try { new FontFace("a"); } catch (e) { log.push(["one-arg", e.constructor.name]); }
const a = new FontFace("Outlook Icons", 'local("No Such Font"), url(font.ttf)', { weight: "bold", style: "normal" });
log.push(["a", a.status, desc(a)]);
const b = new FontFace("My Font", "url(y.woff2) format('woff2')", { weight: "100 400", style: "oblique 10deg 20deg", stretch: "condensed", unicodeRange: "U+0-7F, U+100", display: "swap", sizeAdjust: "90%", featureSettings: '"liga" 0' });
log.push(["b", b.status, desc(b)]);
const c = new FontFace("x", "url(z)", { weight: "heavy" });
log.push(["c", c.status, desc(c)]);
await c.loaded.then(() => log.push(["c-loaded", "resolved"]), e => log.push(["c-loaded", err(e)]));
const d = new FontFace("x", "not a url(");
log.push(["d", d.status, desc(d)]);
await d.load().then(() => log.push(["d-load", "resolved"]), e => log.push(["d-load", err(e)]));
const e1 = new FontFace("a/b", "url(q)");
log.push(["e1", e1.status, e1.family]);
try { a.weight = "nope"; } catch (e) { log.push(["set-bad", err(e)]); }
a.weight = "300"; a.variant = "small-caps";
log.push(["set-good", a.weight, a.variant]);
const p = a.load();
log.push(["load-sync", a.status, p === a.loaded, p === a.load()]);
const v = await p;
log.push(["load-done", a.status, v === a]);
const bytes = await (await fetch("font.ttf")).arrayBuffer();
const buf = new FontFace("buf", bytes);
log.push(["buffer", buf.status, buf.load() === buf.loaded]);
await buf.loaded;
log.push(["buffer-done", buf.status]);
const junk = new FontFace("junk", new Uint8Array([1, 2, 3, 4, 5, 6, 7, 8]));
log.push(["junk", junk.status]);
await junk.loaded.then(() => log.push(["junk-loaded", "resolved"]), e => log.push(["junk-loaded", err(e)]));
const empty = new FontFace("empty", new ArrayBuffer(0));
log.push(["empty", empty.status]);
const fonts = document.fonts;
log.push(["set0", fonts.size, fonts.has(a)]);
const added = fonts.add(a);
log.push(["add-result", Object.prototype.toString.call(added), added === document.fonts, added === fonts]);
fonts.delete(a);
log.push(["add", fonts.add(a) === fonts, fonts.add(b) === fonts, fonts.add(a) === fonts, fonts.size, fonts.has(a)]);
const seen = []; fonts.forEach((x, y, s) => seen.push(x.family + (x === y) + (s === fonts)));
log.push(["forEach", seen.join(",")]);
log.push(["iter", [...fonts].map(f => f.family).join(","), FontFaceSet.prototype.keys === FontFaceSet.prototype.values, FontFaceSet.prototype[Symbol.iterator] === FontFaceSet.prototype.values]);
try { fonts.add({}); } catch (e) { log.push(["add-bad", e.constructor.name]); }
log.push(["delete", fonts.delete(a), fonts.delete(a), fonts.size]);
fonts.clear();
log.push(["clear", fonts.size]);
await FontFace.prototype.load.call({}).then(() => log.push(["guard", "resolved"]), e => log.push(["guard", e.constructor.name]));
})();
''' + "</script>")
        result, data = self.run_page("font-face")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "font-face.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(lines, [
            ["typeof", "function", 2, "[object FontFace]"],
            ["call", "TypeError"],
            ["one-arg", "TypeError"],
            ["a", "unloaded", "Outlook Icons|normal|bold|normal|U+0-10FFFF|normal|normal|normal|auto|normal|normal|normal|100%"],
            ["b", "unloaded", "My Font|oblique 10deg 20deg|100 400|condensed|U+0-7F, U+100|normal|\"liga\" 0|normal|swap|normal|normal|normal|90%"],
            ["c", "error", "|normal|normal|normal|U+0-10FFFF|normal|normal|normal|auto|normal|normal|normal|normal"],
            ["c-loaded", "SyntaxError: Invalid font descriptor font-weight: heavy"],
            ["d", "error", "x|normal|normal|normal|U+0-10FFFF|normal|normal|normal|auto|normal|normal|normal|100%"],
            ["d-load", "SyntaxError: Invalid source url not a url("],
            ["e1", "unloaded", "\"a/b\""],
            ["set-bad", "SyntaxError: FontFace.weight setter: Invalid font descriptor font-weight: nope"],
            ["set-good", "300", "normal"],
            ["load-sync", "loading", True, True],
            ["load-done", "loaded", True],
            ["buffer", "loaded", True],
            ["buffer-done", "loaded"],
            ["junk", "error"],
            ["junk-loaded", "SyntaxError: Invalid source buffer"],
            ["empty", "error"],
            ["set0", 0, False],
            ["add-result", "[object Undefined]", False, False],
            ["add", False, False, False, 2, True],
            ["forEach", "Outlook Iconstruetrue,My Fonttruetrue"],
            ["iter", "Outlook Icons,My Font", True, True],
            ["add-bad", "TypeError"],
            ["delete", True, False, 1],
            ["clear", 0],
            ["guard", "TypeError"],
        ])

    def test_customized_built_in_elements(self):
        self.maxDiff = None
        # Outlook's search box (task 4881e) is an <input is=...> and a <button is=...> React makes
        # with createElement(tag, {is}). Expected: Firefox 153 running the same page script. (In
        # Firefox a customized built-in element whose upgrade throws stops later upgrades of the
        # page, so that case is last.)
        (self.root / "built-ins.html").write_text("<!doctype html><body><script>\n" + '''(async () => {
const log = window.__log = [];
const err = e => e && (e.constructor.name + ":" + e.name);
class Mag extends HTMLButtonElement {
  constructor() { super(); this.made = (this.made || 0) + 1; }
  connectedCallback() { log.push(["connected", this.localName, this.getAttribute("is")]); }
}
customElements.define("x-mag", Mag, { extends: "button" });
log.push(["get", customElements.get("x-mag") === Mag, customElements.getName(Mag)]);
const a = document.createElement("button", { is: "x-mag" });
log.push(["create", a instanceof Mag, a.localName, a.outerHTML, a.made, a.matches(":defined")]);
const b = new Mag();
log.push(["new", b instanceof Mag, b.localName, b.outerHTML, b.made]);
document.body.append(a);
const d = document.createElement("div");
d.innerHTML = '<button is="x-mag">p</button><input is="x-combo">';
log.push(["parsed", d.firstChild instanceof Mag, d.firstChild.made, d.lastChild.matches(":defined")]);
class Combo extends HTMLInputElement {}
customElements.define("x-combo", Combo, { extends: "input" });
log.push(["late-define-detached", d.lastChild instanceof Combo]);
document.body.append(d);
log.push(["late-define-attached", d.lastChild instanceof Combo, d.lastChild.matches(":defined")]);
const c = d.firstChild.cloneNode(true);
log.push(["clone", c instanceof Mag, c.getAttribute("is")]);
const c2 = a.cloneNode();
log.push(["clone-created", c2 instanceof Mag, c2.outerHTML]);
for (const [name, ext] of [["x-e1", "x-other"], ["x-e2", "bgsound"], ["x-e3", "foo"], ["x-e4", "BUTTON"]]) {
  try { customElements.define(name, class extends HTMLElement {}, { extends: ext }); log.push(["def", name, "ok"]); } catch (e) { log.push(["def", name, err(e)]); }
}
try { new (class W extends HTMLDivElement {})(); } catch (e) { log.push(["undefined-new", err(e)]); }
class Auto extends HTMLElement {}
customElements.define("x-auto", Auto);
log.push(["auto-is", document.createElement("x-auto", { is: "x-mag" }) instanceof Auto, document.createElement("div", { is: "x-auto" }) instanceof Auto]);
log.push(["string-opt", document.createElement("button", "x-mag") instanceof Mag]);
const ns = document.createElementNS("http://www.w3.org/1999/xhtml", "button", { is: "x-mag" });
log.push(["ns", ns instanceof Mag]);
try { new HTMLButtonElement(); } catch (e) { log.push(["illegal", err(e)]); }
log.push(["undef-div", document.createElement("div", { is: "x-none" }).matches(":defined")]);
const later = document.createElement("button", { is: "x-later" });
document.body.append(later);
class Later extends HTMLButtonElement {}
customElements.define("x-later", Later, { extends: "button" });
log.push(["later", later instanceof Later]);
const holder = document.createElement("div");
holder.innerHTML = '<button is="x-later2">q</button>';
document.body.append(holder);
const detached = document.createElement("button", { is: "x-later2" });
class Later2 extends HTMLButtonElement {}
customElements.define("x-later2", Later2, { extends: "button" });
log.push(["later-parsed", holder.firstChild instanceof Later2, detached instanceof Later2]);
customElements.upgrade(later);
log.push(["later-upgrade", later instanceof Later]);
document.body.append(detached);
log.push(["later-detached-connected", detached instanceof Later2]);
class Auto2 extends HTMLElement {}
const autoEl = document.createElement("x-auto2");
document.body.append(autoEl);
customElements.define("x-auto2", Auto2);
log.push(["auto-later", autoEl instanceof Auto2]);
class Wrong extends HTMLDivElement {}
customElements.define("x-wrong", Wrong, { extends: "button" });
try { new Wrong(); } catch (e) { log.push(["wrong-iface", err(e)]); }
const w = document.createElement("button", { is: "x-wrong" });
log.push(["wrong-create", Object.prototype.toString.call(w), w instanceof Wrong, w.matches(":defined")]);
})();
''' + "</script>")
        result, data = self.run_page("built-ins")
        self.assert_standalone(result, data)
        log = (self.root / "logs" / "built-ins.log").read_text()
        lines = next(json.loads(line.split("CASELOG ", 1)[1]) for line in log.splitlines() if "CASELOG " in line)
        self.assertEqual(lines, [
            ["get", True, "x-mag"],
            ["create", True, "button", "<button is=\"x-mag\"></button>", 1, True],
            ["new", True, "button", "<button is=\"x-mag\"></button>", 1],
            ["connected", "button", None],
            ["parsed", True, 1, False],
            ["late-define-detached", False],
            ["connected", "button", "x-mag"],
            ["late-define-attached", True, True],
            ["clone", True, "x-mag"],
            ["clone-created", True, "<button is=\"x-mag\"></button>"],
            ["def", "x-e1", "DOMException:NotSupportedError"],
            ["def", "x-e2", "DOMException:NotSupportedError"],
            ["def", "x-e3", "DOMException:NotSupportedError"],
            ["def", "x-e4", "DOMException:NotSupportedError"],
            ["undefined-new", "TypeError:TypeError"],
            ["auto-is", True, False],
            ["string-opt", False],
            ["ns", True],
            ["illegal", "TypeError:TypeError"],
            ["undef-div", False],
            ["later", True],
            ["later-parsed", True, False],
            ["later-upgrade", True],
            ["later-detached-connected", True],
            ["auto-later", True],
            ["wrong-iface", "TypeError:TypeError"],
            ["wrong-create", "[object HTMLButtonElement]", False, False],
        ])

    def test_explicit_environment_override(self):
        env = self.environment_output("environment", API_ENV=str(self.recording))
        self.assertEqual(env["ua"], "mrt-test")
        self.assertEqual(env["viewport"], [800, 600])
        self.assertEqual(env["request"], {"ua": "mrt-test", "language": "en-US"})

    def test_malformed_environment_fails(self):
        recording = self.root / "invalid-env.json"
        for contents in ("{broken", "[]", '{"entries": [], "viewport": [800, 600]}'):
            with self.subTest(contents=contents):
                recording.write_text(contents)
                result, data = self.run_page("network", API_ENV=str(recording))
                self.assertEqual(result.returncode, 1)
                self.assertIn("invalid environment recording", data["error"])

    def test_missing_context_fails(self):
        recording = self.root / "insecure-only.json"
        data = json.loads(self.recording.read_text())
        data["entries"]["secure=0,isolated=0"] = data["entries"].pop("secure=1,isolated=0")
        recording.write_text(json.dumps(data))
        result, data = self.run_page("network", API_ENV=str(recording))
        self.assertEqual(result.returncode, 1)
        self.assertIn("has no environment", data["error"])

    def test_missing_environment_fails(self):
        result, data = self.run_page("network", API_ENV=str(self.root / "missing.json"))
        self.assertEqual(result.returncode, 1)
        self.assertIn("invalid environment recording", data["error"])

    def test_interactive_rejected_without_marionette(self):
        result, _ = self.run_page("network", INTERACTIVE="1")
        self.assertEqual(result.returncode, 1)
        self.assertIn("cannot use INTERACTIVE", result.stderr)


if __name__ == "__main__":
    unittest.main()
