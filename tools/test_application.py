"""Run with python3 tools/test_application.py after tools/build.py on Linux."""
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import unittest
from application import CAP, encode


class Peer(unittest.TestCase):
    def setUp(self):
        self.s, other = socket.socketpair()
        self.s.settimeout(4)
        self.addCleanup(self.s.close)
        with other:
            fd = other.fileno()
            self.proc = subprocess.Popen(
                [
                    sys.executable,
                    Path(__file__).with_name("view.py"),
                    "--application-runtime",
                    "--host-rpc-fd",
                    str(fd),
                ],
                pass_fds=(fd,),
                env={"HOME": "/dev/null"},
            )
        self.addCleanup(self.cleanup)
        self.n = 0

    def cleanup(self):
        self.s.close()
        try:
            self.proc.wait(2)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
            self.fail("runtime did not exit")

    def send(self, **fields):
        data = encode(dict(jsonrpc="2.0", **fields))
        self.s.sendall(len(data).to_bytes(4, "big")[:2])
        self.s.sendall(len(data).to_bytes(4, "big")[2:] + data)

    def exact(self, n):
        buf = bytearray()
        while len(buf) < n:
            part = self.s.recv(n - len(buf))
            self.assertTrue(part)
            buf.extend(part)
        return buf

    def recv(self):
        n = int.from_bytes(self.exact(4), "big")
        self.assertTrue(0 < n <= CAP["frameBytes"])
        return json.loads(self.exact(n))

    def request(self, name, **params):
        self.n += 1
        self.send(id=f"host-{self.n}", method="runtime." + name, params=params)

    def hello(self, **limits):
        self.request("hello", version=1, limits={**CAP, **limits})
        self.assertEqual(
            self.recv()["result"], dict(version=1, limits={**CAP, **limits})
        )

    def start(self, body, timeout=2000):
        self.request(
            "run",
            execution=str(self.n),
            sdk="h=>h",
            source="async (args,h)=>{" + body + "}",
            args={"a": "π"},
            timeoutMs=timeout,
        )

    def failure(self, reason):
        self.assertEqual(self.recv()["error"]["data"]["reason"], reason)

    def test_calls(self):
        self.hello()
        self.start('return Promise.all([h.call("a",args),h.call("b",{})])')
        a, b = self.recv(), self.recv()
        self.assertEqual(
            a["params"], dict(execution="1", method="a", params={"a": "π"})
        )
        self.start("return 0")
        self.failure("busy")
        self.send(id=b["id"], result=2)
        self.send(id=a["id"], result=1)
        self.assertEqual(self.recv()["result"], [1, 2])

    def test_browser(self):
        root = Path(__file__).resolve().parents[1] / "mrt-js"
        result = subprocess.run(
            [
                root / "target/release/realsite",
                root / "tests/application-isolation.html",
                "https://example.org/",
                "--console",
                "--timer-limit",
                "1000",
            ],
            input=b'{"ok":{"navigator":{},"screen":{}}}\n' * 100,
            capture_output=True,
            timeout=5,
            check=True,
        )
        for realm in ("page", "dedicated", "shared"):
            self.assertIn(f"console: {realm}:undefined".encode(), result.stderr)

    def test_denial(self):
        self.hello()
        self.start('return h.call("browser.run",{})')
        self.send(
            id=self.recv()["id"],
            error=dict(code=-32000, message="hidden", data=dict(reason="denied")),
        )
        self.failure("denied")

    def test_heap(self):
        self.hello(heapBytes=8388608)
        self.start("let a=[];while(true)a.push({x:a})")
        self.failure("limit_exceeded")
        self.start("return true")
        self.assertTrue(self.recv()["result"])

    def test_pending_limit(self):
        self.hello(maxPending=1)
        self.start('return Promise.all([h.call("x",{}),h.call("y",{})])')
        self.send(id=self.recv()["id"], result=1)
        self.failure("limit_exceeded")

    def test_depth_and_frame(self):
        self.hello(maxDepth=4, frameBytes=512)
        self.start("return [[[1]]]")
        self.assertEqual(self.recv()["result"], [[[1]]])
        self.start("return [[[[1]]]]")
        self.failure("limit_exceeded")
        self.start('return h.call("x","a".repeat(500))')
        self.failure("limit_exceeded")

    def test_stalled_reader(self):
        self.hello()
        self.start('return h.call("x","a".repeat(3000000))', 300)
        # A full socket must not prevent the deadline from killing the worker.
        import time

        time.sleep(0.7)
        base = Path(f"/proc/{self.proc.pid}")
        self.assertFalse((base / "task" / base.name / "children").read_text().strip())
        self.assertEqual(self.recv()["method"], "host.call")
        self.failure("timeout")

    def test_invalid_utf8(self):
        self.s.sendall(b"\x00\x00\x00\x01\xff")
        self.assertEqual(self.s.recv(1), b"")

    def test_bad_descriptor(self):
        with open(os.devnull) as f:
            fd = f.fileno()
            result = subprocess.run(
                [
                    sys.executable,
                    Path(__file__).with_name("view.py"),
                    "--application-runtime",
                    "--host-rpc-fd",
                    str(fd),
                ],
                pass_fds=(fd,),
                timeout=2,
            )
            self.assertNotEqual(result.returncode, 0)

    def test_stale(self):
        self.hello()
        self.start("return 1")
        self.recv()
        self.request("cancel", execution="1")
        self.assertFalse(self.recv()["result"]["accepted"])
        self.request(
            "run",
            execution="1",
            args={},
            source="async()=>1",
            sdk="h=>h",
            timeoutMs=500,
        )
        self.assertEqual(self.recv()["error"]["code"], -32602)

    def test_settlement(self):
        self.hello()
        self.start(
            'Promise.resolve().then(()=>h.call("late",{})).catch(()=>{}); return 1'
        )
        self.assertEqual(self.recv()["result"], 1)

    def test_cancel(self):
        self.hello()
        for tail in ("await p", "while(true){}", "while(true)await 1"):
            execution = str(self.n)
            self.start('const p=h.call("read",{});' + tail)
            call = self.recv()
            self.request("cancel", execution=execution)
            self.assertTrue(self.recv()["result"]["accepted"])
            self.failure("cancelled")
            self.send(id=call["id"], result=0)
        self.start("return 42")
        self.assertEqual(self.recv()["result"], 42)

    def test_checkpoint(self):
        self.hello()
        self.start('h.call("x",{});return 0')
        self.send(id=self.recv()["id"], result=1)
        self.failure("pending_calls")
        for expr in (
            "NaN",
            "Infinity",
            "9007199254740992",
            "undefined",
            "1n",
            "{x:undefined}",
            "new Date",
            "Symbol()",
            "(()=>{let a={};a.a=a;return a})()",
        ):
            self.start("return " + expr)
            self.failure("script_error")
        self.start('Promise.reject("secret");return 0')
        self.failure("script_error")

    def test_limits(self):
        self.hello(summaryBytes=5, maxPending=1, maxCalls=1)
        self.start('return "abc"')
        self.assertEqual(self.recv()["result"], "abc")
        self.start('return "abcd"')
        self.failure("limit_exceeded")
        self.start('await h.call("x",{});return h.call("x",{})')
        self.send(id=self.recv()["id"], result=1)
        self.failure("limit_exceeded")
        for body in ("while(true){}", "while(true) await 1"):
            self.start(body, 100)
            self.failure("timeout")

    def test_isolation(self):
        self.hello()
        self.start("Object.prototype.secret=1;JSON.stringify=()=>0;return args")
        self.assertEqual(self.recv()["result"], {"a": "π"})
        self.start(
            "return [typeof secret,typeof document,typeof fetch,typeof process,typeof WebAssembly,typeof SharedArrayBuffer,typeof _emit,typeof host]"
        )
        self.assertEqual(self.recv()["result"], ["undefined"] * 8)

    def test_disconnect(self):
        self.hello()
        self.start('h.call("x",{});while(true){}')
        self.recv()
        base = Path(f"/proc/{self.proc.pid}")
        child = (base / "task" / base.name / "children").read_text().strip()
        path = Path("/proc") / child
        self.assertTrue(child)
        self.assertFalse(
            any(os.readlink(fd).startswith("socket:") for fd in (path / "fd").iterdir())
        )
        self.s.sendall(b"\0\0")
        self.s.close()
        self.proc.wait(2)
        self.assertFalse(path.exists())

    def test_duplicate(self):
        self.s.sendall(b'\0\0\0\r{"a":1,"a":2}')
        self.assertEqual(self.s.recv(1), b"")

    def test_oversize(self):
        self.hello()
        self.s.sendall(b"\xff" * 4)
        self.assertEqual(self.s.recv(1), b"")

    def test_version(self):
        self.request("hello", version=2, limits=CAP)
        self.assertEqual(self.recv()["error"]["code"], -32602)
        self.assertEqual(self.s.recv(1), b"")


if __name__ == "__main__":
    unittest.main()
