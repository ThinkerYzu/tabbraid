"""Check the background driver (background_driver.py, task 9ccca) on disposable pages.

Serves bench/background-fixtures/ on 127.0.0.1:PORT (the frame fixture's child is the same server
as localhost, another site, so it runs in a frame runtime of its own), runs mini_realsites.py with
INTERACTIVE=1 BACKGROUND=1 on each fixture, and fails unless every outcome is the expected one:

  bg-long    scroll       ok         the whole schedule: every point, hibernated and woken, timers ran
  bg-video   pause_video  ok         the same
  bg-frame   none         none       the same, with two runtimes at every point, and the frame
                                     runtime's timer messages reaching the page before and after
                                     the background
  bg-frames2 none         none       the same with two frames of one site: one runtime for both
                                     (Firefox's process per site), both windows' messages arriving
  bg-oneproc none         none       the same, with every kind of frame (task b720e): same-origin,
                                     cross-site with a worker and a nested frame of the page's site,
                                     a cross-site frame navigated and one removed; cross-origin
                                     access denied both ways, messages both ways. FRAMES_IN_PAGE=1:
                                     one runtime (one PID) at every point; else two (page, localhost)
  bg-short   scroll       no_effect  stopped after the action, no memory point, the page measured
  bg-inner   scroll       no_effect  the same (only the window's own scrolling is read)
  bg-throws  scroll       error      the same (the page's scrollBy throws)
  bg-grow    scroll       ok         the feed race of task cc867: a step asked at the document's end
                                     that grows during the pause (step kinds at_end and moved)
  bg-growvp  scroll       ok         the same at width=device-width
  bg-revert  scroll       no_effect  scrolling undone by the page's scroll listener (blocked)
  bg-lockmid scroll       no_effect  the same from the second step on (moved, then blocked)
  bg-noop    scroll       no_effect  the page's scrollBy does nothing (blocked)
  bg-hidden  scroll       ok         the root's overflow hidden: script scrolling still moves it
  bg-idb     scroll       ok         IndexedDB through the background (task 80d08): an upgrade that
                                     waits for the page to close its old connection on versionchange,
                                     then rounds 250 ms apart: a readwrite transaction queued behind another
                                     (must read its value) and an aborted one (must change nothing);
                                     rounds keep growing, no error
  bg-idbframe scroll      ok         the same in a cross-site frame (with FRAMES_IN_PAGE=1 a root
                                     window of the page's runtime)
  bg-hang    scroll       ok         fetches the server never answers, one every 3 s (task 3ed91): in
                                     the hidden tab (suspended on Android) each is answered pending at
                                     the bridge's bound, and no tab op holds the runtime 10 s or more
  bg-fixedwidth scroll    ok         the layout viewport (task 32794): a page with no meta viewport and
                                     a 1002 px minimum width. With VIEWPORTS='{"bg-fixedwidth":
                                     {"layout": [W, H], "inner": [IW, IH]}}' the root's client size is
                                     W x H and innerWidth/innerHeight IW x IH from the first script on,
                                     and each scroll step moves IH; without it, the bridge tab's size
  bg-vpresize scroll      ok         the same for width media queries (CSS and matchMedia) and resize

With MRT_ADB=1 the runtime is on the phone and the bridge is Fenix (use SCRATCH_PROFILE=1 to keep
the app's data); the server is reached there through adb reverse. Run with the Python that has
marionette_driver (a Firefox tree's mach virtualenv), MRT_PHONE_SUPPORT set, FIREFOX_BIN on desktop.

It runs under eatmydata where that is installed, as compare_bridge.py does: on a busy hard disk
Firefox's syncs made a fresh profile's first IndexedDB delete take 21 s, and bg-idb then measured the
disk (task 4f02afb1).

usage: background_check.py OUT.json   (ONLY=bg-long,bg-frame; PORT=8799; BG_WAIT=10)
"""
import functools, http.server, json, os, subprocess, sys, threading

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "tools"))
import run_tests

