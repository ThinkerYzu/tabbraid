"""Persistent checkpoints on eligible pages beyond the fixture (task 4726a): python3 -S bench/checkpoint_pages.py

Build realsite first (mrt-js: cargo build --release --bin realsite). Each page runs in
`realsite --interactive` driven from here on its stdin, as bench/test_checkpoints.py does, with the
environment of mrt-js/tests/checkpoint/env.json plus `driverControl` (driver `control` records run a
function body in the page and answer with a string: bridge.js runControl). Before its own code, each
page gets a probe script that names the globals the page adds and computes a digest of the page's
state: the document's markup, form values, scroll offsets, and the page's own globals walked to depth
4 (functions by name and length). A page marks what changes on its own clock (a ticking counter) as
volatile, and the digest leaves it out.

For every page:
- cycles: the page loads and settles, then CYCLES times: digest, save, exit; a fresh process
  restores the image, its digest must equal the source's, before and after the runtime's cleanup (a
  shrinking GC, task 363f4), an input changes the state, and that
  process saves for the next. Each restore must land the page's objects at different addresses
  (ASLR: every process is fresh), which the digest does not see; the state must survive anyway.
- interrupted saves: with a good image published at the path, a source is killed (SIGKILL) at
  delays from 0 to 400 ms after it was asked to save (a save takes about 140 to 250 ms on the small
  pages, longer on the large ones). The path must then hold the old image byte for byte or
  a whole new one that restores, and nothing else is left beside it but a .tmp the next save removes.
- malformed images: truncated, JSON fields changed, another profile, an empty file, trailing bytes:
  each restore must be refused (exit status 4, "checkpoint refused") before the runtime asks anything.
  The field cases are sealed again (a new digest), so they test the checks behind the digest: a JSON
  image's fields set to null, or a binary image's (task ef234) header fields, part lengths and graph
  changed; an unsealed body and a flipped digest bit are refused as "corrupt image". Then FLIPS images with
  one bit flipped at a random place, and six with 1 to 6 flips: each refused as "corrupt image" (the
  digest line, task 05aad); never a crash.
- measured, RUNS times each in their own processes: in-process hibernation (USS visible and hidden,
  wake to the first input), the checkpoint (save pause, image bytes, restore from spawn to the first
  input, USS and peak RSS of the restored process, and its USS after the runtime's cleanup: a
  shrinking GC and malloc_trim; realsite also runs that cleanup once right after a restore, task
  c91fd, and reports the restore's phases, recorded as restore_*_ms, and the peak resident size
  as each phase closed, restore_peak_*_kib, task 0dc13), and a cold reload (spawn to the first input after the page settles,
  USS and peak RSS, and USS after the same cleanup).

usage:
  python3 -S bench/checkpoint_pages.py [page ...]   default: every page in PAGES (EXTRA_PAGES by name)
  CHECKPOINT_PAGES_OUT=FILE   results JSON (default: bench/checkpoint_pages.json)
  CYCLES=N (default 5)  RUNS=N (default 5)  FLIPS=N single-bit flips per page (default 40)
  MEASURE_ONLY=1   only the three paths' measurements (no cycles, killed saves or damaged images)
  MRT_RESTORE_CLEANUP=0   (passed to realsite) no cleanup after a restore, as before task c91fd
  CHECKPOINT_JSON=1   save JSON images (format 35) instead of binary ones, the default since task
                      ef234 (realsite --checkpoint-json), to compare the two formats
  EVICT_IMAGE=1   (task bde1e) drop each measured image from the page cache before its restore, for a
                  read from disk; the work directory must then be on a disk (TMPDIR), not a tmpfs
  MRT_CHECKPOINT_INPUT=mmap, MRT_CHECKPOINT_WARMUP=thread   (passed to realsite) how a restore reads
                  the image (tasks f65c5, bde1e)
  INPUT_ARMS=buffered,mmap,mmap+thread   (task 44c63, with MEASURE_ONLY=1) compare input arms on the
                  same image: each run saves once, then restores that image once per arm with the file
                  in the page cache, then once per arm with it evicted (checked with mincore), the arms'
                  order rotated each run. Each restore's state is compared with the source's. Results
                  go in the page's "inputs" (samples by arm and cache state) instead of "samples".
"""
import ctypes
import hashlib
import json
import os
import random
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
REALSITE = os.environ.get("REALSITE_BIN", str(ROOT / "mrt-js" / "target" / "release" / "realsite"))
ENV = dict(json.loads((ROOT / "mrt-js" / "tests" / "checkpoint" / "env.json").read_text()), driverControl=True)
PROFILE = "checkpoint-pages-4726a"
OUT = Path(os.environ.get("CHECKPOINT_PAGES_OUT", HERE / "checkpoint_pages.json"))
CYCLES = int(os.environ.get("CYCLES", "5"))
RUNS = int(os.environ.get("RUNS", "5"))
FLIPS = int(os.environ.get("FLIPS", "40"))
MEASURE_ONLY = os.environ.get("MEASURE_ONLY") == "1"
# (task 2f8a2) a directory to copy each measured run's saved image into, as <page>-<binary|heap>.ckpt
KEEP_IMAGES = os.environ.get("KEEP_IMAGES")
# (task ef234) realsite saves binary images unless CHECKPOINT_JSON=1 (--checkpoint-json); restore reads
# both, and the damaged-image cases take either
BINARY = os.environ.get("CHECKPOINT_JSON") != "1"
EVICT_IMAGE = os.environ.get("EVICT_IMAGE") == "1"
# (task 44c63) each arm's realsite environment: MRT_CHECKPOINT_INPUT and MRT_CHECKPOINT_WARMUP
INPUT_ARM_ENV = {"buffered": {}, "mmap": {"MRT_CHECKPOINT_INPUT": "mmap"},
                 "mmap+thread": {"MRT_CHECKPOINT_INPUT": "mmap", "MRT_CHECKPOINT_WARMUP": "thread"}}
