"""Linux application protocol v1. Single owner of all routing and deadlines."""
import hashlib
import json
import math
import os
from pathlib import Path
import re
import select
import socket
import subprocess
import sys
from time import monotonic

WORKER = Path(__file__).resolve().parents[1] / "mrt-js/target/release/application"
CAP = dict(
    frameBytes=4194304,
    summaryBytes=16384,
    timeoutMs=60000,
    heapBytes=134217728,
    queueBytes=8388608,
    maxPending=16,
    maxCalls=1024,
    maxDepth=64,
)


def require(condition):
    if not condition:
        raise ValueError


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs))
    return result


def validate(x, depth):
    if isinstance(x, (list, dict)):
        require(depth > 0)
        for item in x.values() if isinstance(x, dict) else x:
            validate(item, depth - 1)
    elif isinstance(x, (float, int)):
        require(math.isfinite(x) and abs(x) <= 9007199254740991)


def encode(x):
    return json.dumps(
        x, ensure_ascii=False, separators=(",", ":"), allow_nan=False
    ).encode()


def decode(data, depth):
    x = json.loads(data.decode(), object_pairs_hook=unique)
    require(type(x) == dict)
    validate(x, depth)
    encode(x)  # reject isolated surrogates
    return x


def positive(x):
    return type(x) == int and x > 0