FIXTURES = os.path.join(HERE, "background-fixtures")
PORT = int(os.environ.get("PORT", "8799"))
PHONE = os.environ.get("MRT_ADB") == "1"
ADB = os.path.expanduser("~/.mozbuild/android-sdk-linux/platform-tools/adb")
CASES = {
    "bg-long": ("long.html", "scroll", "ok"),
    "bg-video": ("video.html", "pause_video", "ok"),
    "bg-frame": ("frame.html", "none", "none"),
    "bg-frames2": ("frames2.html", "none", "none"),
    "bg-oneproc": ("oneproc.html", "none", "none"),
    "bg-short": ("short.html", "scroll", "no_effect"),
    "bg-inner": ("inner.html", "scroll", "no_effect"),
    "bg-throws": ("throws.html", "scroll", "error"),
    "bg-grow": ("grow.html", "scroll", "ok"),
    "bg-growvp": ("growvp.html", "scroll", "ok"),
    "bg-revert": ("revert.html", "scroll", "no_effect"),
    "bg-lockmid": ("lockmid.html", "scroll", "no_effect"),
    "bg-noop": ("noop.html", "scroll", "no_effect"),
    "bg-hidden": ("hidden.html", "scroll", "ok"),
    "bg-idb": ("idb.html", "scroll", "ok"),
    "bg-idbframe": ("idbframe.html", "scroll", "ok"),
    "bg-hang": ("hang.html", "scroll", "ok"),
    "bg-fixedwidth": ("fixedwidth.html", "scroll", "ok"),
    "bg-vpresize": ("vpresize.html", "scroll", "ok"),
}
# step kinds (realsites_phone.step_kind) a scroll fixture must produce (task cc867)
KINDS = {"bg-grow": ("at_end", "moved"), "bg-growvp": ("at_end", "moved"), "bg-revert": ("blocked",), "bg-lockmid": ("moved", "blocked"),
         "bg-noop": ("blocked",)}
FULL = ("fg_raw", "fg", "bg_raw", "bg", "reselected")
FRAMES_IN_PAGE = os.environ.get("FRAMES_IN_PAGE") == "1"
# the runtimes beside the page's a fixture of frames of one other site has: none with FRAMES_IN_PAGE
OTHER = 0 if FRAMES_IN_PAGE else 1


def check(name, r):
    """The ways result `r` of fixture `name` is not what it should be (empty: it passed)."""
    _, _, want = CASES[name]
    b = r.get("background") or {}
    bad = []
    if r.get("error"):
        bad.append("run error: " + str(r["error"])[:200])
    if b.get("error"):
        bad.append("driver error: " + b["error"][:200])
    status = (b.get("action") or {}).get("status")
    if status != want:
        bad.append(f"action {status}, want {want}")
    kinds = (b.get("action") or {}).get("step_kinds") or []
    if [k for k in KINDS.get(name, ()) if k not in kinds]:
        bad.append(f"step kinds {kinds}, want {KINDS[name]} among them")
    if name.startswith("bg-grow") and not any(st.get("request", {}).get("at_end") and st["moved"] <= 0 and st["grew"] > 0
                                     for st in (b.get("action") or {}).get("steps", [])):
        bad.append("no step was asked at the end and grew before it settled (the race not reproduced)")
    points = b.get("points", {})
    if want not in ("ok", "none"):
        if points:
            bad.append(f"memory points after a failed action: {sorted(points)}")
        if r.get("uss_mb") is None:
            bad.append("the page was not measured (no report)")
        return bad
    missing = [p for p in FULL if p not in points]
    if missing:
        bad.append(f"points missing: {missing}")
    if b.get("hidden_by") != "tab" or (b.get("resume") or {}).get("shown_by") != "tab":
        bad.append(f"the tab's own visibilitychange did not come: hidden by {b.get('hidden_by')}, shown by {(b.get('resume') or {}).get('shown_by')}")
    for p in FULL:
        if points.get(p, {}).get("adj_differs"):
            bad.append(f"{p}: runtimes {points[p]['adj_differs']} not at the bridge's oom_score_adj")
    if b.get("hibernated_at_s") is None:
        bad.append("the page never hibernated")
    if (b.get("resume") or {}).get("woken_after_show_s") is None:
        bad.append("the page never woke")
    for what, asked in (b.get("cleanup") or {}).items():
        if asked["missing"]:
            bad.append(f"cleanup {what}: no answer from {asked['missing']}")
    kept = b.get("state_kept", {})
    fx = kept.get("fixture") or [None, None]
    if not (fx[0] and fx[1] and fx[1]["ticks"] > fx[0]["ticks"]):
        bad.append(f"the page's timer did not run on: {fx}")
    if name == "bg-frame":
        counts = {p: points[p]["count"] for p in points}
        if any(c < 1 + OTHER for c in counts.values()):
            bad.append(f"not every point has the frame runtime: {counts}")
        if not (fx[0] and fx[1] and fx[0]["messages"] > 0 and fx[1]["messages"] > fx[0]["messages"] and fx[1]["last"] > fx[0]["last"]):
            bad.append(f"the frame runtime's messages did not keep coming: {fx}")
        frames = r.get("frames") or []
        if not FRAMES_IN_PAGE and not any("report" in f for f in frames):
            bad.append("no frame runtime report")
    if name == "bg-frames2":
        counts = {p: points[p]["count"] for p in points}
        if any(c != 1 + OTHER for c in counts.values()):
            bad.append(f"the two same-site frames are not {'in the page runtime' if FRAMES_IN_PAGE else 'one runtime beside the page'}: {counts}")
        if not (fx[0] and fx[1] and all(fx[0][w] > 0 and fx[1][w] > fx[0][w] for w in ("a", "b"))):
            bad.append(f"both frames' messages did not keep coming: {fx}")
        frames = r.get("frames") or []
        if not FRAMES_IN_PAGE and not any(len(f.get("frames", [])) == 2 and "report" in f for f in frames):
            bad.append(f"no frame runtime ran both frames: {[(f.get('id'), len(f.get('frames', []))) for f in frames]}")
    if name == "bg-oneproc":
        bad += check_oneproc(points, fx, b)
    if name in ("bg-fixedwidth", "bg-vpresize"):
        bad += check_viewport(name, r, b, fx)
    if name == "bg-hang":
        slow = [o for o in r.get("slow_tab_ops") or [] if o["ms"] >= 10000]
        if slow:
            bad.append(f"tab ops held the runtime 10 s or more: {slow[:3]}")
        if not (fx[1] and fx[1].get("started", 0) > (fx[0] or {}).get("started", 0)):
            bad.append(f"no unanswered fetch started through the background: {fx}")
    if name in ("bg-idb", "bg-idbframe") and fx[1]:
        f = fx[1]
        if f.get("errors") or f.get("orderBad") or f.get("abortBad"):
            bad.append(f"IndexedDB: errors {f.get('errors')}, order {f.get('orderBad')}, abort {f.get('abortBad')}")
        if f.get("version") != 2 or not f.get("versionchange"):
            bad.append(f"IndexedDB upgrade: version {f.get('version')}, versionchange {f.get('versionchange')}")
    return bad