INPUT_ARMS = [a for a in os.environ.get("INPUT_ARMS", "").split(",") if a]
assert all(a in INPUT_ARM_ENV for a in INPUT_ARMS), f"INPUT_ARMS: one of {list(INPUT_ARM_ENV)}"
ORIGIN = "https://pages.test"

# The probe: run before the page's scripts. __probeDigest() is what the driver's control records call.
PROBE = r"""<script>(function () {
  const base = new Set(Object.getOwnPropertyNames(window));
  function walk(v, depth, seen) {
    if (v === null) return "null";
    const t = typeof v;
    if (t === "function") return "fn:" + v.name + "/" + v.length;
    if (t === "symbol") return "sym:" + String(v.description);
    if (t === "bigint") return "big:" + v;
    if (t !== "object") return t + ":" + String(v);
    if (v instanceof Node) return "node:" + v.nodeName + (v.id ? "#" + v.id : "") + (v.isConnected ? "" : "(detached)");
    if (seen.has(v)) return "cycle";
    if (depth <= 0) return "obj";
    seen.add(v);
    let out;
    if (Array.isArray(v)) out = "[" + v.map(x => walk(x, depth - 1, seen)).join(",") + "]";
    else if (v instanceof Map) out = "Map{" + [...v].map(([k, x]) => walk(k, depth - 1, seen) + "=>" + walk(x, depth - 1, seen)).join(",") + "}";
    else if (v instanceof Set) out = "Set{" + [...v].map(x => walk(x, depth - 1, seen)).join(",") + "}";
    else if (v instanceof Date) out = "Date:" + v.getTime();
    else if (ArrayBuffer.isView(v)) out = v.constructor.name + ":" + Array.prototype.join.call(v.length > 64 ? v.slice(0, 64) : v, ",");
    else {
      const proto = Object.getPrototypeOf(v);
      out = (proto && proto.constructor ? proto.constructor.name : "null") + "{" +
        Object.keys(v).sort().map(k => k + ":" + walk(v[k], depth - 1, seen)).join(",") + "}";
    }
    seen.delete(v);
    return out;
  }
  function hash(s) {
    let h1 = 0x811c9dc5, h2 = 0x1000193;
    for (let i = 0; i < s.length; i++) { const c = s.charCodeAt(i); h1 = Math.imul(h1 ^ c, 16777619); h2 = Math.imul(h2 + c, 2246822519) ^ (h2 >>> 13); }
    return (h1 >>> 0).toString(16) + (h2 >>> 0).toString(16) + ":" + s.length;
  }
  window.__probeDigest = function () {
    const volatile = new Set(window.__volatile || []);
    // (no clone: a clone's nodes would stay in the arena, which the image carries whole, GAPS B10)
    const parts = [];
    (function serialize(node, skip) {
      if (node.nodeType === 3 || node.nodeType === 4) { if (!skip) parts.push(node.data); return; }
      if (node.nodeType === 8) { parts.push("<!--" + node.data + "-->"); return; }
      if (node.nodeType !== 1) return;
      parts.push("<" + node.localName + [...node.attributes].map(a => " " + a.name + "=" + a.value).sort().join("") + ">");
      const quiet = skip || node.localName === "script" || node.hasAttribute("data-volatile");
      for (let c = node.firstChild; c; c = c.nextSibling) serialize(c, quiet);
      parts.push("</" + node.localName + ">");
    })(document.documentElement, false);
    const forms = [...document.querySelectorAll("input,textarea,select")].map(e => e.type === "checkbox" ? e.checked : e.value).join("|");
    const scroll = [scrollX, scrollY, ...[...document.querySelectorAll("[data-scroll]")].map(e => e.scrollTop)].join(",");
    const names = Object.getOwnPropertyNames(window).filter(k => !base.has(k) && !k.startsWith("__probe") && k !== "__volatile" && !volatile.has(k)).sort();
    const js = names.map(k => { let d; try { d = walk(window[k], 4, new Set()); } catch (e) { d = "threw"; } return k + "=" + d; }).join(";");
    const out = { dom: hash(parts.join("")), forms: hash(forms), scroll, js: hash(js), url: location.href, title: document.title, globals: names.length };
    return JSON.stringify(out);
  };
})();</script>"""

# Local pages beyond the in-git corpus: the state a small web app holds.
APP_STATE = r"""<!doctype html><html><head><meta charset="utf-8"><title>app-state</title>
<style>#log{height:60px;overflow:auto}#log p{margin:0;height:20px}</style></head><body>
<h1>Store</h1><p>Count: <span id="count">0</span> Clock: <span id="clock" data-volatile>0</span></p>
<form id="f"><input id="name" value="initial"><input type="checkbox" id="flag"><textarea id="notes">a note</textarea>
<select id="pick"><option>one</option><option>two</option></select></form>
<button id="inc">+1</button><div id="log" data-scroll></div><x-badge id="badge" level="1"></x-badge>
<script>
window.__volatile = ["ticks"];
class Store {
  #items = new Map(); #listeners = new Set(); static created = 0;
  constructor(name) { this.name = name; Store.created++; }
  add(key, value) { this.#items.set(key, value); for (const l of this.#listeners) l(key, value); }
  get size() { return this.#items.size; }
  subscribe(fn) { this.#listeners.add(fn); return () => this.#listeners.delete(fn); }
  toJSON() { return { name: this.name, items: [...this.#items] }; }
}
const store = new Store("main");
var snapshot = () => JSON.stringify(store);
const seen = new WeakMap(), tags = new Set(["a", "b"]);
let count = 0, ticks = 0;
const counter = document.getElementById("count"), log = document.getElementById("log");
store.subscribe((k, v) => { counter.textContent = String(store.size); const p = document.createElement("p"); p.textContent = k + "=" + JSON.stringify(v); log.appendChild(p); seen.set(p, k); });
document.getElementById("inc").addEventListener("click", () => { count++; store.add("item" + count, { n: count, at: "click", tags: [...tags] }); });
customElements.define("x-badge", class extends HTMLElement {
  static observedAttributes = ["level"];
  attributeChangedCallback(name, old, value) { this.textContent = "level " + value; }
});
const controller = new AbortController();
controller.signal.addEventListener("abort", () => { window.aborted = controller.signal.reason; });
var history_state = [];
history.pushState({ step: 1 }, "", "#step1"); history_state.push(location.hash);
sessionStorage.setItem("visits", "1");
var observed = [];
new MutationObserver(records => observed.push(records.length)).observe(document.getElementById("badge"), { attributes: true });
var settled = Promise.resolve(41).then(v => (window.answer = v + 1));
var textCodec = new TextEncoder();
var bytes = textCodec.encode("héllo");
var re = /x(\d+)/g; re.lastIndex = 2;
var when = new Date(Date.UTC(2026, 11, 14));
for (let i = 0; i < 6; i++) document.getElementById("inc").click();
document.getElementById("name").value = "typed by the user";
document.getElementById("flag").checked = true;
document.getElementById("pick").selectedIndex = 1;
document.getElementById("badge").setAttribute("level", "3");
log.scrollTop = 40;
setInterval(() => { ticks++; document.getElementById("clock").textContent = String(ticks); }, 1000);
</script></body></html>"""

