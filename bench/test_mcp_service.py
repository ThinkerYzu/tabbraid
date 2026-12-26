"""MCP endpoint checks (bench/mcp_service.py), with the official SDK's own clients over real HTTP:

    <python with tools/requirements-mcp.txt> bench/test_mcp_service.py

The driver runs in MCP mode (VIEWER_MCP) with the real runtime on local fixtures. Clients: the
pinned SDK's Client in its default mode (MCP 2026-07-28) and in legacy mode (the 2025-11-25
initialize handshake and sessions), and raw HTTP for what clients do not send: wrong credentials,
hosts, origins, sizes and versions, and requests dropped mid-call. MCP_LEGACY_PYTHON, when set, is a
Python with an older SDK release (mcp 1.x) whose client must work too.
"""
import asyncio
import fcntl
import functools
import http.server
import json
import os
from pathlib import Path
import selectors
import signal
import socket
import subprocess
import sys
import tempfile
import textwrap
import threading
import time
import unittest
from urllib.error import HTTPError
from urllib.request import Request, urlopen

import httpx2
from mcp import Client
from mcp.client.streamable_http import streamable_http_client

import runtime_control
import test_runtime_control

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
TOOLS = {"runtime.list", "runtime.open", "runtime.close", "page.info", "page.read", "page.evaluate", "page.click", "page.type", "page.key",
         "page.scroll", "page.set_files", "page.navigate", "page.diagnostics", "page.clear_history", "operation.status", "operation.cancel"}
MODERN = {"Accept": "application/json, text/event-stream", "Content-Type": "application/json", "MCP-Protocol-Version": "2026-07-28"}


class Driver(unittest.TestCase):
    """The driver in MCP mode on local fixtures, and SDK clients for it."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="mrt-mcp-")
        self.root = Path(self.tmp.name)
        site = self.root / "site"
        site.mkdir()

        class Quiet(http.server.SimpleHTTPRequestHandler):
            def log_message(self, *args):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(site)))
        for name, text in test_runtime_control.FIXTURES.items():
            (site / name).write_text(text.replace("@PORT@", str(self.server.server_port)))
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.base = f"http://localhost:{self.server.server_port}/"
        self.proc = None
        self.counter = 0

    def start(self, url=None, **extra):
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(("MRT_", "API_", "REALSITE", "REPLAY", "BRIDGE_", "MINI_", "VIEWER_"))
               and k not in ("ONLY", "EXTRA_SITES", "NO_FIREFOX", "INTERACTIVE", "INTERACTIVE_S", "RENDER", "HEAP_SCAN", "DISPLAY", "WAYLAND_DISPLAY")}
        for key in ("REALSITE_BIN", "API_BIN"):
            if os.environ.get(key):
                env[key] = os.environ[key]
        env.update(VIEWER_HTTP="127.0.0.1:0", VIEWER_MCP=str(self.root / "token"), FIREFOX_BIN="/nonexistent/firefox",
                   REALSITES_PROFILE=str(self.root / "profile"), MINI_OUT=str(self.root / "result.json"),
                   MINI_DIR=str(self.root / "logs"), MRT_CONSOLE_DIR=str(self.root / "console"), **extra)
        if url:
            env.update(ONLY="page", EXTRA_SITES=json.dumps({"page": url}))
        self.stderr = open(self.root / "driver.log", "w")
        self.proc = subprocess.Popen([sys.executable, str(HERE / "mini_realsites.py")], env=env,
                                     stdout=subprocess.PIPE, stderr=self.stderr, text=True)
        selector = selectors.DefaultSelector()
        selector.register(self.proc.stdout, selectors.EVENT_READ)
        try:
            self.assertTrue(selector.select(30), "service did not start")
            line = self.proc.stdout.readline()
            self.assertTrue(line.startswith("VIEWER_URL "), line + (self.root / "driver.log").read_text())
            mcp_line = self.proc.stdout.readline()
        finally:
            selector.close()
        self.viewer_url = line.split()[1]
        self.origin = self.viewer_url.split("/?")[0]
        self.viewer_token = self.viewer_url.split("token=")[1]
        self.assertEqual(mcp_line.split()[:2], ["MCP", self.origin + "/mcp"])
        self.endpoint = self.origin + "/mcp"
        self.assertEqual(os.stat(self.root / "token").st_mode & 0o777, 0o600)
        self.token = (self.root / "token").read_text().strip()
        self.assertNotIn(self.token, self.viewer_url)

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
            self.stderr.close()
        self.server.shutdown()
        self.server.server_close()
        self.tmp.cleanup()

    # ---- clients ----

    def client(self, mode="auto", token=None):
        http = httpx2.AsyncClient(headers={"Authorization": "Bearer " + (token or self.token)}, timeout=httpx2.Timeout(120))
        return Client(streamable_http_client(self.endpoint, http_client=http), mode=mode, raise_exceptions=True)

    def run_async(self, coro, timeout=180):
        return asyncio.run(asyncio.wait_for(coro, timeout))

    def op(self, prefix="op"):
        self.counter += 1
        return f"{prefix}-{self.counter}"

    @staticmethod
    async def call(client, tool, **args):
        """A tool call's (structured content, is_error)"""
        out = await client.call_tool(tool, args)
        if not out.is_error:
            # (the JSON text fallback says the same)
            assert json.loads(out.content[0].text) == out.structured_content, out
        return out.structured_content, out.is_error

    async def ok(self, client, tool, **args):
        value, error = await self.call(client, tool, **args)
        self.assertFalse(error, value)
        return value

    async def read(self, client, **args):
        """One answer of page.read, made again while the call's time limit cut it short, as
        test_runtime_control.Read.read does and explains"""
        for _ in range(5):
            out = await self.ok(client, "page.read", **args)
            if not test_runtime_control.Read.cut_by_time(out, args.get("max_chars", runtime_control.READ_CHARS)):
                break
        return out

    async def fails(self, client, tool, code, **args):
        value, error = await self.call(client, tool, **args)
        self.assertTrue(error, value)
        self.assertEqual(value["error"]["code"], code, value)
        self.assertEqual(set(value["error"]), {"code", "message", "phase", "execution_state"})
        return value

    async def open(self, client, page="second.html"):
        info = await self.ok(client, "runtime.open", url=self.base + page, operation_id=self.op("open"))
        main = next(f for f in info["frames"] if f["frame_id"] == "main")
        return info, main["document_id"]

    async def started(self, client):
        """page.info of the runtime start(url) opened, once its page is ready. The service answers
        before it starts that runtime: until then the state is "starting" and `frames` may be empty."""
        end = time.monotonic() + 30
        while True:
            listed = await self.ok(client, "runtime.list")
            if listed["runtimes"] and listed["runtimes"][0]["state"] == "ready":
                break
            self.assertLess(time.monotonic(), end, f"the page did not become ready: {listed}")
            await asyncio.sleep(0.05)
        self.assertEqual(len(listed["runtimes"]), 1)
        return await self.ok(client, "page.info", runtime_id=listed["runtimes"][0]["runtime_id"])

    async def evaluate(self, client, info, doc, script, **kw):
        return await self.call(client, "page.evaluate", runtime_id=info["runtime_id"], document_id=doc,
                               operation_id=kw.pop("operation_id", None) or self.op("eval"), script=script, **kw)

    def raw(self, body, headers=None, path="/mcp", method="POST"):
        """A raw HTTP request to the endpoint: (status, headers, body bytes)"""
        data = json.dumps(body).encode() if isinstance(body, (dict, list)) else body
        headers = {"Authorization": "Bearer " + self.token, **MODERN, **(headers or {})}
        req = Request(self.origin + path, data=data, method=method, headers={k: v for k, v in headers.items() if v is not None})
        try:
            with urlopen(req, timeout=60) as response:
                return response.status, dict(response.headers), response.read()
        except HTTPError as e:
            with e:
                return e.code, dict(e.headers), e.read()

    @staticmethod
    def rpc(method, params=None, ident=1):
        meta = {"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientInfo": {"name": "raw", "version": "1"},
                "io.modelcontextprotocol/clientCapabilities": {}}
        return {"jsonrpc": "2.0", "id": ident, "method": method, "params": dict(params or {}, _meta=meta)}


