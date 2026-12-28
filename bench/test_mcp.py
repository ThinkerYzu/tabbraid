"""Combined acceptance of the viewer's MCP service (task 084d5), through public interfaces only:

    <python with tools/requirements-mcp.txt> bench/test_mcp.py
    VIEWER_BROWSER=1 FIREFOX_BIN=/path/to/firefox PYTHONPATH=<venv site-packages> xvfb-run -a <mach python> bench/test_mcp.py
    MCP_LIVE=1 ...   adds the live Wikipedia smoke (supplementary)

The service is started the way a user starts it, `tools/view.py --mcp`, in a temporary profile and
cache. Clients are the pinned official SDK (2026-07-28 and its 2025-11-25 legacy mode), raw HTTP for
the access policy, and, with MCP_LEGACY_PYTHON, an mcp 1.x ClientSession. The viewer tab is a real
Firefox tab driven by Marionette. Nothing here imports the service's modules: every outcome is what
an MCP client or a person at the viewer would see.
"""
import asyncio
from contextlib import contextmanager
import fcntl
import functools
import http.server
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import sys
import tempfile
import textwrap
import threading
import time
import unittest
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen

import httpx2
from mcp import Client, StdioServerParameters
from mcp.client.stdio import stdio_client
from mcp.client.streamable_http import streamable_http_client
from mcp.shared.subscriptions import ResourceUpdated

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
WINDOWS_URI = "mini-runtime://viewer/windows"
MODERN = {"Accept": "application/json, text/event-stream", "Content-Type": "application/json", "MCP-Protocol-Version": "2026-07-28"}

# localhost:PORT is the page's origin, 127.0.0.1:PORT a second one (its child frames run in runtimes of their own)
SITE = {
    "app.html": """<!doctype html><title>app</title>
<input id=q><button id=go>go</button><ul id=list></ul><a id=next href="next.html">next</a>
<iframe id=kid src="http://127.0.0.1:@PORT@/kid.html" width=300 height=100></iframe>
<img src="/missing-image.gif" alt=""><div style="height:3000px">tall</div>
<script>
window.appState = {clicks: 0, loads: (window.appState ? 1 : 0)};
document.getElementById('go').addEventListener('click', () => {
  appState.clicks++;
  // added a little later, so an observer has to wait for it
  setTimeout(() => { const li = document.createElement('li'); li.textContent = 'item ' + appState.clicks;
                     document.getElementById('list').append(li); }, 300);
});
console.warn('app loaded');
fetch('/missing.json').catch(() => {});
</script>""",
    "kid.html": """<!doctype html><title>kid</title><input id=k><script>window.kidMark = 'kid:' + location.host;
console.error('kid error');</script>""",
    "kid2.html": "<!doctype html><title>kid2</title><p>replaced</p><script>window.kidMark = 'kid2';</script>",
    "next.html": "<!doctype html><title>next</title><p id=p>next page</p>",
    "windows.html": """<!doctype html><title>New tabs</title><button id=open>Open</button>
<script>
let released = false;
let child;
document.getElementById('open').addEventListener('click', () => {
  const openWhenReleased = () => {
    if (released) child = window.open('next.html');
    else setTimeout(openWhenReleased, 25);
  };
  setTimeout(openWhenReleased, 25);
});
</script>""",
    # strings with half of a surrogate pair, which UTF-8 cannot encode, beside a whole pair
    "surrogate.html": r"""<!doctype html><title>t</title><p id=p></p><button id=b>b</button>
<script>
p.textContent = 'text \ud800 \ud83d\ude00';
document.title = 'title \udc00 end';
console.error('console \ud800');
</script>""",
    "whole.html": r"""<!doctype html><title>whole</title><p id=p></p><script>p.textContent = 'text \ud83d\ude00';</script>""",
}


def wait_for(check, timeout=20, step=0.1, what="condition"):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        value = check()
        if value:
            return value
        time.sleep(step)
    raise AssertionError(f"timed out waiting for {what}")


class Service(unittest.TestCase):
    """`tools/view.py --mcp` in a temporary profile, a local site on two origins, and SDK clients"""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="mrt-mcp-accept-")
        self.root = Path(self.tmp.name)
        site = self.root / "site"
        site.mkdir()

        class Quiet(http.server.SimpleHTTPRequestHandler):
            def log_message(self, *args):
                pass

        self.site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(site)))
        for name, text in SITE.items():
            (site / name).write_text(text.replace("@PORT@", str(self.site.server_port)))
        threading.Thread(target=self.site.serve_forever, daemon=True).start()
        self.base = f"http://localhost:{self.site.server_port}/"
        self.proc = None
        self.counter = 0

    def start(self, url=None):
        env = dict(os.environ, XDG_CACHE_HOME=str(self.root / "cache"), XDG_DATA_HOME=str(self.root / "data"))
        env.pop("DISPLAY", None) if not os.environ.get("VIEWER_BROWSER") else None
        wheel = os.environ.get("MRT_TEST_WHEEL")
        if wheel:
            cmd = ["uvx", "--from", str(Path(wheel).resolve(strict=True)), "tabbraid"]
        else:
            cmd = [sys.executable, str(ROOT / "tools" / "view.py")]
        cmd.extend(["--mcp", "--profile", str(self.root / "profile")])
        self.log = open(self.root / "service.log", "w")
        self.proc = subprocess.Popen(cmd + ([url] if url else []), env=env, stdout=subprocess.PIPE, stderr=self.log, text=True,
                                     cwd=str(self.root))
        lines = {}

        def read():  # (a reader thread: the pipe's buffered lines would not wake a selector)
            for line in self.proc.stdout:
                key, _, rest = line.partition(" ")
                lines[key] = rest.strip()
                if key == "MCP":
                    return
        reader = threading.Thread(target=read, daemon=True)
        reader.start()
        reader.join(60)
        self.assertIn("MCP", lines, (self.root / "service.log").read_text()[-3000:])
        self.viewer_url = lines["VIEWER_URL"]
        self.origin = self.viewer_url.split("/?")[0]
        self.viewer_token = self.viewer_url.split("token=")[1]
        self.endpoint, _, token_file = lines["MCP"].partition(" token file ")
        self.assertEqual(self.endpoint, self.origin + "/mcp")
        self.assertEqual(os.stat(token_file).st_mode & 0o777, 0o600)
        self.token = Path(token_file).read_text().strip()

    def tearDown(self):
        if self.proc:
            if self.proc.poll() is None:
                self.proc.send_signal(signal.SIGINT)
                try:
                    self.proc.wait(timeout=30)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
                    self.proc.wait()
            self.proc.stdout.close()
            self.log.close()
            # clean shutdown releases the profile lock and leaves no runtime behind
            self.assertEqual(self.proc.returncode in (0, 130, -signal.SIGINT), True, self.proc.returncode)
        self.site.shutdown()
        self.site.server_close()
        self.tmp.cleanup()

    # ---- clients ----

    def client(self, mode="auto"):
        http = httpx2.AsyncClient(headers={"Authorization": "Bearer " + self.token}, timeout=httpx2.Timeout(120))
        return Client(streamable_http_client(self.endpoint, http_client=http), mode=mode, raise_exceptions=True)

    def run_async(self, coro, timeout=300):
        return asyncio.run(asyncio.wait_for(coro, timeout))

    def op(self, prefix="op"):
        self.counter += 1
        return f"{prefix}-{self.counter}"

    @staticmethod
    async def call(client, tool, **args):
        out = await client.call_tool(tool, args)
        return out.structured_content, out.is_error

    async def ok(self, client, tool, **args):
        value, error = await self.call(client, tool, **args)
        self.assertFalse(error, (tool, value))
        return value

    async def fails(self, client, tool, code, **args):
        value, error = await self.call(client, tool, **args)
        self.assertTrue(error, (tool, value))
        self.assertEqual(value["error"]["code"], code, value)
        return value

    async def frames(self, client, runtime_id, count=2):
        """page.info's frames once `count` frames are known"""
        end = time.monotonic() + 20
        while True:
            info = await self.ok(client, "page.info", runtime_id=runtime_id)
            if len(info["frames"]) >= count or time.monotonic() > end:
                return {f["frame_id"]: f for f in info["frames"]}
            await asyncio.sleep(0.2)

    async def value_of(self, client, rid, doc, script, frame="main", **kw):
        out, error = await self.call(client, "page.evaluate", runtime_id=rid, frame_id=frame, document_id=doc, operation_id=self.op("v"),
                                     script=script, **kw)
        self.assertFalse(error, out)
        return out["result"].get("value", out["result"])

    def pid_alive(self, pid):
        try:
            os.kill(pid, 0)
            if sys.platform == "darwin":
                stat = subprocess.check_output(["ps", "-o", "stat=", "-p", str(pid)], text=True).strip()
                return bool(stat) and not stat.startswith("Z")
            return Path(f"/proc/{pid}/stat").read_text().split()[2] != "Z"
        except (ProcessLookupError, FileNotFoundError, subprocess.CalledProcessError):
            return False

    def raw(self, body, headers=None, path="/mcp"):
        data = json.dumps(body).encode()
        headers = {"Authorization": "Bearer " + self.token, **MODERN, **(headers or {})}
        req = Request(self.origin + path, data=data, method="POST", headers={k: v for k, v in headers.items() if v})
        try:
            with urlopen(req, timeout=60) as response:
                return response.status, response.read()
        except HTTPError as e:
            with e:
                return e.code, e.read()

    async def window_subscription_flow(self, client):
        resources = await client.list_resources()
        self.assertIn(WINDOWS_URI, {str(resource.uri) for resource in resources.resources})

        async def windows():
            result = await client.read_resource(WINDOWS_URI)
            return json.loads(result.contents[0].text)["windows"]

        async def on_change(subscription):
            event = await asyncio.wait_for(anext(subscription), 10)
            self.assertEqual(event, ResourceUpdated(WINDOWS_URI))
            return await windows()

        opened = await self.ok(client, "runtime.open", url=self.base + "windows.html", operation_id=self.op())
        rid = opened["runtime_id"]
        doc = (await self.frames(client, rid, count=1))["main"]["document_id"]
        origin, token = opened["viewer_url"].split("/?token=")

        def viewer_request(path, data=None):
            request = Request(origin + "/api/" + path, data=None if data is None else json.dumps(data).encode(),
                              headers={"X-Viewer-Token": token, "Content-Type": "application/json"})
            with urlopen(request, timeout=5) as response:
                return json.load(response)

        def nodes(spec):
            if isinstance(spec, dict):
                yield spec
                for child in spec.get("c", []):
                    yield from nodes(child)

        # The renderer input path grants the page transient user activation.
        session = viewer_request("attach", {"runtime": "page", "viewport": [800, 600]})["session"]
        snapshot = viewer_request(f"poll?session={session}&after=0")["batches"]
        button = next(node["i"] for batch in snapshot for op in batch["ops"] if op[0] == "c"
                      for spec in op[2] for node in nodes(spec) if dict(node.get("a", [])).get("id") == "open")
        seq = snapshot[-1]["seq"]
        viewer_request("input", {"session": session, "ack": seq, "events": []})
        async with client.listen(resource_subscriptions=[WINDOWS_URI]) as subscription:
            self.assertEqual(subscription.honored.resource_subscriptions, [WINDOWS_URI])
            self.assertEqual(await windows(), [])
            viewer_request("input", {"session": session, "ack": seq, "events": [
                {"type": "click", "iface": "MouseEvent", "target": button, "active": button, "task": 1,
                 "bubbles": True, "cancelable": True, "composed": True, "fields": {"button": 0}},
            ]})
            self.assertEqual(await windows(), [])
            await self.value_of(client, rid, doc, "() => { released = true; }")
            while True:
                tabs = await on_change(subscription)
                self.assertEqual(len(tabs), 1)
                self.assertEqual(tabs[0]["url"], self.base + "next.html")
                if tabs[0]["state"] == "ready":
                    break
                self.assertEqual(tabs[0]["state"], "opening")
            tab = tabs[0]
            self.assertIsInstance(tab["id"], int)
            self.assertNotEqual(tab["viewer_url"], opened["viewer_url"])
            with urlopen(tab["viewer_url"], timeout=5) as response:
                self.assertEqual(response.status, 200)
            runtimes = (await self.ok(client, "runtime.list"))["runtimes"]
            self.assertEqual([runtime["runtime_id"] for runtime in runtimes], [rid])
            await self.value_of(client, rid, doc, "() => { child.close(); }")
            while await on_change(subscription):
                pass

    async def lone_surrogate_flow(self, client):
        """Each reply with a lone surrogate from the page arrives with U+FFFD in its place, and the
        next call still works."""
        async def open_page(name):
            opened = await self.ok(client, "runtime.open", url=self.base + name, operation_id=self.op())
            rid = opened["runtime_id"]
            return rid, (await self.frames(client, rid, count=1))["main"]["document_id"]

        async def text(rid, doc):
            # (a call stops after 0.3 s, on a busy machine before the end of the page)
            items, more = [], {}
            while True:
                page = await self.ok(client, "page.read", runtime_id=rid, document_id=doc, **more)
                items += page["items"]
                if not page["has_more"]:
                    break
                more = {"cursor": page["next_cursor"]}
            return page["title"], " ".join(item["text"] for item in items if item["type"] == "text")

        # a control: a whole pair is one character and is left alone
        rid, doc = await open_page("whole.html")
        self.assertEqual(await text(rid, doc), ("whole", "text \U0001f600"))
        self.assertEqual(await self.value_of(client, rid, doc, "() => p.textContent"), "text \U0001f600")
        await self.ok(client, "runtime.close", runtime_id=rid, operation_id=self.op())

        rid, doc = await open_page("surrogate.html")
        title, body = await text(rid, doc)
        self.assertEqual(title, "title \ufffd end")
        self.assertIn("text \ufffd \U0001f600", body)
        self.assertEqual((await self.frames(client, rid, count=1))["main"]["state"]["title"], "title \ufffd end")
        records = await self.ok(client, "page.diagnostics", runtime_id=rid)
        self.assertIn("console \ufffd", [entry.get("message") for entry in records["entries"]])

        # a result, its key and its JSON text; then the same outcome read back
        page, status_id = {"runtime_id": rid, "document_id": doc}, self.op("surrogate")
        out = await client.call_tool("page.evaluate", {**page, "operation_id": status_id,
                                                       "script": r"() => ({text: p.textContent, ['key \udc00']: ['\ude00\ud83d']})"})
        self.assertFalse(out.is_error, out)
        value = {"text": "text \ufffd \U0001f600", "key \ufffd": ["\ufffd\ufffd"]}
        self.assertEqual(out.structured_content["result"]["value"], value)
        self.assertEqual(json.loads(out.content[0].text), out.structured_content)
        status = await self.ok(client, "operation.status", operation_id=status_id)
        self.assertEqual(status["result"]["value"], value)

        error = await self.fails(client, "page.evaluate", "script_error", **page, operation_id=self.op(),
                                 script=r"() => { throw new Error('thrown \ud800'); }")
        self.assertEqual(error["error"]["message"], "Error: thrown \ufffd")

        # the page's own strings are as it made them
        self.assertEqual(await self.value_of(client, rid, doc, "() => [p.textContent.charCodeAt(5), document.title.charCodeAt(6)]"),
                         [0xd800, 0xdc00])
        await self.ok(client, "page.click", **page, target={"selector": "#b"}, operation_id=self.op())
        await self.ok(client, "runtime.close", runtime_id=rid, operation_id=self.op())


