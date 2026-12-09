#!/usr/bin/env python3
"""Measure the opt-in ad frame pilot (task a9f54): the same page with the pilot off and on, and
(task a22d1) with its expansion (mode `expanded`: the rules plus VIEWER_FRAME_AD_EXPANDED), and
(task dd9cd) with the rules written as a scripted policy: mode `script` (the script alone,
VIEWER_FRAME_POLICY_SCRIPT, no rules) and mode `check` (the rules plus a script that answers as
they do and labels each decision agree.* or differ.*, from its facts' built-in decision).

Each run starts the standalone viewer driver (mini_realsites.py, no Firefox) with a fresh profile
(a cold cache), attaches one viewer at a fixed viewport, and samples twice:

  before   the page loaded, then SETTLE seconds with no input (no release trigger)
  after    a fixed scroll path down the page (STEPS scrolls, STEP_S apart), then SETTLE seconds

Each sample has the requests and bytes the API processes fetched (MRT_NET_TRACE; bytes are
response bodies as received), the frame runtimes started so far, the live processes, their CPU
time (the driver's reaped children included) and their PSS, the page runtime's PSS alone, and the
pilot's decisions (frame-policy lines of every runtime: `policy` by decision, `reasons` by decision,
reason and condition, `releases` by trigger), and for live pages the ad server's responses, SafeFrame
containers, creative files and the interactive embeds' frame documents fetched (`ads`), and the GPT slots
the viewer's copy shows resized to a creative (`gpt`: Yahoo's masthead and right-side ads). Each run also has the time from launch until the viewer has
the page's first snapshot (time to usable content) and, for the local fixtures, the time from the
first scroll to the first ad that had been held running (time to the first usable frame), and for
every page the time from the first scroll to the first frame-policy release (any reason).

  python3 bench/frame_ad_measure.py [--runs N] [--rules FILE] [--out FILE] CASE...

A CASE is a URL, or one of the local fixtures: `heavy` (an article with 12 ad slots, each an ad
document with a script that keeps working, an image and a nested sync frame) and
`sync` (task a22d1: `heavy` plus what the rules miss: 6 hidden and 1x1 cross-site
cookie-sync frames of the page, and 2 of each ad's own, one far down and one in view), and
`blank:N` / `none:N` (N ad frames held far down, against N divs: the residual cost of a held
frame's initial window), and (task dd9cd) `many:N` (page script inserts N ad frames far down in
one loop, timed with performance.now, `insert_ms`, then changes the first one's src 2000 times,
`swap_ms`: a decision each without a new window, the decision cost alone). Local fixtures use
the test rules (127.0.0.1's /ads/) and bench/frame-policy/test-rules.js; URLs use --rules (default
bench/frame-ad-rules/reviewed.json) and --script (default bench/frame-policy/reviewed-rules.js).
"""
import argparse
import http.server
import json
import os
import re
import selectors
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import parse_qs, urlsplit
from urllib.error import HTTPError
from urllib.request import Request, urlopen

HERE = Path(__file__).resolve().parent
PAGE_SIZE = os.sysconf("SC_PAGE_SIZE")
TICKS = os.sysconf("SC_CLK_TCK")
VIEWPORT = [1280, 800]
# (task a22d1) what a live page's ads fetched, by URL: Google Ad Manager's ad responses, SafeFrame
# containers, and creative files (Google's image and HTML5 creatives, and DoubleClick's media host)
ADS = {"ad_responses": r"//securepubads\.g\.doubleclick\.net/gampad/ads\b",
       "safeframes": r"\.safeframe\.googlesyndication\.com/",
       "creatives": r"//(tpc\.googlesyndication\.com/(simgad|sadbundle|pimgad)|s0\.2mdn\.net/)",
       # the interactive embeds' frame documents: a YouTube player, Google sign-in, Stripe's fields
       "youtube_embed": r"//www\.youtube(-nocookie)?\.com/embed/",
       "google_signin": r"//accounts\.google\.com/gsi/(iframe|button)",
       "stripe_fields": r"//js\.stripe\.com/v3/elements-inner"}

AD_SCRIPT = "\n".join(["// filler: an ad library's bytes", "/*" + "x" * 120_000 + "*/",
    "let n = 0; const box = document.getElementById('ad');",
    "setInterval(() => { let s = 0; for (let i = 0; i < 2e5; i++) s += Math.sqrt(i); n++;",
    "  box.textContent = 'ad ' + n + ' ' + (s | 0); }, 250);"])