def check_viewport(name, r, b, fx):
    """The page's layout viewport and inner size are VIEWPORTS's for it, else the bridge tab's, from
    its first script to the end: in script (innerWidth/innerHeight, the root's client size,
    matchMedia), in layout (width, CSS media queries) and in the scroll steps (task 32794)."""
    bad = []
    spec = json.loads(os.environ.get("VIEWPORTS") or "{}").get(name)
    if isinstance(spec, dict):
        layout, inner = spec["layout"], spec.get("inner") or spec["layout"]
    elif spec:
        layout = inner = spec
    else:
        layout = inner = b.get("viewport")
    src = r.get("viewport_source") or {}
    if spec and (src.get("viewport") != layout or src.get("inner") != inner):
        bad.append(f"viewport_source {src}, want layout {layout}, inner {inner}")
    if b.get("viewport") != layout:
        bad.append(f"runtime --viewport {b.get('viewport')}, want {layout}")
    for label, f in (("after_use", fx[0]), ("final", fx[1])):
        if not f:
            bad.append(f"no fixture state at {label}")
            continue
        if f["parsed"]["inner"] != inner or f["inner"] != inner:
            bad.append(f"{label}: innerWidth/innerHeight at parse {f['parsed']['inner']}, now {f['inner']}, want {inner}")
        if f["resizes"]:
            bad.append(f"{label}: {f['resizes']} resize events (the viewport changed after the first script)")
        if name == "bg-fixedwidth":
            if f["client"] != layout or f["parsed"]["client"] != layout or f["width"] != max(1002, layout[0]):
                bad.append(f"{label}: client at parse {f['parsed']['client']}, now {f['client']}, laid out {f['width']} wide; "
                           f"want {layout}, width {max(1002, layout[0])}")
        else:
            wide = layout[0] >= 1000
            box = 30000 if wide else 20000
            if f["parsed"]["mq1000"] != wide or f["mq1000"] != wide or f["box"] != box or f["mqChanges"]:
                bad.append(f"{label}: media query (parse {f['parsed']['mq1000']}, now {f['mq1000']}, {f['mqChanges']} changes), box {f['box']}, want {wide} and {box}")
    vp = ((b.get("states") or {}).get("loaded") or {}).get("vp") or {}
    if vp.get("inner") != inner:
        bad.append(f"state loaded inner {vp.get('inner')}, want {inner}")
    moved = [st.get("moved") for st in (b.get("action") or {}).get("steps", [])]
    if not moved or any(abs(m - inner[1]) > 1 for m in moved):
        bad.append(f"scroll steps moved {moved}, want {inner[1]} each")
    return bad