FRAMES_LOCAL = r"""<!doctype html><html><head><meta charset="utf-8"><title>frames-local</title></head><body>
<p>Pongs: <span id="pongs">0</span></p>
<iframe id="child" srcdoc="<!doctype html><p id=c>0</p><script>let got = 0; addEventListener('message', e => { got++; document.getElementById('c').textContent = got; e.source.postMessage({pong: got}, '*'); });</script>"></iframe>
<script>
var pongs = [];
addEventListener("message", e => { if (e.data && e.data.pong) { pongs.push(e.data.pong); document.getElementById("pongs").textContent = pongs.length; } });
var ping = () => document.getElementById("child").contentWindow.postMessage({ ping: pongs.length }, "*");
document.getElementById("child").addEventListener("load", () => { ping(); ping(); });
var channel = new MessageChannel();
var portLog = [];
channel.port1.onmessage = e => portLog.push(e.data);
channel.port2.postMessage("first");
</script></body></html>"""

LISTENERS = r"""<!doctype html><html><head><meta charset="utf-8"><title>listeners</title></head><body><div id="root"></div><script>
// 2,000 buttons, each with its own closure over a record; a delegated listener counts all clicks.
var records = [], clicks = 0;
const root = document.getElementById("root");
for (let i = 0; i < 2000; i++) {
  const rec = { id: i, label: "Button " + i, pressed: 0 };
  records.push(rec);
  const b = document.createElement("button");
  b.id = "b" + i; b.textContent = rec.label;
  b.addEventListener("click", () => { rec.pressed++; b.textContent = rec.label + " (" + rec.pressed + ")"; });
  root.appendChild(b);
}
root.addEventListener("click", () => { clicks++; });
for (let i = 0; i < 2000; i += 7) document.getElementById("b" + i).click();
</script></body></html>"""

# (task dbd7c) synthetic-js with its data model scaled to `n` records, to put an image near the size
# limit (MAX_IMAGE_BYTES, 16 MiB): near-limit-json's JSON image (format 35) and near-limit-binary's
# binary one (format 37) sit just under it; the JSON image of near-limit-binary is over it
def scaled_store(n):
    html = (ROOT / "pages" / "synthetic-js.html").read_text(encoding="utf-8")
    assert "i < 100000;" in html
    return html.replace("i < 100000;", f"i < {n};").replace("<title>synthetic-js", f"<title>store-{n}")


NEAR_LIMIT_JSON_RECORDS = int(os.environ.get("NEAR_LIMIT_JSON_RECORDS", "131000"))
NEAR_LIMIT_BINARY_RECORDS = int(os.environ.get("NEAR_LIMIT_BINARY_RECORDS", "515000"))

# Each page: its file (pages/ or generated), and the input: a function body run as a control record
# after the layout is read; it changes the state and returns a string.
INPUT_PREFIX = "document.body.getBoundingClientRect(); "
PAGES = {
    "todo-js": (ROOT / "pages" / "todo-js.html", "document.querySelector('#list li').click(); return document.getElementById('count').textContent;"),
    "table-sort-js": (ROOT / "pages" / "table-sort-js.html", "document.querySelectorAll('th')[3].click(); return document.querySelector('#t tbody tr td').textContent;"),
    "layout-js": (ROOT / "pages" / "layout-js.html", "const c = document.querySelector('.card'); c.style.height = (c.offsetHeight + 1) + 'px'; return String(document.getElementById('grid').getBoundingClientRect().height);"),
    "synthetic": (ROOT / "pages" / "synthetic.html", "const r = document.querySelector('div'); r.setAttribute('data-touched', String(Number(r.getAttribute('data-touched') || 0) + 1)); return String(document.body.getBoundingClientRect().height);"),
    "synthetic-js": (ROOT / "pages" / "synthetic-js.html", "const r = document.getElementById('root').firstElementChild; r.setAttribute('data-touched', String(Number(r.getAttribute('data-touched') || 0) + 1)); return String(document.body.getBoundingClientRect().height);"),
    "app-state": (APP_STATE, "document.getElementById('inc').click(); return document.getElementById('count').textContent;"),
    "frames-local": (FRAMES_LOCAL, "ping(); return String(pongs.length);"),
    "listeners": (LISTENERS, "document.getElementById('b1').click(); return String(clicks);"),
}
# (task dbd7c) not in the default list: run them by name
EXTRA_PAGES = {
    "near-limit-json": (scaled_store(NEAR_LIMIT_JSON_RECORDS), PAGES["synthetic-js"][1]),
    "near-limit-binary": (scaled_store(NEAR_LIMIT_BINARY_RECORDS), PAGES["synthetic-js"][1]),
}
ALL_PAGES = {**PAGES, **EXTRA_PAGES}


def private_kib(pid):
    """The process's private resident memory (Private_Clean + Private_Dirty, KiB): what its exit frees."""
    total = 0
    for line in Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines():
        if line.startswith(("Private_Clean:", "Private_Dirty:")):
            total += int(line.split()[1])
    return total