AD_IMAGE = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;" + b"\x00" * 60_000


def heavy_page(port):
    slots = []
    for n in range(12):
        slots.append(f"<p>{'Article text. ' * 120}</p>")
        slots.append(f'<iframe id="ad-{n}" src="http://127.0.0.1:{port}/ads/heavy.html?{n}" width=300 height=250></iframe>')
    return ("<!doctype html><meta charset=utf-8><title>Ad-heavy article</title>"
            "<style>body{font:16px serif;margin:16px;max-width:800px}iframe{display:block;border:0;margin:12px 0}</style>"
            "<h1 id=state>article</h1>" + "".join(slots) +
            "<script>addEventListener('load', () => { document.getElementById('state').textContent = 'article loaded'; });"
            "addEventListener('message', e => { if (e.data && e.data.ran) console.log('ad-ran ' + e.data.ran); });</script>")


def heavy_ad(port, query):
    # (task a22d1, `sync`) an ad's own cookie-sync frames, to another site than its own: one in view
    # (1x1) and one below its fold, which the expanded pilot holds as frames of an ad's runtime
    syncs = "" if not query.startswith("sync-") else (
        f"<iframe src=http://localhost:{port}/sync/frame.html?{query}-a width=1 height=1 style=border:0></iframe>"
        f"<div style=height:2000px></div><iframe src=http://localhost:{port}/sync/frame.html?{query}-b width=1 height=1 style=border:0></iframe>")
    return (syncs + f"<!doctype html><meta charset=utf-8><body style=margin:0><p id=ad>ad</p><img src=/ads/pixel.gif?{query}>"
            f"<iframe src=http://127.0.0.1:{port}/ads/sync.html?{query} width=1 height=1 style=border:0></iframe>"
            f"<script src=/ads/lib.js?{query}></script><script>top.postMessage({{ran: '{query}'}}, '*')</script>")


def sync_page(port):
    """`heavy` plus the cookie-sync frames that match no rule (task a22d1): 3 display:none and 3 1x1
    frames of another site (127.0.0.1's /sync/), each with a script, an image and a pixel"""
    sync = lambda n, style: f'<iframe src="http://127.0.0.1:{port}/sync/frame.html?page-{n}" style="{style}"></iframe>'
    hidden = "".join(sync(n, "display:none") for n in range(3))
    tiny = "".join(sync(n, "width:1px;height:1px;border:0") for n in range(3, 6))
    # hidden ones at the top, 1x1 ones appended at the end of the body, as sync scripts do
    return (heavy_page(port).replace("<h1 id=state>article</h1>", "<h1 id=state>article</h1>" + hidden) + tiny) \
        .replace("/ads/heavy.html?", "/ads/heavy.html?sync-")


def sync_frame(port, query):
    return (f"<!doctype html><meta charset=utf-8><img src=/ads/pixel.gif?sync-{query}>"
            f"<script src=/ads/lib.js?sync-{query}></script>")


def many_page(port, count):
    """(task dd9cd) N ad frames inserted far down by page script in one loop, then the loop's time"""
    return ("<!doctype html><meta charset=utf-8><title>Many frames</title><h1 id=state>many</h1>"
            "<div style=height:4000px></div><div id=box></div><script>"
            f"const box = document.getElementById('box'); const t0 = performance.now();"
            f"for (let n = 0; n < {count}; n++) {{ const f = document.createElement('iframe'); f.width = 300; f.height = 250;"
            f"  f.src = 'http://127.0.0.1:{port}/ads/heavy.html?many-' + n; box.appendChild(f); }}"
            f"console.log('insert-ms {count} ' + (performance.now() - t0).toFixed(2));"
            # then 2000 src changes of the first held frame: a decision each, no new window
            f"const f0 = box.firstChild; const t1 = performance.now();"
            f"for (let n = 0; n < 2000; n++) f0.src = 'http://127.0.0.1:{port}/ads/heavy.html?swap-' + n;"
            f"console.log('swap-ms 2000 ' + (performance.now() - t1).toFixed(2));"
            "addEventListener('load', () => { document.getElementById('state').textContent = 'many loaded'; });</script>")


def blank_page(port, count, frames):
    body = "".join(f'<iframe src="http://127.0.0.1:{port}/ads/heavy.html?{n}" width=300 height=250></iframe>' if frames
                   else '<div style="width:300px;height:250px"></div>' for n in range(count))
    return ("<!doctype html><meta charset=utf-8><title>Blank frames</title><h1 id=state>blank</h1>"
            "<div style=height:4000px></div>" + body +
            "<script>addEventListener('load', () => { document.getElementById('state').textContent = 'blank loaded'; });</script>")