class Stdio(Service):
    """Launch stdio the way an MCP host does, and verify cleanup without a browser."""

    def parameters(self, *args):
        args = ["--mcp-stdio", "--profile", str(self.root / "profile"), *args]
        wheel = os.environ.get("MRT_TEST_WHEEL")
        release = os.environ.get("MRT_TEST_PYPI_VERSION")
        if wheel and release:
            raise ValueError("select either a local wheel or a PyPI release")
        if wheel:
            command = "uvx"
            args = ["--from", str(Path(wheel).resolve(strict=True)), "tabbraid", *args]
        elif release:
            command = "uvx"
            args = ["--no-config", "--default-index", "https://pypi.org/simple", f"tabbraid=={release}", *args]
        else:
            command = sys.executable
            args = [str(ROOT / "tools/view.py"), *args]
        env = {"XDG_CACHE_HOME": str(self.root / "cache"), "XDG_DATA_HOME": str(self.root / "data")}
        if wheel and os.environ.get("UV_CACHE_DIR"):
            env["UV_CACHE_DIR"] = os.environ["UV_CACHE_DIR"]
        return StdioServerParameters(command=command, args=args, cwd=self.root, env=env)

    def assert_profile_released(self):
        with (self.root / "profile/.viewer.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)

    def assert_packaged_runtime(self, pid):
        if sys.platform == "darwin":
            result = subprocess.check_output(["lsof", "-a", "-p", str(pid), "-d", "txt", "-Fn"], text=True)
            files = [Path(line[1:]) for line in result.splitlines() if line.startswith("n/")]
            binary = next(path for path in files if path.name == "realsite")
            engine = [path for path in files if path.name.startswith("libmozjs-")]
            self.assertIn("mini_runtime", binary.parts)
            self.assertTrue(engine)
            self.assertTrue(all(path.parent == binary.parent / "lib" for path in engine), engine)
            return
        binary = Path(f"/proc/{pid}/exe").resolve(strict=True)
        self.assertIn("mini_runtime", binary.parts)
        maps = Path(f"/proc/{pid}/maps").read_text().splitlines()
        engine = [mapping for mapping in maps if "/libmozjs-" in mapping]
        self.assertTrue(engine)
        self.assertTrue(all(str(binary.parent / "lib") in mapping for mapping in engine), engine)

    async def flow(self, mode, *args):
        with (self.root / "stderr.log").open("w+") as stderr:
            async with Client(stdio_client(self.parameters(*args), errlog=stderr), mode=mode, raise_exceptions=True) as client:
                self.assertIn("page.evaluate", {tool.name for tool in (await client.list_tools()).tools})
                resource = await client.read_resource(WINDOWS_URI)
                self.assertEqual(json.loads(resource.contents[0].text), {"windows": []})
                self.assertEqual((await self.ok(client, "runtime.list"))["runtimes"], [])
                opened = await self.ok(client, "runtime.open", url=self.base + "app.html", operation_id=self.op())
                rid, pid, viewer_url = opened["runtime_id"], opened["pid"], opened["viewer_url"]
                if os.environ.get("MRT_TEST_WHEEL") or os.environ.get("MRT_TEST_PYPI_VERSION"):
                    self.assert_packaged_runtime(pid)
                doc = (await self.frames(client, rid, count=1))["main"]["document_id"]
                await self.ok(client, "page.click", runtime_id=rid, document_id=doc, target={"selector": "#go"},
                              operation_id=self.op())
                self.assertEqual(await self.value_of(client, rid, doc, "() => appState.clicks"), 1)
                with urlopen(viewer_url, timeout=5) as response:
                    self.assertEqual(response.status, 200)
                self.origin, self.viewer_token = viewer_url.split("/?token=")
                with urlopen(self.origin + "/viewer.js", timeout=5) as response:
                    self.assertEqual(response.status, 200)
                self.token = self.viewer_token
                headers = {"X-Viewer-Token": self.viewer_token}
                with urlopen(Request(self.origin + "/api/runtimes", headers=headers), timeout=5) as response:
                    self.assertEqual(json.load(response)[0]["pid"], pid)
                for path in ("/mcp", "/control/runtime.list"):
                    self.assertEqual(self.raw({}, headers, path=path)[0], 404)
            stderr.seek(0)
            self.assertIn(f"VIEWER_URL {viewer_url}", stderr.read())
        self.assertFalse(self.pid_alive(pid))
        self.assert_profile_released()
        with self.assertRaises(URLError) as closed:
            urlopen(viewer_url, timeout=2)
        self.assertIsInstance(closed.exception.reason, ConnectionRefusedError)

    def test_modern(self):
        self.run_async(self.flow("2026-07-28"), timeout=60)

    def test_legacy(self):
        self.run_async(self.flow("legacy"), timeout=60)

    def test_frame_policy_flags(self):
        rules = self.root / "rules.json"
        rules.write_text(json.dumps({"rules": [{"id": "test", "host": "example.org"}]}))
        script = self.root / "policy.js"
        script.write_text('function decide(facts) { return "pass"; }')
        self.run_async(self.flow("2026-07-28", "--frame-ad-rules", str(rules),
                                 "--frame-policy-script", str(script)), timeout=60)

    def test_window_subscription(self):
        async def flow():
            with (self.root / "stderr.log").open("w") as stderr:
                async with Client(stdio_client(self.parameters(), errlog=stderr), mode="2026-07-28") as client:
                    await self.window_subscription_flow(client)

        self.run_async(flow(), timeout=40)

    def test_lone_surrogates(self):
        async def flow():
            with (self.root / "stderr.log").open("w") as stderr:
                async with Client(stdio_client(self.parameters(), errlog=stderr), mode="2026-07-28") as client:
                    await self.lone_surrogate_flow(client)

        self.run_async(flow(), timeout=60)

    @contextmanager
    def launch(self, *args):
        params = self.parameters(*args)
        with (self.root / "launcher.stderr").open("wb") as stderr:
            with subprocess.Popen([params.command, *params.args], env=dict(os.environ, **params.env),
                                  cwd=params.cwd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr) as process:
                try:
                    yield process
                finally:
                    if process.poll() is None:
                        process.kill()

    def launcher_stderr(self):
        return (self.root / "launcher.stderr").read_bytes()

    def assert_clean_exit(self, process):
        self.assertEqual(process.wait(timeout=5), 0, self.launcher_stderr())
        self.assertEqual(process.stdout.read(), b"")
        self.assertIn(b"VIEWER_URL ", self.launcher_stderr())
        self.assert_profile_released()

    def test_eof_during_initial_fetch(self):
        with socket.create_server(("127.0.0.1", 0)) as server:
            server.settimeout(30)
            with self.launch(f"http://127.0.0.1:{server.getsockname()[1]}/pending") as process:
                try:
                    connection, _ = server.accept()
                except TimeoutError:
                    log = self.launcher_stderr().decode(errors="replace")
                    self.fail(f"launcher did not connect to the fixture (status {process.poll()}):\n{log}")
                with connection:
                    process.stdin.close()
                    self.assert_clean_exit(process)

    def test_request_limit(self):
        with self.launch() as process:
            process.stdin.write(b" " * (1024 * 1024 + 2))
            process.stdin.flush()
            self.assert_clean_exit(process)


class Headless(Service):
    """The whole flow with no renderer at all"""

    def test_window_subscription(self):
        self.start()

        async def flow():
            async with self.client(mode="2026-07-28") as client:
                await self.window_subscription_flow(client)

        self.run_async(flow(), timeout=40)

    def lone_surrogates(self, mode):
        self.start()

        async def flow():
            async with self.client(mode) as client:
                await self.lone_surrogate_flow(client)

        self.run_async(flow(), timeout=60)

    def test_lone_surrogates(self):
        self.lone_surrogates("2026-07-28")

    def test_lone_surrogates_legacy(self):
        self.lone_surrogates("legacy")

    def test_access_policy(self):
        self.start()
        meta = {"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientInfo": {"name": "raw", "version": "1"},
                "io.modelcontextprotocol/clientCapabilities": {}}
        call = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "runtime.list", "arguments": {}, "_meta": meta}}
        hdr = {"Mcp-Method": "tools/call", "Mcp-Name": "runtime.list"}
        self.assertEqual(self.raw(call, hdr)[0], 200)
        for headers, path, code in (({"Authorization": None}, "/mcp", 401),
                                    ({"Authorization": "Bearer " + self.viewer_token}, "/mcp", 401),
                                    ({}, "/mcp?token=" + self.viewer_token, 400),
                                    ({"Origin": "http://evil.test"}, "/mcp", 403),
                                    ({"Host": "evil.test"}, "/mcp", 403)):
            self.assertEqual(self.raw(call, dict(hdr, **headers), path)[0], code, (headers, path))

    def test_flow(self):
        self.start()
        self.run_async(self.flow())

    async def flow(self):
        async with self.client() as client:
            tools = {t.name for t in (await client.list_tools()).tools}
            self.assertEqual(tools, {"runtime.list", "runtime.open", "runtime.close", "page.info", "page.read", "page.evaluate", "page.click",
                                     "page.type", "page.key", "page.scroll", "page.set_files", "page.navigate", "page.diagnostics", "page.clear_history",
                                     "operation.status", "operation.cancel"})
            self.assertEqual((await self.ok(client, "runtime.list"))["runtimes"], [])
            opened = await self.ok(client, "runtime.open", url=self.base + "app.html", operation_id="open-app")
            rid = opened["runtime_id"]
            self.assertTrue(opened["viewer_url"].startswith(self.origin))
            await self.fails(client, "runtime.open", "runtime_exists", url=self.base + "next.html", operation_id=self.op())
            frames = await self.frames(client, rid)
            self.assertEqual(len(frames), 2, frames)
            doc = frames["main"]["document_id"]
            kid = next(f for f in frames if f != "main")
            kid_doc = frames[kid]["document_id"]
            listed = (await self.ok(client, "runtime.list"))["runtimes"][0]
            self.assertEqual((listed["runtime_id"], listed["renderer"]["attached"]), (rid, False))
            pid = listed["pid"]

            async def ev(script, frame="main", document=None, **kw):
                return await self.call(client, "page.evaluate", runtime_id=rid, frame_id=frame, document_id=document or doc,
                                       operation_id=kw.pop("operation_id", None) or self.op("ev"), script=script, **kw)

            async def value(script, **kw):
                out, error = await ev(script, **kw)
                self.assertFalse(error, out)
                return out["result"].get("value", out["result"])

            # --- results: values, undefined, errors are all different answers ---
            self.assertEqual(await value("() => ({a: 1, b: [true, null, 'x'], n: -0})"), {"a": 1, "b": [True, None, "x"], "n": 0})
            self.assertEqual(await value("(args) => args.x * 2", args={"x": 21}), 42)
            self.assertEqual(await value("() => {}"), {"kind": "undefined"})
            self.assertEqual(await value("async () => { await new Promise(r => setTimeout(r, 50)); return 'later'; }"), "later")
            for script, code, phase, state in (("() => { throw new Error('boom') }", "script_error", "execution", "started"),
                                               ("async () => { throw new TypeError('async boom') }", "script_error", "execution", "started"),
                                               ("() => (", "script_error", "compile", "not_started"),
                                               ("() => new Map()", "unsupported_value", None, None),
                                               ("() => ({f() {}})", "unsupported_value", None, None),
                                               ("() => { const a = {}; a.a = a; return a; }", "unsupported_value", None, None),
                                               ("() => 'x'.repeat(2 << 20)", "result_too_large", None, None)):
                out, error = await ev(script)
                self.assertTrue(error, (script, out))
                self.assertEqual(out["error"]["code"], code, out)
                if phase:
                    self.assertEqual((out["error"]["phase"], out["error"]["execution_state"]), (phase, state), out)
            self.assertIn("boom", (await ev("() => { throw new Error('boom') }"))[0]["error"]["message"])

            # --- an observer waits while a basic click (another call) makes the change ---
            observe = asyncio.ensure_future(ev("""(args, context) => new Promise(resolve => {
                const list = document.getElementById('list');
                const mo = new MutationObserver(() => { if (list.firstChild) resolve(list.firstChild.textContent); });
                mo.observe(list, {childList: true});
                context.onCleanup(() => { mo.disconnect(); window.observerCleaned = true; });
              })""", operation_id="observe-1", timeout_ms=20000))
            await asyncio.sleep(0.5)
            self.assertFalse(observe.done())
            click_args = dict(runtime_id=rid, document_id=doc, operation_id="click-go", target={"selector": "#go"})
            clicked = await self.ok(client, "page.click", **click_args)
            types = [e["type"] for e in clicked["result"]["events"]] if "events" in clicked.get("result", {}) else []
            out, error = await observe
            self.assertFalse(error, out)
            self.assertEqual(out["result"]["value"], "item 1")
            self.assertEqual(await value("() => [appState.clicks, window.observerCleaned === true]"), [1, True])
            # the same operation id with the same arguments is the same operation: no second click
            again = await self.ok(client, "page.click", **click_args)
            self.assertEqual(again["sequence"], clicked["sequence"])
            await self.fails(client, "page.click", "operation_conflict", **dict(click_args, target={"selector": "#q"}))
            self.assertEqual(await value("() => appState.clicks"), 1)
            if types:
                self.assertEqual(types[-1], "click", types)

            # --- typing, a key, scrolling ---
            await self.ok(client, "page.type", runtime_id=rid, document_id=doc, operation_id=self.op(), target={"selector": "#q"}, text="hello")
            await self.ok(client, "page.key", runtime_id=rid, document_id=doc, operation_id=self.op(), key="Backspace")
            self.assertEqual(await value("() => [document.getElementById('q').value, document.activeElement.id]"), ["hell", "q"])
            scrolled = await self.ok(client, "page.scroll", runtime_id=rid, document_id=doc, operation_id=self.op(), by=[0, 500])
            self.assertEqual(await value("() => Math.round(scrollY)"), 500, scrolled)
            await self.fails(client, "page.click", "target_not_found", runtime_id=rid, document_id=doc, operation_id=self.op(),
                             target={"selector": "#nothing"})

            # --- the child frame (another origin, its own runtime) ---
            self.assertEqual(await value("() => window.kidMark", frame=kid, document=kid_doc), f"kid:127.0.0.1:{self.site.server_port}")
            await self.ok(client, "page.type", runtime_id=rid, frame_id=kid, document_id=kid_doc, operation_id=self.op(),
                          target={"selector": "#k"}, text="in kid")
            self.assertEqual(await value("() => document.getElementById('k').value", frame=kid, document=kid_doc), "in kid")
            self.assertEqual(await value("() => document.getElementById('q').value"), "hell")

            # --- node references, and one going stale ---
            ref = await value("(a, context) => context.ref(document.querySelector('#list li'))")
            self.assertEqual(await value("(a, context) => context.node(a.ref).textContent", args={"ref": ref}), "item 1")
            await self.ok(client, "page.click", runtime_id=rid, document_id=doc, operation_id=self.op(), target={"node_ref": ref})
            await value("() => document.querySelector('#list li').remove()")
            out, error = await ev("(a, context) => context.node(a.ref).textContent", args={"ref": ref})
            self.assertEqual((error, out["error"]["code"]), (True, "stale_node"), out)
            await self.fails(client, "page.click", "stale_node", runtime_id=rid, document_id=doc, operation_id=self.op(), target={"node_ref": ref})

            # --- diagnostics: the page's warning and failed fetch, the child's error, paged ---
            entries, cursor = [], 0
            for _ in range(10):
                page = await self.ok(client, "page.diagnostics", runtime_id=rid, cursor=cursor, limit=1)
                entries += page["entries"]
                cursor = page["next_cursor"]
                if not page["has_more"]:
                    break
            kinds = {(e["kind"], e["frame_id"] == "main", e.get("message", e.get("url", ""))) for e in entries}
            self.assertIn(("console", True, "app loaded"), kinds)
            self.assertIn(("console", False, "kid error"), kinds)
            self.assertTrue(any(e["kind"] == "request_failed" and e["url"].endswith("/missing.json") and e.get("status") == 404
                                for e in entries), entries)
            self.assertTrue(any(e["kind"] == "request_failed" and e.get("resource") == "image"
                                and (e.get("url") or "").endswith("/missing-image.gif") for e in entries), entries)
            self.assertEqual([e["seq"] for e in entries], sorted(e["seq"] for e in entries))

            # --- cooperative deadline and cancellation; the runtime lives on ---
            out, error = await ev("(a, context) => new Promise(() => { context.onCleanup(() => { window.deadlineCleaned = true; }); })",
                                  timeout_ms=500)
            self.assertEqual((error, out["error"]["code"], out["error"]["execution_state"]), (True, "deadline_exceeded", "started"), out)
            self.assertTrue(await value("() => window.deadlineCleaned"))
            pending = asyncio.ensure_future(ev("(a, context) => new Promise((_, reject) => context.signal.addEventListener('abort', () => "
                                               "{ window.aborted = true; reject(new Error('aborted')); }))", operation_id="to-cancel"))
            await asyncio.sleep(0.5)
            async with self.client() as other:  # another client cancels it
                await self.ok(other, "operation.cancel", operation_id="to-cancel")
            out, error = await pending
            self.assertEqual((error, out["error"]["code"], out["error"]["execution_state"]), (True, "cancelled", "started"), out)
            self.assertTrue(await value("() => window.aborted"))
            self.assertTrue(self.pid_alive(pid))

        # --- a reply lost with its client: a new client reads the outcome, nothing reruns ---
        async with self.client() as client:
            status = await self.ok(client, "operation.status", operation_id="observe-1")
            self.assertEqual((status["state"], status["result"]["value"]), ("done", "item 1"), status)
            status = await self.ok(client, "operation.status", operation_id="click-go")
            self.assertEqual(status["state"], "done", status)
            # a call dropped mid-way cancels only itself
            slow = asyncio.ensure_future(self.call(client, "page.evaluate", runtime_id=rid, document_id=doc, operation_id="dropped",
                                                   script="(a, c) => new Promise(r => { c.onCleanup(() => { window.dropCleaned = true; }); setTimeout(() => r(1), 5000); })"))
            other = asyncio.ensure_future(self.call(client, "page.evaluate", runtime_id=rid, document_id=doc, operation_id="kept",
                                                    script="() => new Promise(r => setTimeout(() => r('kept'), 1500))"))
            await asyncio.sleep(0.7)
            slow.cancel()
            out, error = await other
            self.assertEqual(out["result"]["value"], "kept", out)
            status = await self.ok(client, "operation.status", operation_id="dropped")
            self.assertEqual((status["state"], status["error"]["code"]), ("cancelled", "cancelled"), status)
            self.assertEqual(status["error"]["execution_state"], "started", status)
            self.assertEqual(await self.value_of(client, rid, doc, "() => window.dropCleaned === true"), True)

            # --- navigation: an awaiting operation ends document_changed; ids change; back/reload ---
            waiting = asyncio.ensure_future(self.call(client, "page.evaluate", runtime_id=rid, document_id=doc, operation_id="forever",
                                                      script="() => new Promise(() => {})", timeout_ms=30000))
            await asyncio.sleep(0.5)
            nav = await self.ok(client, "page.navigate", runtime_id=rid, document_id=doc, operation_id=self.op(), action="goto",
                                url=self.base + "next.html")
            out, error = await waiting
            self.assertEqual((error, out["error"]["code"]), (True, "document_changed"), out)
            # the call's own identity is the document it ran in; its result names the new one
            self.assertEqual(nav["document_id"], doc)
            next_doc = nav["result"]["value"]["document_id"]
            self.assertEqual(nav["result"]["value"]["previous_document_id"], doc, nav)
            self.assertNotEqual(next_doc, doc)
            await self.fails(client, "page.click", "stale_document", runtime_id=rid, document_id=doc, operation_id=self.op(),
                             target={"selector": "#go"})
            self.assertEqual(await self.value_of(client, rid, next_doc, "() => document.title"), "next")
            back = await self.ok(client, "page.navigate", runtime_id=rid, document_id=next_doc, operation_id=self.op(), action="back")
            back = back["result"]["value"]
            self.assertNotIn(back["document_id"], (doc, next_doc))
            self.assertEqual(await self.value_of(client, rid, back["document_id"], "() => [document.title, appState.clicks]"), ["app", 0])
            info = await self.ok(client, "page.info", runtime_id=rid)
            main = next(f for f in info["frames"] if f["frame_id"] == "main")
            self.assertTrue(main["state"]["history"]["can_go_forward"], main)
            reload = await self.ok(client, "page.navigate", runtime_id=rid, document_id=back["document_id"], operation_id=self.op(), action="reload")
            doc = reload["result"]["value"]["document_id"]
            self.assertNotEqual(doc, back["document_id"])

            # --- an endless loop: the runtime is killed, HTTP keeps answering, nothing is replayed ---
            started = time.monotonic()
            answered = []

            async def lister():
                while time.monotonic() - started < 3:
                    t0 = time.monotonic()
                    await self.ok(client, "runtime.list")
                    answered.append(time.monotonic() - t0)
                    await asyncio.sleep(0.2)
            watcher = asyncio.ensure_future(lister())
            out, error = await self.call(client, "page.evaluate", runtime_id=rid, document_id=doc, operation_id="loop",
                                         script="() => { for (;;) {} }", timeout_ms=500)
            await watcher
            self.assertEqual((error, out["error"]["execution_state"]), (True, "runtime_terminated"), out)
            self.assertLess(time.monotonic() - started, 10)
            self.assertGreater(len(answered), 5)
            self.assertLess(max(answered), 2.0, answered)
            after = await self.ok(client, "runtime.list")
            self.assertEqual((after["runtimes"], after["previous"]["runtime_id"], after["previous"]["state"]), ([], rid, "terminated"), after)
            wait_for(lambda: not self.pid_alive(pid), what="runtime process gone")
            await self.fails(client, "page.info", "runtime_not_found", runtime_id=rid)
            # the same listener opens a fresh runtime; old operation ids report their kept outcomes and are not rerun
            reopened = await self.ok(client, "runtime.open", url=self.base + "app.html", operation_id="open-again")
            self.assertNotEqual(reopened["runtime_id"], rid)
            status = await self.ok(client, "operation.status", operation_id="loop")
            self.assertEqual(status["error"]["execution_state"], "runtime_terminated", status)
            rid2 = reopened["runtime_id"]
            doc2 = next(f for f in reopened["frames"] if f["frame_id"] == "main")["document_id"]
            self.assertEqual(await self.value_of(client, rid2, doc2, "() => appState.clicks"), 0)
            await self.ok(client, "runtime.close", runtime_id=rid2, operation_id="close-1")
            self.assertEqual((await self.ok(client, "runtime.list"))["runtimes"], [])
        # the listener outlived every page and client
        async with self.client("legacy") as client:
            self.assertEqual((await self.ok(client, "runtime.list"))["runtimes"], [])

    def test_slow_bridge_wait_is_logged(self):
        """What holds the page's thread for a second is named in its log, without the URL's query (task e680d)"""
        mute = socket.create_server(("127.0.0.1", 0))  # takes the connection and never answers
        self.addCleanup(mute.close)
        port = mute.getsockname()[1]
        self.start(self.base + "whole.html")

        async def flow():
            async with self.client() as client:
                rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
                doc = (await self.frames(client, rid, count=1))["main"]["document_id"]
                # (from a timer: a command whose own turn passes 1 s ends the runtime)
                script = f"""() => {{ setTimeout(() => {{ const r = new XMLHttpRequest();
                    r.open('GET', 'http://127.0.0.1:{port}/slow?token=secret', false); try {{ r.send(); }} catch (e) {{}} }}, 100); return 'set'; }}"""
                self.assertEqual(await self.value_of(client, rid, doc, script), "set")
        self.run_async(flow())

        def slow():
            logs = (self.root / "cache").glob("mini-runtime/sessions/*/*.log")
            return [line for log in logs for line in log.read_text(errors="replace").splitlines() if line.startswith("bridge-slow ")]
        lines = wait_for(slow, what="a bridge-slow line")
        self.assertTrue(any("longest fetch" in line and line.endswith(f" http://127.0.0.1:{port}/slow") for line in lines), lines)
        self.assertNotIn("secret", "".join(lines))

    def test_media_type_query_without_a_viewer(self):
        """B432: with no viewer, a page that asks for media types answers commands, also one whose own
        script asks; the page hears that nothing plays"""
        (self.root / "site" / "media.html").write_text("""<!doctype html><title>media</title><script>
            const video = document.createElement('video');
            window.answers = ['video/mp4', 'video/webm', 'audio/mp4'].map(t => [video.canPlayType(t), MediaSource.isTypeSupported(t)]);
            </script>""")
        self.start(self.base + "whole.html")

        async def flow():
            async with self.client() as client:
                rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
                doc = (await self.frames(client, rid, count=1))["main"]["document_id"]
                # (in the command's own turn, which may take a second)
                self.assertEqual(await self.value_of(client, rid, doc, "() => document.createElement('video').canPlayType('video/mp4')"), "")
                for name in ("media.html?1", "media.html?2"):
                    began = time.monotonic()
                    await self.ok(client, "page.navigate", runtime_id=rid, document_id=doc, action="goto", url=self.base + name,
                                  operation_id=self.op("go"))
                    doc = (await self.frames(client, rid, count=1))["main"]["document_id"]
                    self.assertEqual(await self.value_of(client, rid, doc, "() => answers"), [["", False]] * 3)
                    took.append(time.monotonic() - began)
                # runtime.open waits for a page that asks while it loads; the new runtime may get a viewer
                await self.ok(client, "runtime.close", runtime_id=rid, operation_id=self.op("close"))
                began = time.monotonic()
                opened = await self.ok(client, "runtime.open", url=self.base + "media.html", operation_id=self.op("open"))
                took.append(time.monotonic() - began)
                doc = next(f for f in opened["frames"] if f["frame_id"] == "main")["document_id"]
                self.assertEqual(await self.value_of(client, opened["runtime_id"], doc, "() => answers"), [["", False]] * 3)
        took = []
        self.run_async(flow())
        self.assertLess(took[0], 9)
        self.assertGreater(took[2], 4)
        self.assertLess(took[2], 15)
        self.assertLess(took[1], 3, "no viewer came for the document before: this one does not wait")

    def test_slow_frame_documents_do_not_hold_the_page(self):
        """B550: while the documents of frames of the page's origin and site are fetched, the page runs its
        timers and IndexedDB; its load waits for them; a replaced or removed frame drops its document"""
        held, asked = {"load": threading.Event(), "after": threading.Event()}, []
        page = """<!doctype html><title>slow frames</title><script>
            const log = [], sent = [];
            onmessage = e => sent.push(e.data);
            onload = () => log.push('load');
            setTimeout(() => log.push('timer'), 100);
            const opened = indexedDB.open('probe', 1);
            opened.onupgradeneeded = () => opened.result.createObjectStore('s');
            opened.onsuccess = () => { opened.result.transaction('s').objectStore('s').get('x').onsuccess = () => log.push('idb'); };
            </script>""" + "".join(f"<iframe name=to-{k} id={k} src='{host}/held?k={k}' onload='log.push(this.id)'></iframe>"
                                    for k, host in (("a", ""), ("b", "@SITE@"), ("c", ""), ("d", "@SITE@"), ("e", ""), ("f", "@SITE@"))) + """
            <form id=near method=post target=to-a action='/held?k=near'><input name=q value=1></form>
            <form id=far method=post target=to-b action='@SITE@/held?k=far'><input name=q value=2></form>
            <form id=none method=post target=to-c action='/held?k=none'></form>"""

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0)).decode()
                path, _, name = self.path.partition("?k=")
                if name:
                    asked.append((self.command, name, body))
                if path == "/held":
                    held["load" if name in "abcdef" else "after"].wait()
                text = page.replace("@SITE@", f"http://x.a.localhost:{self.server.server_port}") if path == "/page" else \
                    f"<!doctype html><title>{name}</title><script>parent.postMessage('{path[1:]} {name}', '*')</script>"
                try:
                    self.send_response(204 if name == "none" else 200)
                    self.send_header("Content-Type", "text/html")
                    self.send_header("Content-Length", "0" if name == "none" else str(len(text)))
                    self.end_headers()
                    if name != "none":
                        self.wfile.write(text.encode())
                except OSError:
                    pass

            do_POST = do_GET

        site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        site.daemon_threads = True
        threading.Thread(target=site.serve_forever, daemon=True).start()
        self.addCleanup(site.server_close)
        self.addCleanup(site.shutdown)
        for event in held.values():
            self.addCleanup(event.set)
        far = f"http://x.a.localhost:{site.server_port}"
        self.start(f"http://a.localhost:{site.server_port}/page")

        async def flow():
            async with self.client() as client:
                rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
                doc = (await self.frames(client, rid, count=1))["main"]["document_id"]

                async def until(script, want):
                    end = time.monotonic() + 20
                    while True:
                        value = await self.value_of(client, rid, doc, script)
                        if value == want or time.monotonic() > end:
                            self.assertEqual(value, want)
                            return
                        await asyncio.sleep(0.1)

                await until("() => log.slice().sort()", ["idb", "timer"])
                self.assertEqual(await self.value_of(client, rid, doc, "() => document.readyState"), "interactive")
                wait_for(lambda: len(asked) == 6, what="the six documents asked for")
                await self.value_of(client, rid, doc, f"""() => {{
                    c.src = '/quick?k=c2'; d.src = '{far}/quick?k=d2'; e.remove(); f.remove(); }}""")
                # (the frames' new documents, while the old ones are still held)
                await until("() => sent.slice().sort()", ["quick c2", "quick d2"])
                self.assertFalse(await self.value_of(client, rid, doc, "() => log.includes('load')"))
                held["load"].set()
                await until("() => sent.slice().sort()", ["held a", "held b", "quick c2", "quick d2"])
                await until("() => [log.at(-1), log.slice().sort()]", ["load", ["a", "b", "c", "d", "idb", "load", "timer"]])

                # forms into the frames, and an answer without content, which keeps the frame's document
                await self.value_of(client, rid, doc, """() => { sent.length = log.length = 0; near.submit(); far.submit();
                    none.submit(); setTimeout(() => log.push('timer'), 100); }""")
                await until("() => log", ["timer"])
                wait_for(lambda: len(asked) == 11, what="the submissions")
                self.assertEqual(await self.value_of(client, rid, doc, "() => a.contentDocument.title"), "a")
                held["after"].set()
                await until("() => [sent.slice().sort(), log.slice().sort()]", [["held far", "held near"], ["a", "b", "timer"]])
                self.assertEqual(await self.value_of(client, rid, doc, "() => c.contentDocument.title"), "c2")
        self.run_async(flow())
        self.assertEqual(sorted(asked[-3:]), [("POST", "far", "q=2"), ("POST", "near", "q=1"), ("POST", "none", "")])

    def test_slow_scripts_and_preloads_do_not_hold_the_page(self):
        """B553: while preload links, inserted module scripts with their imports, and workers' scripts are
        fetched, the page runs its timers and IndexedDB; then each runs once, in order, with its events"""
        held = threading.Event()
        asked = []
        scripts = {
            # (an inserted module's graph: two levels, one of them shared with the next script)
            "top": "import {b} from '/s/b.js'; import '/s/shared.js'; log.push('top ' + b);",
            "b": "import {c} from './c.js'; export const b = 'b' + c;",
            "c": "export const c = 'c';",
            "shared": "log.push('shared');",
            "first": "import '/s/shared.js'; log.push('first');",
            "second": "log.push('second ' + (document.currentScript !== null));",
            "third": "log.push('third');",
            "gone": "import '/s/missing.js'; log.push('never');",
            "bad": "import '/s/syntax.js'; log.push('never');",
            "syntax": "let let = 1;",
            "late": "log.push('wrong src');",
            "worker": "importScripts('/s/part.js'); postMessage('worker ' + part);",
            "part": "self.part = 'part';",
            "mworker": "import {c} from '/s/c.js'; postMessage('mworker ' + c);",
        }
        page = """<!doctype html><title>slow scripts</title><script>
            const log = [];
            onerror = m => { log.push('error ' + m); return true; };
            onload = () => log.push('load');
            setTimeout(() => log.push('timer'), 100);
            const opened = indexedDB.open('probe', 1);
            opened.onupgradeneeded = () => opened.result.createObjectStore('s');
            opened.onsuccess = () => { opened.result.transaction('s').objectStore('s').get('x').onsuccess = () => log.push('idb'); };
            const add = (tag, set, name) => {
              const el = Object.assign(document.createElement(tag), set);
              el.onload = () => log.push(name + ' loaded');
              el.onerror = () => log.push(name + ' failed');
              document.head.append(el);
              return el;
            };
            const module = (name, set) => add('script', {type: 'module', src: '/s/' + name + '.js', ...set}, name);
            module('top');
            module('first', {async: false});
            add('script', {src: '/s/second.js', async: false}, 'second');
            module('third', {async: false}).src = '/s/late.js';
            module('gone');
            module('bad');
            add('script', {type: 'module', textContent: "import {c} from '/s/c.js'; log.push('inline ' + c);"}, 'inline');
            add('link', {rel: 'preload', as: 'fetch', href: '/s/c.js'}, 'pre-fetch');
            add('link', {rel: 'preload', as: 'script', href: '/s/missing.js'}, 'pre-script');
            add('link', {rel: 'preload', as: 'image', href: '/s/missing.png'}, 'pre-image');
            add('link', {rel: 'preload', as: 'style', href: '/s/removed.css'}, 'pre-removed').remove();
            for (const [name, type] of [['worker', 'classic'], ['mworker', 'module'], ['missing', 'classic']]) {
              const w = new Worker('/s/' + name + '.js', {type});
              w.onmessage = e => log.push(e.data);
              w.onerror = () => log.push(name + ' worker failed');
            }
            </script>"""

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                name = self.path.removeprefix("/s/").partition(".")[0]
                if self.path != "/page":
                    asked.append(self.path)
                    held.wait()
                text = page if self.path == "/page" else scripts.get(name)
                try:
                    self.send_response(404 if text is None else 200)
                    self.send_header("Content-Type", "text/html" if self.path == "/page" else "text/javascript")
                    self.send_header("Content-Length", str(len(text or "")))
                    self.end_headers()
                    self.wfile.write((text or "").encode())
                except OSError:
                    pass

        site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        site.daemon_threads = True
        threading.Thread(target=site.serve_forever, daemon=True).start()
        self.addCleanup(site.server_close)
        self.addCleanup(site.shutdown)
        self.addCleanup(held.set)
        self.start(f"http://a.localhost:{site.server_port}/page")

        async def flow():
            async with self.client() as client:
                rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
                doc = (await self.frames(client, rid, count=1))["main"]["document_id"]

                async def until(script, want):
                    end = time.monotonic() + 20
                    while True:
                        value = await self.value_of(client, rid, doc, script)
                        if value == want or time.monotonic() > end:
                            self.assertEqual(value, want)
                            return
                        await asyncio.sleep(0.1)

                await until("() => log.slice().sort()", ["idb", "timer"])
                # (longer than the 5 s after which the page's own waits give up)
                await self.value_of(client, rid, doc, """() => { window.gap = 0; let last = Date.now();
                    window.beat = setInterval(() => { gap = Math.max(gap, Date.now() - last); last = Date.now(); }, 50); }""")
                await asyncio.sleep(6)
                self.assertLess(await self.value_of(client, rid, doc, "() => { clearInterval(beat); return gap; }"), 1000)
                self.assertEqual(await self.value_of(client, rid, doc, "() => log.slice().sort()"), ["idb", "timer"])
                held.set()
                want = sorted(["idb", "timer", "load", "shared", "top bc", "top loaded", "first", "first loaded", "second true",
                               "second loaded", "third", "third loaded", "gone failed", "error SyntaxError: let is a reserved identifier", "bad loaded", "inline c",
                               "pre-fetch loaded", "pre-script failed", "pre-image failed", "worker part", "mworker c",
                               "missing worker failed"])
                await until("() => log.slice().sort()", want)
                # the ordered scripts in their order; the load event after every script and preload
                self.assertEqual(await self.value_of(client, rid, doc, "() => log.filter(e => /^(first|second|third)/.test(e))"),
                                 ["first", "first loaded", "second true", "second loaded", "third", "third loaded"])
                self.assertEqual(await self.value_of(client, rid, doc, "() => log.slice(log.indexOf('load') + 1).filter(e => !/worker/.test(e))"), [])
        self.run_async(flow())
        # each module fetched once for the page (c.js: also the preload and the module worker)
        for name, count in {"top": 1, "b": 1, "shared": 1, "third": 1, "late": 0, "c": 3}.items():
            self.assertEqual(asked.count(f"/s/{name}.js"), count, name)

    def test_worker_that_waits_in_a_script_does_not_hold_the_page(self):
        """B556: while importScripts or a synchronous XMLHttpRequest of a worker waits for its server, the page
        and the other workers go on; the worker runs nothing else, and can be terminated or left"""
        held, asked = threading.Event(), []
        LARGE = 17 << 20  # (more than the 16 MiB of a job that does not block a script)
        large = f"large {LARGE}"
        scripts = {
            "waits": """postMessage('posted before');
                onmessage = e => postMessage('message ' + e.data);
                setTimeout(() => postMessage('worker timer'), 0);
                Promise.resolve().then(() => postMessage('microtask'));
                importScripts('/held/a.js', '/held/b.js');
                postMessage('ran ' + a + b);
                try { importScripts('/held/missing.js'); } catch (e) { postMessage(e.name); }
                try { importScripts('/held/syntax.js'); } catch (e) { postMessage(e.name); }
                const x = new XMLHttpRequest();
                x.open('POST', '/held/echo', false);
                x.send('text');
                postMessage('xhr ' + x.status + ' ' + x.responseText);
                x.open('GET', '/held/large', false);
                x.send();
                postMessage('large ' + x.responseText.length);""",
            "xhr": """onmessage = () => { const x = new XMLHttpRequest(); x.open('GET', '/held/a.js', false); x.send();
                postMessage('second ' + x.responseText); };""",
            "ended": """const go = () => { try { importScripts('/held/a.js'); } catch (e) {} finally { postMessage('never'); } };
                Promise.resolve().then(() => postMessage('never'));
                go(); postMessage('never'); go();""",
            "quick": "onmessage = e => postMessage('quick ' + e.data);",
            "shared": "importScripts('/held/a.js'); onconnect = e => e.ports[0].postMessage('shared ' + a);",
            "a": "self.a = 'a';", "b": "self.b = a + 'b';", "syntax": "let let = 1;",
        }
        page = """<!doctype html><title>waiting workers</title><script>
            const log = [];
            const start = name => { const w = new Worker('/s/' + name + '.js'); w.onmessage = e => log.push(e.data);
              w.onerror = e => log.push(name + ' error ' + e.message); return w; };
            const waits = start('waits'), xhr = start('xhr'), ended = start('ended'), quick = start('quick');
            waits.postMessage('early'); xhr.postMessage('');
            new SharedWorker('/s/shared.js').port.onmessage = e => log.push(e.data);
            </script>"""

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                body = self.rfile.read(int(self.headers.get("Content-Length") or 0)).decode()
                asked.append(self.path)
                if self.path.startswith("/held/"):
                    held.wait()
                name = self.path.rpartition("/")[2].partition(".")[0]
                text = {"page": page, "next": "<!doctype html><title>next</title>", "echo": f"{self.command} {body}", "large": "x" * LARGE}.get(name) or scripts.get(name)
                try:
                    self.send_response(404 if text is None else 200)
                    self.send_header("Content-Type", "text/html" if name in ("page", "next") else "text/javascript")
                    self.send_header("Content-Length", str(len(text or "")))
                    self.end_headers()
                    self.wfile.write((text or "").encode())
                except OSError:
                    pass

            do_POST = do_GET

        site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        site.daemon_threads = True
        threading.Thread(target=site.serve_forever, daemon=True).start()
        self.addCleanup(site.server_close)
        self.addCleanup(site.shutdown)
        self.addCleanup(held.set)
        base = f"http://a.localhost:{site.server_port}"
        self.start(base + "/page")

        async def flow():
            async with self.client() as client:
                rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
                doc = (await self.frames(client, rid, count=1))["main"]["document_id"]

                async def until(script, want):
                    end = time.monotonic() + 20
                    while True:
                        value = await self.value_of(client, rid, doc, script)
                        if value == want or time.monotonic() > end:
                            self.assertEqual(value, want)
                            return
                        await asyncio.sleep(0.1)

                wait_for(lambda: asked.count("/held/a.js") == 4, what="the four workers' requests")
                await self.value_of(client, rid, doc, """() => { window.gap = 0; let last = Date.now();
                    window.beat = setInterval(() => { gap = Math.max(gap, Date.now() - last); last = Date.now(); }, 50);
                    quick.postMessage('worker'); }""")
                await until("() => log", ["posted before", "quick worker"])
                took = await self.value_of(client, rid, doc, "() => { const t = Date.now(); ended.terminate(); return Date.now() - t; }")
                self.assertLess(took, 1000)
                # (longer than the 5 s after which the page's own waits give up)
                await asyncio.sleep(6)
                self.assertLess(await self.value_of(client, rid, doc, "() => { clearInterval(beat); return gap; }"), 1000)
                self.assertEqual(await self.value_of(client, rid, doc, "() => log"), ["posted before", "quick worker"])
                held.set()
                await until("() => log.slice().sort()", sorted([
                    "posted before", "quick worker", "ran aab", "NetworkError", "SyntaxError", "xhr 200 POST text", large, "microtask",
                    "worker timer", "message early", "second self.a = 'a';", "shared a"]))
                # the script first, then its microtask, then the worker's tasks
                self.assertEqual(await self.value_of(client, rid, doc, "() => log.filter(e => !/^(quick|second|shared)/.test(e)).slice(0, 7)"),
                                 ["posted before", "ran aab", "NetworkError", "SyntaxError", "xhr 200 POST text", large, "microtask"])

                # a page left while a worker waits
                held.clear()
                before = asked.count("/held/a.js")
                await self.value_of(client, rid, doc, "() => { xhr.postMessage(''); }")
                wait_for(lambda: asked.count("/held/a.js") > before, what="the last request")
                began = time.monotonic()
                await self.ok(client, "page.navigate", runtime_id=rid, document_id=doc, action="goto", url=base + "/next",
                              operation_id=self.op("go"))
                self.assertLess(time.monotonic() - began, 4)
                doc = (await self.frames(client, rid, count=1))["main"]["document_id"]
                self.assertEqual(await self.value_of(client, rid, doc, "() => document.title"), "next")
        self.run_async(flow())

    def test_frame_navigation_without_content(self):
        """A frame's navigation answered with 204 or 205 leaves its document and fires no load event, for
        documents of the page's origin, its site and another site (bridge-cases/frame-no-content.html,
        whose log in Firefox is beside it)"""
        self.check_page_log("frame-no-content")

    def test_history_entries_of_a_frame(self):
        """(GAPS B673) A frame keeps the entries of its earlier documents, and back(), forward(), go() and
        traverseTo() load them again (bridge-cases/frame-history.html, whose log in Firefox is beside it)"""
        self.check_page_log("frame-history")

    def test_history_entries_of_a_frame_and_other_navigations(self):
        """The same, with other navigations, other kinds of documents and frames that still load
        (bridge-cases/frame-history-more.html)"""
        self.check_page_log("frame-history-more")

    def test_document_open_ends_the_navigation_of_its_frame(self):
        """document.open, write and stop() on a frame's document while the frame loads another one, of the
        page's origin, its site or another site: what was written stays (bridge-cases/frame-open-loading.html,
        whose log in Firefox is beside it)"""
        self.check_page_log("frame-open-loading")

    def test_document_open_ends_the_navigation_of_its_own_window(self):
        """document.open, write and stop() in a page that has just started to navigate itself: which navigations
        still load (bridge-cases/own-window-open-loading.html, whose log in Firefox is beside it)"""
        self.check_page_log("own-window-open-loading", part="top")

    def test_document_open_ends_the_navigation_of_a_frame_of_another_site(self):
        """the same in a frame of another site, which loads other documents in its own window (GAPS B608)"""
        self.check_page_log("own-window-open-loading", part="frame")

    # What document.open, write and stop() end of the loads of the page's own window (GAPS B689,
    # bridge-cases/own-window-loads.html, whose log in Firefox is beside it)
    def test_loads_of_its_own_window_loading(self):
        """during the document's own load"""
        self.check_page_log("own-window-loads", part="loading")

    def test_loads_of_its_own_window_parsing(self):
        """while its parser runs or waits for a script, and at DOMContentLoaded"""
        self.check_page_log("own-window-loads", part="parsing")

    def test_loads_of_its_own_window_loaded(self):
        """after its load event"""
        self.check_page_log("own-window-loads", part="loaded")

    def test_loads_of_its_own_window_written(self):
        """in a written document, closed or not"""
        self.check_page_log("own-window-loads", part="written")

    def test_loads_of_its_own_window_moved(self):
        """right after location was set"""
        self.check_page_log("own-window-loads", part="moved")

    def test_loads_of_its_own_window_form(self):
        """right after a form was submitted, or a reload started"""
        self.check_page_log("own-window-loads", part="form")

    # Of several navigations a page starts in its own window in one task, the one that loads (GAPS B542,
    # bridge-cases/own-window-navigation-order.html, whose log in Firefox is beside it)
    def test_navigations_of_its_own_window_in_one_task(self):
        """location, links, forms, reloads, history.back() and fragments, each before and after each other"""
        self.check_page_log("own-window-navigation-order", part="pairs")

    def test_javascript_urls_and_navigations_of_its_own_window(self):
        """javascript: URLs before and after those, and each other: which scripts run"""
        self.check_page_log("own-window-navigation-order", part="scripts")

    def test_three_navigations_of_its_own_window(self):
        self.check_page_log("own-window-navigation-order", part="triples")

    def test_entries_of_fragments_while_a_document_starts_to_load(self):
        """fragments and pushState after location and the others: whether they add a history entry (GAPS B625)"""
        self.check_page_log("own-window-navigation-order", part="entries")

    def test_frame_of_another_site_navigates_itself(self):
        """What a frame's next document and the page around it see when the frame's own script loads it: location,
        a link, forms, a reload, a redirect, no content, and a removal meanwhile (GAPS B608)"""
        self.check_page_log("remote-frame-navigates")

    def test_page_sets_the_location_of_a_frame_of_another_origin(self):
        """A page sets the location of its frame of another origin, of its site and of another site: documents,
        fragments, replace(), URLs that do nothing, and a src set in the same task (bridge-cases/
        frame-location-sites.html, whose log in Firefox is beside it)"""
        self.check_page_log("frame-location-sites")

    # The tab's history when a frame of another site loads other documents itself (GAPS B616): the parts of
    # one page, each in a test of its own so that they run at the same time.
    def test_history_of_a_frame_of_another_site_walk(self):
        self.check_page_log("remote-frame-history", part="walk")

    def test_history_of_a_frame_of_another_site_blank(self):
        self.check_page_log("remote-frame-history", part="blank")

    def test_history_of_a_frame_of_another_site_page(self):
        self.check_page_log("remote-frame-history", part="page")

    def test_history_of_a_frame_of_another_site_ends(self):
        self.check_page_log("remote-frame-history", part="ends")

    def test_history_of_a_frame_of_another_site_leave(self):
        self.check_page_log("remote-frame-history", part="leave")

    def test_back_in_a_frame_of_another_site(self):
        """page.navigate back and forward go through the documents of a frame of another site; several at
        once end at the last; a document that does not come again leaves the frame and the history as they are"""
        cut = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                path, _, name = self.path.partition("?")
                if name in cut:
                    self.connection.close()
                    return
                text = ("""<!doctype html><title>page</title><script>const said = []; onmessage = e => said.push(e.data);</script>
                        <iframe src="http://127.0.0.1:PORT/frame?a"></iframe>""".replace("PORT", str(self.server.server_port)) if path == "/page" else
                        """<!doctype html><script>onmessage = e => { if (e.data === 'say') say(); else location.href = e.data; };
                        const say = () => parent.postMessage(location.search.slice(1) + ' ' + history.length, '*'); onload = () => setTimeout(say);</script>""")
                try:
                    self.send_response(200)
                    self.send_header("Content-Type", "text/html")
                    self.send_header("Content-Length", str(len(text)))
                    self.end_headers()
                    self.wfile.write(text.encode())
                except OSError:
                    pass

        site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        site.daemon_threads = True
        threading.Thread(target=site.serve_forever, daemon=True).start()
        self.addCleanup(site.server_close)
        self.addCleanup(site.shutdown)
        self.start(f"http://localhost:{site.server_port}/page")

        async def flow():
            async with self.client() as client:
                rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
                doc = (await self.frames(client, rid))["main"]["document_id"]

                async def said(want):
                    end = time.monotonic() + 60
                    while (last := await self.value_of(client, rid, doc, "() => said[said.length - 1]")) != want and time.monotonic() < end:
                        await asyncio.sleep(0.1)
                    self.assertEqual(last, want)

                async def run(script):
                    await self.value_of(client, rid, doc, "() => { said.length = 0; " + script + " }")

                async def go(action):
                    await run("")
                    out = await self.ok(client, "page.navigate", runtime_id=rid, document_id=doc, operation_id=self.op(), action=action)
                    self.assertEqual(out["result"]["value"].get("document_id", doc), doc, out)
                await said("a 1")
                await run("frames[0].postMessage('/frame?b', '*')")
                await said("b 2")
                await run("frames[0].postMessage('/frame?c', '*')")
                await said("c 3")
                await go("back")
                await said("b 3")
                await go("forward")
                await said("c 3")
                await run("history.back(); history.back();")
                await said("a 3")
                # b does not come: a stays, and what follows is dropped by the frame's next document
                cut.append("b")
                await run("history.forward()")
                await asyncio.sleep(1)
                await run("frames[0].postMessage('say', '*')")
                await said("a 3")
                await run("frames[0].postMessage('/frame?d', '*')")
                await said("d 3")
                await go("back")
                await said("a 3")
        self.run_async(flow())

    # The navigation entry of a document and performance.navigation.type (GAPS B618,
    # bridge-cases/navigation-timing.html, whose log in Firefox is beside it)
    def test_navigation_types_of_the_page(self):
        """What each document of the page gets when it is loaded by a link, location, replace(), a reload, history,
        a form, a redirect, a javascript: string, or before the one before it has loaded; and the history's length"""
        self.check_page_log("navigation-timing", part="types")

    def test_navigation_entry(self):
        """The entry's members, its times during and after the load, the calls that give it, and frames' entries"""
        self.check_page_log("navigation-timing", part="entry")

    def check_page_log(self, case, part=None):
        """The log of bridge-cases/<case>.html, once it ends with "done", is Firefox's. `part`: the page is opened
        with that query and has only this part of Firefox's log, below the line "== <part>". It may load itself
        again and again, so each look is at the document there is then."""
        bench = Path(__file__).resolve().parent
        ports = []
        for _ in range(2):
            server = subprocess.Popen([sys.executable, str(bench / "ws_echo.py"), "0"], stdout=subprocess.PIPE, text=True)
            self.addCleanup(lambda s=server: (s.kill(), s.wait(), s.stdout.close()))
            ports.append(int(server.stdout.readline().split()[1]))
        self.start(f"http://localhost:{ports[0]}/doc/{case}.html?{part or f'ws2={ports[1]}'}")

        async def flow():
            async with self.client() as client:
                rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
                doc = (await self.frames(client, rid, count=1))["main"]["document_id"]
                end = time.monotonic() + 180   # (some take 40 s alone, and much longer on a busy machine)
                if part:
                    log = []
                    while time.monotonic() < end:
                        await asyncio.sleep(0.5)
                        try:
                            rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
                            doc = (await self.frames(client, rid, count=1))["main"]["document_id"]
                            log = await self.value_of(client, rid, doc, "() => window.__log || JSON.parse(sessionStorage.getItem('state') || '{}').log || []")
                        except (AssertionError, LookupError):  # (between two documents)
                            continue
                        if log[-1:] == ["done"]:
                            break
                    return log
                while (log := await self.value_of(client, rid, doc, "() => window.__log"))[-1:] != ["done"] and time.monotonic() < end:
                    await asyncio.sleep(0.5)
                return log
        self.maxDiff = None
        log = asyncio.run(asyncio.wait_for(flow(), 210))
        expected = (bench / "bridge-cases" / f"{case}.firefox.txt").read_text()
        if part:
            expected = expected.split(f"== {part}\n")[1].split("\n== ")[0]
        self.assertEqual("\n".join(log), expected.rstrip("\n"))

    def test_frame_keeps_its_document_until_the_next_one_comes(self):
        """A frame with a document of another site keeps it while its next one, of any site, is fetched; a
        newer navigation or the frame's removal drops that one, and a server that fails ends the old one.
        frames[name] is the frame's window after each of these, also when it was read just before (8cc7a)"""
        held, asked = threading.Event(), []
        page = """<!doctype html><title>keeps</title><script>
            const sent = [], loads = [];
            onmessage = e => sent.push(e.data + (frames[e.data.split(' ')[1]] === e.source ? '' : ' from elsewhere'));
            const ask = () => { sent.length = 0; for (const f of document.querySelectorAll('iframe')) f.contentWindow.postMessage('ping', '*'); };
            </script>""" + "".join(f"<iframe name={k} id=f{k} src='@OTHER@/quick?old' onload='loads.push(this.name)'></iframe>" for k in "abcdef")

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                path, _, name = self.path.partition("?")
                asked.append(name)
                if path == "/held":
                    held.wait()
                port = self.server.server_port
                text = page.replace("@OTHER@", f"http://127.0.0.1:{port}") if path == "/page" else \
                    f"<!doctype html><title>{name}</title><script>onmessage = e => e.data === 'ping' ? parent.postMessage('{name} ' + window.name, '*') : location = e.data</script>"
                try:
                    if name == "cut":
                        self.connection.close()
                        return
                    self.send_response(200)
                    self.send_header("Content-Type", "text/html")
                    self.send_header("Content-Length", str(len(text)))
                    self.end_headers()
                    self.wfile.write(text.encode())
                except (OSError, ValueError):
                    pass

        site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        site.daemon_threads = True
        threading.Thread(target=site.serve_forever, daemon=True).start()
        self.addCleanup(site.server_close)
        self.addCleanup(site.shutdown)
        self.addCleanup(held.set)
        port = site.server_port
        other, near = f"http://127.0.0.1:{port}", f"http://x.a.localhost:{port}"
        self.start(f"http://a.localhost:{port}/page")

        async def flow():
            async with self.client() as client:
                rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
                doc = (await self.frames(client, rid))["main"]["document_id"]

                async def answers(want):
                    end, pause = time.monotonic() + 60, 0.3
                    while True:
                        await self.value_of(client, rid, doc, "ask")
                        await asyncio.sleep(pause)
                        pause = min(pause * 1.5, 3)   # (a busy machine's frames answer late)
                        value = await self.value_of(client, rid, doc, "() => sent.slice().sort()")
                        if value == want or time.monotonic() > end:
                            self.assertEqual(value, want)
                            return
                # (nothing changes the DOM between this read of the names and the next document)
                read = "for (const f of document.querySelectorAll('iframe')) frames[f.name];"
                await answers([f"old {k}" for k in "abcdef"])
                await self.value_of(client, rid, doc, f"""() => {{ loads.length = 0;
                    fa.src = '{other}/held?new'; fb.src = '/held?new'; fc.src = '{near}/held?new'; fd.src = '{other}/held?never'; fe.src = '{other}/held?gone';
                    ff.src = '{other}/held?cut'; }}""")
                wait_for(lambda: len(asked) == 13, what="the documents asked for")
                await answers([f"old {k}" for k in "abcdef"])
                await self.value_of(client, rid, doc, f"() => {{ fd.src = '{other}/quick?newer'; fe.remove(); {read} }}")
                await answers(["newer d", "old a", "old b", "old c", "old f"])
                held.set()
                await answers(["new a", "new b", "new c", "newer d"])
                self.assertEqual(await self.value_of(client, rid, doc, "() => loads.slice().sort()"), ["a", "b", "c", "d"])
                frames = await self.frames(client, rid)
                self.assertEqual(sorted(f["url"].rpartition("?")[2] for f in frames.values() if f["url"].startswith(other)), ["new", "newer"], frames)
                self.assertEqual(await self.value_of(client, rid, doc, "() => [fa, fb, fc, fd, ff].map(f => frames[f.name] === f.contentWindow)"), [True] * 5)
                # the frame navigates itself
                await self.value_of(client, rid, doc, f"() => {{ {read} frames.d.postMessage('/quick?last', '*'); }}")
                await answers(["last d", "new a", "new b", "new c"])
        self.run_async(flow())

    def held_page(self, page, held, answer):
        """Starts the service on `page`, from a server that waits for held(NAME), an event, before it
        answers /s/NAME.EXT with answer(NAME), a content type and a text"""
        asked = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                name = self.path.removeprefix("/s/").partition(".")[0]
                kind, text = "text/html", page if self.path == "/page" else ""
                if self.path.startswith("/s/"):
                    asked.append(held(name))
                    asked[-1].wait()
                    kind, text = answer(name)
                try:
                    self.send_response(200)
                    self.send_header("Content-Type", kind)
                    self.send_header("Content-Length", str(len(text)))
                    self.end_headers()
                    self.wfile.write(text.encode())
                except OSError:
                    pass

        site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        site.daemon_threads = True
        threading.Thread(target=site.serve_forever, daemon=True).start()
        self.addCleanup(site.server_close)
        self.addCleanup(site.shutdown)
        self.addCleanup(lambda: [event.set() for event in asked])
        self.start(f"http://a.localhost:{site.server_port}/page")

    async def page_state(self, client):
        """The page's runtime and document ids, and a function that waits until its state() is a value"""
        rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
        end = time.monotonic() + 20
        while True:
            main = next((f for f in (await self.ok(client, "page.info", runtime_id=rid))["frames"] if f.get("document_id")), None)
            if main or time.monotonic() > end:
                break
            await asyncio.sleep(0.1)
        doc = main["document_id"]

        async def until(want):
            end = time.monotonic() + 20
            while True:
                value = await self.value_of(client, rid, doc, "() => state()")
                if value == want or time.monotonic() > end:
                    self.assertEqual(value, want)
                    return
                await asyncio.sleep(0.1)
        return rid, doc, until

    def test_slow_written_scripts_do_not_hold_the_page(self):
        """B554: a script written into a frame blocks that document's parser only: the page runs on, the
        load events wait, later writes and close() keep their order; a frame opened again, navigated or
        removed meanwhile does not run it and holds no load"""
        held = threading.Event()
        page = """<!doctype html><title>slow written scripts</title><body><script>
            const log = [], loads = [];
            const ids = doc => [...doc.querySelectorAll('[id]')].map(e => e.id).join('');
            const ext = name => '<script src="/s/' + name + '.js"></scr' + 'ipt>';
            window.ran = (win, name) => {
              log.push(name + ' ' + win.document.readyState + ' ' + ids(win.document));
              if (name === 'one') { win.document.write(ext('two') + '<i id=x></i>'); win.document.write('<i id=y></i>'); }
            };
            onload = () => loads.push('page');
            const frame = (name, html) => {
              const f = document.createElement('iframe');
              f.onload = () => loads.push(name);
              document.body.append(f);
              loads.length = 0;
              f.contentDocument.write(html);
              return f;
            };
            const kept = frame('kept', '<i id=a></i>' + ext('one') + '<i id=b></i>');
            kept.contentDocument.write('<i id=c></i>');
            kept.contentDocument.close();
            const again = frame('again', ext('never'));
            again.contentDocument.open();
            again.contentDocument.write('<i id=n></i>');
            again.contentDocument.close();
            const gone = frame('gone', ext('never'));
            gone.contentDocument.close();
            gone.remove();
            const moved = frame('moved', ext('never'));
            moved.contentDocument.close();
            moved.srcdoc = '<i id=s></i>';
            const state = () => [ids(kept.contentDocument), kept.contentDocument.readyState, ids(again.contentDocument),
              ids(moved.contentDocument), log.join(), loads.slice().sort().join(), document.readyState];
            </script>"""

        self.held_page(page, lambda name: held, lambda name: ("text/javascript", f"parent.ran(window, '{name}');"))

        async def flow():
            async with self.client() as client:
                rid, doc, until = await self.page_state(client)
                waiting = ["a", "loading", "n", "s", "", "again,moved", "interactive"]
                await until(waiting)
                await self.value_of(client, rid, doc, """() => { window.gap = 0; let last = Date.now();
                    window.beat = setInterval(() => { gap = Math.max(gap, Date.now() - last); last = Date.now(); }, 50); }""")
                # (longer than the 5 s after which the page's own waits give up)
                await asyncio.sleep(6)
                self.assertLess(await self.value_of(client, rid, doc, "() => { clearInterval(beat); return gap; }"), 1000)
                await until(waiting)
                held.set()
                await until(["axybc", "complete", "n", "s", "one loading a,two loading a", "again,kept,moved,page", "complete"])
                self.assertEqual(await self.value_of(client, rid, doc, "() => loads.slice(-2)"), ["kept", "page"])
        self.run_async(flow())

    IMPORTS = {
        # (a graph of two levels, one module of it shared with the next import)
        "top": "import {b} from '/s/b.js'; import '/s/shared.js'; log.push('top runs'); export const v = 'top ' + b;",
        "b": "import {c} from './c.js'; export const b = 'b' + c;",
        "c": "export const c = 'c';",
        "shared": "log.push('shared runs'); export const v = 'shared';",
        "gone": "import '/s/missing.js'; log.push('never');",
        "bad": "import '/s/syntax.js'; log.push('never');",
        "syntax": "let let = 1;",
        "throws": "throw new Error('thrown');",
        "quick": "export const v = 'quick';",
        "chain": "export const v = (await import('/s/last.js')).v + ' of chain';",
        "last": "export const v = 'last';",
        "worker": "import('/s/c.js').then(m => postMessage('worker ' + m.c)); setTimeout(() => postMessage('worker timer'), 100);",
    }
    IMPORT_PAGE = """<!doctype html><title>slow imports</title><script>
        const log = [];
        onload = () => log.push('load');
        setTimeout(() => log.push('timer'), 100);
        const opened = indexedDB.open('probe', 1);
        opened.onupgradeneeded = () => opened.result.createObjectStore('s');
        opened.onsuccess = () => { opened.result.transaction('s').objectStore('s').get('x').onsuccess = () => log.push('idb'); };
        const told = (name, promise) => promise.then(m => log.push(name + ': ' + m), e => log.push(name + ' failed: ' + e.name));
        told('top', import('/s/top.js').then(m => m.v));
        told('top again', import('/s/top.js').then(m => m.v));
        told('json', import('/s/data.json', {with: {type: 'json'}}).then(m => m.default.v));
        told('missing', import('/s/missing.js'));
        told('quick', import('/s/quick.js').then(m => m.v));
        told('data', import('data:text/javascript,export const v = 1').then(m => m.v));
        const blob = URL.createObjectURL(new Blob(['export const v = 2'], {type: 'text/javascript'}));
        told('blob', import(blob).then(m => m.v));
        new Worker('/s/worker.js').onmessage = e => log.push(e.data);
        // (made later: with those above they would take all 6 connections to the host)
        const more = () => {
          told('shared', import('/s/shared.js').then(m => m.v));
          told('gone', import('/s/gone.js'));
          told('bad', import('/s/bad.js'));
          told('throws', import('/s/throws.js'));
          told('chain', import('/s/chain.js').then(m => m.v));
        };
        </script>"""

    def test_slow_imports_do_not_hold_the_page(self):
        """B555: while the modules of import() calls are fetched, the page and its workers run their timers,
        IndexedDB and other imports; then each import settles, each module that loads fetched and run once"""
        held = threading.Event()
        asked = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                name = self.path.removeprefix("/s/").partition(".")[0]
                kind, text = "text/javascript", self.server.scripts.get(name)
                if self.path == "/page":
                    kind, text = "text/html", self.server.page
                elif self.path == "/s/data.json":
                    kind, text = "application/json", '{"v": "json"}'
                if self.path != "/page":
                    asked.append(self.path)
                    if name not in ("quick", "worker"):
                        held.wait()
                try:
                    self.send_response(404 if text is None else 200)
                    self.send_header("Content-Type", kind)
                    self.send_header("Content-Length", str(len(text or "")))
                    self.end_headers()
                    self.wfile.write((text or "").encode())
                except OSError:
                    pass

        site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        site.daemon_threads = True
        site.scripts, site.page = self.IMPORTS, self.IMPORT_PAGE
        threading.Thread(target=site.serve_forever, daemon=True).start()
        self.addCleanup(site.server_close)
        self.addCleanup(site.shutdown)
        self.addCleanup(held.set)
        self.start(f"http://a.localhost:{site.server_port}/page")

        async def flow():
            async with self.client() as client:
                rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
                doc = (await self.frames(client, rid, count=1))["main"]["document_id"]

                async def until(script, want):
                    end = time.monotonic() + 20
                    while True:
                        value = await self.value_of(client, rid, doc, script)
                        if value == want or time.monotonic() > end:
                            self.assertEqual(value, want)
                            return
                        await asyncio.sleep(0.1)

                early = sorted(["idb", "timer", "quick: quick", "data: 1", "blob: 2", "worker timer"])
                await until("() => log.slice().sort()", early)
                # (longer than the 5 s after which the page's own waits give up)
                await self.value_of(client, rid, doc, """() => { window.gap = 0; let last = Date.now();
                    window.beat = setInterval(() => { gap = Math.max(gap, Date.now() - last); last = Date.now(); }, 50); }""")
                await asyncio.sleep(6)
                self.assertLess(await self.value_of(client, rid, doc, "() => { clearInterval(beat); return gap; }"), 1000)
                self.assertEqual(await self.value_of(client, rid, doc, "() => log.slice().sort()"), early)
                held.set()
                first = early + ["load", "shared runs", "top runs", "top: top bc", "top again: top bc", "json: json",
                                 "missing failed: TypeError", "worker c"]
                await until("() => log.slice().sort()", sorted(first))
                # as Firefox: the load event once the last graph has arrived, then that graph's run
                order = await self.value_of(client, rid, doc, "() => log.filter(e => /^(load|top|shared)/.test(e))")
                self.assertEqual(order, ["load", "shared runs", "top runs", "top: top bc", "top again: top bc"])
                await self.value_of(client, rid, doc, "() => more()")
                await until("() => log.slice().sort()", sorted(first + [
                    "shared: shared", "gone failed: TypeError", "bad failed: SyntaxError", "throws failed: Error",
                    "chain: last of chain"]))
                # an import() after the load, of a module that is there
                await self.value_of(client, rid, doc, "() => { told('later', import('/s/top.js').then(m => m.v)); }")
                await until("() => log.at(-1)", "later: top bc")
        self.run_async(flow())
        # (c.js: for the page and for the worker; missing.js: again for gone.js, once it had failed)
        for name, count in {"top": 1, "b": 1, "shared": 1, "missing": 2, "last": 1, "c": 2}.items():
            self.assertEqual(asked.count(f"/s/{name}.js"), count, name)

    def test_slow_written_loads_do_not_hold_the_page(self):
        """B557: async, deferred and module scripts and stylesheets written into a frame load beside the
        page: the deferred ones run in order after the parser's end, a stylesheet holds them and a script
        that blocks the parser back, the load events wait; a frame opened again, navigated or removed
        meanwhile runs none of them and holds no load"""
        names = ["async", "defer1", "defer2", "module", "moduleasync", "sheet", "sheet2", "blocking", "never"]
        held = {name: threading.Event() for name in names}
        page = """<!doctype html><title>slow written loads</title><body><script>
            const log = [], loads = [];
            const ext = (kind, name) => '<script ' + kind + ' src="/s/' + name + '.js"></scr' + 'ipt>';
            const css = name => `<link rel=stylesheet href="/s/${name}.css" onload="parent.ran(window, '${name}')">`;
            const width = f => f.contentWindow.getComputedStyle(f.contentDocument.getElementById('w')).width;
            window.ran = (win, name) => log.push(name + ' ' + win.document.readyState);
            onload = () => loads.push('page');
            const frame = (name, html) => {
              const f = document.createElement('iframe');
              f.onload = () => loads.push(name);
              document.body.append(f);
              loads.length = 0;
              f.contentDocument.write(html);
              return f;
            };
            const scripts = frame('scripts', ext('async', 'async') + ext('defer', 'defer1') + ext('type=module', 'module') +
              ext('type=module async', 'moduleasync') + ext('defer', 'defer2'));
            scripts.contentDocument.close();
            const div = '<div id=w style="height:1px"></div>';
            const sheet = frame('sheet', css('sheet') + div + ext('defer', 'defer1'));
            sheet.contentDocument.close();
            const blocked = frame('blocked', css('sheet2') + div + ext('', 'blocking') + '<i id=end></i>');
            blocked.contentDocument.close();
            const all = css('never') + ext('async', 'never') + ext('defer', 'never') + ext('type=module', 'never');
            const again = frame('again', all);
            again.contentDocument.open();
            again.contentDocument.write('<i id=n></i>');
            again.contentDocument.close();
            const gone = frame('gone', all);
            gone.contentDocument.close();
            gone.remove();
            const moved = frame('moved', all);
            moved.contentDocument.close();
            moved.srcdoc = '<i id=s></i>';
            const state = () => [log.join(), loads.slice().sort().join(), document.readyState, scripts.contentDocument.readyState,
              width(sheet) === '50px', !!blocked.contentDocument.getElementById('end')];
            </script>"""

        self.held_page(page, held.get, lambda name:
                       ("text/css", "#w { width: 50px }") if name.startswith("sheet") else ("text/javascript", f"parent.ran(window, '{name}');"))

        async def flow():
            async with self.client() as client:
                rid, doc, until = await self.page_state(client)
                log, loads = [], "again,moved"

                async def step(names, more, ready="interactive", styled=False, end=False):
                    """The answers `names` come; then the log has `more` too"""
                    for name in names:
                        held[name].set()
                    log.extend(more)
                    await until([",".join(log), loads, "complete" if "page" in loads else "interactive", ready, styled, end])

                await step([], [])
                await self.value_of(client, rid, doc, """() => { window.gap = 0; let last = Date.now();
                    window.beat = setInterval(() => { gap = Math.max(gap, Date.now() - last); last = Date.now(); }, 50); }""")
                # (longer than the 5 s after which the page's own waits give up)
                await asyncio.sleep(6)
                self.assertLess(await self.value_of(client, rid, doc, "() => { clearInterval(beat); return gap; }"), 1000)
                await step([], [])
                await step(["async"], ["async interactive"])
                # (out of order: neither the second deferred script nor the module runs before the first)
                await step(["defer2", "moduleasync"], ["moduleasync interactive"])
                await step(["module"], [])
                # (its answer serves the frame of the sheet too, where the sheet holds it back)
                loads = "again,moved,scripts"
                await step(["defer1"], ["defer1 interactive", "module interactive", "defer2 interactive"], "complete")
                await step(["blocking"], [], "complete")
                loads = "again,moved,scripts,sheet"
                await step(["sheet"], ["defer1 interactive", "sheet interactive"], "complete", True)
                loads = "again,blocked,moved,page,scripts,sheet"
                await step(["sheet2"], ["sheet2 loading", "blocking loading"], "complete", True, True)
                held["never"].set()
                await asyncio.sleep(0.5)
                await step([], [], "complete", True, True)
                self.assertEqual(await self.value_of(client, rid, doc, "() => loads.at(-1)"), "page")
        self.run_async(flow())

    PARSED_MODULES = {
        "top": "import {b} from '/s/b.js'; import '/s/shared.js'; log.push('top ' + b);",
        "b": "import {c} from './c.js'; export const b = 'b' + c;",
        "c": "export const c = 'c';",
        "shared": "log.push('shared');",
        "deferred": "log.push('deferred');",
        "gone": "import '/s/missing.js'; log.push('never');",
        "throws": "log.push('throws'); throw new Error('thrown');",
        "async": "import '/s/shared.js'; log.push('async');",
        "fast": "log.push('fast');",
        "wrong": "log.push('wrong src');",
        "framed": "parent.log.push('frame module');",
    }
    PARSED_MODULE_PAGES = {
        "/page": """<!doctype html><title>parsed modules</title><script>
            const log = window.log = [];
            onerror = m => { log.push(m); return true; };
            document.onreadystatechange = () => log.push(document.readyState);
            document.addEventListener('DOMContentLoaded', () => log.push('content loaded'));
            onload = () => log.push('load');
            const told = (el, name) => { el.onload = () => log.push(name + ' loaded'); el.onerror = () => log.push(name + ' failed'); };
            setTimeout(() => { log.push('timer'); top1.src = '/s/wrong.js'; }, 100);
            const opened = indexedDB.open('probe', 1);
            opened.onupgradeneeded = () => opened.result.createObjectStore('s');
            opened.onsuccess = () => { opened.result.transaction('s').objectStore('s').get('x').onsuccess = () => log.push('idb'); };
            </script>
            <script type=module src=/s/top.js id=top1 onload="log.push('top loaded')"></script>
            <script defer src=/s/deferred.js></script>
            <script type=module>import {c} from '/s/c.js'; log.push('inline ' + c);</script>
            <script type=module src=/s/gone.js onerror="log.push('gone failed')"></script>
            <script type=module async src=/s/async.js></script>
            <script type=module async src=/s/fast.js></script>
            <script type=module src=/s/throws.js onload="log.push('throws loaded')"></script>
            <script type=module>log.push('plain');</script>
            <iframe src=/frame onload="log.push('frame loaded')"></iframe>
            <script>log.push('parser');</script>""",
        "/frame": """<!doctype html><script>
            setTimeout(() => parent.log.push('frame timer'), 100);
            document.addEventListener('DOMContentLoaded', () => parent.log.push('frame content loaded'));
            </script><script type=module src=/s/framed.js></script>""",
    }

    def test_slow_parsed_modules_do_not_hold_the_page(self):
        """B558: while module scripts in the page's HTML, and in a frame's, are fetched, the page runs its
        timers and IndexedDB; the deferred scripts then run in order, before DOMContentLoaded and load"""
        held = threading.Event()
        asked = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                name = self.path.removeprefix("/s/").partition(".")[0]
                page = self.server.pages.get(self.path)
                text = self.server.scripts.get(name) if page is None else page
                if page is None:
                    asked.append(self.path)
                    # (five are held: a sixth would take the last connection to the host)
                    if name not in ("fast", "deferred", "throws"):
                        held.wait()
                try:
                    self.send_response(404 if text is None else 200)
                    self.send_header("Content-Type", "text/html" if page is not None else "text/css" if ".css" in self.path else "text/javascript")
                    self.send_header("Content-Length", str(len(text or "")))
                    self.end_headers()
                    self.wfile.write((text or "").encode())
                except OSError:
                    pass

        site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        site.daemon_threads = True
        site.scripts, site.pages = self.PARSED_MODULES, self.PARSED_MODULE_PAGES
        threading.Thread(target=site.serve_forever, daemon=True).start()
        self.addCleanup(site.server_close)
        self.addCleanup(site.shutdown)
        self.addCleanup(held.set)
        self.start(f"http://a.localhost:{site.server_port}/page")

        async def flow():
            async with self.client() as client:
                rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
                doc = (await self.frames(client, rid, count=1))["main"]["document_id"]

                async def until(script, want):
                    end = time.monotonic() + 20
                    while True:
                        value = await self.value_of(client, rid, doc, script)
                        if value == want or time.monotonic() > end:
                            self.assertEqual(value, want)
                            return
                        await asyncio.sleep(0.1)

                early = sorted(["parser", "interactive", "timer", "idb", "fast", "frame timer"])
                await until("() => log.slice().sort()", early)
                # (longer than the 5 s after which the page's own waits give up)
                await self.value_of(client, rid, doc, """() => { window.gap = 0; let last = Date.now();
                    window.beat = setInterval(() => { gap = Math.max(gap, Date.now() - last); last = Date.now(); }, 50); }""")
                await asyncio.sleep(6)
                self.assertLess(await self.value_of(client, rid, doc, "() => { clearInterval(beat); return gap; }"), 1000)
                self.assertEqual(await self.value_of(client, rid, doc, "() => log.slice().sort()"), early)
                held.set()
                # (shared.js runs with whichever of its importers is ready first)
                ordered = ["top bc", "top loaded", "deferred", "inline c", "gone failed", "throws", "Error: thrown", "throws loaded",
                           "plain", "content loaded", "complete", "load"]
                framed = ["frame module", "frame content loaded", "frame loaded"]
                await until("() => log.slice().sort()", sorted(early + ordered + framed + ["shared", "async"]))
                log = await self.value_of(client, rid, doc, "() => log")
                self.assertEqual([e for e in log if e in ordered], ordered)
                self.assertEqual([e for e in log if e in framed], framed)
                self.assertEqual(log[-1], "load")
                self.assertLess(log.index("shared"), min(log.index("top bc"), log.index("async")))
        self.run_async(flow())
        for name, count in {"top": 1, "b": 1, "c": 1, "shared": 1, "missing": 1, "wrong": 0, "framed": 1}.items():
            self.assertEqual(asked.count(f"/s/{name}.js"), count, name)

    def test_written_scripts_wait_or_are_cancelled(self):
        """B560: while a script written into a frame blocks its parser, the async ones that have loaded wait
        for it, at most 2.5 s; a navigation of the frame cancels what its written document loads, with an
        error event at each element, before the new document has come"""
        names = ["async", "moduleasync", "blocking", "early", "late", "sheet", "cancelled", "next"]
        held = {name: threading.Event() for name in names}
        page = """<!doctype html><title>written scripts wait</title><body><script>
            const log = [];
            const events = name => ` onload="parent.ran(window, '${name} load')" onerror="parent.ran(window, '${name} error')"`;
            const ext = (kind, name, label = name) => '<script ' + kind + ' src="/s/' + name + '.js"' + (label === name ? '' : events(label)) + '></scr' + 'ipt>';
            window.ran = (win, name) => log.push(name + ' ' + win.document.readyState);
            const frame = html => {
              const f = document.body.appendChild(document.createElement('iframe'));
              f.contentDocument.write(html);
              f.contentDocument.close();
              return f;
            };
            frame(ext('async', 'async') + ext('type=module async', 'moduleasync') + ext('', 'blocking') + '<i></i>');
            frame(ext('async', 'early') + ext('', 'late'));
            const moved = frame('<link rel=stylesheet href="/s/sheet.css"' + events('sheet') + '>' + ext('async', 'cancelled', 'async') +
              ext('defer', 'cancelled', 'defer') + ext('type=module', 'cancelled', 'module') + ext('type=module async', 'cancelled', 'moduleasync'));
            const state = () => [log.join(), moved.contentDocument.readyState, !!moved.contentDocument.getElementById('next')];
            </script>"""
        types = {"sheet": ("text/css", "i { width: 50px }"), "next": ("text/html", "<i id=next></i>")}
        self.held_page(page, held.get, lambda name: types.get(name) or ("text/javascript", f"parent.ran(window, '{name}');"))

        async def flow():
            async with self.client() as client:
                rid, doc, until = await self.page_state(client)
                await until(["", "interactive", False])
                # the answers that come wait for the script that blocks the parser
                held["async"].set()
                held["moduleasync"].set()
                await asyncio.sleep(0.7)
                await until(["", "interactive", False])
                held["blocking"].set()
                for _ in range(100):
                    ran = (await self.value_of(client, rid, doc, "() => log.join()")).split(",")
                    if len(ran) == 3:
                        break
                    await asyncio.sleep(0.05)
                self.assertEqual(ran[0], "blocking loading")
                self.assertEqual(sorted(ran[1:]), ["async interactive", "moduleasync interactive"])
                # one that waits for longer than 2.5 s runs before it
                await self.value_of(client, rid, doc, "() => { log.length = 0; }")
                held["early"].set()
                await asyncio.sleep(1)
                await until(["", "interactive", False])
                await until(["early loading", "interactive", False])
                held["late"].set()
                await until(["early loading,late loading", "interactive", False])
                # the navigation cancels the loads when it starts, not when its answer comes
                await self.value_of(client, rid, doc, "() => { log.length = 0; moved.src = '/s/next.html'; }")
                errors = ",".join(f"{name} error interactive" for name in ["sheet", "async", "moduleasync", "defer", "module"])  # (Firefox's order varies)
                await until([errors, "interactive", False])
                held["sheet"].set()
                held["cancelled"].set()
                await asyncio.sleep(0.5)
                await until([errors, "interactive", False])
                held["next"].set()
                await until([errors, "complete", True])
        self.run_async(flow())

    PARSED_SCRIPTS = {
        "first": "say('first ' + document.readyState + ' ' + !!document.getElementById('one'));"
                 "document.write('<script src=/s/written.js><\\/script><p id=w></p>'); say('wrote ' + !!document.getElementById('w'));",
        "written": "say('written ' + !!document.getElementById('w') + ' ' + !!document.getElementById('one'));",
        "second": "say('second ' + !!document.getElementById('w') + ' ' + !!document.getElementById('one') + ' ' + !!document.getElementById('two'));",
        "deferred": "say('deferred ' + document.readyState);",
        "quick": "say('quick');",
        "async": "say('async');",
        "module": "say('module');",
        "wrong": "say('wrong src');",
        # (stylesheets: B561)
        "sheet": "#t { width: 77px }", "sheet2": "#t { height: 7px }", "sheetlast": "#t { color: red }", "sheetparent": "p { margin: 0 }",
    }
    PARSED_SCRIPT_SAY = """<!doctype html><title>parsed scripts</title><script>
            const log = window.log = [];
            onmessage = e => log.push(e.data);
            const say = parent === window ? m => log.push(m) : m => parent.postMessage(location.search.slice(1) + ' ' + m, '*');</script>"""
    PARSED_SCRIPT_START = PARSED_SCRIPT_SAY + """<script>
            document.addEventListener('DOMContentLoaded', () => say('content loaded'));
            addEventListener('load', () => say('load'));
            </script>"""
    PARSED_SCRIPT_PAGES = {
        # (each held script has a file of its own; `moved`, which a script moves and changes, still runs once)
        "/page": PARSED_SCRIPT_START + """<script>
            setTimeout(() => { say('timer ' + document.readyState + ' ' + !!document.getElementById('one'));
              moved.src = '/s/wrong.js'; document.head.append(moved); }, 100);
            const opened = indexedDB.open('probe', 1);
            opened.onupgradeneeded = () => opened.result.createObjectStore('s');
            opened.onsuccess = () => { opened.result.transaction('s').objectStore('s').get('x').onsuccess = () => say('idb'); };
            </script>
            <script async src=/s/async.js onload="say('async loaded')"></script>
            <script src=/s/first.js id=moved onload="say('first loaded')"></script><p id=one></p>
            <script src=/s/second.js></script><p id=two></p>
            <script>say('inline');</script>
            <script defer src=/s/deferred.js onload="say('deferred loaded')"></script>
            <script type=module src=/s/module.js></script>
            <script defer src=/s/quick.js></script>
            <script src=/s/missing.js onerror="say('missing failed')"></script>
            <script>say('end');</script>""",
        "/frames": PARSED_SCRIPT_START + """<iframe src=/frame?same onload="say('same loaded')"></iframe>
            <iframe src=http://b.test.localhost:PORT/frame?cross onload="say('cross loaded')"></iframe><script>say('end');</script>""",
        "/frame": PARSED_SCRIPT_START + """<script>setTimeout(() => say('timer'), 100);</script>
            <script async src=/s/async.js></script><script src=/s/second.js></script><script>say('inline');</script>
            <script defer src=/s/deferred.js></script><script defer src=/s/quick.js></script>""",
        # (the parser reaches a second script that blocks it, which has loaded by then)
        "/ready-frames": PARSED_SCRIPT_START + """<iframe src=/ready-frame?same onload="say('same loaded')"></iframe>
            <iframe src=http://b.test.localhost:PORT/ready-frame?cross onload="say('cross loaded')"></iframe><script>say('end');</script>""",
        "/ready-frame": PARSED_SCRIPT_START + """<script>setTimeout(() => say('timer'), 100);</script>
            <script async src=/s/async.js></script><script src=/s/second.js></script><script src=/s/quick.js></script>
            <script>say('inline');</script>""",
        # (stylesheets that scripts wait for: B561)
        "/sheets": PARSED_SCRIPT_START + """<p id=t>t</p><script>
            setTimeout(() => say('timer ' + document.readyState + ' ' + !!document.getElementById('one')), 100);
            const opened = indexedDB.open('probe', 1);
            opened.onupgradeneeded = () => opened.result.createObjectStore('s');
            opened.onsuccess = () => { opened.result.transaction('s').objectStore('s').get('x').onsuccess = () => say('idb'); };
            </script>
            <link rel=stylesheet href=/s/sheet.css onload="say('sheet loaded')">
            <link rel=stylesheet href=/s/sheet2.css onload="say('sheet2 loaded')">
            <script>say('inline ' + getComputedStyle(t).width + ' ' + getComputedStyle(t).height);</script><p id=one></p>
            <link rel=stylesheet href=/s/missing.css onerror="say('missing failed')">
            <script src=/s/quick.js></script>
            <script defer src=/s/deferred.js onload="say('deferred loaded')"></script>
            <link rel=stylesheet href=/s/sheetlast.css onload="say('sheetlast loaded')">""",
        # (the first link is removed and the second changed while the script after them waits)
        "/sheets-changed": PARSED_SCRIPT_START + """<p id=t>t</p>
            <link rel=stylesheet id=a href=/s/sheet.css onload="say('never')"><link rel=stylesheet id=b href=/s/sheet2.css onload="say('changed loaded')">
            <script>say('inline ' + getComputedStyle(t).width);</script>""",
        # (sheet2 and sheetlast are for print: B563)
        "/sheets-media": PARSED_SCRIPT_START + """<link rel=stylesheet media=print href=/s/sheet2.css onload="say('sheet2 loaded')">
            <link rel=stylesheet href=/s/sheet.css onload="say('sheet loaded')"><script>say('inline');
            const l = document.createElement('link'); l.rel = 'stylesheet'; l.media = 'print'; l.href = '/s/sheetlast.css';
            l.onload = () => say('sheetlast loaded'); document.head.append(l);</script>
            <link rel=stylesheet href=/s/sheetparent.css onload="say('sheetparent loaded')">""",
        "/sheets-media-scan": PARSED_SCRIPT_START + """<link rel=stylesheet media=print href=/s/sheet2.css onload="say('sheet2 loaded')">
            <script src=/s/second.js></script>
            <link rel=stylesheet href=/s/sheet.css onload="say('sheet loaded')"><script>say('end');</script>""",
        "/sheets-media-changed": PARSED_SCRIPT_START + """<link rel=stylesheet href=/s/sheet.css onload="say('sheet loaded')">
            <link rel=stylesheet id=b media=print href=/s/sheet2.css onload="say('sheet2 loaded')">""",
        "/sheets-frames": PARSED_SCRIPT_START + """<iframe src=/sheets-frame?same onload="say('same loaded')"></iframe>
            <iframe src=http://b.test.localhost:PORT/sheets-frame?cross onload="say('cross loaded')"></iframe><script>say('end');</script>""",
        "/sheets-frame": PARSED_SCRIPT_START + """<p id=t>t</p><script>setTimeout(() => say('timer'), 100);</script>
            <link rel=stylesheet href=/s/sheet.css onload="say('sheet loaded')"><script>say('inline ' + getComputedStyle(t).width);</script>
            <script defer src=/s/deferred.js></script><link rel=stylesheet href=/s/sheetlast.css onload="say('sheetlast loaded')">""",
        # (a frame's scripts wait for the stylesheets of the page around it)
        "/sheets-around": PARSED_SCRIPT_START + """<p>page</p><script>setTimeout(() => {
              const f = document.createElement('iframe'); f.src = '/plain?same'; document.body.append(f); say('inserted'); }, 100);</script>
            <link rel=stylesheet href=/s/sheetparent.css onload="say('sheet loaded')"><script>say('inline');</script>""",
        "/plain": PARSED_SCRIPT_SAY + """<script>say('frame inline');</script>""",
        "/opens-sheet": PARSED_SCRIPT_START + """<iframe src=/open-sheet?same onload="say('same loaded')"></iframe>
            <iframe src=http://b.test.localhost:PORT/open-sheet?cross onload="say('cross loaded')"></iframe><script>say('end');</script>""",
        "/open-sheet": PARSED_SCRIPT_SAY + """<script>OPEN</script><link rel=stylesheet href=/s/sheet.css onload="say('never')">
            <script>say('never');</script>""",
        # a script opens the document while its parser (or, in the second, the end of its parse) waits
        "/opens": PARSED_SCRIPT_START + """<iframe src=/open?same onload="say('same loaded')"></iframe>
            <iframe src=http://b.test.localhost:PORT/open?cross onload="say('cross loaded')"></iframe><script>say('end');</script>""",
        "/opens-deferred": PARSED_SCRIPT_START + """<iframe src=/open-deferred?same onload="say('same loaded')"></iframe>
            <script>say('end');</script>""",
        # (no listeners of its own: document.open does not remove them here, B342)
        "/open": PARSED_SCRIPT_SAY + """<script>OPEN</script><script defer src=/s/quick.js></script><script src=/s/second.js></script>
            <script>say('never');</script>""",
        "/open-deferred": PARSED_SCRIPT_SAY + """<script>OPEN</script><script defer src=/s/deferred.js></script><script defer src=/s/quick.js></script>""",
    }
    PARSED_SCRIPT_OPEN = """setTimeout(() => { document.open(); document.write("<script>say('written'); addEventListener('load', () => say('written load'));"
              + "document.addEventListener('DOMContentLoaded', () => say('written content'));<\\/script><p>w</p>"); document.close(); }, 300);"""

    def held_site(self, pages, scripts, held):
        """A server of `pages` and the scripts `/s/NAME.js`; those in `held` (name: event) answer once theirs
        is set. Returns its port and the paths of the scripts asked for."""
        asked = []

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                name = self.path.removeprefix("/s/").partition(".")[0]
                page = pages.get(self.path.partition("?")[0])
                text = scripts.get(name) if page is None else page.replace("OPEN", Headless.PARSED_SCRIPT_OPEN).replace("PORT", str(self.server.server_port))
                if page is None:
                    asked.append(self.path)
                    if name in held:
                        held[name].wait(150)
                try:
                    self.send_response(404 if text is None else 200)
                    self.send_header("Content-Type", "text/html" if page is not None else "text/css" if ".css" in self.path else "text/javascript")
                    self.send_header("Content-Length", str(len(text or "")))
                    self.end_headers()
                    self.wfile.write((text or "").encode())
                except OSError:
                    pass

        site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        site.daemon_threads = True
        threading.Thread(target=site.serve_forever, daemon=True).start()
        self.addCleanup(site.server_close)
        self.addCleanup(site.shutdown)
        for event in held.values():
            self.addCleanup(event.set)
        return site.server_port, asked

    def parsed_scripts(self, path, held, steps, beat=0):
        """Open `path` with the scripts `held` held back, then for each of `steps` release scripts (or
        none; or run a function's text in the page) and wait for what the page and its frames say: {who: [messages in order]}"""
        self.maxDiff = None
        held = {name: threading.Event() for name in held}
        port, asked = self.held_site(self.PARSED_SCRIPT_PAGES, self.PARSED_SCRIPTS, held)
        self.start(f"http://a.localhost:{port}{path}")

        async def flow():
            async with self.client() as client:
                rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
                doc = (await self.frames(client, rid))["main"]["document_id"]
                want = {}

                async def said():
                    out = {}
                    for message in await self.value_of(client, rid, doc, "() => log"):
                        who, _, what = message.partition(" ")
                        frame = who in ("same", "cross") and what != "loaded"
                        out.setdefault(who if frame else "page", []).append(what if frame else message)
                    # (either order: what comes from different processes, a timer and the database, and an
                    # async script held back until the parser goes on and the inline script it goes on to)
                    for list_ in out.values():
                        for one, other in (("timer loading false", "idb"), ("cross loaded", "same loaded"), ("inline", "async")):
                            if one in list_ and other in list_ and abs(list_.index(one) - list_.index(other)) == 1:
                                at = sorted((list_.index(one), list_.index(other)))
                                list_[at[0]], list_[at[1]] = one, other
                    return out

                for i, (release, more) in enumerate(steps):
                    if isinstance(release, str):
                        await self.value_of(client, rid, doc, release)
                        release = ()
                    for n, name in enumerate(release):
                        # (they arrive in the order named, well within the 2.5 s that a waiting parser holds an async one back)
                        if n:
                            await asyncio.sleep(0.5)
                        held[name].set()
                    released = time.monotonic()
                    for who, messages in more.items():
                        want.setdefault(who, []).extend(messages)
                    if release and not more:
                        await asyncio.sleep(0.5)  # (what it must not start would show by then)
                    end = time.monotonic() + 20
                    while (now := await said()) != want and time.monotonic() < end:
                        await asyncio.sleep(0.1)
                    self.assertEqual(now, want, f"after {release}")
                    if release == ("async",):
                        # (a parser that waits holds it back for 2.5 s)
                        self.assertGreater(time.monotonic() - released, 2)
                    if i == 0 and beat:
                        # (longer than the 5 s after which the page's own waits give up)
                        await self.value_of(client, rid, doc, """() => { window.gap = 0; let last = Date.now();
                            window.beat = setInterval(() => { gap = Math.max(gap, Date.now() - last); last = Date.now(); }, 50); }""")
                        await asyncio.sleep(beat)
                        self.assertLess(await self.value_of(client, rid, doc, "() => { clearInterval(beat); return gap; }"), 1000)
                await asyncio.sleep(0.5)
                self.assertEqual(await said(), want)
        self.run_async(flow())
        return asked

    # (the orders below are Firefox's for the same pages and the same releases)
    def test_slow_parsed_scripts_do_not_hold_the_page(self):
        """B560: while classic scripts in the page's HTML are fetched, its timers and IndexedDB run; the parser
        waits at a plain one, which holds an async one back for 2.5 s; the deferred ones run after the parse"""
        asked = self.parsed_scripts("/page", ("async", "first", "written", "second", "deferred"), [
            ((), {"page": ["timer loading false", "idb"]}),
            (("async",), {"page": ["async", "async loaded"]}),
            (("second",), {}),
            (("first",), {"page": ["first loading false", "wrote false", "first loaded"]}),
            (("written",), {"page": ["written false false", "second true true false", "inline", "missing failed", "end"]}),
            (("deferred",), {"page": ["deferred interactive", "deferred loaded", "module", "quick", "content loaded", "load"]}),
        ], beat=6)
        for name, count in {"async": 1, "first": 1, "written": 1, "second": 1, "deferred": 1, "quick": 1, "missing": 1, "wrong": 0}.items():
            self.assertEqual(asked.count(f"/s/{name}.js"), count, name)

    def test_slow_parsed_scripts_in_frames(self):
        """B560: the same in a frame of the page's origin and in one of another site"""
        frame = lambda *messages: {"same": list(messages), "cross": list(messages)}
        self.parsed_scripts("/frames", ("async", "second", "deferred"), [
            ((), dict(frame("timer"), page=["end", "content loaded"])),
            (("async", "second"), frame("second false false false", "inline", "async")),
            (("deferred",), dict(frame("deferred interactive", "quick", "content loaded", "load"),
                                 page=["cross loaded", "same loaded", "load"])),
        ])

    def test_held_script_waits_for_loaded_parsed_scripts(self):
        """An async script held back while the parser waits also runs after the next script that blocks the
        parser, when that one has loaded already"""
        frame = lambda *messages: {"same": list(messages), "cross": list(messages)}
        self.parsed_scripts("/ready-frames", ("async", "second"), [
            ((), dict(frame("timer"), page=["end", "content loaded"])),
            (("async", "second"), dict(frame("second false false false", "quick", "inline", "async", "content loaded", "load"),
                                       page=["cross loaded", "same loaded", "load"])),
        ])

    def test_document_opened_while_a_parsed_script_loads(self):
        """B560: document.open while the parser waits for a script: the script and the rest of the document are
        dropped, and the written document's load is the frame's. (Firefox fires DOMContentLoaded twice, for the
        load that was stopped and for the written document: B342)"""
        written = ["written", "written content", "written load"]
        self.parsed_scripts("/opens", ("second",), [
            ((), {"page": ["end", "content loaded", "cross loaded", "same loaded", "load"], "same": written, "cross": written}),
            (("second",), {}),
        ])

    def test_document_opened_while_a_deferred_script_loads(self):
        """B560: the same while the end of the parse waits: only the script that is still loading is dropped.
        (Firefox never fires the load events after that; here they come)"""
        self.parsed_scripts("/opens-deferred", ("deferred",), [
            ((), {"page": ["end", "content loaded", "same loaded", "load"], "same": ["written", "quick", "written content", "written load"]}),
            (("deferred",), {}),
        ])

    def test_slow_parsed_sheets_do_not_hold_the_page(self):
        """B561: while stylesheets in the page's HTML are fetched, its timers and IndexedDB run. The scripts after
        one wait for it, inline ones too; the last one's event comes after the deferred scripts and
        DOMContentLoaded, and load waits for all"""
        asked = self.parsed_scripts("/sheets", ("sheet", "sheet2", "missing", "sheetlast"), [
            ((), {"page": ["timer loading false", "idb"]}),
            (("sheet2",), {"page": ["sheet2 loaded"]}),
            (("sheet",), {"page": ["sheet loaded", "inline 77px 7px"]}),
            (("missing",), {"page": ["missing failed", "quick"]}),
            (("sheetlast",), {"page": ["deferred interactive", "deferred loaded", "content loaded", "sheetlast loaded", "load"]}),
        ], beat=6)
        for name in ("sheet", "sheet2", "missing", "sheetlast"):
            self.assertEqual(asked.count(f"/s/{name}.css"), 1, name)

    def test_changed_parsed_sheet_holds_no_script(self):
        """B561: a link that a script removes or gives another sheet holds the script after it back no more"""
        self.parsed_scripts("/sheets-changed", ("sheet", "sheet2", "sheetlast"), [
            ((), {}),
            ("() => a.remove()", {}),
            ("() => { b.href = '/s/sheetlast.css'; t.style.width = '55px'; }", {"page": ["inline 55px", "content loaded"]}),
            (("sheet", "sheet2"), {}),
            (("sheetlast",), {"page": ["changed loaded", "load"]}),
        ])

    def test_slow_parsed_sheets_in_frames(self):
        """B561: the same in a frame of the page's origin and in one of another site"""
        frame = lambda *messages: {"same": list(messages), "cross": list(messages)}
        self.parsed_scripts("/sheets-frames", ("sheet", "sheetlast"), [
            ((), dict(frame("timer"), page=["end", "content loaded"])),
            (("sheet",), frame("sheet loaded", "inline 77px")),
            (("sheetlast",), dict(frame("deferred interactive", "content loaded", "sheetlast loaded", "load"),
                                  page=["cross loaded", "same loaded", "load"])),
        ])

    def test_sheet_of_other_media_starts_after_the_others(self):
        """B563: a stylesheet whose media does not match, in the page's HTML or inserted, is not asked for while
        another one loads"""
        self.parsed_scripts("/sheets-media", ("sheet", "sheet2", "sheetlast", "sheetparent"), [
            (("sheet2",), {}),
            (("sheet",), {"page": ["sheet loaded", "inline", "content loaded"]}),
            (("sheetparent",), {"page": ["sheetparent loaded", "sheet2 loaded"]}),
            (("sheetlast",), {"page": ["sheetlast loaded", "load"]}),
        ])

    def test_sheet_of_other_media_waits_for_the_preload_scan(self):
        """B563: it also waits for one that the parser has not reached, but not for the script in between"""
        self.parsed_scripts("/sheets-media-scan", ("sheet", "sheet2", "second"), [
            (("sheet2",), {}),
            (("sheet",), {"page": ["sheet2 loaded"]}),
            (("second",), {"page": ["second false false false", "sheet loaded", "end", "content loaded", "load"]}),
        ])

    def test_held_sheet_starts_when_its_media_matches(self):
        """B563: a script that makes its media match starts it at once"""
        self.parsed_scripts("/sheets-media-changed", ("sheet", "sheet2"), [
            ((), {"page": ["content loaded"]}),
            (("sheet2",), {}),
            ("() => { b.media = 'all'; }", {"page": ["sheet2 loaded"]}),
            (("sheet",), {"page": ["sheet loaded", "load"]}),
        ])

    def test_parsed_sheet_holds_the_scripts_of_frames(self):
        """B561: a frame's scripts wait for the stylesheets of the page around it"""
        self.parsed_scripts("/sheets-around", ("sheetparent",), [
            ((), {"page": ["inserted"]}),
            (("sheetparent",), {"page": ["sheet loaded", "inline", "content loaded", "load"], "same": ["frame inline"]}),
        ])

    def test_document_opened_while_a_parsed_sheet_loads(self):
        """B561: document.open while a script waits for a stylesheet: both are dropped, with the rest of the
        document (Firefox fires DOMContentLoaded twice: B342)"""
        written = ["written", "written content", "written load"]
        self.parsed_scripts("/opens-sheet", ("sheet",), [
            ((), {"page": ["end", "content loaded", "cross loaded", "same loaded", "load"], "same": written, "cross": written}),
            (("sheet",), {}),
        ])

    def test_inserted_loads_are_cancelled(self):
        """B561: a navigation of a frame cancels what scripts inserted in its document and the module scripts
        of its text, before the new document has come: an error event at each, in Firefox's order, and none
        runs in the new document. A script that waited for a cancelled one runs in the old document"""
        names = ["slow", "sheet", "module", "dep", "parsed", "ready", "first", "third", "blocking", "next"]
        held = {name: threading.Event() for name in names}
        held["ready"].set()
        page = """<!doctype html><title>inserted loads</title><body><script>
            const logs = { ordered: [], deferred: [], waits: [], inserted: [], nested: [] }, frames = {};
            window.ran = (win, name) => logs[win.name || win.parent.name].push(name + ' ' + win.document.readyState);
            const close = '</scr' + 'ipt>';
            const events = name => ` onload="top.ran(window, '${name} load')" onerror="top.ran(window, '${name} error')"`;
            const ext = (kind, name) => `<script ${kind} src="/s/${name}.js?${kind.replace(/\\W/g, '')}"${events(name)}>${close}`;
            const put = `const put = (tag, name, set) => { const el = Object.assign(document.createElement(tag), set);
              el.onload = () => top.ran(window, name + ' load'); el.onerror = () => top.ran(window, name + ' error');
              document.documentElement.append(el); };`;
            const loads = `<script>${put} put('script', 'slow', { src: '/s/slow.js' }); put('link', 'sheet', { rel: 'stylesheet', href: '/s/sheet.css' });${close}`;
            const make = (name, html) => {
              const f = frames[name] = document.createElement('iframe');
              f.name = name;
              f.srcdoc = html;
              document.body.append(f);
            };
            // (these first: with 6 loads held, a later one waits for its connection)
            make('ordered', `<script>${put} put('script', 'first', { async: false, src: '/s/first.js' }); put('script', 'ready', { async: false, src: '/s/ready.js?o' });${close}`);
            make('deferred', `<script>document.addEventListener('DOMContentLoaded', () => top.ran(window, 'DOMContentLoaded'));${close}` +
              ext('type=module', 'first') + ext('defer', 'ready') + ext('defer', 'third') + ext('type=module', 'ready'));
            // (the parser waits at a script)
            make('waits', `<script>document.addEventListener('DOMContentLoaded', () => top.ran(window, 'DOMContentLoaded'));
              document.addEventListener('readystatechange', () => top.ran(window, 'state'));${close}` + loads + ext('', 'blocking') + ext('defer', 'ready') + ext('', 'ready'));
            make('inserted', loads + `<script>put('script', 'module', { type: 'module', src: '/s/module.js' });
              put('script', 'ordered module', { type: 'module', async: false, src: '/s/module.js?2' });
              put('script', 'inline module', { type: 'module', text: 'import "/s/dep.js"; top.ran(window, "inline module")' });${close}` + ext('type=module async', 'parsed'));
            make('nested', `<iframe></iframe><script>document.querySelector('iframe').srcdoc = ${JSON.stringify(loads).replaceAll('</', '<\\\\/')};${close}`);
            const all = f => Object.keys(logs).map(f);
            const state = () => all(name => [logs[name].join(), frames[name].contentDocument.readyState, !!frames[name].contentDocument.getElementById('next')]);
            </script>"""
        types = {"sheet": ("text/css", "i { width: 50px }"), "next": ("text/html", "<i id=next></i>")}
        self.held_page(page, held.get, lambda name: types.get(name) or ("text/javascript", f"top.ran(window, '{name}');"))

        async def flow():
            async with self.client() as client:
                rid, doc, until = await self.page_state(client)
                await until([["", state, False] for state in ("interactive", "interactive", "loading", "interactive", "interactive")])
                await asyncio.sleep(0.7)  # (the answers that are there have come)
                await until([["", state, False] for state in ("interactive", "interactive", "loading", "interactive", "interactive")])
                await self.value_of(client, rid, doc, "() => { for (const name in frames) { frames[name].removeAttribute('srcdoc'); frames[name].src = '/s/next.html?' + name; } }")
                errors = lambda *names: ",".join(f"{name} error complete" for name in names)
                want = [
                    errors("first") + ",ready complete,ready load complete",
                    "first error interactive,ready interactive,ready load interactive,third error interactive,"
                    "ready interactive,ready load interactive,DOMContentLoaded interactive",
                    "state interactive,state complete,DOMContentLoaded complete," + errors("sheet"),
                    errors("slow", "sheet", "module", "inline module", "parsed", "ordered module"),
                    errors("slow", "sheet"),
                ]
                await until([[log, "complete", False] for log in want])
                for name in names[:-1]:
                    held[name].set()
                await asyncio.sleep(0.5)
                await until([[log, "complete", False] for log in want])
                held["next"].set()
                await until([[log, "complete", True] for log in want])
        self.run_async(flow())

    def test_other_loads_are_cancelled(self):
        """B562: a navigation of a frame also cancels the images, import()s, XMLHttpRequests, fetch()es and
        preload links of its document, with Firefox's events, all in the old document. A removed frame's
        document becomes complete within remove(), and nothing it loaded tells its scripts any more"""
        names = ["image", "import", "xhr", "fetch", "preload", "blocking", "next"]
        held = {name: threading.Event() for name in names}
        page = """<!doctype html><title>other loads</title><body><script>
            const logs = { all: [], nested: [], removed: [], waits: [], around: [] }, frames = {};
            window.ran = (win, name) => logs[win.name || win.parent.name].push(name + ' ' + win.document.readyState);
            const close = '</scr' + 'ipt>';
            const events = `<script>document.addEventListener('readystatechange', () => top.ran(window, 'state'));
              addEventListener('load', () => top.ran(window, 'load'));${close}`;
            const loads = `<script>const tell = (o, name, types) => { for (const t of types) o.addEventListener(t, () => top.ran(window, name + ' ' + t)); return o; };
              const both = ['load', 'error'];
              window.image = tell(new Image(), 'image', both); image.src = '/s/image.gif';
              import('/s/import.js').then(() => top.ran(window, 'import resolved'), e => top.ran(window, 'import ' + e.name));
              window.x = tell(new XMLHttpRequest(), 'xhr', ['load', 'error', 'abort', 'loadend']); x.open('GET', '/s/xhr.txt'); x.send();
              fetch('/s/fetch.txt').then(() => top.ran(window, 'fetch resolved'), e => top.ran(window, 'fetch ' + e.name));
              document.head.append(tell(Object.assign(document.createElement('link'), { rel: 'preload', as: 'script', href: '/s/preload.js' }), 'preload', both));${close}`;
            const make = (name, html) => {
              const f = frames[name] = document.createElement('iframe');
              f.name = name;
              f.srcdoc = html;
              document.body.append(f);
            };
            const inner = html => `<iframe></iframe><script>document.querySelector('iframe').srcdoc = ${JSON.stringify(html).replaceAll('</', '<\\\\/')};${close}`;
            make('all', loads);
            make('nested', inner(loads));
            make('removed', events + loads);
            make('waits', events + `<script src="/s/blocking.js">${close}`);
            make('around', events + inner(loads));
            // (removed by its own script, before its load events are due: the page's load must not wait for it)
            const own = document.body.appendChild(document.createElement('iframe'));
            own.srcdoc = `<script>parent.own.remove();${close}`;
            window.own = own;
            const docs = Object.keys(logs).map(name => () => frames[name].contentDocument);
            const state = () => [Object.values(logs).map(log => log.join()), docs.map(doc => { const d = doc(); return d && d.readyState + (d.getElementById('next') ? ' next' : ''); })];
            const act = () => {
              for (const name of ['removed', 'waits', 'around']) { frames[name].remove(); logs[name].push('removed'); }
              for (const name of ['all', 'nested']) { frames[name].removeAttribute('srcdoc'); frames[name].src = '/s/next.html?' + name; }
            };
            </script>"""
        types = {"next": ("text/html", "<i id=next></i>"), "image": ("image/gif", "GIF89a\x01\0\x01\0\0\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;")}
        self.held_page(page, held.get, lambda name: types.get(name) or ("text/javascript", f"top.ran(window, '{name}');"))

        async def flow():
            async with self.client() as client:
                rid, doc, until = await self.page_state(client)
                await until([["", "", "state interactive", "", "state interactive"], ["interactive", "interactive", "interactive", "loading", "interactive"]])
                await self.value_of(client, rid, doc, "() => act()")
                # (the XMLHttpRequest of a frame in the navigated one gets an abort event too)
                want = ["xhr loadend complete,import TypeError complete,fetch TypeError complete,preload error complete",
                        "xhr abort complete,xhr loadend complete,import TypeError complete,fetch TypeError complete,preload error complete",
                        "state interactive,state complete,removed",
                        "state interactive,state complete,removed",
                        "state interactive,state complete,load complete,removed"]

                async def until_same(states):
                    # (the events of different loads come in no fixed order in Firefox)
                    end = time.monotonic() + 20
                    while True:
                        logs, now = await self.value_of(client, rid, doc, "() => state()")
                        same = [sorted(log.split(",")) for log in logs[:2]] == [sorted(log.split(",")) for log in want[:2]] and logs[2:] == want[2:]
                        if same and now == states or time.monotonic() > end:
                            self.assertEqual((sorted(logs[0].split(",")), sorted(logs[1].split(",")), logs[2:], now),
                                             (sorted(want[0].split(",")), sorted(want[1].split(",")), want[2:], states))
                            return
                        await asyncio.sleep(0.1)
                await until_same(["complete", "complete", None, None, None])
                self.assertTrue(await self.value_of(client, rid, doc, "() => frames.all.contentWindow.image.complete"))
                for name in names[:-1]:
                    held[name].set()
                await asyncio.sleep(0.5)
                await until_same(["complete", "complete", None, None, None])
                held["next"].set()
                # (the old documents are complete too: " next" tells the new ones from them)
                await until_same(["complete next", "complete next", None, None, None])
                self.assertEqual(await self.value_of(client, rid, doc, "() => [own.isConnected, document.readyState]"), [False, "complete"])
        self.run_async(flow())

    def test_document_open_ends_other_loads(self):
        """B565: document.open ends the images, import()s, XMLHttpRequests and fetch()es of a frame's document
        that is still in its own load (own), or whose frame is navigated (moved: before the loads' answers,
        flight: before the loads start). Those of a document past its load event (late) or written go on,
        and the images and import()s hold back the load event of what the page writes (B688)"""
        names = ["image", "import", "xhr", "fetch", "next"]
        held = {name: threading.Event() for name in names}
        page = """<!doctype html><title>opened loads</title><body><script>
            const logs = { own: [], late: [], written: [], moved: [], flight: [] }, frames = {};
            window.ran = (win, name) => logs[win.name].push(name);
            const close = '</scr' + 'ipt>';
            const script = name => `<script>const tell = (o, name, types) => { for (const t of types) o.addEventListener(t, () => top.ran(window, name + ' ' + t)); return o; };
              window.start = () => {
                window.image = tell(new Image(), 'image', ['load', 'error']); image.src = '/s/image.gif?${name}';
                import('/s/import.js?${name}').then(() => top.ran(window, 'import resolved, ' + document.readyState), e => top.ran(window, 'import ' + e.name));
                window.x = tell(new XMLHttpRequest(), 'xhr', ['load', 'error', 'abort', 'loadend']); x.open('GET', '/s/xhr.txt?${name}'); x.send();
                fetch('/s/fetch.txt?${name}').then(() => top.ran(window, 'fetch resolved'), e => top.ran(window, 'fetch ' + e.name));
              };${close}`;
            const now = `<script>start();${close}`;
            for (const name in logs) {
              const f = frames[name] = document.createElement('iframe');
              f.name = name;
              if (name === 'own') f.srcdoc = script(name) + now;
              else if (name !== 'written') f.srcdoc = script(name);
              document.body.append(f);
            }
            const write = (name, html) => { const d = frames[name].contentDocument; d.open(); d.write(html); d.close(); };
            write('written', script('written') + now);
            const go = name => { frames[name].contentWindow.location.href = '/s/next.html?' + name; };
            const state = () => Object.keys(logs).map(name => { const d = frames[name].contentDocument; return d.readyState + (d.getElementById('text') ? ' text' : ''); });
            const act = () => {
              for (const name of ['late', 'moved']) frames[name].contentWindow.start();
              go('flight');
            };
            const open = () => {
              frames.flight.contentWindow.start();
              go('moved');
              for (const name in logs) write(name, '<i id=text></i>');
            };
            </script>"""
        types = {"next": ("text/html", "<i id=next></i>"), "image": ("image/gif", "GIF89a\x01\0\x01\0\0\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;")}
        self.held_page(page, held.get, lambda name: types.get(name) or ("text/javascript", ""))
        ended = ["fetch TypeError", "import TypeError", "xhr loadend"]
        went_on = ["fetch resolved", "image load", "import resolved, complete", "xhr load", "xhr loadend"]

        async def flow():
            async with self.client() as client:
                rid, doc, until = await self.page_state(client)

                async def logged(want):
                    end = time.monotonic() + 20
                    while True:
                        # (the events of different loads come in no fixed order in Firefox)
                        logs = await self.value_of(client, rid, doc, "() => Object.values(logs).map(log => [...log].sort())")
                        if logs == want or time.monotonic() > end:
                            self.assertEqual(logs, want)
                            return
                        await asyncio.sleep(0.1)
                await until(["interactive", "complete", "interactive", "complete", "complete"])
                await self.value_of(client, rid, doc, "() => act()")
                await asyncio.sleep(0.5)
                await self.value_of(client, rid, doc, "() => open()")
                aborted = sorted([*ended, "xhr abort"])
                await logged([aborted, [], [], ended, aborted])
                self.assertEqual(await self.value_of(client, rid, doc, "() => ['own', 'late', 'written', 'moved', 'flight'].map(name => frames[name].contentWindow.image.complete)"),
                                 [True, False, False, True, True])
                # (an XMLHttpRequest and a fetch() hold no load event back)
                states = ["complete text", "interactive text", "interactive text", "complete text", "complete text"]
                await until(states)
                for name, event in held.items():
                    if name != "import":
                        event.set()
                waits = [line for line in went_on if not line.startswith("import")]
                await logged([aborted, waits, waits, ended, aborted])
                await until(states)
                # (the import() resolves after the load event, as Firefox's does)
                held["import"].set()
                await logged([aborted, went_on, went_on, ended, aborted])
                await until(["complete text"] * 5)
        self.run_async(flow())

    def test_frame_replacement(self):
        """A cross-origin child frame navigated by its parent: a new document, the old one stale, one frame"""
        self.start(self.base + "app.html")

        async def flow():
            async with self.client() as client:
                rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
                frames = await self.frames(client, rid)
                doc = frames["main"]["document_id"]
                kid = next(f for f in frames if f != "main")
                kid_doc = frames[kid]["document_id"]
                # an operation still awaiting in the old document ends with it
                waiting = asyncio.ensure_future(self.call(client, "page.evaluate", runtime_id=rid, frame_id=kid, document_id=kid_doc,
                                                          operation_id=self.op(), script="() => new Promise(() => {})", timeout_ms=30000))
                await asyncio.sleep(0.5)
                await self.value_of(client, rid, doc, f"() => {{ document.getElementById('kid').src = 'http://127.0.0.1:{self.site.server_port}/kid2.html'; }}")
                end = time.monotonic() + 20
                while True:
                    frames = await self.frames(client, rid)
                    fresh = [f for f in frames.values() if f["url"].endswith("/kid2.html") and f["ready"]]
                    if fresh or time.monotonic() > end:
                        break
                    await asyncio.sleep(0.2)
                self.assertTrue(fresh, frames)
                pending, error = await asyncio.wait_for(waiting, 10)
                self.assertEqual((error, pending["error"]["code"]), (True, "document_changed"), pending)
                self.assertEqual(await self.value_of(client, rid, fresh[0]["document_id"], "() => window.kidMark", frame=fresh[0]["frame_id"]), "kid2")
                await asyncio.sleep(2)
                old, error = await self.call(client, "page.evaluate", runtime_id=rid, frame_id=kid, document_id=kid_doc,
                                             operation_id=self.op(), script="() => window.kidMark")
                frames = await self.frames(client, rid)
                children = [f for f in frames.values() if f["frame_id"] != "main"]
                print(f"\nFRAME-REPLACEMENT old document answered {old}; child frames listed {[(f['frame_id'], f['url']) for f in children]}",
                      file=sys.stderr)
                self.assertTrue(error, old)
                self.assertIn(old["error"]["code"], ("stale_document", "frame_not_found"), old)
                self.assertEqual(len(children), 1, frames)
                # and its runtime process ended (realsite's arguments name the frame's URL)
                old_url = f"127.0.0.1:{self.site.server_port}/kid.html"
                left = []
                for pid in filter(str.isdigit, os.listdir("/proc")):
                    try:
                        with open(f"/proc/{pid}/cmdline", "rb") as f:
                            if old_url.encode() in f.read():
                                left.append(pid)
                    except OSError:
                        pass
                self.assertEqual(left, [])
        self.run_async(flow())

    def test_legacy_clients(self):
        """SDK 2.3.0 legacy mode (2025-11-25 handshake) and, with MCP_LEGACY_PYTHON, an mcp 1.x client"""
        self.start(self.base + "app.html")

        async def flow():
            async with self.client("legacy") as client:
                runtime = (await self.ok(client, "runtime.list"))["runtimes"][0]
                doc = (await self.frames(client, runtime["runtime_id"], 1))["main"]["document_id"]
                await self.ok(client, "page.click", runtime_id=runtime["runtime_id"], document_id=doc, operation_id="legacy-click",
                              target={"selector": "#go"})
                out = await self.value_of(client, runtime["runtime_id"], doc, "() => appState.clicks")
                self.assertEqual(out, 1)
                return runtime["runtime_id"], doc
        rid, doc = self.run_async(flow())
        legacy = os.environ.get("MCP_LEGACY_PYTHON")
        if not legacy:
            return
        script = textwrap.dedent("""
            import asyncio, json, sys
            from mcp import ClientSession
            from mcp.client.streamable_http import streamablehttp_client
            async def main(url, token, rid, doc):
                async with streamablehttp_client(url, headers={"Authorization": "Bearer " + token}) as (r, w, _):
                    async with ClientSession(r, w) as s:
                        init = await s.initialize()
                        names = sorted(t.name for t in (await s.list_tools()).tools)
                        out = await s.call_tool("page.evaluate", {"runtime_id": rid, "document_id": doc, "operation_id": "old-sdk",
                                                                 "script": "() => ({clicks: appState.clicks, title: document.title})"})
                        print(json.dumps({"version": init.protocolVersion, "tools": len(names), "error": out.isError,
                                          "result": out.structuredContent}))
            asyncio.run(main(*sys.argv[1:]))
        """)
        done = subprocess.run([legacy, "-c", script, self.endpoint, self.token, rid, doc], capture_output=True, text=True, timeout=120)
        self.assertEqual(done.returncode, 0, done.stderr[-2000:])
        out = json.loads(done.stdout.strip().splitlines()[-1])
        self.assertEqual((out["version"], out["tools"], out["error"]), ("2025-11-25", 13, False), out)
        self.assertEqual(out["result"]["result"]["value"], {"clicks": 1, "title": "app"})