def status_kib(pid, field):
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith(field + ":"):
            return int(line.split()[1])
    return None


class Runtime:
    """One realsite --interactive, driven step by step. `pump()` answers the requests that are not
    waits and returns the next wait; every method that answers a wait reads on to the next one."""

    def __init__(self, page_file, url, partition, restore=None, profile=PROFILE, env=None):
        args = [REALSITE, str(page_file), url, "--interactive", "--console",
                "--checkpoint-profile", profile, "--checkpoint-partition", partition]
        if restore:
            args += ["--restore", str(restore)]
        if not BINARY:
            args += ["--checkpoint-json"]
        self.spawned = time.perf_counter()
        self.spawned_epoch_ms = time.time() * 1000
        self.stderr_file = tempfile.TemporaryFile(mode="w+")
        self.p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.stderr_file, text=True,
                                  env=env or dict(os.environ, MRT_IDLE_GC_S="0", VIEWER_HTTP="1"))
        self.task = 0
        self.saved = []
        self.controls = {}
        self.wait = None
        self.asked = 0

    def send(self, reply):
        self.p.stdin.write(json.dumps(reply) + "\n")
        self.p.stdin.flush()

    def pump(self):
        """Answer requests until a wait comes; returns it, or None when the runtime ended."""
        while True:
            line = self.p.stdout.readline()
            if not line:
                self.wait = None
                return None
            request = json.loads(line)
            op = request.get("op")
            self.asked += 1
            if op == "wait":
                self.wait = request
                return request
            reply = {"ok": None}
            if op == "env":
                reply = {"ok": ENV}
            elif op == "checkpointSaved":
                self.saved.append((time.perf_counter(), request))
            elif op == "controlResult":
                self.controls[request["id"]] = (time.perf_counter(), request)
            self.send(reply)

    def answer(self, ok):
        self.send({"ok": ok})
        return self.pump()

    def settle(self, limit_s=30.0):
        """Run the page until nothing is due within 500 ms (or `limit_s` passes)."""
        end = time.perf_counter() + limit_s
        w = self.wait or self.pump()
        while w is not None and time.perf_counter() < end:
            until, now = w.get("until"), w.get("now")
            if not w.get("busy") and (until is None or until - now > 500):
                return w
            if until is not None and now is not None and until > now:
                time.sleep(min(0.05, (until - now) / 1000))
            w = self.answer({})
        return w

    def control(self, source, limit_s=30.0):
        """Run `source` in the page as a control record; its string value (raises on its error)."""
        self.task += 1
        cid = f"c{self.task}"
        w = self.answer({"events": [{"type": "control", "id": cid, "source": source, "task": self.task}]})
        end = time.perf_counter() + limit_s
        while cid not in self.controls:
            if w is None or time.perf_counter() > end:
                raise RuntimeError(f"no control result: {self.tail()}")
            w = self.answer({})
        _, result = self.controls[cid]
        if "value" not in result:
            raise RuntimeError(f"control failed: {result}")
        return result["value"]

    def digest(self):
        return json.loads(self.control("return __probeDigest();"))

    def checkpoint(self, path):
        """Save at this wait; (pause ms, report)."""
        n = len(self.saved)
        t = time.perf_counter()
        self.send({"ok": {"checkpoint": str(path)}})
        self.pump()
        if len(self.saved) == n:
            raise RuntimeError(f"no checkpointSaved: {self.tail()}")
        done, report = self.saved[-1]
        return (done - t) * 1000, report

    def stop(self):
        try:
            if self.wait is not None:
                self.send({"ok": {"stop": True}})
                while self.p.stdout.readline():
                    self.send({"ok": None})
        except (BrokenPipeError, ValueError):
            pass
        code = self.p.wait(timeout=60)
        return code

    def kill(self):
        if self.p.poll() is None:
            self.p.kill()
        self.p.wait()

    def restore_phases(self):
        """(task c91fd) The restore's phases in ms, from realsite's `restore phases` line, with
        `spawn_to_main` (from this side's spawn to realsite's main) added; None without the line."""
        self.stderr_file.seek(0)
        for line in self.stderr_file.read().splitlines():
            if line.startswith("realsite: restore phases "):
                phases = json.loads(line.split("realsite: restore phases ", 1)[1])
                phases["spawn_to_main"] = round(phases.pop("main_epoch_ms") - self.spawned_epoch_ms, 1)
                return {k: round(v, 1) if isinstance(v, float) else v for k, v in phases.items()}
        return None

    def save_phases(self):
        """(task 1868e) The last save's phases in ms, from realsite's `save phases` line (each
        phase's own time, not cumulative); None without the line."""
        self.stderr_file.seek(0)
        found = None
        for line in self.stderr_file.read().splitlines():
            if line.startswith("realsite: save phases "):
                found = json.loads(line.split("realsite: save phases ", 1)[1])
        return found and {k: round(v, 1) for k, v in found.items()}

    def tail(self, n=3000):
        self.stderr_file.seek(0)
        return self.stderr_file.read()[-n:]


def page_source(spec):
    return spec.read_text(encoding="utf-8") if isinstance(spec, Path) else spec


def with_probe(html):
    """The page with the probe as its first script (after <head>, or at the very start)."""
    i = html.lower().find("<head>")
    if i < 0:
        return PROBE + html
    return html[:i + 6] + PROBE + html[i + 6:]


def ms(t0):
    return (time.perf_counter() - t0) * 1000


class Page:
    def __init__(self, name, work):
        spec, self.input = ALL_PAGES[name]
        self.name = name
        self.dir = work / name
        self.dir.mkdir(parents=True)
        self.file = self.dir / "page.html"
        self.file.write_text(with_probe(page_source(spec)), encoding="utf-8")
        self.url = f"{ORIGIN}/{name}.html"
        self.partition = f"{ORIGIN}^{ORIGIN}"

    def run(self, restore=None, profile=PROFILE, env=None):
        return Runtime(self.file, self.url, self.partition, restore, profile, env)

    def first_input(self, rt):
        return rt.control(INPUT_PREFIX + self.input)