class Fixtures(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        port = self.server.server_port
        url = urlsplit(self.path)
        query = url.query
        kind, data = "text/html; charset=utf-8", None
        if url.path == "/heavy.html":
            data = heavy_page(port)
        elif url.path == "/blank.html":
            q = parse_qs(query)
            data = blank_page(port, int(q["n"][0]), q["kind"][0] == "blank")
        elif url.path == "/many.html":
            data = many_page(port, int(parse_qs(query)["n"][0]))
        elif url.path == "/sync.html":
            data = sync_page(port)
        elif url.path == "/sync/frame.html":
            data = sync_frame(port, query)
        elif url.path == "/ads/heavy.html":
            data = heavy_ad(port, query)
        elif url.path == "/ads/sync.html":
            data = "<!doctype html><p>sync</p>"
        elif url.path == "/ads/lib.js":
            kind, data = "text/javascript", AD_SCRIPT
        elif url.path == "/ads/pixel.gif":
            kind, data = "image/gif", AD_IMAGE
        if data is None:
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        body = data if isinstance(data, bytes) else data.encode()
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def children(pid):
    """All descendants of `pid` (from /proc's parent links)."""
    kids = {}
    for entry in os.listdir("/proc"):
        if entry.isdigit():
            try:
                stat = Path(f"/proc/{entry}/stat").read_text()
            except OSError:
                continue
            ppid = int(stat[stat.rindex(")") + 2:].split()[1])
            kids.setdefault(ppid, []).append(int(entry))
    out, todo = [], [pid]
    while todo:
        for kid in kids.get(todo.pop(), []):
            out.append(kid)
            todo.append(kid)
    return out


def proc_info(pid):
    try:
        stat = Path(f"/proc/{pid}/stat").read_text()
        fields = stat[stat.rindex(")") + 2:].split()
        name = stat[stat.index("(") + 1:stat.rindex(")")]
        rollup = Path(f"/proc/{pid}/smaps_rollup").read_text()
        pss = int(re.search(r"^Pss:\s+(\d+) kB", rollup, re.M).group(1))
        return {"name": name, "cpu": (int(fields[11]) + int(fields[12])) / TICKS,
                "reaped": (int(fields[13]) + int(fields[14])) / TICKS, "pss_kb": pss}
    except (OSError, AttributeError, ValueError):
        return None


class Run:
    def __init__(self, url, rules, tmp, label, expanded=False, script=None):
        self.root = Path(tmp)
        env = {k: v for k, v in os.environ.items()
               if not k.startswith(("MRT_", "API_", "REALSITE", "REPLAY", "BRIDGE_", "MINI_"))
               and k not in ("VIEWER_HTTP", "VIEWER_FRAME_AD_RULES", "VIEWER_FRAME_AD_EXPANDED", "VIEWER_FRAME_POLICY_SCRIPT", "NO_FIREFOX", "INTERACTIVE", "DISPLAY", "WAYLAND_DISPLAY")}
        env.update(VIEWER_HTTP="127.0.0.1:0", FIREFOX_BIN="/nonexistent/firefox", ONLY="demo",
                   EXTRA_SITES=json.dumps({"demo": url}), REALSITES_PROFILE=str(self.root / "profile"),
                   MINI_OUT=str(self.root / "result.json"), MINI_DIR=str(self.root / "logs"),
                   REALSITE_ARGS="--console", MRT_NET_TRACE="1")
        if rules:
            env["VIEWER_FRAME_AD_RULES"] = str(rules)
        if expanded:
            env["VIEWER_FRAME_AD_EXPANDED"] = "1"
        if script:
            env["VIEWER_FRAME_POLICY_SCRIPT"] = str(script)
        self.label = label
        self.stderr = open(self.root / "driver.log", "w")
        self.t0 = time.monotonic()
        self.proc = subprocess.Popen([sys.executable, "-S", str(HERE / "mini_realsites.py")], env=env,
                                     stdout=subprocess.PIPE, stderr=self.stderr, text=True)
        sel = selectors.DefaultSelector()
        sel.register(self.proc.stdout, selectors.EVENT_READ)
        if not sel.select(30):
            raise RuntimeError("service did not start")
        line = self.proc.stdout.readline()
        if not line.startswith("VIEWER_URL "):
            raise RuntimeError(line + (self.root / "driver.log").read_text()[-2000:])
        parsed = urlsplit(line.split()[1])
        self.origin = f"{parsed.scheme}://{parsed.netloc}"
        self.token = parse_qs(parsed.query)["token"][0]
        self.batches = []
        self.navigations = 0
        self.reattached_at = []
        self.media_queries = self.webgl_jobs = 0

    def call(self, path, body=None):
        req = Request(self.origin + "/api/" + path, data=None if body is None else json.dumps(body).encode(),
                      headers={"X-Viewer-Token": self.token, "Content-Type": "application/json"})
        with urlopen(req, timeout=30) as response:
            return json.load(response)

    def attach(self):
        self.session = self.call("attach", {"runtime": "demo", "viewport": VIEWPORT})["session"]
        self.batches = []

    def poll(self):
        try:
            reply = self.call(f"poll?session={self.session}&after={self.batches[-1]['seq'] if self.batches else 0}")
        except HTTPError as e:
            # the page navigated (a redirect by script): its new document takes a new viewer
            if e.code != 409:
                raise
            e.close()
            self.navigations += 1
            self.reattached_at.append(round(time.monotonic() - self.t0, 2))
            self.attach()
            return
        self.batches += reply["batches"]
        if reply.get("mediaType"):
            # the viewer's browser answers canPlayType/isTypeSupported: as Firefox, for the common types
            kind = reply["mediaType"]["type"] or ""
            ok = kind.split(";")[0].strip().lower() in ("video/mp4", "audio/mp4", "video/webm", "audio/webm", "audio/mpeg")
            self.media_queries += 1
            self.call("media-type", {"session": self.session, "id": reply["mediaType"]["id"], "reply": [ok, "probably" if ok else ""]})
        if reply.get("webgl"):
            self.webgl_jobs += 1
        if reply["batches"]:
            self.call("input", {"session": self.session, "ack": self.batches[-1]["seq"], "events": []})

    def log(self, name="demo.log"):
        path = self.root / "logs" / name
        return path.read_text(errors="replace") if path.exists() else ""

    def wait(self, check, timeout):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            self.poll()
            if check():
                return True
            time.sleep(0.25)
        return False

    def idle(self, seconds):
        self.wait(lambda: False, seconds)

    def gpt_slots(self):
        """(task a22d1) Google Ad Manager's slot frames in the viewer's copy (id google_ads_iframe_*):
        how many there are, and which GPT resized from its 1x1 placeholder to a creative's size (its
        style's width and height, set when the creative rendered), by slot name"""
        attrs = {}
        def walk(spec):
            if isinstance(spec, dict):
                if spec.get("n") == "iframe":
                    attrs[spec["i"]] = dict(a[:2] for a in spec.get("a", []) if len(a) > 1)
                for c in spec.get("c", []) + [spec.get("r"), spec.get("f")]:
                    walk(c)
        for b in self.batches:
            for op in b["ops"]:
                if op[0] == "c":
                    for spec in op[2]:
                        walk(spec)
                elif op[0] == "rf":
                    walk(op[2])
                elif op[0] == "a" and op[1] in attrs:
                    attrs[op[1]] = dict(a[:2] for a in op[2] if len(a) > 1)
        slots = {a["id"].rsplit("/", 1)[-1]: a.get("style", "") for a in attrs.values() if a.get("id", "").startswith("google_ads_iframe_")}
        sized = {}
        for name, style in slots.items():
            m = re.search(r"width: (\d+)px; height: (\d+)px", style)
            if m and int(m.group(1)) > 1:
                sized[name] = f"{m.group(1)}x{m.group(2)}"
        return {"slots": len(slots), "rendered": sized}

    def policy_lines(self):
        """The frame-policy lines of the page's runtime and of every frame runtime (ad-runtime holds)"""
        logs = self.root / "logs"
        return [l[l.index("frame-policy ") + 13:] for p in [logs / "demo.log", *sorted(logs.glob("demo-frame*.log"))] if p.exists()
                for l in p.read_text(errors="replace").splitlines() if "frame-policy " in l]

    def sample(self):
        logs = self.root / "logs"
        requests = bytes_ = 0
        ads = {k: [0, 0] for k in ADS}
        for api in logs.glob("*-api-*.log"):
            for m in re.finditer(r"^net-trace \S+ (\S+) .* bytes (\d+)$", api.read_text(errors="replace"), re.M):
                requests += 1
                bytes_ += int(m.group(2))
                for k, pattern in ADS.items():
                    if re.search(pattern, m.group(1)):
                        ads[k][0] += 1
                        ads[k][1] += int(m.group(2))
        procs = {pid: proc_info(pid) for pid in children(self.proc.pid)}
        procs = {pid: p for pid, p in procs.items() if p}
        driver = proc_info(self.proc.pid)
        pids = self.call("runtimes")
        page_pid = pids[0]["pid"] if pids else None
        lines = self.policy_lines()
        policy = [l.split()[0] for l in lines]
        field = lambda l, k: next((w[len(k) + 1:] for w in l.split() if w.startswith(k + "=")), None)
        reasons = [" ".join(x for x in (l.split()[0], field(l, "reason"), field(l, "cond")) if x) for l in lines if l.split()[0] != "access"]
        releases = [field(l, "by") for l in lines if l.split()[0] == "release"]
        # (task dd9cd) the scripted policy: its decisions by label (agree.*/differ.* in mode check),
        # its fallbacks by why (script=pass, budget, ...), and its error and off lines
        decided = [l for l in lines if l.split()[0] in ("defer", "eager")]
        script = {"labels": {}, "fallbacks": {}, "failures": sum(1 for l in lines if l.startswith("script-"))}
        for l in decided:
            if field(l, "reason") == "script":
                k = (field(l, "rule") or "-") + (" geometry" if field(l, "trigger") == "geometry" else "")
                script["labels"][k] = script["labels"].get(k, 0) + 1
            elif field(l, "script"):
                script["fallbacks"][field(l, "script")] = script["fallbacks"].get(field(l, "script"), 0) + 1
        return {"t": round(time.monotonic() - self.t0, 2), "requests": requests, "bytes": bytes_,
                "frame_runtimes": len(list(logs.glob("demo-frame*.log"))),
                "live_runtimes": sum(1 for p in procs.values() if p["name"].startswith("realsite")),
                "cpu_s": round(sum(p["cpu"] for p in procs.values()) + (driver["reaped"] if driver else 0), 2),
                "driver_cpu_s": round(driver["cpu"], 2) if driver else None,
                "pss_mb": round(sum(p["pss_kb"] for p in procs.values()) / 1024, 1),
                "page_pss_mb": round(procs[page_pid]["pss_kb"] / 1024, 1) if page_pid in procs else None,
                "policy": {k: policy.count(k) for k in sorted(set(policy))},
                "reasons": {k: reasons.count(k) for k in sorted(set(reasons))},
                "releases": {k: releases.count(k) for k in sorted(set(releases))},
                "script": script,
                "ads": {k: {"requests": n, "kb": round(b / 1024)} for k, (n, b) in ads.items()},
                "gpt": self.gpt_slots()}

    def scroll(self, y, task):
        """Scroll the page's copy to `y`, as the viewer does (after the page's last scroll)."""
        for _ in range(3):
            self.poll()
            if not self.batches:
                time.sleep(0.5)
                continue
            seq = next((op[1] for b in reversed(self.batches) for op in reversed(b["ops"]) if op[0] == "scroll"), 0)
            try:
                self.call("input", {"session": self.session, "ack": self.batches[-1]["seq"], "events": [
                    {"type": "scroll", "iface": "UIEvent", "target": 0, "active": None, "task": task, "bubbles": True,
                     "cancelable": False, "composed": False, "fields": {}, "scroll": [0, y], "scrollSeq": seq}]})
                return
            except HTTPError as e:
                if e.code != 409:
                    raise
                e.close()
                self.navigations += 1
                self.attach()

    def stop(self):
        try:
            self.call("stop", {})
            self.proc.wait(timeout=30)
        except Exception:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
        self.proc.stdout.close()
        self.stderr.close()


def measure(url, rules, label, settle, steps, step_s, height, expanded=False, script=None):
    with tempfile.TemporaryDirectory(prefix="mrt-ad-measure-", dir=os.environ.get("TMPDIR"),
                                     delete=not os.environ.get("FRAME_AD_MEASURE_KEEP")) as tmp:
        run = Run(url, rules, tmp, label, expanded, script)
        try:
            run.attach()
            # usable content: the viewer has the page's copy (its first snapshot with elements)
            loaded = run.wait(lambda: any(op[0] in ("n", "s", "c") for b in run.batches for op in b["ops"]), 60)
            t_load = round(time.monotonic() - run.t0, 2)
            run.idle(settle)
            before = run.sample()
            # (many:N) the insertion loop's time, from the page's console
            insert_ms = [float(m) for m in re.findall(r"insert-ms \d+ ([\d.]+)", run.log())]
            swap_ms = [float(m) for m in re.findall(r"swap-ms \d+ ([\d.]+)", run.log())]
            ran_before = run.log().count("ad-ran ")
            t_scroll = time.monotonic()
            first_release = first_policy_release = None
            releases_before = sum(1 for l in run.policy_lines() if l.startswith("release "))
            for i in range(1, steps + 1):
                run.scroll(int(height * i / steps), i)
                end = time.monotonic() + step_s
                while time.monotonic() < end:
                    run.poll()
                    if first_release is None and run.log().count("ad-ran ") > ran_before:
                        first_release = round(time.monotonic() - t_scroll, 2)
                    if first_policy_release is None and sum(1 for l in run.policy_lines() if l.startswith("release ")) > releases_before:
                        first_policy_release = round(time.monotonic() - t_scroll, 2)
                    time.sleep(0.1)
            run.idle(settle)
            after = run.sample()
        finally:
            run.stop()
        result = json.loads((run.root / "result.json").read_text()).get("demo", {}) if (run.root / "result.json").exists() else {}
        return {"label": label, "load_seen": loaded, "insert_ms": insert_ms, "swap_ms": swap_ms, "t_load_s": t_load, "before": before, "after": after,
                "first_ad_after_scroll_s": first_release, "first_release_after_scroll_s": first_policy_release, "js_errors": result.get("js_errors"), "reattached": run.navigations, "reattached_at": run.reattached_at, "media_queries": run.media_queries, "webgl_jobs": run.webgl_jobs,
                "hibernations": len(result.get("interactive_hibernations") or []), "navigations": result.get("navigations"), "exit": run.proc.returncode}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("cases", nargs="+")
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--rules", default=str(HERE / "frame-ad-rules" / "reviewed.json"))
    ap.add_argument("--settle", type=float, default=8.0)
    ap.add_argument("--steps", type=int, default=4)
    ap.add_argument("--step-s", type=float, default=1.5)
    ap.add_argument("--height", type=int, default=12000, help="the scroll path's end (px)")
    ap.add_argument("--script", help="mode script's policy (default: reviewed-rules.js for URLs, test-rules.js for the fixtures)")
    ap.add_argument("--modes", default="off,on", help="off, on (the rules), expanded, script and check, comma-separated")
    ap.add_argument("--out")
    args = ap.parse_args()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixtures)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    port = server.server_port
    with tempfile.TemporaryDirectory(prefix="mrt-ad-rules-") as rules_dir:
        test_rules = Path(rules_dir) / "rules.json"
        test_rules.write_text(json.dumps({"rules": [{"id": "test-ads", "host": "127.0.0.1", "path": "/ads/"}]}))
        # (task dd9cd) mode check's script: check-reviewed.js, with the test rule for the fixtures
        check = HERE / "frame-policy" / "check-reviewed.js"
        test_check = Path(rules_dir) / "check-test.js"
        test_check.write_text(re.sub(r"(?ms)^const RULES = \[.*?^\];", 'const RULES = [["test-ads", "127.0.0.1", "/ads/"]];', check.read_text()))
        out = []
        for case in args.cases:
            if case == "heavy":
                url, rules = f"http://localhost:{port}/heavy.html", test_rules
            elif case == "sync":
                url, rules = f"http://localhost:{port}/sync.html", test_rules
            elif case.startswith("many:"):
                url, rules = f"http://localhost:{port}/many.html?n={case.split(':')[1]}", test_rules
            elif case.startswith(("blank:", "none:")):
                kind, n = case.split(":")
                url, rules = f"http://localhost:{port}/blank.html?n={n}&kind={kind}", test_rules
            else:
                url, rules = case, Path(args.rules)
            local = rules == test_rules
            scripts = {"script": Path(args.script) if args.script else HERE / "frame-policy" / ("test-rules.js" if local else "reviewed-rules.js"),
                       "check": test_check if local else check}
            for run in range(args.runs):
                for mode in args.modes.split(","):
                    r = measure(url, rules if mode in ("on", "expanded", "check") else None, f"{case} {mode} #{run + 1}",
                                args.settle, args.steps, args.step_s, args.height, mode == "expanded", scripts.get(mode))
                    r.update(case=case, mode=mode, run=run + 1)
                    print(json.dumps(r), flush=True)
                    out.append(r)
    server.shutdown()
    if args.out:
        Path(args.out).write_text(json.dumps(out, indent=1))


if __name__ == "__main__":
    main()