@unittest.skipUnless(os.environ.get("VIEWER_BROWSER") == "1", "set VIEWER_BROWSER=1 with FIREFOX_BIN and Marionette to drive Firefox")
class Viewer(Service):
    """A person in a real viewer tab and an MCP client on the same page; the tab is closed and replaced"""

    def test_tab_replacement_and_shared_control(self):
        from marionette_driver.marionette import Marionette
        sys.path.insert(0, str(HERE))
        import firefox_exit
        self.start()

        async def open_page():
            async with self.client() as client:
                return await self.ok(client, "runtime.open", url=self.base + "app.html", operation_id=self.op())

        opened = self.run_async(open_page())
        viewer_url = opened["viewer_url"]
        browser = Marionette(bin=os.environ["FIREFOX_BIN"], prefs={"marionette.allowSystemAccess": True,
            "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False})
        browser.start_session()

        def connected():
            return browser.execute_script('const s = document.getElementById("status"); return !!s && s.textContent.startsWith("Connected")')

        def in_page(script):
            browser.switch_to_frame(browser.find_element("id", "page"))
            try:
                return browser.execute_script(script)
            finally:
                browser.switch_to_frame()

        def runtime():
            return self.run_async(self._list())["runtimes"][0]

        try:
            browser.set_context("content")
            first = runtime()
            rid, pid = first["runtime_id"], first["pid"]
            doc = self.run_async(self._doc(rid))
            browser.navigate(viewer_url)
            wait_for(connected, what="viewer connected")
            wait_for(lambda: runtime()["renderer"]["attached"], what="renderer attached")
            # MCP leaves page state, a person types in the tab, MCP types after it: one value, no takeover
            self.run_async(self._eval(rid, doc, "() => { window.marker = 42; }"))
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "q").send_keys("hu")
            browser.switch_to_frame()
            wait_for(lambda: self.run_async(self._eval(rid, doc, "() => document.getElementById('q').value")) == "hu",
                     what="the person's typing in the runtime")
            self.run_async(self._act("page.type", rid, doc, target={"selector": "#q"}, text="mc"))
            wait_for(lambda: in_page('return document.getElementById("q").value') == "humc", what="MCP typing shown in the tab")
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "q").send_keys("!")
            browser.switch_to_frame()
            wait_for(lambda: self.run_async(self._eval(rid, doc, "() => document.getElementById('q').value")) == "humc!",
                     what="merged value")
            self.assertTrue(runtime()["renderer"]["attached"])

            # the tab is closed (not reloaded): the runtime and MCP go on without any renderer
            spare = browser.open(type="tab")["handle"]
            browser.close()
            browser.switch_to_window(spare)
            wait_for(lambda: not runtime()["renderer"]["attached"], what="renderer detached after the tab closed")
            observe = self._eval_task(rid, doc, """() => new Promise(resolve => new MutationObserver((r, mo) => {
                mo.disconnect(); resolve(document.querySelectorAll('#list li').length); }).observe(document.getElementById('list'), {childList: true}))""")
            self.run_async(self._act("page.click", rid, doc, target={"selector": "#go"}))
            wait_for(lambda: self.run_async(self._eval(rid, doc, "() => document.querySelectorAll('#list li').length")) == 1,
                     what="detached click's item")
            self.assertEqual(observe.result(timeout=30), 1)
            # a new tab on the same viewer URL: same runtime, same document, the page's JS state kept
            tab = browser.open(type="tab", focus=True)["handle"]
            browser.switch_to_window(tab)
            browser.navigate(viewer_url)
            wait_for(connected, what="new tab connected")
            now = runtime()
            self.assertEqual((now["runtime_id"], now["pid"], now["renderer"]["attached"]), (rid, pid, True))
            self.assertEqual(self.run_async(self._doc(rid)), doc)
            self.assertEqual(self.run_async(self._eval(rid, doc, "() => [window.marker, appState.clicks]")), [42, 1])
            wait_for(lambda: in_page('return [document.getElementById("q").value, document.querySelectorAll("#list li").length]') == ["humc!", 1],
                     what="the new tab showing the kept state")
            # MCP waits on an observer; the person's click in the new tab resolves it
            observe = self._eval_task(rid, doc, """() => new Promise(resolve => new MutationObserver((r, mo) => {
                mo.disconnect(); resolve(document.querySelector('#list').lastChild.textContent); }).observe(document.getElementById('list'), {childList: true}))""")
            time.sleep(0.5)
            browser.switch_to_frame(browser.find_element("id", "page"))
            browser.find_element("id", "go").click()
            browser.switch_to_frame()
            self.assertEqual(observe.result(timeout=30), "item 2")
            self.assertTrue(runtime()["renderer"]["attached"])
        finally:
            firefox_exit.close(browser)

    # synchronous helpers (each its own client: a person's tab and MCP calls interleave)
    async def _list(self):
        async with self.client() as client:
            return await self.ok(client, "runtime.list")

    async def _doc(self, rid):
        async with self.client() as client:
            return (await self.frames(client, rid, 1))["main"]["document_id"]

    async def _eval(self, rid, doc, script):
        async with self.client() as client:
            out, error = await self.call(client, "page.evaluate", runtime_id=rid, document_id=doc, operation_id=self.op("b"), script=script)
            self.assertFalse(error, out)
            return out["result"].get("value")

    async def _act(self, tool, rid, doc, **args):
        async with self.client() as client:
            return await self.ok(client, tool, runtime_id=rid, document_id=doc, operation_id=self.op("a"), **args)

    def _eval_task(self, rid, doc, script):
        """An evaluation running on its own thread; .result() waits for its value"""
        import concurrent.futures
        pool = concurrent.futures.ThreadPoolExecutor(1)
        future = pool.submit(lambda: self.run_async(self._evaluate_waiting(rid, doc, script)))
        pool.shutdown(wait=False)
        time.sleep(0.5)
        return future

    async def _evaluate_waiting(self, rid, doc, script):
        async with self.client() as client:
            out, error = await self.call(client, "page.evaluate", runtime_id=rid, document_id=doc, operation_id=self.op("w"), script=script,
                                         timeout_ms=30000)
            self.assertFalse(error, out)
            return out["result"]["value"]