def check_oneproc(points, fx, b):
    """bg-oneproc: the runtimes and frames at each point, and what the frames did (b720e)."""
    bad = []
    counts = {p: points[p]["count"] for p in points}
    if any(c != 1 + OTHER for c in counts.values()):
        bad.append(f"runtimes at the points {counts}, want {1 + OTHER}")
    for p in FULL:
        pids = {r["pid"] for r in points.get(p, {}).get("runtimes", [])}
        fr = points.get(p, {}).get("frames") or {}
        urls = sorted((f["url"] or "").rsplit("/", 1)[-1] for f in fr.get("open", []))
        # B and D's second document (E removed, D's first replaced); C, of the page's site under B,
        # is a root window of the page's runtime per site, and with FRAMES_IN_PAGE a window in B's
        # runtime (its runtime's site), listed with the contexts
        want = ["oneproc-cross.html", "oneproc-nav.html?2"] + ([] if FRAMES_IN_PAGE else ["oneproc-nested.html"])
        ctx = [u.rsplit("/", 1)[-1] for u in fr.get("contexts", [])]
        if FRAMES_IN_PAGE and ctx != ["oneproc-nested.html"]:
            bad.append(f"{p}: contexts {ctx}, want C")
        if urls != want:
            bad.append(f"{p}: open frames {urls}, want {want}")
        hosts = {f["host_pid"] for f in fr.get("open", [])}
        if FRAMES_IN_PAGE and (len(pids) != 1 or hosts - pids):
            bad.append(f"{p}: pids {pids}, frame hosts {hosts}: not one process")
    log = b.get("frame_log") or []
    closed = {e["frame"] for e in log if e["op"] == "close"}
    opened = {e["frame"]: (e.get("url") or "").rsplit("/", 1)[-1] for e in log if e["op"] == "open"}
    if sorted(opened[f] for f in closed if f in opened) != ["oneproc-nav.html?1", "oneproc-nav.html?e"]:
        bad.append(f"closed frames {[opened.get(f) for f in closed]}, want D's first document and E")
    f0, f1 = fx
    if not (f0 and f1):
        return bad + [f"no fixture state: {fx}"]
    for k, want in (("pageDenied", "SecurityError"), ("frameDenied", "SecurityError"), ("sameTitle", "same-origin frame"), ("dGen", 2)):
        if f1.get(k) != want:
            bad.append(f"{k} {f1.get(k)!r}, want {want!r}")
    # (C posts to B, which counts it: cFromB)
    for k in ("b", "d", "pongs", "workerTicks", "cFromB"):
        if not ((f0.get(k) or 0) > 0 and (f1.get(k) or 0) > (f0.get(k) or 0)):
            bad.append(f"{k} did not keep growing: {f0.get(k)} -> {f1.get(k)}")
    if f1.get("removedAt") is None or f1["e"] > f1["removedAt"] + 1 or f1["e"] != f0["e"]:
        bad.append(f"the removed frame went on posting: at removal {f1.get('removedAt')}, then {f0.get('e')} -> {f1.get('e')}")
    return bad


class Fixtures(http.server.SimpleHTTPRequestHandler):
    """The fixtures, and /hang (bg-hang): a request held unanswered for HANG_S, then 204."""

    def do_GET(self):
        if self.path.startswith("/hang?"):
            threading.Event().wait(HANG_S)
            try:
                self.send_response(204)
                self.end_headers()
            except OSError:
                pass
            return
        super().do_GET()


HANG_S = 300


def main():
    out = sys.argv[1]
    names = os.environ.get("ONLY", ",".join(CASES)).split(",")
    handler = functools.partial(Fixtures, directory=FIXTURES)
    handler.log_message = lambda *a: None
    server = http.server.ThreadingHTTPServer(("127.0.0.1", PORT), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env = dict(os.environ, INTERACTIVE="1", BACKGROUND="1", ONLY=",".join(names),
               EXTRA_SITES=json.dumps({n: f"http://127.0.0.1:{PORT}/{CASES[n][0]}" for n in names}),
               BG_ACTIONS=json.dumps({n: CASES[n][1] for n in names}),
               MINI_OUT=os.path.abspath(out), MINI_DIR=os.environ.get("MINI_DIR", "realsites-mini-background-check"))
    env.setdefault("BG_WAIT", "10")
    if PHONE:
        # the reverse forward is removed by mrt_phone.close_bridge after each site: set again each time
        env["MRT_REVERSE_PORTS"] = str(PORT)
    try:
        subprocess.run([*run_tests.NO_FSYNC, sys.executable, os.path.join(HERE, "mini_realsites.py")], env=env, check=False)
    finally:
        server.shutdown()
    results = json.load(open(out))
    failures = 0
    for n in names:
        bad = check(n, results.get(n, {"error": "no result"}))
        failures += bool(bad)
        print("PASS" if not bad else "FAIL", n, "; ".join(bad), flush=True)
    results["_check"] = {n: check(n, results.get(n, {})) for n in names}
    json.dump(results, open(out, "w"), indent=1)
    print("failures", failures)
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