class Runtime:
    def __init__(self, sock):
        self.sock = sock
        self.limits = CAP
        self.hello = False
        self.worker = None
        self.deadline = monotonic() + 10
        self.output = bytearray()
        self.incoming = bytearray()
        self.write_until = None
        self.seen = set()
        self.host_id = self.js_id = 0
        self.pending = {}

    def send(self, key, **fields):
        msg = dict(jsonrpc="2.0", id=key, **fields)
        validate(msg, self.limits["maxDepth"])
        data = encode(msg)
        require(len(data) <= self.limits["frameBytes"])
        require(len(self.output) + len(data) + 4 <= self.limits["queueBytes"])
        if not self.output:
            self.write_until = monotonic() + 10
        self.output.extend(len(data).to_bytes(4, "big") + data)

    def error(self, key, reason, code=-32000):
        self.send(key, error=dict(code=code, message=reason, data=dict(reason=reason)))

    def stop(self):
        if self.worker:
            self.worker.kill()
            self.worker.wait(timeout=1)
            self.worker.stdin.close()
            self.worker.stdout.close()
            self.worker = None
            self.pending.clear()
            self.to_child = self.from_child = None

    def finish(self, reason=None, result=None):
        self.stop()
        if monotonic() >= self.deadline and reason != "cancelled":
            reason = "timeout"
        self.deadline = None
        if not reason:
            try:
                require(len(encode(result)) <= self.limits["summaryBytes"])
                self.send(self.key, result=result)
                return
            except ValueError:
                reason = "limit_exceeded"
        self.error(self.key, reason)

    def negotiate(self, key, p):
        limits = p.get("limits")
        if not (
            p.keys() == {"version", "limits"}
            and positive(p["version"])
            and p["version"] == 1
            and isinstance(limits, dict)
            and limits.keys() == CAP.keys()
            and all(map(positive, limits.values()))
        ):
            return False
        agreed = {k: min(v, limits[k]) for k, v in CAP.items()}
        if (
            agreed["frameBytes"] < 512
            or agreed["maxDepth"] < 3
            or agreed["queueBytes"] < 1024
            or agreed["heapBytes"] < 4194304
        ):
            return False
        self.limits = agreed
        self.hello = True
        self.deadline = None
        self.send(key, result=dict(version=1, limits=agreed))
        return True

    def request(self, msg):
        key = msg["id"]
        require(msg.get("jsonrpc") == "2.0" and isinstance(key, str))
        if "method" not in msg:
            require(
                self.hello
                and re.fullmatch("js-[1-9][0-9]*", key)
                and int(key[3:]) <= self.js_id
            )
            require(
                set(msg) in ({"jsonrpc", "id", "result"}, {"jsonrpc", "id", "error"})
            )
            if "error" in msg:
                err = msg["error"]
                require(
                    type(err) == dict
                    and type(err.get("code")) == int
                    and isinstance(err.get("message"), str)
                )
            local = self.pending.pop(key, None)
            if local is None:
                return
            response = dict(id=local)
            if "error" in msg:
                data = err.get("data")
                response["error"] = (
                    data.get("reason")
                    if isinstance(data, dict)
                    and isinstance(data.get("reason"), str)
                    and data["reason"]
                    else "denied"
                )
            else:
                response["result"] = msg["result"]
            self.to_child.extend(encode(response) + b"\n")
            if len(self.to_child) > self.limits["queueBytes"]:
                self.finish("limit_exceeded")
            return
        require(
            re.fullmatch("host-[1-9][0-9]{0,19}", key) and int(key[5:]) > self.host_id
        )
        self.host_id = int(key[5:])
        require(
            set(msg) <= {"id", "jsonrpc", "method", "params"}
            and isinstance(msg["method"], str)
        )
        method, p = msg["method"], msg.get("params")
        if not self.hello:
            if (
                method != "runtime.hello"
                or type(p) != dict
                or not self.negotiate(key, p)
            ):
                self.error(key, "invalid_params", -32602)
                self.closing = True
            return
        if method not in ("runtime.run", "runtime.cancel"):
            return self.error(key, "method_not_found", -32601)
        if (
            type(p) != dict
            or not isinstance(p.get("execution"), str)
            or not p["execution"]
        ):
            return self.error(key, "invalid_params", -32602)
        execution = p["execution"]
        if method == "runtime.cancel":
            if len(p) != 1:
                return self.error(key, "invalid_params", -32602)
            accepted = self.worker is not None and execution == self.execution
            self.send(key, result=dict(accepted=accepted))
            if accepted:
                self.finish("cancelled")
            return
        if self.worker:
            return self.error(key, "busy")
        if (
            set(p) != {"execution", "sdk", "source", "args", "timeoutMs"}
            or not positive(p["timeoutMs"])
            or not all(isinstance(p[k], str) for k in ("source", "sdk"))
            or hashlib.sha256(execution.encode()).digest() in self.seen
        ):
            return self.error(key, "invalid_params", -32602)
        self.deadline = (
            monotonic() + min(p["timeoutMs"], self.limits["timeoutMs"]) / 1000
        )
        # Bound generation history even when the peer supplies long execution IDs.
        require(len(self.seen) < 65536)
        self.seen.add(hashlib.sha256(execution.encode()).digest())
        self.execution, self.key = execution, key
        self.to_child = bytearray(
            encode(
                dict(
                    source=p["source"], sdk=p["sdk"], args=p["args"], limits=self.limits
                )
            )
            + b"\n"
        )
        self.from_child = bytearray()
        if len(self.to_child) > self.limits["queueBytes"]:
            self.to_child = None
            return self.finish("limit_exceeded")
        self.worker = subprocess.Popen(
            [WORKER, str(self.limits["heapBytes"]), str(os.getpid())],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            bufsize=0,
            env={},
        )
        for pipe in (self.worker.stdin, self.worker.stdout):
            os.set_blocking(pipe.fileno(), False)

    def event(self, line):
        try:
            msg = decode(line, self.limits["maxDepth"] + 1)
            if "id" not in msg:
                return self.finish(msg.get("failure"), msg.get("result"))
            require(len(self.pending) < self.limits["maxPending"])
            self.js_id += 1
            key = f"js-{self.js_id}"
            params = dict(
                execution=self.execution, method=msg["method"], params=msg["params"]
            )
            require(
                len(self.output) + len(encode(params)) + 384
                <= self.limits["queueBytes"]
            )
            self.send(key, method="host.call", params=params)
            self.pending[key] = msg["id"]
        except ValueError:
            self.finish("limit_exceeded")

    def serve(self):
        self.closing = False
        self.sock.setblocking(False)
        while not self.closing or self.output:
            now = monotonic()
            if self.write_until and now >= self.write_until:
                return
            if self.deadline and now >= self.deadline:
                if not self.hello:
                    return
                self.finish("timeout")
                continue
            child = self.worker
            reads = [] if self.closing else [self.sock]
            writes = [self.sock] if self.output else []
            if child:
                # GC accounting excludes ArrayBuffers and other native allocations.
                # Retire large workers. This sampling is not an OS memory ceiling.
                try:
                    pages = int(Path(f"/proc/{child.pid}/statm").read_text().split()[1])
                    if pages * os.sysconf("SC_PAGE_SIZE") > 384 * 1024 * 1024:
                        self.finish("limit_exceeded")
                        continue
                except FileNotFoundError:
                    pass
                reads.append(child.stdout)
                if self.to_child:
                    writes.append(child.stdin)
            deadlines = [x - now for x in (self.deadline, self.write_until) if x]
            if child:
                deadlines.append(0.025)
            r, w, _ = select.select(reads, writes, [], min(deadlines, default=None))
            if self.deadline and monotonic() >= self.deadline:
                continue
            if self.sock in w:
                del self.output[: self.sock.send(self.output)]
                if not self.output:
                    self.write_until = None
            if self.sock in r:
                buf = self.incoming
                size = int.from_bytes(buf[:4], "big") if len(buf) >= 4 else 0
                chunk = self.sock.recv(min(65536, 4 + size - len(buf)))
                if not chunk:
                    return
                buf.extend(chunk)
                if len(buf) >= 4:
                    size = int.from_bytes(buf[:4], "big")
                    require(
                        0
                        < size
                        <= min(self.limits["frameBytes"], self.limits["queueBytes"])
                    )
                    if len(buf) == 4 + size:
                        self.request(decode(buf[4:], self.limits["maxDepth"]))
                        buf.clear()
            if not child or self.worker is not child:
                continue
            if child.stdout in r:
                data = child.stdout.read(65536)
                if not data:
                    self.finish(
                        "script_error"
                        if child.wait(timeout=1) == 1
                        else "limit_exceeded"
                    )
                    continue
                self.from_child.extend(data)
                while self.worker and b"\n" in self.from_child:
                    line, _, self.from_child = self.from_child.partition(b"\n")
                    self.event(line)
                if self.worker and len(self.from_child) > self.limits["frameBytes"]:
                    self.finish("limit_exceeded")
            if self.worker and child.stdin in w:
                try:
                    written = child.stdin.write(self.to_child)
                    if written:
                        del self.to_child[:written]
                except BrokenPipeError:
                    self.to_child.clear()


def main(fd):
    require(fd > 2 and os.access(WORKER, os.X_OK))
    os.set_inheritable(fd, False)
    with socket.socket(fileno=fd) as sock:
        require(sock.family == socket.AF_UNIX and sock.type == socket.SOCK_STREAM)
        sock.getpeername()
        server = Runtime(sock)
        try:
            server.serve()
        finally:
            server.stop()


if __name__ == "__main__":
    try:
        main(int(sys.argv[1]))
    except (
        ValueError,
        KeyError,
        OverflowError,
        RecursionError,
        OSError,
        subprocess.TimeoutExpired,
    ):
        sys.exit(1)