@unittest.skipUnless(os.environ.get("MCP_LIVE") == "1", "set MCP_LIVE=1 for the live Wikipedia smoke (network)")
class Live(Service):
    """Supplementary: search Wikipedia and follow a result. A network or site refusal is a skip, not a runtime failure."""

    def test_wikipedia_search(self):
        try:
            socket.create_connection(("en.wikipedia.org", 443), timeout=10).close()
        except OSError as e:
            self.skipTest(f"network: cannot reach en.wikipedia.org ({e})")
        self.start()

        async def flow():
            async with self.client() as client:
                out, error = await self.call(client, "runtime.open", url="https://en.wikipedia.org/wiki/Main_Page", operation_id="live-open")
                if error:
                    code = out["error"]["code"]
                    if code in ("navigation_failed",):
                        self.skipTest(f"network/site: {out['error']}")
                    self.fail(f"runtime failure opening Wikipedia: {out}")
                rid = out["runtime_id"]
                doc = next(f for f in out["frames"] if f["frame_id"] == "main")["document_id"]
                # the page has more than one search field (header and a hidden one); take the first shown
                field = await self.value_of(client, rid, doc, """(a, context) => {
                    const f = Array.from(document.querySelectorAll('input[name=search]')).find(e => e.getClientRects().length);
                    return f ? context.ref(f) : null; }""")
                self.assertIsNotNone(field, "no visible search field on the Main Page")
                status = await self.value_of(client, rid, doc, "() => document.title")
                self.assertIn("Wikipedia", status)
                text = "Ada Lovelace"
                outcome, error = await self.call(client, "page.type", runtime_id=rid, document_id=doc, operation_id="live-type",
                                                 target={"node_ref": field}, text=text)
                if error and outcome["error"]["code"] == "focus_lost":
                    # Wikipedia's search app replaces the field with its own input once it loads, carrying the
                    # value and the focus over; when that lands mid-typing, page.type stops (focus_lost) and a
                    # client types the rest into the field that has the focus now, as a person's keys would go
                    focused = await self.value_of(client, rid, doc, """(a, context) => {
                        const f = document.activeElement;
                        return f && f.localName === 'input' && a.text.startsWith(f.value) ? {ref: context.ref(f), value: f.value} : null; }""",
                        args={"text": text})
                    if not focused:
                        self.fail(f"focus_lost without a search field holding the typed prefix: {outcome}")
                    print(f"\nLIVE: the search field was replaced after {focused['value']!r}; typing the rest into the new one", file=sys.stderr)
                    field = focused["ref"]
                    if len(focused["value"]) < len(text):
                        outcome, error = await self.call(client, "page.type", runtime_id=rid, document_id=doc, operation_id="live-type-rest",
                                                         target={"node_ref": field}, text=text[len(focused["value"]):])
                if error:
                    self.fail(f"runtime failure typing the search: {outcome}")
                outcome, error = await self.call(client, "page.key", runtime_id=rid, document_id=doc, operation_id="live-enter", key="Enter")  # (to the focused field: it may have been replaced again)
                if error:
                    self.fail(f"runtime failure pressing Enter: {outcome}")
                # the submitted search navigates; wait for the new document
                end = time.monotonic() + 60
                while time.monotonic() < end:
                    info = await self.ok(client, "page.info", runtime_id=rid)
                    main = next(f for f in info["frames"] if f["frame_id"] == "main")
                    if main["document_id"] != doc and main.get("state", {}).get("title"):
                        break
                    await asyncio.sleep(0.5)
                else:
                    self.fail(f"the search did not navigate: {info}")
                title = await self.value_of(client, rid, main["document_id"], "() => document.title")
                if "Ada Lovelace" not in title:
                    diags = await self.ok(client, "page.diagnostics", runtime_id=rid)
                    failed = [e for e in diags["entries"] if e["kind"] == "request_failed" and e.get("resource") == "document"]
                    if failed:
                        self.skipTest(f"network/site refused the search: {failed}")
                    self.fail(f"unexpected page after the search: {title!r}")
                print(f"\nLIVE: search reached {title!r}", file=sys.stderr)
                await self.ok(client, "runtime.close", runtime_id=rid, operation_id="live-close")
        self.run_async(flow())


if __name__ == "__main__":
    unittest.main()