def cycles(page):
    """Save and restore CYCLES times, each in a fresh process; the digest must survive each."""
    out = {"cycles": [], "ok": True}
    rt = page.run()
    try:
        rt.settle()
        before = rt.digest()
        image = page.dir / "cycle0.ckpt"
        pause, report = rt.checkpoint(image)
        out["first_save"] = {"pause_ms": round(pause, 1), **{k: report.get(k) for k in ("records", "bytes", "error")}}
        if "error" in report:
            out["ok"] = False
            out["refused"] = report["error"]
            return out
    finally:
        rt.stop()
    for n in range(1, CYCLES + 1):
        rt = page.run(restore=image)
        entry = {"cycle": n}
        try:
            w = rt.pump()
            if w is None:
                entry["error"] = "restore ended: " + rt.tail(600)
                out["ok"] = False
                out["cycles"].append(entry)
                break
            after = rt.digest()
            entry["same"] = after == before
            if not entry["same"]:
                entry["diff"] = {k: (before.get(k), after.get(k)) for k in before if before.get(k) != after.get(k)}
                out["ok"] = False
            # (task 363f4) and again after the runtime's cleanup, a shrinking GC that moves the
            # restored objects (heap image cells included)
            rt.answer({"cleanup": True})
            entry["same_after_gc"] = rt.digest() == before
            if not entry["same_after_gc"]:
                out["ok"] = False
            entry["input"] = page.first_input(rt)
            rt.settle(5)
            before = rt.digest()
            image = page.dir / f"cycle{n}.ckpt"
            pause, report = rt.checkpoint(image)
            entry.update(pause_ms=round(pause, 1), records=report.get("records"), bytes=report.get("bytes"))
            if "error" in report:
                entry["error"] = report["error"]
                out["ok"] = False
        finally:
            entry["exit"] = rt.stop()
            if entry["exit"] != 0:
                out["ok"] = False
        out["cycles"].append(entry)
        if "error" in entry:
            break
    out["inputs"] = [c.get("input") for c in out["cycles"]]
    return out


def interrupted(page):
    """Kill the source during its save: the published path holds the old image or a whole new one."""
    good = page.dir / "cycle0.ckpt"
    if not good.exists():
        return {"skipped": "no image"}
    old = good.read_bytes()
    results = []
    for delay_ms in (0, 20, 60, 100, 120, 140, 160, 180, 200, 230, 260, 300, 400):
        target = page.dir / "interrupted" / f"d{delay_ms}" / "page.ckpt"
        target.parent.mkdir(parents=True)
        target.write_bytes(old)
        rt = page.run()
        try:
            rt.settle()
            # (an input first, so that a new image differs from the old one)
            page.first_input(rt)
            rt.settle(5)
            rt.send({"ok": {"checkpoint": str(target)}})
            time.sleep(delay_ms / 1000)
            rt.p.send_signal(signal.SIGKILL)
        finally:
            rt.kill()
        data = target.read_bytes()
        state = "old" if data == old else "new"
        left = sorted(p.name for p in target.parent.iterdir() if p.name != "page.ckpt")
        entry = {"delay_ms": delay_ms, "published": state, "left": left}
        if state == "new":
            check = page.run(restore=target)
            try:
                entry["restores"] = check.pump() is not None and bool(check.digest())
            finally:
                check.stop()
        else:
            entry["restores"] = True
        # the next save removes a .tmp left by the killed one
        if left:
            rt = page.run(restore=target)
            try:
                rt.pump()
                _, report = rt.checkpoint(target)
                entry["next_save"] = report.get("error", "ok")
                entry["left_after_next_save"] = sorted(p.name for p in target.parent.iterdir() if p.name != "page.ckpt")
            finally:
                rt.stop()
        results.append(entry)
    ok = all(e["restores"] and (not e["left"] or (e.get("next_save") == "ok" and not e["left_after_next_save"])) for e in results)
    return {"ok": ok, "runs": results}


SEAL_PREFIX = b"tabbraid-checkpoint sha256:"
SEAL_BYTES = len(SEAL_PREFIX) + 64 + 1


def seal(body):
    """(task 05aad) An image of `body`, its JSON: the digest line, then the body."""
    return SEAL_PREFIX + hashlib.sha256(body).hexdigest().encode() + b"\n" + body


# (task c39cc, ef234) A binary image: the magic, the body's SHA-256, then the body.
BINARY_MAGIC = b"\0tbckpt\n"
BINARY_SEAL_BYTES = len(BINARY_MAGIC) + 32


def seal_binary(body):
    return BINARY_MAGIC + hashlib.sha256(body).digest() + body


def binary_field_cases(body):
    """A binary image's body changed behind its digest (sealed again): each header field, a part's
    length past the end, the last byte of the last part gone, a byte after it."""
    cases = {}
    def changed(at, x=1):
        b = bytearray(body)
        b[at] ^= x
        return seal_binary(bytes(b))
    cases["field-version"] = changed(0)
    cases["field-registry"] = changed(4)
    at = 8
    for name in ("build", "profile", "partition"):
        n = int.from_bytes(body[at:at + 2], "little")
        if n:
            cases[f"field-{name}"] = changed(at + 2)
        at += 2 + n
    # the meta part's length (a u64) past the end
    cases["field-meta-length"] = changed(at + 7, 0x40)
    cases["field-last-byte"] = seal_binary(body[:-1])
    cases["field-trailing"] = seal_binary(body + b"\0")
    cases.update(heap_cases(body, at))
    return cases


def heap_cases(body, at):
    """(task ecc1f) A binary image with a heap image part (MRT_HEAP_IMAGE=1 on the experiment's engine),
    changed behind its digest: the part gone while the graph names its cells, the engine's magic and
    format version, a byte after the part. `at` is where the meta part starts."""
    for _ in range(3):  # meta, arena, graph
        at += 8 + int.from_bytes(body[at:at + 8], "little")
    n = int.from_bytes(body[at:at + 4], "little")
    at += 4
    for _ in range(n):
        at += 8 + int.from_bytes(body[at:at + 8], "little")
    if at >= len(body):
        return {}
    heap = at + 1 + 8  # the marker byte, the blob's length, then the engine's bytes
    def changed(pos, x=1):
        b = bytearray(body)
        b[pos] ^= x
        return seal_binary(bytes(b))
    return {"field-heap-removed": seal_binary(body[:at]), "field-heap-magic": changed(heap), "field-heap-version": changed(heap + 8),
            "field-heap-cell-trailing": seal_binary(body[:heap - 8] + (int.from_bytes(body[heap - 8:heap], "little") + 1).to_bytes(8, "little")
                                                    + body[heap:] + b"\0")}