class Endpoint(Driver):
    def test_discovery_values_and_errors(self):
        """2026-07-28 client: tools with schemas, lifecycle, structured values and errors"""
        self.start()

        async def flow():
            async with self.client() as client:
                self.assertEqual(client.protocol_version, "2026-07-28")
                tools = {t.name: t for t in (await client.list_tools()).tools}
                self.assertEqual(set(tools), TOOLS)
                for tool in tools.values():
                    self.assertEqual(tool.input_schema["type"], "object", tool.name)
                    self.assertEqual(tool.output_schema["type"], "object", tool.name)
                self.assertTrue(tools["page.evaluate"].annotations.destructive_hint)
                self.assertTrue(tools["runtime.list"].annotations.read_only_hint)
                self.assertEqual(await self.ok(client, "runtime.list"), {"runtimes": []})

                info, doc = await self.open(client, "main.html")
                self.assertIn("viewer_url", info)
                self.assertEqual(info["renderer"], {"attached": False})
                # values
                value = await self.ok(client, "page.evaluate", runtime_id=info["runtime_id"], document_id=doc, operation_id="v1",
                                      script="({a}) => ({title: document.title, a, list: [1, null, true, 'x'], neg: -0})",
                                      args={"a": {"deep": [1, 2]}})
                self.assertEqual(value["result"], {"kind": "value", "value": {"title": "main", "a": {"deep": [1, 2]},
                                                                               "list": [1, None, True, "x"], "neg": 0}})
                self.assertEqual((value["operation_id"], value["runtime_id"], value["frame_id"], value["document_id"], value["state"]),
                                 ("v1", info["runtime_id"], "main", doc, "done"))
                self.assertEqual((await self.evaluate(client, info, doc, "() => undefined"))[0]["result"], {"kind": "undefined"})
                self.assertEqual((await self.evaluate(client, info, doc, "() => null"))[0]["result"], {"kind": "value", "value": None})
                out, _ = await self.evaluate(client, info, doc, "() => new Promise(r => setTimeout(() => r('later'), 300))")
                self.assertEqual(out["result"]["value"], "later")
                # a repeated id with the same arguments is the same operation; other arguments fail
                again = await self.ok(client, "page.evaluate", runtime_id=info["runtime_id"], document_id=doc, operation_id="v1",
                                      script="({a}) => ({title: document.title, a, list: [1, null, true, 'x'], neg: -0})",
                                      args={"a": {"deep": [1, 2]}})
                self.assertEqual(again["sequence"], value["sequence"])
                await self.fails(client, "page.evaluate", "operation_conflict", runtime_id=info["runtime_id"], document_id=doc,
                                 operation_id="v1", script="() => 2")
                # errors are tool errors with a structured error, never values
                err = await self.fails(client, "page.evaluate", "script_error", runtime_id=info["runtime_id"], document_id=doc,
                                       operation_id=self.op(), script="() => { throw new Error('boom') }")
                self.assertEqual((err["error"]["phase"], err["error"]["execution_state"]), ("execution", "started"))
                self.assertIn("boom", err["error"]["message"])
                self.assertEqual(err["document_id"], doc)
                err = await self.fails(client, "page.evaluate", "script_error", runtime_id=info["runtime_id"], document_id=doc,
                                       operation_id=self.op(), script="() => {")
                self.assertEqual((err["error"]["phase"], err["error"]["execution_state"]), ("compile", "not_started"))
                await self.fails(client, "page.evaluate", "script_error", runtime_id=info["runtime_id"], document_id=doc,
                                 operation_id=self.op(), script="() => Promise.reject(new Error('no'))")
                await self.fails(client, "page.evaluate", "unsupported_value", runtime_id=info["runtime_id"], document_id=doc,
                                 operation_id=self.op(), script="() => document.body")
                await self.fails(client, "page.evaluate", "unsupported_value", runtime_id=info["runtime_id"], document_id=doc,
                                 operation_id=self.op(), script="() => new Date()")
                # schema checks before admission
                err = await self.fails(client, "page.evaluate", "invalid_request", runtime_id=info["runtime_id"], operation_id=self.op(),
                                       script="() => 1")
                self.assertIn("document_id", err["error"]["message"])
                await self.fails(client, "page.click", "invalid_request", runtime_id=info["runtime_id"], document_id=doc,
                                 operation_id=self.op(), target={"selector": "#b", "node_ref": "x"})
                await self.fails(client, "page.scroll", "invalid_request", runtime_id=info["runtime_id"], document_id=doc,
                                 operation_id=self.op(), to=[0, 1], by=[0, 1])
                await self.fails(client, "page.evaluate", "stale_document", runtime_id=info["runtime_id"], document_id="d-gone",
                                 operation_id=self.op(), script="() => 1")
                await self.fails(client, "page.info", "runtime_not_found", runtime_id="r-gone")
                await self.fails(client, "runtime.open", "runtime_exists", url=self.base + "second.html", operation_id=self.op())
                # an unknown tool is a protocol error
                with self.assertRaises(Exception):
                    await client.call_tool("page.screenshot", {})
                # basic actions through MCP
                clicked = await self.ok(client, "page.click", runtime_id=info["runtime_id"], document_id=doc, operation_id=self.op(),
                                        target={"selector": "#b"})
                self.assertEqual(clicked["state"], "done")
                count = (await self.evaluate(client, info, doc, "() => document.getElementById('n').textContent"))[0]
                self.assertEqual(count["result"]["value"], "1")
                status = await self.ok(client, "operation.status", operation_id="v1")
                self.assertEqual((status["state"], status["result"]["kind"]), ("done", "value"))
                self.assertEqual((await self.ok(client, "operation.status", operation_id="never"))["state"], "unknown")
                # close, and the endpoint stays for another open
                open_id = info["operation_id"]
                closed = await self.ok(client, "runtime.close", runtime_id=info["runtime_id"], operation_id=self.op("close"))
                self.assertEqual(closed["state"], "closed")
                self.assertEqual((await self.ok(client, "operation.status", operation_id=open_id))["state"], "done")
                self.assertEqual((await self.ok(client, "runtime.list"))["runtimes"], [])
                info2, _ = await self.open(client)
                self.assertNotEqual(info2["runtime_id"], info["runtime_id"])
                # (an open is not repeated by a repeated id)
                again = await self.ok(client, "runtime.open", url=self.base + "second.html", operation_id=info2["operation_id"])
                self.assertEqual(again["runtime_id"], info2["runtime_id"])
        self.run_async(flow())
        log = (self.root / "logs" / "mcp.log").read_text()
        self.assertIn("tool page.evaluate op=v1 ok", log)
        for secret in (self.token, self.viewer_token, "boom", "document.title", "deep"):
            self.assertNotIn(secret, log)

    def test_read(self):
        """page.read through both client modes: a form's fields, typing by a field's reference, a long
        page in parts, stale documents; no password in a result, nothing of the page in the log"""
        self.start()

        async def flow(mode):
            async with self.client(mode) as client:
                tool = {t.name: t for t in (await client.list_tools()).tools}["page.read"]
                self.assertTrue(tool.annotations.read_only_hint)
                self.assertNotIn("operation_id", tool.input_schema["properties"])
                info, doc = await self.open(client, "read-login.html")
                where = {"runtime_id": info["runtime_id"], "document_id": doc}
                out = await self.read(client, **where)
                self.assertEqual((out["runtime_id"], out["frame_id"], out["document_id"], out["title"], out["has_more"], out["next_cursor"]),
                                 (info["runtime_id"], "main", doc, "login", False, None))
                items = out["items"]
                self.assertEqual([(i["type"], i.get("text") or i.get("label")) for i in items],
                                 [("text", "Sign in now"), ("text", "Email"), ("field", "Email"), ("text", "Password"), ("field", "Password"),
                                  ("button", "Go"), ("link", "Forgot?")])
                self.assertEqual((items[2]["required"], items[2]["value"], items[4]["filled"]), (True, "", False))
                for ref, text in ((items[2]["node_ref"], "me@example.com"), (items[4]["node_ref"], "hunter2-SECRET")):
                    await self.ok(client, "page.type", **where, operation_id=self.op(), target={"node_ref": ref}, text=text)
                out = await self.read(client, **where)
                self.assertEqual((out["items"][2]["value"], out["items"][4]["filled"]), ("me@example.com", True))
                self.assertNotIn("SECRET", json.dumps(out))
                await self.ok(client, "page.click", **where, operation_id=self.op(), target={"node_ref": items[5]["node_ref"]})
                # a field in a frame that shares the page's runtime, by the page's own ids
                await self.evaluate(client, info, doc, "() => new Promise(done => { const f = document.createElement('iframe'); f.onload = () => done(true); "
                                                       "f.srcdoc = '<!DOCTYPE html><input aria-label=\"Code\">'; document.body.append(f); })")
                frame = next(i for i in (await self.read(client, **where))["items"] if i["type"] == "frame")
                code = (await self.read(client, **where, frame_ref=frame["frame_ref"]))["items"][0]
                await self.ok(client, "page.type", **where, operation_id=self.op(), target={"node_ref": code["node_ref"]}, text="123")
                self.assertEqual((await self.read(client, **where, frame_ref=frame["frame_ref"]))["items"][0]["value"], "123")
                # a long page in parts
                await self.evaluate(client, info, doc, "() => { for (let i = 0; i < 200; i++) { const p = document.createElement('p'); "
                                                       "p.textContent = 'line ' + i; document.body.append(p); } }")
                texts, cursor, calls = [], None, 0
                while cursor or not calls:
                    out = await self.ok(client, "page.read", **where, max_chars=1000, **({"cursor": cursor} if cursor else {}))
                    self.assertEqual(out["has_more"], out["next_cursor"] is not None)
                    texts += [i["text"] for i in out["items"] if i["type"] == "text"]
                    cursor, calls = out["next_cursor"], calls + 1
                self.assertEqual(texts[-200:], [f"line {n}" for n in range(200)])
                self.assertGreater(calls, 3)
                await self.fails(client, "page.read", "stale_cursor", **where, cursor="c-0")
                await self.fails(client, "page.read", "invalid_request", **where, max_chars=1)
                await self.fails(client, "page.read", "invalid_request", **where, script="() => 1")
                await self.fails(client, "page.read", "stale_document", runtime_id=info["runtime_id"], document_id="d-gone")
                await self.fails(client, "page.read", "frame_not_found", **where, frame_id="f-gone")
                await self.ok(client, "runtime.close", runtime_id=info["runtime_id"], operation_id=self.op("close"))
        self.run_async(flow("auto"))
        self.run_async(flow("legacy"))
        log = (self.root / "logs" / "mcp.log").read_text()
        self.assertIn("tool page.read op=- ok", log)
        self.assertIn("tool page.read op=- stale_cursor", log)
        for text in ("SECRET", "me@example", "Forgot"):
            self.assertNotIn(text, log)

    def test_diagnostics(self):
        """page.diagnostics through both client modes: the page's and its child frame's errors, a
        failed request, cursor paging; a quiet page has none; nothing of it in the service log"""
        self.start(self.base + "diag.html")

        async def flow():
            async with self.client() as client:
                rid = (await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"]
                tools = {t.name: t for t in (await client.list_tools()).tools}
                self.assertTrue(tools["page.diagnostics"].annotations.read_only_hint)
                end = time.monotonic() + 30
                records, cursor = [], 0
                while time.monotonic() < end:
                    info = await self.ok(client, "page.info", runtime_id=rid)
                    out = await self.ok(client, "page.diagnostics", runtime_id=rid, cursor=cursor, limit=3)
                    self.assertLessEqual(len(out["entries"]), 3)
                    records += out["entries"]
                    cursor = out["next_cursor"]
                    frames = {r["frame_id"] for r in records}
                    if len(frames) == 2 and any(r["kind"] == "unhandled_rejection" for r in records) and not out["has_more"]:
                        break
                    await asyncio.sleep(0.2 if not out["has_more"] else 0)
                self.assertEqual([r["seq"] for r in records], list(range(1, len(records) + 1)))
                kinds = {r["kind"] for r in records}
                self.assertLessEqual({"console", "uncaught_error", "unhandled_rejection"}, kinds)
                child = next(f for f in info["frames"] if f["frame_id"] != "main")
                self.assertIn(("console", "error"), {(r["kind"], r.get("level")) for r in records if r["frame_id"] == child["frame_id"]})
                doc = info["frames"][0]["document_id"]
                await self.evaluate(client, info, doc, "async () => (await fetch('/nothing-here')).status")
                failed = (await self.ok(client, "page.diagnostics", runtime_id=rid, cursor=cursor))["entries"]
                self.assertEqual([(r["kind"], r["resource"], r["status"]) for r in failed], [("request_failed", "fetch", 404)])
                await self.fails(client, "page.diagnostics", "invalid_request", runtime_id=rid, limit=500)
                await self.fails(client, "page.diagnostics", "runtime_not_found", runtime_id="r-gone")
                return rid
        rid = self.run_async(flow())

        async def legacy():
            async with self.client("legacy") as client:
                again = await self.ok(client, "page.diagnostics", runtime_id=rid, limit=1)
                self.assertEqual((again["entries"][0]["seq"], again["has_more"]), (1, True))
                await self.ok(client, "runtime.close", runtime_id=rid, operation_id=self.op("close"))
                info, _ = await self.open(client)
                quiet = await self.ok(client, "page.diagnostics", runtime_id=info["runtime_id"])
                self.assertEqual((quiet["entries"], quiet["next_cursor"], quiet["has_more"]), ([], 0, False))
        self.run_async(legacy())
        log = (self.root / "logs" / "mcp.log").read_text()
        self.assertIn("tool page.diagnostics", log)
        for text in ("bad thing", "nobody caught", "nothing-here"):
            self.assertNotIn(text, log)

    def test_injected(self):
        """page.info's `injected` through both client modes: false until page.evaluate, false again
        after a reload"""
        self.start(self.base + "main.html")

        async def flow(mode):
            async with self.client(*mode) as client:
                info = await self.started(client)
                rid = info["runtime_id"]
                tool = next(t for t in (await client.list_tools()).tools if t.name == "page.info")
                self.assertIn("injected", tool.output_schema["required"])
                doc = info["frames"][0]["document_id"]
                await self.ok(client, "page.read", runtime_id=rid, document_id=doc)
                self.assertIs((await self.ok(client, "page.info", runtime_id=rid))["injected"], False)
                await self.evaluate(client, info, doc, "() => 1")
                self.assertIs((await self.ok(client, "page.info", runtime_id=rid))["injected"], True)
                await self.ok(client, "page.navigate", runtime_id=rid, document_id=doc, operation_id=self.op("reload"), action="reload")
                self.assertIs((await self.ok(client, "page.info", runtime_id=rid))["injected"], False)
        self.run_async(flow(()))
        self.run_async(flow(("legacy",)))

    def test_clear_history(self):
        """page.clear_history through both client modes: the outcomes of the page operations and of
        runtime.open and runtime.close are forgotten, and a failure names its part"""
        self.start()

        async def flow(mode):
            async with self.client(*mode) as client:
                info, _ = await self.open(client, "main.html")
                await self.ok(client, "runtime.close", runtime_id=info["runtime_id"], operation_id=self.op("close"))
                closed = f"close-{self.counter}"
                info, doc = await self.open(client, "main.html?secret")
                rid = info["runtime_id"]
                moved = await self.ok(client, "page.navigate", runtime_id=rid, document_id=doc, operation_id=self.op("nav"),
                                      action="goto", url=self.base + "second.html")
                nav, new = moved["operation_id"], moved["result"]["value"]["document_id"]
                self.assertIn("secret", json.dumps(await self.ok(client, "operation.status", operation_id=info["operation_id"])))
                self.assertIn("previous", await self.ok(client, "runtime.list"))
                await self.fails(client, "page.clear_history", "stale_document", runtime_id=rid, document_id=doc)
                await self.fails(client, "page.clear_history", "invalid_request", runtime_id=rid)
                # an operation that does not finish in time is named
                waiting = asyncio.create_task(self.evaluate(client, info, new, "() => new Promise(done => setTimeout(done, 2500))"))
                await asyncio.sleep(0.5)
                left = await self.fails(client, "page.clear_history", "clear_incomplete", runtime_id=rid, document_id=new, timeout_ms=500)
                self.assertEqual(list(left["not_cleared"]), ["operations"])
                self.assertNotIn("operations", left["cleared"])
                self.assertFalse((await waiting)[1])
                out = await self.ok(client, "page.clear_history", runtime_id=rid, document_id=new)
                self.assertEqual(out, {"runtime_id": rid, "document_id": new, "windows_closed": 0,
                                       "cleared": ["windows", "history", "session_storage", "diagnostics", "operations"]})
                for op_id in (info["operation_id"], closed, nav):
                    self.assertEqual((await self.ok(client, "operation.status", operation_id=op_id))["state"], "unknown")
                self.assertNotIn("previous", await self.ok(client, "runtime.list"))
                self.assertEqual((await self.ok(client, "page.info", runtime_id=rid))["frames"][0]["document_id"], new)
                await self.ok(client, "runtime.close", runtime_id=rid, operation_id=self.op("close"))
        self.run_async(flow(()))
        self.run_async(flow(("legacy",)))

    def test_legacy_client_and_sse(self):
        """2025-11-25 client (initialize handshake, a protocol session, SSE responses): same tools;
        the session's end closes nothing"""
        self.start(self.base + "main.html")

        async def flow():
            async with self.client("legacy") as client:
                self.assertEqual(client.protocol_version, "2025-11-25")
                self.assertEqual({t.name for t in (await client.list_tools()).tools}, TOOLS)
                info = await self.started(client)
                doc = info["frames"][0]["document_id"]
                out, error = await self.evaluate(client, info, doc, "() => new Promise(r => setTimeout(() => r(location.pathname), 100))")
                self.assertEqual((error, out["result"]["value"]), (False, "/main.html"))
                return info
            # (leaving the client deletes its protocol session)
        info = self.run_async(flow())

        async def after():
            async with self.client() as client:
                self.assertEqual([r["runtime_id"] for r in (await self.ok(client, "runtime.list"))["runtimes"]], [info["runtime_id"]])
        self.run_async(after())
        # a legacy request's answer is an event stream
        status, headers, body = self.raw({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                                          "params": {"protocolVersion": "2025-11-25", "capabilities": {},
                                                     "clientInfo": {"name": "raw", "version": "1"}}},
                                         headers={"MCP-Protocol-Version": None})
        self.assertEqual(status, 200, body)
        self.assertTrue(headers["content-type"].startswith("text/event-stream"), headers)
        self.assertIn(b'"protocolVersion":"2025-11-25"', body)
        self.assertIn("mcp-session-id", {k.lower() for k in headers})

    def test_json_sse_and_versions(self):
        """2026-07-28: a quick answer is JSON, one that takes longer than the SDK's 15 s deferral
        window becomes an event stream; unsupported versions are refused"""
        self.start(self.base + "second.html")

        async def ids():
            async with self.client() as client:
                runtime = await self.started(client)
                return runtime, runtime["frames"][0]["document_id"]
        runtime, doc = self.run_async(ids())
        status, headers, body = self.raw(self.rpc("tools/call", {"name": "runtime.list", "arguments": {}}),
                                         headers={"Mcp-Method": "tools/call", "Mcp-Name": "runtime.list"})
        self.assertEqual(status, 200, body)
        self.assertTrue(headers["content-type"].startswith("application/json"), headers)
        self.assertEqual(json.loads(body)["result"]["structuredContent"]["runtimes"][0]["runtime_id"], runtime["runtime_id"])
        args = {"runtime_id": runtime["runtime_id"], "document_id": doc, "operation_id": "slow", "timeout_ms": 30000,
                "script": "() => new Promise(r => setTimeout(() => r('slow'), 16000))"}
        status, headers, body = self.raw(self.rpc("tools/call", {"name": "page.evaluate", "arguments": args}),
                                         headers={"Mcp-Method": "tools/call", "Mcp-Name": "page.evaluate"})
        self.assertEqual(status, 200, body)
        self.assertTrue(headers["content-type"].startswith("text/event-stream"), headers)
        last = [line for line in body.decode().splitlines() if line.startswith("data:")][-1]
        self.assertEqual(json.loads(last[5:])["result"]["structuredContent"]["result"]["value"], "slow")
        # unsupported protocol versions
        status, _, body = self.raw(self.rpc("tools/list"), headers={"MCP-Protocol-Version": "2099-01-01", "Mcp-Method": "tools/list"})
        self.assertIn(status, (400, 200), body)
        self.assertIn("error", json.loads(body), body)
        status, _, body = self.raw({"jsonrpc": "2.0", "id": 1, "method": "initialize",
                                    "params": {"protocolVersion": "1999-01-01", "capabilities": {},
                                               "clientInfo": {"name": "raw", "version": "1"}}}, headers={"MCP-Protocol-Version": "1999-01-01"})
        self.assertIn("error", body.decode(), body)

    def test_access_policy(self):
        self.start()
        call = self.rpc("tools/call", {"name": "runtime.list", "arguments": {}})
        hdr = {"Mcp-Method": "tools/call", "Mcp-Name": "runtime.list"}
        self.assertEqual(self.raw(call, hdr)[0], 200)
        for headers, path, code in (({"Authorization": ""}, "/mcp", 401), ({"Authorization": "Bearer wrong"}, "/mcp", 401),
                                    ({"Authorization": "Bearer " + self.viewer_token}, "/mcp", 401),
                                    ({"Authorization": "Basic " + self.token}, "/mcp", 401),
                                    ({}, "/mcp?token=" + self.viewer_token, 400), ({}, "/mcp?x=1", 400),
                                    ({"Origin": "http://evil.test"}, "/mcp", 403), ({"Origin": "null"}, "/mcp", 403),
                                    ({"Host": "evil.test"}, "/mcp", 403), ({}, "/mcp/other", 404),
                                    ({}, "/control/runtime.list", 404)):
            status, out, body = self.raw(call, dict(hdr, **headers), path=path)
            self.assertEqual(status, code, (headers, path, body))
            if code == 401:
                self.assertIn("Bearer", out.get("www-authenticate", out.get("WWW-Authenticate", "")))
        # the viewer's own origin as Origin is fine
        self.assertEqual(self.raw(call, dict(hdr, Origin=self.origin))[0], 200)
        # bodies over 1 MiB
        big = self.rpc("tools/call", {"name": "runtime.list", "arguments": {"pad": "x" * (1 << 20)}})
        self.assertEqual(self.raw(big, hdr)[0], 413)
        # the MCP token opens no viewer API, and the viewer's token still does
        req = Request(self.origin + "/api/runtimes", headers={"X-Viewer-Token": self.token})
        with self.assertRaises(HTTPError) as e:
            urlopen(req, timeout=10)
        self.assertEqual(e.exception.code, 403)
        e.exception.close()
        with urlopen(Request(self.origin + "/api/runtimes", headers={"X-Viewer-Token": self.viewer_token}), timeout=10) as r:
            self.assertEqual(json.load(r), [])
        # a GET without a session, and a WebSocket to /mcp, are refused by the SDK and the endpoint
        self.assertIn(self.raw(None, {"Accept": "text/event-stream"}, method="GET")[0], (400, 405, 406))

    def test_cancellation_socket_loss_and_status(self):
        """A dropped request cancels its own operation and only it; its outcome is kept, and a
        reply lost after completion leaves a done outcome for operation.status"""
        self.start(self.base + "main.html")

        async def ids():
            async with self.client() as client:
                runtime = await self.started(client)
                return runtime, runtime["frames"][0]["document_id"]
        runtime, doc = self.run_async(ids())
        script = "(_, context) => new Promise(() => { window.cleaned = 0; context.onCleanup(() => window.cleaned++); })"

        def dropped(op_id, sleep=1.0, body_script=script):
            """Send a modern tools/call and close the connection while it waits"""
            body = json.dumps(self.rpc("tools/call", {"name": "page.evaluate", "arguments": {
                "runtime_id": runtime["runtime_id"], "document_id": doc, "operation_id": op_id, "timeout_ms": 30000,
                "script": body_script}})).encode()
            host = self.origin.split("//")[1]
            sock = socket.create_connection(tuple(host.split(":")[0:1]) + (int(host.split(":")[1]),))
            head = "".join(f"{k}: {v}\r\n" for k, v in dict(MODERN, **{"Authorization": "Bearer " + self.token, "Host": host,
                                                                        "Mcp-Method": "tools/call", "Mcp-Name": "page.evaluate",
                                                                        "Content-Length": str(len(body))}).items())
            sock.sendall(f"POST /mcp HTTP/1.1\r\n{head}\r\n".encode() + body)
            time.sleep(sleep)
            sock.close()

        async def flow():
            async with self.client() as client:
                # another operation in flight from a second client must survive the first one's loss
                other = asyncio.ensure_future(self.evaluate(client, runtime, doc, "() => new Promise(r => setTimeout(() => r('kept'), 2500))",
                                                            operation_id="kept"))
                await asyncio.sleep(0.3)
                await asyncio.to_thread(dropped, "lost")
                end = time.monotonic() + 10
                while time.monotonic() < end:
                    status = await self.ok(client, "operation.status", operation_id="lost")
                    if status["state"] not in ("running", "awaiting", "cancelling", "queued"):
                        break
                    await asyncio.sleep(0.1)
                self.assertEqual((status["state"], status["error"]["code"], status["error"]["execution_state"]),
                                 ("cancelled", "cancelled", "started"), status)
                cleaned = await self.evaluate(client, runtime, doc, "() => window.cleaned")
                self.assertEqual(cleaned[0]["result"]["value"], 1)
                out, error = await other
                self.assertEqual((error, out["result"]["value"]), (False, "kept"))
                # a reply lost after the operation finished: status has the outcome
                await asyncio.to_thread(dropped, "finished", 1.5, "() => 'done before the loss'")
                status = await self.ok(client, "operation.status", operation_id="finished")
                self.assertEqual((status["state"], status["result"]["value"]), ("done", "done before the loss"))
                # a legacy client's cancellation (notifications/cancelled) cancels the call's operation
            async with self.client("legacy") as legacy:
                task = asyncio.ensure_future(self.evaluate(legacy, runtime, doc, script, operation_id="legacy-cancel"))
                await asyncio.sleep(0.8)
                task.cancel()
                with self.assertRaises(asyncio.CancelledError):
                    await task
                async with self.client() as client:
                    end = time.monotonic() + 10
                    while time.monotonic() < end:
                        status = await self.ok(client, "operation.status", operation_id="legacy-cancel")
                        if status["state"] == "cancelled":
                            break
                        await asyncio.sleep(0.1)
                    self.assertEqual(status["state"], "cancelled", status)
                    # explicit cancel through the tool
                    task = asyncio.ensure_future(self.evaluate(client, runtime, doc, script, operation_id="tool-cancel"))
                    await asyncio.sleep(0.5)
                    cancelled = await self.ok(client, "operation.cancel", operation_id="tool-cancel")
                    self.assertEqual(cancelled["state"], "cancelled")
                    out, error = await task
                    self.assertEqual((error, out["error"]["code"]), (True, "cancelled"))
                    # the runtime is still the same and usable
                    self.assertEqual((await self.ok(client, "runtime.list"))["runtimes"][0]["runtime_id"], runtime["runtime_id"])
        self.run_async(flow())

    def test_runaway_script_terminates_only_the_runtime(self):
        self.start(self.base + "second.html")

        async def flow():
            async with self.client() as client:
                runtime = await self.started(client)
                doc = runtime["frames"][0]["document_id"]
                started = time.monotonic()
                listed = []

                async def lister():
                    while time.monotonic() - started < 2.5:
                        listed.append(await self.ok(client, "runtime.list"))
                        await asyncio.sleep(0.2)
                watcher = asyncio.ensure_future(lister())
                out, error = await self.evaluate(client, runtime, doc, "() => { for (;;) {} }", timeout_ms=500)
                await watcher
                self.assertTrue(error)
                self.assertEqual(out["error"]["execution_state"], "runtime_terminated", out)
                self.assertGreater(len(listed), 5)  # the endpoint kept answering
                after = await self.ok(client, "runtime.list")
                self.assertEqual((after["runtimes"], after["previous"]["state"]), ([], "terminated"))
                await self.open(client)
        self.run_async(flow())

    def test_renderer_coexistence(self):
        """A human viewer stays attached through MCP connects, calls and disconnects"""
        self.start(self.base + "main.html")

        def api(op, body):
            req = Request(self.origin + "/api/" + op, data=json.dumps(body).encode(),
                          headers={"X-Viewer-Token": self.viewer_token, "Content-Type": "application/json"})
            with urlopen(req, timeout=10) as r:
                return json.load(r)
        end = time.monotonic() + 60
        runtimes = []
        while not runtimes and time.monotonic() < end:
            with urlopen(Request(self.origin + "/api/runtimes", headers={"X-Viewer-Token": self.viewer_token}), timeout=10) as r:
                runtimes = json.load(r)
            time.sleep(0.1)
        name = runtimes[0]["id"]
        session = api("attach", {"runtime": name, "viewport": [800, 600]})["session"]

        async def flow():
            for mode in ("auto", "legacy", "auto"):
                async with self.client(mode) as client:
                    runtime = await self.started(client)
                    self.assertEqual(runtime["renderer"], {"attached": True})
                    doc = runtime["frames"][0]["document_id"]
                    await self.ok(client, "page.click", runtime_id=runtime["runtime_id"], document_id=doc,
                                  operation_id=self.op(), target={"selector": "#b"})
        self.run_async(flow())
        # the human's session is the one it was
        with urlopen(Request(f"{self.origin}/api/poll?session={session}&after=0", headers={"X-Viewer-Token": self.viewer_token}),
                     timeout=10) as r:
            poll = json.load(r)
        self.assertNotIn("error", poll)
        self.assertTrue(poll.get("batches") is not None, poll)

    VISIBILITY = """<!doctype html><title>visibility</title><script>
        var t0 = performance.now(), ticks = 0, changes = [];
        setInterval(() => ticks++, 100);
        document.addEventListener("visibilitychange", () => changes.push(document.visibilityState));
        </script>"""

    async def used_after_navigation(self, client):
        """Navigate to the visibility page, then call page.info for 8 s, past the lease of 5 s a
        navigated page has: (the page.info, its document's id, what the page saw)"""
        (self.root / "site" / "visibility.html").write_text(self.VISIBILITY)
        info, doc = await self.open(client)
        moved = await self.ok(client, "page.navigate", runtime_id=info["runtime_id"], document_id=doc,
                              operation_id=self.op("goto"), action="goto", url=self.base + "visibility.html")
        doc = moved["result"]["value"]["document_id"]
        end = time.monotonic() + 8
        while time.monotonic() < end:
            await self.ok(client, "page.info", runtime_id=info["runtime_id"])
            await asyncio.sleep(0.5)
        return info, doc, await self.seen(client, info, doc)

    async def seen(self, client, info, doc):
        out, error = await self.evaluate(client, info, doc, "() => ({ticks, changes, age: performance.now() - t0})")
        self.assertFalse(error, out)
        return out["result"]["value"]

    def hibernations(self):
        """How often the page's runtimes have hibernated, by their logs"""
        return sum(log.read_text(errors="replace").count("hibernated at") for log in (self.root / "logs").glob("page*.log"))

    def test_set_files(self):
        """page.set_files through an MCP client: files of the named folder reach the page, others do not (task 7ea6d564)"""
        shared = self.root / "shared"
        shared.mkdir()
        (shared / "a.txt").write_text("one")
        self.start(VIEWER_MCP_FILES=json.dumps([str(shared)]))
        asyncio.run(self.set_files(shared))

    async def set_files(self, shared):
        async with self.client() as client:
            info = await self.ok(client, "runtime.open", url=self.base + "second.html", operation_id="open")
            page = {"runtime_id": info["runtime_id"], "document_id": info["frames"][0]["document_id"]}
            await self.ok(client, "page.evaluate", **page, operation_id="made", script="() => { document.body.innerHTML = '<input type=file id=f>'; }")
            give = dict(page, target={"selector": "#f"})
            out = await self.ok(client, "page.set_files", **give, operation_id="set", paths=[str(shared / "a.txt")])
            self.assertEqual(out["result"]["value"]["files"], {"count": 1, "bytes": 3})
            await self.fails(client, "page.set_files", "file_not_allowed", **give, operation_id="outside", paths=[str(self.root / "token")])
            await self.fails(client, "page.set_files", "invalid_request", **give, operation_id="none", paths=[])
            got = await self.ok(client, "page.evaluate", **page, operation_id="read",
                                script="async () => { const [f] = document.getElementById('f').files; return [f.name, await f.text()]; }")
            self.assertEqual(got["result"]["value"], ["a.txt", "one"])

    def test_page_tools_keep_page_visible(self):
        """Task d71c6: with VIEWER_MCP_KEEP_VISIBLE and no viewer, a navigated page stays visible
        while page tools are called, a call longer than the lease included, and hides once idle"""
        self.start(VIEWER_MCP_KEEP_VISIBLE="1")

        async def flow():
            async with self.client() as client:
                info, doc, seen = await self.used_after_navigation(client)
                self.assertEqual(seen["changes"], [])
                self.assertGreater(seen["ticks"], 60, seen)
                out, error = await self.evaluate(client, info, doc, "() => new Promise(done => { const from = ticks;"
                                                 " setTimeout(() => done(ticks - from), 7000); })", timeout_ms=30000)
                self.assertFalse(error, out)
                self.assertGreater(out["result"]["value"], 50)
                self.assertEqual((await self.seen(client, info, doc))["changes"], [])
                self.assertEqual(self.hibernations(), 0)
                await asyncio.sleep(7)
                self.assertEqual(self.hibernations(), 1)
                self.assertEqual((await self.seen(client, info, doc))["changes"][:1], ["hidden"])
        self.run_async(flow())

    def test_page_tools_do_not_keep_page_visible_by_default(self):
        """Task d71c6: without the option, a navigated page with no viewer hides after the lease"""
        self.start()

        async def flow():
            async with self.client() as client:
                _, _, seen = await self.used_after_navigation(client)
                self.assertEqual(seen["changes"][:1], ["hidden"])
                self.assertGreater(self.hibernations(), 0)
        self.run_async(flow())

    @unittest.skipUnless(os.environ.get("MCP_LEGACY_PYTHON"), "set MCP_LEGACY_PYTHON to a Python with mcp 1.x")
    def test_older_sdk_client(self):
        """A client of an earlier SDK release (1.x, 2025-11-25) lists and calls tools"""
        self.start(self.base + "second.html")

        async def ready():
            async with self.client() as client:
                await self.started(client)
        self.run_async(ready())
        script = textwrap.dedent("""
            import asyncio, json, sys
            import httpx
            from mcp import ClientSession
            from mcp.client.streamable_http import streamablehttp_client
            async def main(url, token):
                async with streamablehttp_client(url, headers={"Authorization": "Bearer " + token}) as (r, w, _):
                    async with ClientSession(r, w) as s:
                        init = await s.initialize()
                        tools = sorted(t.name for t in (await s.list_tools()).tools)
                        listed = await s.call_tool("runtime.list", {})
                        rid = listed.structuredContent["runtimes"][0]["runtime_id"]
                        info = (await s.call_tool("page.info", {"runtime_id": rid})).structuredContent
                        doc = info["frames"][0]["document_id"]
                        ev = await s.call_tool("page.evaluate", {"runtime_id": rid, "document_id": doc, "operation_id": "old-1",
                                                                 "script": "() => document.title"})
                        bad = await s.call_tool("page.evaluate", {"runtime_id": rid, "document_id": doc, "operation_id": "old-2",
                                                                  "script": "() => { throw 1 }"})
                        print(json.dumps({"version": init.protocolVersion, "tools": tools, "value": ev.structuredContent["result"],
                                          "error": [bad.isError, bad.structuredContent["error"]["code"]]}))
            asyncio.run(main(sys.argv[1], sys.argv[2]))
        """)
        out = subprocess.run([os.environ["MCP_LEGACY_PYTHON"], "-c", script, self.endpoint, self.token], capture_output=True,
                             text=True, timeout=120)
        self.assertEqual(out.returncode, 0, out.stderr[-3000:])
        got = json.loads(out.stdout.strip().splitlines()[-1])
        self.assertEqual(got["version"], "2025-11-25")
        self.assertEqual(set(got["tools"]), TOOLS)
        self.assertEqual(got["value"], {"kind": "value", "value": "second"})
        self.assertEqual(got["error"], [True, "script_error"])


class Launcher(unittest.TestCase):
    """tools/view.py --mcp: the profile lock lasts as long as the service; missing packages give an
    actionable error only when --mcp is asked for."""

    def env(self, tmp):
        env = {k: v for k, v in os.environ.items() if not k.startswith(("XDG_",))}
        env.update(XDG_CACHE_HOME=str(tmp / "cache"), XDG_DATA_HOME=str(tmp / "data"))
        return env

    def test_profile_lock(self):
        with tempfile.TemporaryDirectory(prefix="mrt-mcp-view-") as tmp:
            tmp = Path(tmp)
            env = self.env(tmp)
            cmd = [sys.executable, str(ROOT / "tools/view.py"), "--mcp", "--profile", str(tmp / "profile")]
            proc = subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            try:
                lines = []
                while not any(line.startswith("MCP ") for line in lines):
                    line = proc.stdout.readline()
                    self.assertTrue(line, "".join(lines))
                    lines.append(line)
                second = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=30)
                self.assertEqual(second.returncode, 1)
                self.assertIn("Profile already in use", second.stderr)
                endpoint, token_file = next(line for line in lines if line.startswith("MCP ")).split()[1::3]
                self.assertTrue(endpoint.endswith("/mcp"))
                self.assertEqual(os.stat(token_file).st_mode & 0o777, 0o600)
                self.assertNotIn(Path(token_file).read_text().strip(), "".join(lines))
                with open(tmp / "profile" / ".viewer.lock", "a") as lock:
                    with self.assertRaises(BlockingIOError):
                        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                proc.send_signal(signal.SIGINT)
                self.assertEqual(proc.wait(timeout=30), 0)
                with open(tmp / "profile" / ".viewer.lock", "a") as lock:
                    fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait()
                proc.stdout.close()

    def test_keep_visible_option(self):
        """Task d71c6: --mcp-keep-visible reaches the driver with --mcp; an inherited variable does not"""
        for option in (True, False):
            with self.subTest(option=option), tempfile.TemporaryDirectory(prefix="mrt-mcp-view-") as tmp:
                tmp = Path(tmp)
                cmd = [sys.executable, str(ROOT / "tools/view.py"), "--mcp", "--profile", str(tmp / "profile")]
                proc = subprocess.Popen(cmd + ["--mcp-keep-visible"] * option, env=dict(self.env(tmp), VIEWER_MCP_KEEP_VISIBLE="1"),
                                        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
                try:
                    while not (line := proc.stdout.readline()).startswith("MCP "):
                        self.assertTrue(line, "the service did not start")
                    env = Path(f"/proc/{proc.pid}/environ").read_bytes().split(b"\0")
                    self.assertEqual(b"VIEWER_MCP_KEEP_VISIBLE=1" in env, option)
                    proc.send_signal(signal.SIGINT)
                    self.assertEqual(proc.wait(timeout=30), 0)
                finally:
                    if proc.poll() is None:
                        proc.kill()
                        proc.wait()
                    proc.stdout.close()

    def test_files_option(self):
        """Task 7ea6d564: the folders of --mcp-files reach the driver, also in a session limited with
        --browser-origins; an inherited variable does not"""
        for origins in ([], ["--browser-origins", "[]"]):
            for option in (True, False):
                with self.subTest(option=option, origins=origins), tempfile.TemporaryDirectory(prefix="mrt-mcp-view-") as tmp:
                    tmp = Path(tmp)
                    (tmp / "shared").mkdir()
                    (tmp / "link").symlink_to("shared")
                    cmd = [sys.executable, str(ROOT / "tools/view.py"), "--mcp", "--profile", str(tmp / "profile"), *origins]
                    proc = subprocess.Popen(cmd + ["--mcp-files", str(tmp / "link"), "--mcp-files", str(tmp)] * option,
                                            env=dict(self.env(tmp), VIEWER_MCP_FILES='["/"]'), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
                    try:
                        while not (line := proc.stdout.readline()).startswith("MCP "):
                            self.assertTrue(line, "the service did not start")
                        env = dict(e.split(b"=", 1) for e in Path(f"/proc/{proc.pid}/environ").read_bytes().split(b"\0") if b"=" in e)
                        self.assertEqual(json.loads(env.get(b"VIEWER_MCP_FILES", b"[]")), [str(tmp.resolve() / "shared"), str(tmp.resolve())] * option)
                        self.assertEqual(env.get(b"API_HTTPS_ORIGINS"), b"[]" if origins else None)
                        proc.send_signal(signal.SIGINT)
                        self.assertEqual(proc.wait(timeout=30), 0)
                    finally:
                        if proc.poll() is None:
                            proc.kill()
                            proc.wait()
                        proc.stdout.close()

    def test_missing_packages(self):
        """A Python without the MCP packages: --mcp says what to install; a URL-only run does not care"""
        with tempfile.TemporaryDirectory(prefix="mrt-mcp-view-") as tmp:
            tmp = Path(tmp)
            out = subprocess.run(["/usr/bin/python3", "-S", str(ROOT / "tools/view.py"), "--mcp", "--profile", str(tmp / "p")],
                                 env=self.env(tmp), capture_output=True, text=True, timeout=30)
            self.assertEqual(out.returncode, 1)
            self.assertIn("tools/requirements-mcp.txt", out.stderr)
            self.assertFalse((tmp / "p").exists())


if __name__ == "__main__":
    unittest.main()