def malformed(page):
    """Each damaged image must be refused before the runtime asks anything (exit 4), never a crash."""
    good = page.dir / "cycle0.ckpt"
    if not good.exists():
        return {"skipped": "no image"}
    data = good.read_bytes()
    rng = random.Random(4726)
    cases = {"empty": b"", "truncated-header": data[:16], "truncated-half": data[:len(data) // 2], "truncated-last-byte": data[:-1],
             "trailing-garbage": data + b"\0garbage"}
    for i in range(6):
        b = bytearray(data)
        for _ in range(1 + i):
            pos = rng.randrange(len(b))
            b[pos] ^= 1 << rng.randrange(8)
        cases[f"flipped-{1 + i}"] = bytes(b)
    binary = data.startswith(BINARY_MAGIC)
    body = data[BINARY_SEAL_BYTES if binary else SEAL_BYTES:]
    cases["unsealed"] = body
    digest = bytearray(data)
    digest[len(BINARY_MAGIC) if binary else len(SEAL_PREFIX)] ^= 1
    cases["flipped-digest"] = bytes(digest)
    if binary:
        cases.update(binary_field_cases(body))
    else:
        try:
            doc = json.loads(body.decode("utf-8"))
            for key in list(doc)[:8]:
                changed = dict(doc)
                changed[key] = None
                cases[f"field-null-{key}"] = seal(json.dumps(changed).encode())
        except (UnicodeDecodeError, ValueError):
            pass
    results = {}
    for name, body in cases.items():
        path = page.dir / "malformed" / f"{name}.ckpt"
        path.parent.mkdir(exist_ok=True)
        path.write_bytes(body)
        rt = page.run(restore=path)
        w = rt.pump()
        if w is not None:
            rt.kill()
        code = rt.p.wait()
        tail = rt.tail(400)
        results[name] = {"exit": code, "asked_wait": w is not None, "refused": "checkpoint refused" in tail,
                         "reason": next((l.split("checkpoint refused: ", 1)[1] for l in tail.splitlines() if "checkpoint refused: " in l), None)}
    # single-bit flips at random places: refused, or restored to a page that still runs; never a crash
    fuzz = {"refused": 0, "restored": 0, "crashed": [], "other": []}
    for i in range(FLIPS):
        b = bytearray(data)
        pos = rng.randrange(len(b))
        b[pos] ^= 1 << rng.randrange(8)
        path = page.dir / "malformed" / "flip.ckpt"
        path.write_bytes(bytes(b))
        rt = page.run(restore=path)
        w = rt.pump()
        if w is not None:
            try:
                rt.digest()
                fuzz["restored"] += 1
                rt.stop()
            except (RuntimeError, BrokenPipeError, ValueError) as e:
                rt.kill()
                fuzz["other"].append({"pos": pos, "error": str(e)[:200]})
            continue
        code = rt.p.wait()
        if code == 4 and "checkpoint refused: corrupt image" in rt.tail(400):
            fuzz["refused"] += 1
        elif code < 0 or code in (101, 134, 139):
            fuzz["crashed"].append({"pos": pos, "exit": code, "context": data[max(0, pos - 30):pos + 10].decode("latin-1"), "tail": rt.tail(300)})
        else:
            fuzz["other"].append({"pos": pos, "exit": code, "tail": rt.tail(300)})
    # another profile: same bytes, the runtime started under another profile id
    rt = page.run(restore=good, profile=PROFILE + "-other")
    w = rt.pump()
    if w is not None:
        rt.kill()
    tail = rt.tail(400)
    results["other-profile"] = {"exit": rt.p.wait(), "asked_wait": w is not None, "refused": "checkpoint refused" in tail,
                                "reason": next((l.split("checkpoint refused: ", 1)[1] for l in tail.splitlines() if "checkpoint refused: " in l), None)}
    ok = all(r["exit"] == 4 and r["refused"] and not r["asked_wait"] for r in results.values())
    # (task 05aad) every damaged image without a new digest line is refused by the digest
    ok = ok and all(r["reason"] == "corrupt image" for name, r in results.items()
                    if not name.startswith("field-") and name != "other-profile")
    # a flip, even inside a string or a number, must be refused as a corrupt image: not restored, not a crash
    ok = ok and fuzz["refused"] == FLIPS
    return {"ok": ok, "cases": results, "flips": fuzz}


def evict(path):
    """(task bde1e) Write the file's pages out and drop them from the page cache."""
    fd = os.open(path, os.O_RDONLY)
    try:
        os.fsync(fd)
        os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
    finally:
        os.close(fd)


def resident_pages(path):
    """(task 44c63) (pages of `path` in the page cache, its pages), by mincore on a mapping of it,
    which does not read the pages it reports."""
    libc = ctypes.CDLL(None, use_errno=True)
    libc.mmap.restype = ctypes.c_void_p
    libc.mmap.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_long]
    libc.mincore.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_char_p]
    libc.munmap.argtypes = [ctypes.c_void_p, ctypes.c_size_t]
    size = path.stat().st_size
    pages = -(-size // os.sysconf("SC_PAGESIZE"))
    fd = os.open(path, os.O_RDONLY)
    try:
        addr = libc.mmap(None, size, 1, 1, fd, 0)  # PROT_READ, MAP_SHARED
        if addr in (None, ctypes.c_void_p(-1).value):
            raise OSError(ctypes.get_errno(), "mmap")
        try:
            vec = ctypes.create_string_buffer(pages)
            if libc.mincore(addr, size, vec) != 0:
                raise OSError(ctypes.get_errno(), "mincore")
            return sum(b & 1 for b in vec.raw), pages
        finally:
            libc.munmap(addr, size)
    finally:
        os.close(fd)


def faults(pid):
    """(task 44c63) The process's (minor, major) page faults so far, all its threads, from /proc/pid/stat."""
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return int(fields[7]), int(fields[9])


def measure_inputs(page, image, run):
    """(task 44c63) One save, then its image restored once per input arm, cached and then evicted.
    Returns {state: {arm: sample}}."""
    rt = page.run()
    try:
        rt.settle()
        page.first_input(rt)
        rt.settle(5)
        pause, report = rt.checkpoint(image)
        if "error" in report:
            raise RuntimeError(f"save refused: {report['error']}")
        # what a restore must give after its first input: the source after the same input
        page.first_input(rt)
        expected = rt.digest()
    finally:
        rt.stop()
    shift = run % len(INPUT_ARMS)
    arms = INPUT_ARMS[shift:] + INPUT_ARMS[:shift]
    out = {"save": {"save_pause_ms": round(pause, 1), "image_bytes": report.get("bytes"), "records": report.get("records"),
                    "arm_order": arms}}
    for state in ("cached", "evicted"):
        out[state] = {}
        for arm in arms:
            if state == "cached":
                image.read_bytes()
            else:
                evict(image)
            resident, pages = resident_pages(image)
            env = dict(os.environ, MRT_IDLE_GC_S="0", VIEWER_HTTP="1")
            env.pop("MRT_CHECKPOINT_INPUT", None)
            env.pop("MRT_CHECKPOINT_WARMUP", None)
            env.update(INPUT_ARM_ENV[arm])
            rt = page.run(restore=image, env=env)
            try:
                if rt.pump() is None:
                    raise RuntimeError(f"{arm} {state}: restore ended: {rt.tail(600)}")
                first = ms(rt.spawned)
                page.first_input(rt)
                to_input = ms(rt.spawned)
                minflt, majflt = faults(rt.p.pid)
                sample = {"resident_pages_before": resident, "pages": pages,
                          "spawn_to_ready_ms": round(first, 1), "spawn_to_input_ms": round(to_input, 1),
                          "process_minflt": minflt, "process_majflt": majflt,
                          "restored_peak_rss_kib": status_kib(rt.p.pid, "VmHWM"), "restored_private_kib": private_kib(rt.p.pid)}
                phases = rt.restore_phases() or {}
                sample.update({"restore_" + k: v for k, v in phases.items()})
                sample["same_state"] = rt.digest() == expected
                rt.answer({"cleanup": True})
                sample["restored_private_after_cleanup_kib"] = private_kib(rt.p.pid)
                # the arm the restore says it took
                sample["arm_ok"] = (phases.get("open_input") == (1 if arm != "buffered" else 0)
                                    and phases.get("open_warm") == (1 if arm == "mmap+thread" else 0))
            finally:
                sample["exit"] = rt.stop()
            out[state][arm] = sample
    return out


def summarize_inputs(runs):
    """(task 44c63) Per cache state and arm, min/median/max of each numeric field over the runs."""
    out = {}
    for state in ("cached", "evicted"):
        for arm in INPUT_ARMS:
            fields = {}
            for r in runs:
                for k, v in r[state][arm].items():
                    if isinstance(v, (int, float)) and not isinstance(v, bool):
                        fields.setdefault(k, []).append(v)
            out.setdefault(state, {})[arm] = {k: {"min": min(v), "median": sorted(v)[len(v) // 2], "max": max(v)}
                                              for k, v in fields.items()}
    return out


def measure_once(page, image):
    """One sample of the three paths, each in its own processes."""
    sample = {}
    # in-process hibernation: visible, hidden, then shown with the first input
    rt = page.run()
    try:
        rt.settle()
        page.first_input(rt)
        rt.settle(5)
        visible = private_kib(rt.p.pid)
        t = time.perf_counter()
        rt.answer({"hidden": True})
        pause = ms(t)
        time.sleep(0.2)
        hidden = private_kib(rt.p.pid)
        t = time.perf_counter()
        rt.task += 1
        cid = f"c{rt.task}"
        w = rt.answer({"hidden": False, "events": [{"type": "control", "id": cid, "source": INPUT_PREFIX + page.input, "task": rt.task}]})
        while cid not in rt.controls and w is not None:
            w = rt.answer({})
        wake = (rt.controls[cid][0] - t) * 1000
        sample["hibernate"] = {"visible_private_kib": visible, "hidden_private_kib": hidden, "reclaimed_kib": visible - hidden,
                               "hide_ms": round(pause, 1), "wake_to_input_ms": round(wake, 1)}
    finally:
        rt.stop()
    # the checkpoint: the source's save, then a fresh process from spawn to its first input
    rt = page.run()
    try:
        rt.settle()
        page.first_input(rt)
        rt.settle(5)
        visible = private_kib(rt.p.pid)
        # (task dbd7c) the source's peak resident size before and after the save: a rise is the save's
        peak_before = status_kib(rt.p.pid, "VmHWM")
        pause, report = rt.checkpoint(image)
        peak_after = status_kib(rt.p.pid, "VmHWM")
        if KEEP_IMAGES and image.exists():
            # (task 2f8a2) a copy of the saved image, to compare image sizes and compression afterwards
            arm = "heap" if os.environ.get("MRT_HEAP_IMAGE") == "1" else "binary"
            Path(KEEP_IMAGES).mkdir(parents=True, exist_ok=True)
            shutil.copyfile(image, Path(KEEP_IMAGES) / f"{page.name}-{arm}.ckpt")
        save_phases = rt.save_phases() or {}
    finally:
        rt.stop()
    if EVICT_IMAGE:
        evict(image)
    rt = page.run(restore=image)
    try:
        rt.pump()
        first = ms(rt.spawned)
        page.first_input(rt)
        to_input = ms(rt.spawned)
        sample["checkpoint"] = {"source_private_kib": visible, "save_pause_ms": round(pause, 1), "image_bytes": report.get("bytes"),
                                "records": report.get("records"), "source_peak_rss_before_save_kib": peak_before,
                                "source_peak_rss_kib": peak_after, "save_peak_rise_kib": peak_after - peak_before, "spawn_to_ready_ms": round(first, 1), "spawn_to_input_ms": round(to_input, 1),
                                "restored_private_kib": private_kib(rt.p.pid), "restored_peak_rss_kib": status_kib(rt.p.pid, "VmHWM")}
        sample["checkpoint"].update({"save_" + k + "_ms": v for k, v in save_phases.items()})
        phases = rt.restore_phases() or {}
        sample["checkpoint"].update({"restore_" + k.removesuffix("_ms") + "_ms": v for k, v in phases.items() if not k.endswith("_kib")})
        # (task 0dc13) the peak resident size as each phase closed
        sample["checkpoint"].update({"restore_" + k: v for k, v in phases.items() if k.startswith("peak_")})
        rt.answer({"cleanup": True})
        sample["checkpoint"]["restored_private_after_cleanup_kib"] = private_kib(rt.p.pid)
    finally:
        rt.stop()
    # cold reload: a fresh process loads the page, settles, first input
    rt = page.run()
    try:
        rt.settle()
        settled = ms(rt.spawned)
        page.first_input(rt)
        sample["cold"] = {"spawn_to_settled_ms": round(settled, 1), "spawn_to_input_ms": round(ms(rt.spawned), 1),
                          "private_kib": private_kib(rt.p.pid), "peak_rss_kib": status_kib(rt.p.pid, "VmHWM")}
        rt.answer({"cleanup": True})
        sample["cold"]["private_after_cleanup_kib"] = private_kib(rt.p.pid)
    finally:
        rt.stop()
    return sample


def summarize(samples):
    out = {}
    for path in samples[0]:
        out[path] = {}
        for field in samples[0][path]:
            values = sorted(s[path][field] for s in samples if isinstance(s[path].get(field), (int, float)))
            if values:
                out[path][field] = {"min": values[0], "median": values[len(values) // 2], "max": values[-1]}
    return out


def main():
    names = sys.argv[1:] or list(PAGES)
    work = Path(tempfile.mkdtemp(prefix="mrt-checkpoint-pages-"))
    results = {"profile": PROFILE, "cycles": CYCLES, "runs": RUNS, "binary": BINARY,
               "heap_image": os.environ.get("MRT_HEAP_IMAGE") == "1", "realsite": REALSITE,
               "input": os.environ.get("MRT_CHECKPOINT_INPUT", "buffered"), "warmup": os.environ.get("MRT_CHECKPOINT_WARMUP", "off"),
               "evict_image": EVICT_IMAGE, "input_arms": INPUT_ARMS,
               "revision": subprocess.run(["git", "-C", str(ROOT), "rev-parse", "--short", "HEAD"], capture_output=True, text=True).stdout.strip(),
               "date": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "pages": {}}
    try:
        for name in names:
            page = Page(name, work)
            entry = {}
            print(f"== {name}", flush=True)
            entry["cycles"] = cycles(page) if not MEASURE_ONLY else {"ok": True, "skipped": True}
            print(f"   cycles ok={entry['cycles']['ok']} {entry['cycles'].get('refused', '')}", flush=True)
            if "refused" not in entry["cycles"]:
                if not MEASURE_ONLY:
                    entry["interrupted"] = interrupted(page)
                    print(f"   interrupted ok={entry['interrupted']['ok']}", flush=True)
                    entry["malformed"] = malformed(page)
                    print(f"   malformed ok={entry['malformed']['ok']}", flush=True)
                if INPUT_ARMS:
                    runs = [measure_inputs(page, page.dir / f"measure{i}.ckpt", i) for i in range(RUNS)]
                    checks = [(st, a, r[st][a]) for r in runs for st in ("cached", "evicted") for a in INPUT_ARMS]
                    entry["inputs"] = {"arms": INPUT_ARMS, "runs": runs, "summary": summarize_inputs(runs),
                                       "ok": all(x["same_state"] and x["arm_ok"] and x["exit"] == 0
                                                 and x["resident_pages_before"] == (x["pages"] if st == "cached" else 0)
                                                 for st, a, x in checks)}
                    for st in ("cached", "evicted"):
                        for a in INPUT_ARMS:
                            m = entry["inputs"]["summary"][st][a]
                            print(f"   {st:7} {a:11} input {m['spawn_to_input_ms']['median']} ms, digest "
                                  f"{m.get('restore_open_digest_ms', {}).get('median')} ms, majflt {m['process_majflt']['median']}", flush=True)
                    print(f"   inputs ok={entry['inputs']['ok']}", flush=True)
                    results["pages"][name] = entry
                    continue
                samples = [measure_once(page, page.dir / f"measure{i}.ckpt") for i in range(RUNS)]
                entry["samples"] = samples
                entry["summary"] = summarize(samples)
                s = entry["summary"]
                print(f"   hibernate reclaimed {s['hibernate']['reclaimed_kib']['median']} KiB, wake {s['hibernate']['wake_to_input_ms']['median']} ms; "
                      f"checkpoint {s['checkpoint']['image_bytes']['median']} B, save {s['checkpoint']['save_pause_ms']['median']} ms, "
                      f"restore to input {s['checkpoint']['spawn_to_input_ms']['median']} ms; cold to input {s['cold']['spawn_to_input_ms']['median']} ms", flush=True)
            results["pages"][name] = entry
    finally:
        shutil.rmtree(work, ignore_errors=True)
        OUT.write_text(json.dumps(results, indent=1) + "\n")
    print(f"results: {OUT}")
    bad = [n for n, e in results["pages"].items() if not e["cycles"]["ok"] and "refused" not in e["cycles"]
           or not e.get("inputs", {"ok": True})["ok"]
           or not e.get("interrupted", {"ok": True}).get("ok", True) or not e.get("malformed", {"ok": True}).get("ok", True)]
    if bad:
        print("FAILED:", ", ".join(bad))
        sys.exit(1)


if __name__ == "__main__":
    main()
