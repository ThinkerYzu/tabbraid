"""Stage 6, phase 1: live sites in the mini runtime, their network, cookies and storage forwarded to
Firefox through the bridge (DESIGN "The bridge, as built in phase 1").

For each site, in a fresh Firefox on a copy of the test profile (as bench/firefox_realsites.py):
  1. the bridge tab: about:blank, its browsingContext.allowJavascript set to false, then the site's
     URL (the site's origin, cookies and logins; none of its code runs)
  2. the document, fetched through the bridge tab, written to bench/realsites-mini/<site>.html
  3. mrt-js's `realsite` on it: every request it writes on its stdout runs in the bridge tab
     (Marionette's content sandbox, the page's principal), the reply goes back on its stdin
  4. its last request is the report (memory, element counts, scripts, the missing-API log)
Writes bench/mini_realsites.json; the documents and the runtime's stderr (bench/realsites-mini/,
not in git: third-party content).

usage (from a Firefox source tree, under Xvfb):
  FIREFOX_BIN=.../firefox xvfb-run -a ./mach python /path/to/mini_realsites.py
  ONLY=cnn,amazon     sites (default: cnn,amazon, phase 1's two)
  EXTRA_SITES='{"name": "url"}'   more sites by name, such as a local test page (compare_idb.py)
  REALSITE_ARGS="--console"   extra arguments for realsite (--timer-limit MS, --max-flushes N: no budget by default)
  INTERACTIVE=1       run the page on the real clock until its bridge tab or window is closed (or
                      INTERACTIVE_S=N seconds after load), then measure it; run without xvfb-run to see the tab
  RENDER=1            render the mini runtime's final DOM in a Firefox tab (JS off, the site's origin)
                      and take screenshots of it and of the real page: realsites-mini/<site>-*.png
  REPLAY=fill|replay  through mitmproxy, from the site's recording (bench/replay.py; DESIGN "Replay");
                      results go to mini_realsites_replay.json unless MINI_OUT is set
START_AT_URL=1      no first visit with JS on, and the runtime opens the site's URL as given, not the one where that
                    visit ended: for a test page, whose scripts would leave their stored data in the profile
                    before the runtime runs them, or change the page's URL (compare_bridge.py)
RESUME=1            sites already in MINI_OUT without an error are kept, not run again
REALSITE_WRAP="heaptrack -o FILE" MRT_EXIT_AFTER_REPORT=1   realsite under a heap profiler (GAPS A16)
BRIDGE_LEAN=1       the bridge tab never loads the page: it opens a small document of the page's origin (a 404
                    at /__mrt_lean_bridge__), fetches the document and serves the runtime from there, as
                    a bridge that renders nothing would (SPEC decision 14); the referrer of its requests
                    is that URL, and the page's final URL after redirects is the replay's recorded one
BRIDGE_MEMORY=1     at the report, the memory of Firefox's processes (after a GC and CC everywhere; plain, then
                    after "Minimize memory usage"): each process's unique and anonymous memory and the windows
                    it holds, and for the bridge tab's process its window by category and its images
                    (with MRT_ADB=1 PACKAGE=org.mozilla.geckoview_example, also each content process's smaps)
                    With API_PROCESS, also each mrt-api's unique and anonymous memory, plain and after its `trim`
                    op (`api_memory`: what memory pressure would give back). Every run lists the bridge tab's
                    ops by kind with their Marionette round trips (`tab_ops`)
BRIDGE_SERIES=1     with BRIDGE_MEMORY, two more plain points 30 and 60 s after the first, before the minimize; on
                    the phone first `quiet`: the bridge's process every 15 s for 60 s and after a minimize
                    alone, with no memory report in between (mrt_phone.quiet_series)
BRIDGE_IDB_STOP=1   with BRIDGE_MEMORY, first end the IndexedDB transactions the bridge keeps open (idb_bridge.js
                    keepOpen spins a request after another while the runtime waits: task 4898)
BRIDGE_PRESS=1      with BRIDGE_MEMORY on the phone, last: memory pressure up to lmkd's first kill below
                    the cached apps, and the bridge's process read again (mrt_phone.pressure_point)
MRT_BRIDGE_DROP=MS  with MRT_HIBERNATE_AT, MS after hibernating the page asks for its bridge tab to be dropped
                    (SPEC decision 14): the tab is closed, and a new one, with the frames' <iframe>s, is made
                    when a request needs it (DESIGN "Bridge recovery, as tested"); `bridge_recovery` lists the
                    drop and the rebuild, with the virtual time, the request that needed it and the pids.
                    MRT_WAKE_AT=MS shows the page again (realsite)
BRIDGE_SANDBOX=reuse  the runtime's plain requests run in one Marionette content sandbox kept for the
                    whole run, not in a new one each (task 4898: the harness's share of the bridge)
                    (SPEC decision 14: the bridge's cost belongs in the comparison); `bridge_memory`.
                    With MRT_ADB, Fenix's processes, by dumpsys meminfo (task bbc6, mrt_phone.memory_reports)
MRT_ADB=1           the runtime on a phone (task 6da8, bench/mrt_phone.py): realsite under /data/local/tmp/mrt
                    through adb, release Fenix as the bridge (replay only; FIREFOX_BIN is not needed); with
                    HEAP_SCAN the pages are read by the phone's memdump; MRT_PAGEOUT=S: after the report the
                    runtime pages its anonymous memory out into zram and stays S seconds, while zram's use is read
VIEWER_HTTP=127.0.0.1:8765  keep one runtime alive and serve an attachable HTTP viewer (ONLY=name).
                    Implies NO_FIREFOX=1 and API_PROCESS=all; open the printed VIEWER_URL in any browser.
MRT_DIRECT_FETCH=0  route the standalone viewer’s fetch and image jobs through Python. Headless-only runs opt in with 1.
MRT_DIRECT_COOKIE=0  send the standalone viewer's document.cookie reads and writes through Python. By default
                    (task ba430) a window asks its API process over the direct channel; MRT_DIRECT_FETCH=0 also
                    selects Python.
MRT_DIRECT_CRYPTO=0  send Web Crypto operations through Python. By default (task 4ea38) a viewer runtime's
                    windows and workers ask their API process over the direct channel, which keeps the
                    keys in the same per-site table; headless runs follow MRT_DIRECT_FETCH=1.
MRT_DIRECT_WS=0     send WebSocket calls (open, poll, send, close) through Python. By default (task 8b043) a viewer
                    runtime's windows and workers make them over the direct channel, on the same connection table;
                    headless runs follow MRT_DIRECT_FETCH=1.
MRT_DIRECT_STORAGE=0  send localStorage calls through Python. By default (task fe183) a viewer runtime's windows
                    ask their API process over the direct channel, from the same per-partition store;
                    headless runs follow MRT_DIRECT_FETCH=1.
MRT_DIRECT_IDB=0    send IndexedDB calls through Python. By default (task 9a797) a viewer runtime's windows and
                    workers make them over the direct channel, on the API process's one table of connections and
                    transactions; headless runs follow MRT_DIRECT_FETCH=1.
MRT_DIRECT_PERMISSIONS=0  send permissions calls (navigator.permissions, Notification's permission, geolocation's
                    answer, navigator.storage) through Python. By default (task 6a3e0) a viewer runtime's windows
                    and workers ask their API process over the direct channel, from the same per-partition store;
                    headless runs follow MRT_DIRECT_FETCH=1.
MRT_DIRECT_WEBGL=0  send the standalone viewer runtime's WebGL batches through the launcher, which waits for the
                    viewer's reply. By default they run in the API process over the direct channel (task bd856) and
                    reach the viewer after the answer, to be drawn.
MRT_DIRECT_DOCUMENT=0  the driver writes each viewer document to a file for its runtime. By default (task 4df38)
                    the first document, a window's first document and each navigation's document stay in the
                    API process that fetched them, and the runtime takes them once over the direct channel.
MRT_DIRECT_ENV=0  a standalone viewer runtime asks env of the driver. By default (task 32cdd) it asks its API
                    process over a connection the driver grants before it starts, with the document's part of
                    the reply (env_context) in the grant. MRT_ENV_TRACE=1 writes each env reply and its route to
                    the runtime's log.
MRT_DIRECT_MEDIA=0  the viewer's /media/ loads (media Range chunks, copy images) start their API-process jobs
                    over its pipe and poll them every 20 ms. By default (task a5bfb) each /media/ response
                    starts and waits on them over a launcher connection of its own, granted for media only.
                    Closing/disconnecting the viewer leaves the runtime running. Ctrl+C stops it.
VIEWER_CONTROL=FILE  with VIEWER_HTTP: runtime control (bench/runtime_control.py). The listener starts
                    before any runtime and outlives it; ONLY/EXTRA_SITES name an optional first page,
                    else the slot starts empty. A bearer token for POST /control/<op> is written to FILE
                    (mode 600). Ctrl+C stops the runtime and the service. page.evaluate's helper
                    (bench/runtime_control.js) is put before any MRT_EVAL_BEFORE script.
VIEWER_MCP=FILE     with VIEWER_HTTP: runtime control served as MCP at /mcp (bench/mcp_service.py) on
                    the ASGI frontend, as VIEWER_CONTROL but with MCP's bearer token written to FILE and
                    no /control/<op>. Needs tools/requirements-mcp.txt (tools/view.py --mcp).
VIEWER_MCP_STDIO=1  with VIEWER_HTTP: serve MCP over the client's pipes (tools/view.py --mcp-stdio).
                    The viewer stays on loopback; closing stdin ends the driver and the page.
VIEWER_MCP_KEEP_VISIBLE=1  with VIEWER_MCP or VIEWER_MCP_STDIO: page.* tool calls keep a page with no viewer
                    attached visible, until 5 s after the last one (task d71c6, tools/view.py
                    --mcp-keep-visible). Off without it: such a page hibernates between the calls.
VIEWER_MCP_FILES=JSON  with runtime control: an array of the folders whose files page.set_files may give
                    a page (tools/view.py --mcp-files). None without it.
VIEWER_FRONTEND=asgi  serve the viewer on the ASGI frontend (bench/viewer_asgi.py) without MCP, for
                    checks; the standard library's serves it otherwise.
VIEWER_PARENT_ORIGIN=ORIGIN  allow this exact HTTP(S) origin to embed the viewer for transport=parent.
VIEWER_GL_MAX_BATCHES=N  tests: the viewer's WebGL replay journal holds N batches (10000) before it overflows.
VIEWER_FRAME_AD_RULES=FILE  with VIEWER_HTTP: the opt-in ad frame pilot (task ded77, bench/frame_ad_rules.py):
                    a cross-site HTTP(S) frame matching a rule of FILE waits until it nears the viewport
                    or the viewer asks for it (tools/view.py --frame-ad-rules). Off without it.
VIEWER_FRAME_AD_EXPANDED=1  with VIEWER_FRAME_AD_RULES: the expanded pilot (task f07c5): also holds a
                    cross-site frame that is display: none or 1 x 1 out of view, and the frames of an
                    ad's runtime (tools/view.py --frame-ad-expanded).
VIEWER_FRAME_POLICY_SCRIPT=FILE  with VIEWER_HTTP: the opt-in scripted frame policy (task 85de4,
                    bench/frame_policy_script.py): FILE's decide(facts) says load, defer or pass for
                    a frame's HTTP(S) navigation; pass and failures leave it to the ad rules, if any
                    (tools/view.py --frame-policy-script).
VIEWER_PROXY_RESOURCES=1  with VIEWER_HTTP: the copy's display resources (images, stylesheets and their
                    imports, CSS images and fonts, posters, tracks) load from the viewer service through
                    the API process, and its frame's CSP refuses any other origin (task 6ba8a,
                    tools/view.py --proxy-resources). Off without it: the copy loads them directly.
VIEWER_MEDIA_REPLAY_UNLIMITED=1  disable HTTP MSE replay byte/command retention quotas.
                    Retained memory can grow without bound; live transport and decoder limits still apply.
                    Startup option; absent or any value other than 1 keeps the bounded default.
MISSING_LOG=0      no missing-API log (missing_apis): realsite installs it (MRT_MISSING_LOG=1) on every run but the
                    HTTP viewer's, since its proxies show in the page's prototype chains (GAPS B141); wpt_run.py sets 0.
NO_FIREFOX=1       run with mrt-api only: no Firefox, Marionette, display or ./mach needed. Defaults to
                    API_PROCESS=all; incompatible with interactive/rendered/phone runs and API_ENV_CHECK.
                    API_ENV=/path/to/env.json selects an optional comparison environment recording (otherwise the
                    built-in desktop profile is used). Missing explicit context recordings and Firefox-only requests
                    fail explicitly; unsupported_ops lists the latter. REALSITES_PROFILE seeds stores as usual.
API_SLOW_MS=150     on stderr, each request a runtime made that the driver took that long to serve (handle-slow:
                    the runtime, op, call, URL) and each API-process call that long (api-slow: the site, and
                    how much of it waited for the site's process to finish another runtime's call) (task 79471)
API_PROCESS=crypto,storage,cookie,fetch  the op kinds sent to an API process of our own, bench/../mrt-api
                    (SPEC decision 27, DESIGN "Phase 6"), not to the bridge tab: a comma list, or `all` for every kind it
                    implements (API_KINDS); one process per site, `api_process` in the results counts the calls and
                    their round trips. Its cookie jar and localStorage are SQLite files in realsites-mini/<site>-api-store,
                    seeded from the test profile. With fetch (which needs cookie) the page's requests and its document's
                    go out from it, through the replay's proxy; with cookie and not fetch, the page's cookie writes are
                    also made in the tab and Firefox's jar is copied back after the tab's network use (`cookie_sync`).
                    idb serves origin-scoped native IndexedDB in the partition SQLite store (fresh, not seeded from Firefox IDB).
                    mediaType is unsupported in plain standalone mode; HTTP viewers and Firefox bridge mode query their real browser backend.
                    permissions answers original-origin queries from persistent profile decisions/default policy, with no viewer-origin UI.
                    image (needs fetch,cookie) decodes network/data/blob images there, returning dimensions without keeping pixels.
                    webgl (needs image) runs the page's WebGL on real OpenGL ES contexts there (EGL surfaceless, Mesa's
                    llvmpipe unless MRT_GL=default); an HTTP viewer then only draws (GAPS B169).
                    ws (needs cookie) makes the page's WebSockets there; env answers the browser's identity from a
                    recording of this Firefox (realsites-env/<build>[-replay].json, made from the tab the first time).
                    With fetch and env routed the run has no bridge tab until the page makes a request only the tab
                    serves, then a lean one (`bridge_tab` in the results: by which request); a bridge drop ends the
                    API processes too. API_ENV_CHECK=1 keeps the tab and compares env with it (`api_process.env_check`).
                    Unset, the bridge tab answers everything. API_BIN=PATH another mrt-api binary
BACKGROUND=1        with INTERACTIVE=1: the matched background measurement (task 9ccca, bench/background_driver.py):
                    the site's scripted use run in the runtime, the bridge tab put in the background and
                    brought back, the memory of every runtime and of the bridge at each point
                    (`background` in the results). Implies MRT_FRAME_REAL_CLOCK=1: the frame runtimes run
                    on the real clock beside the page, each served by a thread of its own
FRAMES_IN_PAGE=1    every frame of another site, wherever nested, runs in the page's runtime as a root window
                    (DESIGN G3's op 14), not in a runtime of its site: one realsite process and one SpiderMonkey
                    runtime for the page and all its frames (the task b720e experiment; DESIGN "Experiment: one
                    process for a page and all its frames"). Each window keeps its origin's global, its bridge-tab
                    context and partition; messages, loads and closes still go through the driver. Firefox bridge only
VIEWPORTS='{"amazon": {"layout": [980, 1833], "inner": [1002, 1874.1]}}'  (or [W, H] for both) lay a
                    site's page out at this layout viewport, in CSS px, instead of the bridge tab's inner size,
                    and give its top window that innerWidth/innerHeight (task 32794: Fenix lays a page without
                    <meta name=viewport> out at its 980 px desktop width and zooms it out to fit content wider
                    than that, while the lean bridge tab is a width=device-width page). VIEWPORTS=match takes
                    each site's from the BG_MATCH run's Firefox probe (viewport.loaded: client, inner). Frames
                    keep their frame element's size. The source is kept in the result (viewport_source)
HEAP_SCAN=1         at the report, the runtime's resident anonymous memory split into SpiderMonkey's GC chunks
                    and the rest, and its DOM as saved (Dom::to_bytes), each compressed (bench/heap_compress.py)
Every request the runtime makes through the bridge is listed in realsites-mini/<site>-requests.jsonl
(method, URL, status or error), to diff against the proxy's log of a Firefox run.
"""
import atexit, contextlib, errno, functools, json, os, queue, re, resource, select, shlex, shutil, subprocess, sys, tempfile, threading, time, uuid

VIEWER_MCP_STDIO = bool(os.environ.get("VIEWER_HTTP")) and os.environ.get("VIEWER_MCP_STDIO") == "1"
if VIEWER_MCP_STDIO:
    # Reserve the original pipes before driver startup or any child can write to stdout.
    mcp_stdin = os.fdopen(os.dup(0), "rb")
    mcp_stdout = os.fdopen(os.dup(1), "w", encoding="utf-8", newline="\n")
    with open(os.devnull, "rb") as devnull:
        os.dup2(devnull.fileno(), 0)
    os.dup2(2, 1)

import firefox_exit
# This process serves every runtime's requests, each runtime's on a thread of its own: the page's and,
# beside a page with ad frames, hundreds of frame runtimes', most of them waking on short timers. A
# thread that wants the GIL waited for each runnable one's 5 ms switch interval, so the page's
# bridge calls took 0.2-1 s and its thread stalled while scrolling Yahoo (B368, task d8d08). A 0.5 ms
# interval gave the page 17 s of CPU in 20 s instead of 10-16 and halved its stalls over a second.
sys.setswitchinterval(0.0005)


def raise_descriptor_limit():
    """Raise this process's open-files soft limit as Firefox does at startup
    (toolkit/xre/nsAppRunner.cpp IncreaseDescriptorLimits): to 65536, or to the hard limit if
    that is lower; never lowered. Called once at import, before any child is made (they inherit it).

    Each live frame runtime holds two or three descriptors here (its pipes), so an ad-heavy page
    reaches the common default soft limit of 1024 at a few hundred live frames (Yahoo, B365).
    MRT_NOFILE_RAISE=0 keeps the inherited limit, to test the EMFILE paths."""
    if os.environ.get("MRT_NOFILE_RAISE") == "0":
        return
    want = 65536
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    if soft == resource.RLIM_INFINITY or soft >= want or soft >= hard:
        return
    try:
        resource.setrlimit(resource.RLIMIT_NOFILE, (want if hard == resource.RLIM_INFINITY else min(want, hard), hard))
    except (ValueError, OSError) as e:
        print(f"setrlimit(RLIMIT_NOFILE): {e!r}", file=sys.stderr, flush=True)


raise_descriptor_limit()


def viewport_override(name):
    """What VIEWPORTS sets for site `name` (task 32794): the layout viewport [width, height] in CSS px
    (realsite --viewport: the initial containing block, what width media queries and the root's
    clientWidth/clientHeight see), the top window's [innerWidth, innerHeight], and where they came
    from; (None, None, None) without it. Fenix zooms a page wider than its layout viewport out to fit,
    so the two differ there: Amazon's 980 x 1833 layout and 1002 x 1874.1 inner size."""
    spec = os.environ.get("VIEWPORTS")
    if not spec:
        return None, None, None
    if spec == "match":
        run = json.load(open(os.environ["BG_MATCH"]))
        probe = ((run.get(name) or {}).get("viewport") or {}).get("loaded") or {}
        if not probe.get("inner") or not probe.get("client"):
            raise SystemExit(f"VIEWPORTS=match: {os.environ['BG_MATCH']} has no viewport.loaded for {name}")
        return ([int(probe["client"][0]), int(probe["client"][1])], list(probe["inner"]),
                {"from": "BG_MATCH viewport.loaded (layout: client, inner: inner)", "run": os.environ["BG_MATCH"]})
    size = json.loads(spec).get(name)
    if not size:
        return None, None, None
    if isinstance(size, dict):
        return [int(v) for v in size["layout"]], list(size.get("inner") or size["layout"]), {"from": "VIEWPORTS"}
    return [int(size[0]), int(size[1])], [size[0], size[1]], {"from": "VIEWPORTS"}


VIEWER_HTTP = os.environ.get("VIEWER_HTTP")
# the missing-API log of every realsite this starts (they inherit the environment), not the viewer's
if os.environ.get("MISSING_LOG") != "0" and not VIEWER_HTTP:
    os.environ.setdefault("MRT_MISSING_LOG", "1")
NO_FIREFOX = os.environ.get("NO_FIREFOX") == "1" or bool(VIEWER_HTTP)
# (task 64af4) Persistent checkpoints of the page and its frame runtimes, on the real-clock path of
# the HTTP viewer (VIEWER_HTTP) and on the Firefox bridge (task 5f15f: the merged loop, or
# INTERACTIVE=1 with MRT_FRAME_REAL_CLOCK=1): CHECKPOINT_PROFILE=ID starts every runtime prepared
# for checkpoints (realsite --checkpoint-profile, and its partition); CHECKPOINT_SAVE=DIR with CHECKPOINT_SAVE_AFTER=S
# has them all saved together S seconds after the page started (Frames.checkpoint: published to DIR
# all at once, or nothing; CHECKPOINT_TIMEOUT=S, default 30, for the runtimes to answer), then
# CHECKPOINT_EXIT=1 stops the run; CHECKPOINT_RESTORE=DIR starts the
# page and its frames from DIR's images instead of their documents (Frames.restore_frames).
CHECKPOINT_PROFILE = os.environ.get("CHECKPOINT_PROFILE")
CHECKPOINT_SAVE = os.environ.get("CHECKPOINT_SAVE")
CHECKPOINT_SAVE_AFTER = float(os.environ.get("CHECKPOINT_SAVE_AFTER", "0") or 0)
CHECKPOINT_RESTORE = os.environ.get("CHECKPOINT_RESTORE")
# (task 4726a) how long the runtimes have to save before nothing is published (a large page's save
# can take longer than the default)
CHECKPOINT_TIMEOUT = float(os.environ.get("CHECKPOINT_TIMEOUT", "30"))
if (CHECKPOINT_SAVE or CHECKPOINT_RESTORE) and not CHECKPOINT_PROFILE:
    sys.exit("CHECKPOINT_SAVE and CHECKPOINT_RESTORE need CHECKPOINT_PROFILE")
CHECKPOINT_MANIFEST = json.load(open(os.path.join(CHECKPOINT_RESTORE, "manifest.json"))) if CHECKPOINT_RESTORE else None


def checkpoint_args(partition, image=None):
    """realsite's arguments for persistent checkpoints (task 64af4): prepared under CHECKPOINT_PROFILE
    and `partition`, and made from `image` (a file of CHECKPOINT_RESTORE) when given."""
    if not CHECKPOINT_PROFILE:
        return []
    args = ["--checkpoint-profile", CHECKPOINT_PROFILE, "--checkpoint-partition", partition]
    return args + (["--restore", os.path.join(CHECKPOINT_RESTORE, image)] if image else [])
if NO_FIREFOX and any(os.environ.get(k) == "1" for k in ("INTERACTIVE", "RENDER", "MRT_ADB", "API_ENV_CHECK")):
    sys.exit("NO_FIREFOX=1 cannot use INTERACTIVE, RENDER, MRT_ADB or API_ENV_CHECK")
if not NO_FIREFOX:
    from marionette_driver.marionette import Marionette
    from marionette_driver import errors

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import replay
import heap_compress
import kept_files
import firefox_process_files
HEAP_SCAN = os.environ.get("HEAP_SCAN") == "1"
BRIDGE_MEMORY = os.environ.get("BRIDGE_MEMORY") == "1"
BRIDGE_LEAN = os.environ.get("BRIDGE_LEAN") == "1"
BRIDGE_SANDBOX = os.environ.get("BRIDGE_SANDBOX", "new")
BRIDGE_SERIES = os.environ.get("BRIDGE_SERIES") == "1"
BRIDGE_PRESS = os.environ.get("BRIDGE_PRESS") == "1"
BRIDGE_IDB_STOP = os.environ.get("BRIDGE_IDB_STOP") == "1"
PHONE = os.environ.get("MRT_ADB") == "1"
if PHONE:
    import mrt_phone
PAGEOUT = os.environ.get("MRT_PAGEOUT")
BIN = os.environ.get("FIREFOX_BIN") if PHONE or NO_FIREFOX else os.environ["FIREFOX_BIN"]
PROFILE = os.environ.get("REALSITES_PROFILE", os.path.expanduser("~/.cache/mrt-realsites-profile"))
REALSITE = os.environ.get("REALSITE_BIN", os.path.join(HERE, "..", "mrt-js", "target", "release", "realsite"))
# MINI_DIR: another directory for the documents and logs, so that two runs (a phone's, a desktop's) do not mix
OUT_DIR = os.path.join(HERE, os.environ.get("MINI_DIR", "realsites-mini"))
CONSOLE_DIR = os.environ.get("MRT_CONSOLE_DIR", os.path.join(HERE, "realsites-console"))
VIEWER_STORE = os.environ.get("MRT_VIEWER_STORE") if VIEWER_HTTP else None
VIEW_W, VIEW_H = 1489, 844
WALL_LIMIT = int(os.environ.get("WALL_LIMIT", "1200"))  # seconds per site
FRAME_WAIT = 10  # seconds a cross-origin frame's <iframe> in the bridge tab has to start its navigation
RENDER = os.environ.get("RENDER") == "1"
START_AT_URL = os.environ.get("START_AT_URL") == "1"
# INTERACTIVE=1: the page runs on the real clock until its bridge tab is closed (Ctrl-C would end
# Firefox and the replay proxy too) or INTERACTIVE_S seconds after it loaded, then is measured (SPEC decision 25); no WALL_LIMIT
INTERACTIVE = os.environ.get("INTERACTIVE") == "1"
INTERACTIVE_S = float(os.environ["INTERACTIVE_S"]) if os.environ.get("INTERACTIVE_S") else None
# BACKGROUND=1: the background driver (bench/background_driver.py, task 9ccca) runs from the page's
# waits; its frame runtimes run on the real clock (MRT_FRAME_REAL_CLOCK=1, realsite --interactive
# --frame), as Firefox's frame processes run beside the page's, not stepped on the virtual clock
BACKGROUND = os.environ.get("BACKGROUND") == "1"
# TESTDRIVER=1 (bench/wpt_run.py): the runtime performs testdriver.js's WebDriver actions itself
# (DESIGN "WebDriver input for the WPT runner", task df66f); for WPT runs only
TESTDRIVER = os.environ.get("TESTDRIVER") == "1"
if BACKGROUND:
    if not INTERACTIVE:
        sys.exit("BACKGROUND=1 needs INTERACTIVE=1")
    os.environ["MRT_FRAME_REAL_CLOCK"] = "1"
    # the bridge on the phone with Gecko's process priority manager on (mrt_phone.bridge)
    os.environ.setdefault("BRIDGE_CFG", "cfg-lmkd.yaml")
    # a lean bridge tab that renders nothing (SPEC decision 14), as the phone's earlier runs had; with
    # BG_MIRROR=1 the tab shows the runtime's copy of the page, its media playing, as INTERACTIVE does
    if os.environ.get("BG_MIRROR") != "1":
        os.environ["MRT_NO_MIRROR"] = "1"
REAL_FRAMES = INTERACTIVE and os.environ.get("MRT_FRAME_REAL_CLOCK") == "1"
# (task 5f15f) an interactive bridge page whose frame runtimes stay at their first step of the merged
# loop has no moment when all of them are at a boundary: its checkpoints need them on the real clock
if CHECKPOINT_PROFILE and INTERACTIVE and not REAL_FRAMES and not VIEWER_HTTP:
    sys.exit("CHECKPOINT_PROFILE with INTERACTIVE=1 needs MRT_FRAME_REAL_CLOCK=1 (frame runtimes on the real clock)")
FRAMES_IN_PAGE = os.environ.get("FRAMES_IN_PAGE") == "1"
# (bridge.js's becomeRootFrame gives a root window of the page's runtime the partition key's
# foreign-ancestor bit, right for a frame of the page's site under another site's frame, wrong for a
# frame of another site; the bridge tab ignores the bit and partitions by its own <iframe>, the API
# process would not)
if FRAMES_IN_PAGE and (NO_FIREFOX or os.environ.get("API_PROCESS")):
    sys.exit("FRAMES_IN_PAGE=1 needs the Firefox bridge tab: not NO_FIREFOX (each frame a runtime) or API_PROCESS")

# the same pages as bench/firefox_realsites.py
SITES = {
    "facebook": "https://www.facebook.com/",
    "instagram": "https://www.instagram.com/",
    "gdocs": os.environ.get("GDOC_URL", "https://docs.google.com/"),
    "gmail": "https://mail.google.com/mail/u/0/#inbox",
    "x": "https://x.com/home",
    "youtube": "https://www.youtube.com/watch?v=jNQXAC9IVRw",
    "gmaps": "https://www.google.com/maps/@48.8566,2.3522,15z",
    "reddit": "https://www.reddit.com/r/AskReddit/top/?t=week",
    "amazon": "https://www.amazon.com/s?k=laptop",
    "cnn": "https://www.cnn.com/",
}
# EXTRA_SITES='{"name": "url"}': more pages, such as a local test page
SITES.update(json.loads(os.environ.get("EXTRA_SITES", "{}")))
NAMES = os.environ.get("ONLY", "cnn,amazon").split(",")
if "gdocs" in NAMES and not os.environ.get("GDOC_URL") and "gdocs" not in json.loads(os.environ.get("EXTRA_SITES", "{}")):
    sys.exit("Set GDOC_URL to your own document, or override gdocs in EXTRA_SITES.")
VIEWER_MCP = os.environ.get("VIEWER_MCP") if VIEWER_HTTP else None
# (task ded77) the ad frame pilot's rules, read once at the start: a standalone viewer launch only
FRAME_AD_RULES = None
if os.environ.get("VIEWER_FRAME_AD_RULES"):
    import frame_ad_rules
    if not VIEWER_HTTP:
        sys.exit("VIEWER_FRAME_AD_RULES needs VIEWER_HTTP (the standalone viewer)")
    try:
        FRAME_AD_RULES = frame_ad_rules.load(os.environ["VIEWER_FRAME_AD_RULES"])
    except ValueError as e:
        sys.exit(f"VIEWER_FRAME_AD_RULES: {e}")
# (task f07c5) the expanded ad frame pilot, on top of the rules
FRAME_AD_EXPANDED = os.environ.get("VIEWER_FRAME_AD_EXPANDED") == "1"
if FRAME_AD_EXPANDED and not FRAME_AD_RULES:
    sys.exit("VIEWER_FRAME_AD_EXPANDED needs VIEWER_FRAME_AD_RULES")
# (task 85de4) the scripted frame policy, read once at the start: a standalone viewer launch only
FRAME_POLICY_SCRIPT = None
if os.environ.get("VIEWER_FRAME_POLICY_SCRIPT"):
    import frame_policy_script
    if not VIEWER_HTTP:
        sys.exit("VIEWER_FRAME_POLICY_SCRIPT needs VIEWER_HTTP (the standalone viewer)")
    try:
        FRAME_POLICY_SCRIPT = frame_policy_script.load(os.environ["VIEWER_FRAME_POLICY_SCRIPT"])
    except ValueError as e:
        sys.exit(f"VIEWER_FRAME_POLICY_SCRIPT: {e}")
# a top-level window another page opened (DESIGN "Top-level windows in the HTTP viewer", GAPS B188):
# the request that opened it and the link to its opener's driver (bench/viewer_windows.py)
WINDOW = OPENER_LINK = None
if VIEWER_HTTP and os.environ.get("MRT_WINDOW"):
    import viewer_windows
    WINDOW = viewer_windows.opening_request(int(os.environ["MRT_WINDOW"]))
if WINDOW is not None and os.environ.get("MRT_WINDOW_FD"):
    OPENER_LINK = viewer_windows.ChildLink(WINDOW, int(os.environ["MRT_WINDOW_FD"]))
VIEWER_CONTROL = (os.environ.get("VIEWER_CONTROL") or VIEWER_MCP) if VIEWER_HTTP else None
CONTROL_ENABLED = VIEWER_CONTROL or VIEWER_MCP_STDIO
if CONTROL_ENABLED and not os.environ.get("ONLY"):
    NAMES = []
if VIEWER_HTTP and len(NAMES) != (0 if CONTROL_ENABLED and not NAMES else 1):
    sys.exit("VIEWER_HTTP serves one runtime per process; select it with ONLY=name")

PREFS = {
    "marionette.allowSystemAccess": True,
    "app.normandy.enabled": False, "messaging-system.rsexperimentloader.enabled": False,
    "app.update.disabledForTesting": True, "app.update.auto": False, "app.update.enabled": False,
    "datareporting.policy.dataSubmissionEnabled": False, "toolkit.telemetry.enabled": False,
    "browser.aboutwelcome.enabled": False, "browser.shell.checkDefaultBrowser": False,
}

JS_OFF = "gBrowser.selectedBrowser.browsingContext.allowJavascript = false;"

# One request from the mini runtime, run in the bridge tab's content sandbox. `window` is the page's
# window seen through Xrays: its WebIDL methods and attributes, none of the page's own JS.
# a bridge fetch Firefox has not answered by then stays in flight in the runtime (a long poll)
PENDING_MS = 5000
# a tab op slower than this is listed in the result (slow_tab_ops) and printed (task 3ed91)
SLOW_OP_MS = int(os.environ.get("SLOW_OP_MS", "3000"))
API_SLOW_MS = float(os.environ.get("API_SLOW_MS", "0"))
# Marionette's script timeout for the session (seconds), and for a bridge op while the bridge tab is
# hidden or being hidden (task 3ed91). On Android Gecko suspends an inactive tab's window
# (dom.suspend_inactive.enabled): its timers stop, so an op bounded by window.setTimeout (a fetch, an
# image or a WebSocket open Firefox has not answered in PENDING_MS) never returns, and the runtime's
# thread stayed in the call until the script timed out, 90 s or 300 s (Facebook's background,
# task e0ea4). There the op gets this much, and its timeout is taken as the bound it would have
# reached (op_at_bound)
SCRIPT_TIMEOUT_S = 90
OP_HIDDEN_TIMEOUT_S = float(os.environ.get("OP_HIDDEN_TIMEOUT_S", str(PENDING_MS / 1000 + 2)))


class TracedLock:
    """Frames.mlock with LOCK_TRACE=1 (task 40579): an RLock that records, while the background
    driver hides or shows the tab (`leaving`, `hidden`), each outermost hold or wait longer than
    0.2 s with its caller, in `trace` (seconds of the real clock)."""

    def __init__(self, frames):
        self.lock = threading.RLock()
        self.frames = frames
        self.local = threading.local()
        self.trace = []

    def __enter__(self):
        depth = getattr(self.local, "depth", 0)
        t_ask = time.time()
        self.lock.acquire()
        if depth == 0:
            f = sys._getframe(1)
            self.local.held = (t_ask, time.time(), f"{f.f_code.co_name}:{f.f_lineno}")
        self.local.depth = depth + 1
        return self

    def __exit__(self, *exc):
        self.local.depth -= 1
        if self.local.depth == 0:
            t_ask, t_got, who = self.local.held
            t_end = time.time()
            fr = self.frames
            watching = fr.leaving or fr.hidden or fr.hidden_override is not None
            if watching and (t_end - t_got > 0.2 or t_got - t_ask > 0.2) and len(self.trace) < 2000:
                self.trace.append({"who": who, "thread": threading.current_thread().name, "ask": round(t_ask, 3),
                                   "wait_ms": round((t_got - t_ask) * 1000), "hold_ms": round((t_end - t_got) * 1000)})
        self.lock.release()
        return False


def set_script_timeout(m, seconds):
    """Marionette's script timeout set to `seconds`, unless it is already (the value is kept on `m`:
    each change is a round trip). Callers that change it otherwise (mrt_phone, chrome_async) put
    back the value kept here."""
    if getattr(m, "mrt_script_timeout", None) != seconds:
        m.timeout.script = seconds
        m.mrt_script_timeout = seconds

OP = """const [req] = arguments; const done = arguments[arguments.length - 1];
const PENDING_MS = """ + str(PENDING_MS) + """;
(async () => {
  switch (req.op) {
    case "env": {
""" + open(os.path.join(HERE, "browser_env.js")).read() + """
    }
    case "fetch": {
      const init = {method: req.method || "GET", credentials: req.credentials || "same-origin", headers: req.headers || [], redirect: req.redirect || "follow"};
      // the page's mode (an opaque answer for no-cors), cache, referrer policy, keepalive and integrity
      for (const k of ["mode", "cache", "referrerPolicy", "keepalive", "integrity"]) if (req[k] !== undefined && req[k] !== "") init[k] = req[k];
      // a script element with crossorigin
      if (req.script) { init.mode = "cors"; init.credentials = /^use-credentials$/i.test(req.crossOrigin) ? "include" : "same-origin"; }
      if (req.requestReferrer !== undefined) init.referrer = req.requestReferrer;
      // a binary request body (YouTube's protobuf POSTs) comes as base64
      if (init.method !== "GET" && init.method !== "HEAD") {
        if (req.bodyBase64 != null) {
          // the page's own Uint8Array: the sandbox's typed arrays cannot cross the Xray into fetch
          const bin = window.atob(req.bodyBase64), bytes = new window.wrappedJSObject.Uint8Array(bin.length);
          for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
          init.body = bytes;
        }
        else if (req.body != null) init.body = req.body;
        // a body the page gave as a stream: Firefox's rules for one (HTTP/2, a CORS preflight, no
        // second sending) come with a stream here too
        if (req.streamingBody && init.body !== undefined && "duplex" in window.Request.prototype) {
          init.body = new window.Response(init.body).body;
          init.duplex = "half";
        }
      }
      // a fetch Firefox has not answered in PENDING_MS is a long poll the server (or the replay,
      // replay_addon.py LONG_POLL_S) holds open: the runtime keeps it in flight, as the page in
      // Firefox has it in flight while it is measured, instead of the runtime waiting on it
      const t0 = Date.now();
      const r = await Promise.race([window.fetch(req.url, init), new Promise(done => window.setTimeout(() => done(null), PENDING_MS))]);
      if (!r) return {pending: true};
      const headers = [];
      r.headers.forEach((v, k) => headers.push([k, v]));
      const type = r.headers.get("content-type") || "";
      // text as text; anything else as base64, so its bytes survive: media segments a page appends
      // to a SourceBuffer, binary APIs, and images and fonts too, as only a page's own fetches and
      // XHRs come here, never an <img>'s (task 85f3: Instagram's ring animation is served as
      // image/x.fb.keyframes and read as an ArrayBuffer; session 49: YouTube's SVG icons)
      // Text in a charset other than UTF-8 comes as both: r.text() is UTF-8, and an XHR decodes the
      // bytes with the charset (task 09c9); scripts, sheets and documents read the text. A request
      // with `bytes` (an XHR whose overriding type has a charset) gets only the bytes
      let body = null, bodyBase64 = null;
      const charset = (/;\\s*charset\\s*=\\s*"?([^";]*)/i.exec(type) || [])[1];
      const utf8 = !charset || /^\\s*(utf-?8|unicode-1-1-utf-8|unicode11utf8|unicode20utf8|x-unicode20utf8)\\s*$/i.test(charset);
      // base64 made by the page's FileReader (the sandbox cannot read the page's ArrayBuffer)
      const base64Of = blob => new Promise((resolve, reject) => {
        const fr = new window.FileReader();
        fr.onload = () => resolve(fr.result.slice(fr.result.indexOf(",") + 1));
        fr.onerror = () => reject(fr.error);
        fr.readAsDataURL(blob);
      });
      // the body by the same deadline: a stream the server keeps open (X's live_pipeline/events,
      // text/event-stream) has its headers at once and never ends, and waiting on it held the driver,
      // and so the runtime, until the script timed out (task 0e92)
      const LATE = {};
      const late = new Promise(done => window.setTimeout(() => done(LATE), Math.max(0, t0 + PENDING_MS - Date.now())));
      const unfinished = await Promise.race([late, (async () => {
        if (!req.noBody) {
          if (type === "" || req.script || /^text\\/|json|xml|javascript|ecmascript|html|x-www-form-urlencoded|mpegurl/i.test(type)) {
            if (req.bytes) bodyBase64 = await base64Of(await r.blob());
            else if (utf8 || req.script) body = await r.text();
            else {
              const blob = await r.blob();
              body = await blob.text();
              bodyBase64 = await base64Of(blob);
            }
          } else bodyBase64 = await base64Of(await r.blob());
        }
      })()]);
      if (unfinished === LATE) return {pending: true};
      return {status: r.status, statusText: r.statusText, url: r.url, redirected: r.redirected, type: r.type, headers, body, bodyBase64, took: Date.now() - t0};
    }
    case "image": {
      // an <img> of the runtime's (bridge.js, GAPS B128): Firefox loads it as an image of this tab's
      // document, not in it; the answer is whether it loaded and its size, with the time it took
      // (no pixels). A blob: URL of the runtime's comes as its bytes, loaded as a data: URL
      const t0 = window.performance.now();
      const img = new window.Image();
      if (req.crossOrigin !== null && req.crossOrigin !== undefined) img.setAttribute("crossorigin", req.crossOrigin);
      if (req.referrerPolicy) img.setAttribute("referrerpolicy", req.referrerPolicy);
      const url = req.bodyBase64 != null ? "data:" + (req.type || "").replace(/[,;].*/, "") + ";base64," + req.bodyBase64 : req.url;
      // one Firefox has not finished in PENDING_MS stays loading in the runtime, as a long fetch does
      const ok = await new Promise(resolve => {
        img.addEventListener("load", () => resolve(true));
        img.addEventListener("error", () => resolve(false));
        img.src = url;
        window.setTimeout(() => resolve(null), PENDING_MS);
      });
      if (ok === null) return {pending: true};
      return {ok, width: img.naturalWidth, height: img.naturalHeight, ms: window.performance.now() - t0};
    }
    case "mediaType":
      // Firefox's own answers (its platform's codecs): MediaSource.isTypeSupported and canPlayType
      return [window.MediaSource ? window.MediaSource.isTypeSupported(req.type) : false, window.document.createElement("video").canPlayType(req.type)];
    case "permissions": {
      // navigator.permissions.query and navigator.storage's estimate, persisted and persist, answered
      // by Firefox for the page's origin (its permission manager and quota manager), with the time
      // Firefox took, which the runtime waits on its clock
      const t0 = window.performance.now();
      const answer = await (async () => {
        try {
          if (req.call === "query") {
            const desc = window.wrappedJSObject.JSON.parse(JSON.stringify(req.desc));
            const status = await window.navigator.permissions.query(desc);
            return {value: {name: status.name, state: status.state}};
          }
          // Notification.permission, and requestPermission (the bridge tab has no user activation,
          // so Firefox's front-end cancels the request; one still pending is never answered)
          if (req.call === "notification") return {value: window.Notification.permission};
          // a geolocation request made in this tab (task 09c9): the error's code, or the position, or
          // pending when Firefox has not answered (a prompt someone could still answer)
          if (req.call === "geolocation") {
            const value = await Promise.race([new Promise(done => window.navigator.geolocation.getCurrentPosition(
              p => done({position: {timestamp: p.timestamp, coords: JSON.parse(window.wrappedJSObject.JSON.stringify(p.coords.toJSON()))}}),
              e => done({code: e.code}), {timeout: PENDING_MS})),
              new Promise(done => window.setTimeout(() => done(null), PENDING_MS))]);
            return value === null ? {pending: true} : {value};
          }
          if (req.call === "requestNotification") {
            const value = await Promise.race([window.Notification.requestPermission(),
                                              new Promise(done => window.setTimeout(() => done(null), PENDING_MS))]);
            return value === null ? {pending: true} : {value};
          }
          // persist() waits on a doorhanger unless the origin's own permission is saved
          if (req.call === "persist") {
            const value = await Promise.race([window.navigator.storage.persist(),
                                              new Promise(done => window.setTimeout(() => done(null), PENDING_MS))]);
            return value === null ? {pending: true} : {value};
          }
          return {value: await window.navigator.storage[req.call]()};
        } catch (e) {
          return {error: {name: e.name, message: e.message}};
        }
      })();
      // the dictionary out of the page's compartment
      if (answer.value && typeof answer.value === "object") answer.value = JSON.parse(window.wrappedJSObject.JSON.stringify(answer.value));
      answer.ms = window.performance.now() - t0;
      return answer;
    }
    case "cookie":
      if ("value" in req) { window.document.cookie = req.value; return null; }
      return window.document.cookie;
    case "storage": {
      // localStorage only: sessionStorage is the tab's, kept in the runtime (SPEC decision 14)
      const s = window[req.area];
      if (req.call === "length") return s.length;
      if (req.call === "names") {
        const names = [];
        for (let i = 0; i < s.length; i++) names.push(s.key(i));
        return names;
      }
      if (req.call === "items") {
        // (B222) every item in order, when keys and values come to at most args[0] UTF-16 units
        const items = [];
        let size = 0;
        for (let i = 0; i < s.length; i++) {
          const k = s.key(i), v = s.getItem(k);
          size += k.length + v.length;
          if (size > req.args[0]) return null;
          items.push([k, v]);
        }
        return items;
      }
      if (req.call === "setItem") {
        // false: the quota is exceeded (the runtime throws QuotaExceededError)
        try { s.setItem(...req.args); } catch (e) { if (e.name === "QuotaExceededError") return false; throw e; }
        return true;
      }
      const v = s[req.call](...req.args);
      return v === undefined ? null : v;
    }
  }
  throw new Error("unknown request " + req.op);
})().then(ok => done({ok: ok === undefined ? null : ok}), e => done({err: String(e)}));"""


# The mini runtime's DOM in place of the page's, in a tab on the site's URL with JS off: same origin
# (fonts, CORS, cookies for images), Firefox loads the stylesheets and images; no script runs.
SWAP_DOM = """const [html] = arguments;
const doc = new window.DOMParser().parseFromString(html, "text/html");
const root = window.document.importNode(doc.documentElement, true);
window.document.replaceChild(root, window.document.documentElement);
return window.document.querySelectorAll("*").length;"""


# The runtime's document copied into the bridge tab (bridge.js mirrorFlush, which lists the ops): run in
# one sandbox kept across calls, whose `mirrorNodes` maps the runtime's ids to the tab's nodes (0 is
# the document), and `mirrorIds` the other way, for the owner's input (INPUT_CAPTURE). A node the ops
# name that the tab lacks is skipped; an attribute or rule Firefox refuses is dropped. A "scroll" op
# (the page's scroll: its number, x, y) moves the tab there at once.
MIRROR_APPLY = open(os.path.join(HERE, "http-viewer", "adopted.js")).read() + """const [ops] = arguments;
const doc = window.document;
const nodes = globalThis.mirrorNodes || (globalThis.mirrorNodes = new Map([[0, doc]]));
const ids = globalThis.mirrorIds || (globalThis.mirrorIds = new WeakMap([[doc, 0]]));
const XHTML = "http://www.w3.org/1999/xhtml";
// (a media element's blob: src names the runtime's MediaSource, nothing in the tab: the tab's
// element gets its own, MEDIA_SETUP's attach)
const isMedia = el => el.namespaceURI === XHTML && (el.localName === "video" || el.localName === "audio");
// (an attribute in a namespace, as SVG's xlink:href, comes with it third: B426)
const setAttrs = (el, attrs) => {
  const key = (ns, name) => (ns || "") + " " + name;
  const want = new Set(attrs.map(([name, , ns]) => key(ns, name)));
  for (const attr of Array.from(el.attributes)) if (!want.has(key(attr.namespaceURI, attr.name))) el.removeAttributeNode(attr);
  for (const [name, value, ns] of attrs) {
    if (name === "src" && value.startsWith("blob:") && isMedia(el)) continue;
    try {
      if (!ns) { if (el.getAttribute(name) !== value) el.setAttribute(name, value); }
      else if (el.getAttributeNS(ns, name.slice(name.indexOf(":") + 1)) !== value) el.setAttributeNS(ns, name, value);
    } catch (e) {}
  }
};
const kidsOf = node => (node.localName === "template" && node.namespaceURI === XHTML ? node.content : node);
// the rules last given to each sheet, by id: Firefox parses a <style> again from its text when it is
// moved, so they are given again to one that moves
const rules = globalThis.mirrorRules || (globalThis.mirrorRules = new Map());
const setRules = (node, list) => {
  const sheet = node.sheet;
  if (!sheet) return;
  try { while (sheet.cssRules.length) sheet.deleteRule(sheet.cssRules.length - 1); } catch (e) { return; }
  for (const rule of list) {
    try { sheet.insertRule(rule, sheet.cssRules.length); }
    catch (e) { refused.count++; if (refused.examples.length < 5) refused.examples.push(e.name + ": " + rule.slice(0, 200)); }
  }
};
const refused = { count: 0, examples: [] };
const mediaRefused = { count: 0, examples: [] };
// a parent's children made `kids`, moving only those out of place (a move of a <style> drops its
// rules in Firefox); the moved ones are returned
// The driver's own <iframe>s (mrt-frame-N, mrt-ctx-N: a frame runtime's context, Frames.open) are not
// the page's and stay where they are: removed, a frame would lose its document (task 9ccca)
const pinned = k => k.nodeType === 1 && k.localName === "iframe" && /^mrt-(frame|ctx)-\\d+$/.test(k.id);
function syncChildren(parent, kids) {
  const want = new Set(kids);
  for (const k of Array.from(parent.childNodes)) if (!want.has(k) && !pinned(k)) k.remove();
  const moved = [];
  let cur = parent.firstChild;
  for (const k of kids) {
    while (cur && pinned(cur) && !want.has(cur)) cur = cur.nextSibling;
    if (cur === k) { cur = cur.nextSibling; continue; }
    if (k.parentNode) moved.push(k);
    parent.insertBefore(k, cur);
  }
  while (cur) { const next = cur.nextSibling; if (!pinned(cur)) cur.remove(); cur = next; }
  return moved;
}
function build(spec) {
  if (typeof spec === "number") return nodes.get(spec) || null;
  let node;
  if (spec.t !== undefined) node = doc.createTextNode(spec.t);
  else if (spec.m !== undefined) node = doc.createComment(spec.m);
  else {
    try { node = doc.createElementNS(spec.s || XHTML, spec.n); } catch (e) { node = doc.createElement("span"); }
    setAttrs(node, spec.a);
    const kids = spec.c.map(build).filter(Boolean);
    kidsOf(node).append(...kids);
    if (spec.r) shadow(node, spec.r);
  }
  nodes.set(spec.i, node);
  ids.set(node, spec.i);
  return node;
}
function shadow(host, spec) {
  let root = host.shadowRoot;
  try { root = root || host.attachShadow({ mode: "open", delegatesFocus: !!spec.f }); } catch (e) { return; }
  nodes.set(spec.i, root);
  ids.set(root, spec.i);
  if (globalThis.inputWatch) globalThis.inputWatch(root);
  if (globalThis.mediaWatch) globalThis.mediaWatch(root);
  root.replaceChildren(...spec.c.map(build).filter(Boolean));
  mirrorAdoptedSheets(root, spec.adopted);
}
let applied = 0;
for (const op of ops) {
  const [kind, id, arg] = op;
  if (kind === "u") { try { window.history.replaceState(null, "", id); } catch (e) {} continue; }
  if (kind === "scroll") {
    // the page scrolled (its `seq`, then x, y): the tab goes there at once; the scroll event this
    // gives the tab is the echo (INPUT_CAPTURE), the runtime having fired its own
    const before = [window.scrollX, window.scrollY];
    window.scrollTo({ left: arg, top: op[3], behavior: "instant" });
    globalThis.mirrorScrollSeq = id;
    const after = [window.scrollX, window.scrollY];
    globalThis.mirrorScrollEcho = before[0] === after[0] && before[1] === after[1] ? null : after;
    continue;
  }
  if (kind === "escroll") {
    // an element scroll container the page scrolled (id, x, y, seq): the tab's copy goes there
    const el = nodes.get(id);
    if (el) el.scrollTo({ left: arg, top: op[3], behavior: "instant" });
    continue;
  }
  if (kind === "focus") {
    // the element the page focused (id, or 0 for none, then seq): the tab's copy takes the focus; its
    // focus and blur events are not the owner's (INPUT_CAPTURE)
    globalThis.mirrorFocusSeq = arg;
    globalThis.mirrorPress = null;
    const el = id ? nodes.get(id) : null;
    let active = doc.activeElement;
    while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
    globalThis.mirrorPageFocus = true;
    try {
      if (el) el.focus({ preventScroll: true });
      else if (active && active !== doc.body) active.blur();
    } finally { globalThis.mirrorPageFocus = false; }
    continue;
  }
  if (kind === "pc") {
    // the page cancelled the owner's press of that task (INPUT_CAPTURE's `mirrorPress`): the focus it
    // moved in the tab goes back, unless there was another press or the focus moved again since
    const press = globalThis.mirrorPress;
    globalThis.mirrorPressUndone = id;
    if (!press || id < press.task) continue;
    globalThis.mirrorPress = null;
    let active = doc.activeElement;
    while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
    globalThis.mirrorPageFocus = true;
    try {
      if (press.focus && press.focus !== doc.body) { if (press.focus !== active && press.focus.isConnected) press.focus.focus({ preventScroll: true }); }
      else if (active && active !== doc.body) active.blur();
    } finally { globalThis.mirrorPageFocus = false; }
    continue;
  }
  if (kind === "m") {
    // what the page asked of its media (MEDIA_SETUP), after the nodes it names
    try { globalThis.mediaApply(id); } catch (e) { mediaRefused.count++; if (mediaRefused.examples.length < 5) mediaRefused.examples.push(id.o + " " + e.name + ": " + e.message); }
    continue;
  }
  if (kind === "adopted") {
    let el = doc.getElementById("__mrt_adopted");
    if (!el && doc.head) { el = doc.createElement("style"); el.id = "__mrt_adopted"; doc.head.append(el); }
    if (el) el.textContent = id;
    continue;
  }
  const node = nodes.get(id);
  if (!node) continue;
  applied++;
  if (kind === "c") {
    const kids = arg.map(build).filter(Boolean);
    if (rules.has(id)) rules.delete(id);
    if (node === doc) {
      for (const k of Array.from(doc.childNodes)) if (k.nodeType === 1 || k.nodeType === 8) k.remove();
      doc.append(...kids);
    } else {
      for (const k of syncChildren(kidsOf(node), kids)) {
        if (k.nodeType !== 1) continue;
        for (const el of [k, ...k.querySelectorAll("style, link")]) {
          for (const [rid, list] of rules) if (nodes.get(rid) === el) setRules(el, list);
        }
      }
    }
  } else if (kind === "a") setAttrs(node, arg);
  else if (kind === "d") {
    node.data = arg;
    // a <style> whose text changed is parsed again on both sides: its stored rules are stale
    for (const [rid] of rules) if (nodes.get(rid) === node.parentNode) rules.delete(rid);
  }
  else if (kind === "r") shadow(node, arg);
  else if (kind === "adopted-root") mirrorAdoptedSheets(node, arg);
  else if (kind === "v") {
    // a form control's value and checkedness (set only when they differ: setting moves the caret)
    // (a file input takes no name: it keeps showing what the tab's own picker gave it)
    if (node.value !== arg && (node.type !== "file" || !arg)) node.value = arg;
    if (node.localName === "input" && node.checked !== op[3]) node.checked = op[3];
    if (node.localName === "input") node.indeterminate = op[4] === true;
  }
  else if (kind === "s") {
    rules.set(id, arg);
    setRules(node, arg);
  }
}
return { applied, refused, mediaRefused };"""

# The copy's media elements playing in the tab (task 753cc, SPEC decision 26; bridge.js "Media in the
# bridge tab" lists the ops): installed once in the mirror sandbox before the first MIRROR_APPLY.
# Each runtime MediaSource is a real one of the tab's window, its URL the copy element's src; the ops
# of a source and its buffers run one at a time in their order, an append or remove waiting for its
# buffer's updateend (abort drops that buffer's waiting ones at once). The bytes come as base64 and
# are decoded in the page's realm (Uint8Array.fromBase64 of the page's window: a sandbox cannot
# write into the page's typed arrays across the Xray, and a data: URL's fetch is the page's CSP's
# to refuse). Back to the runtime, in `mediaQueue` (INPUT_TAKE): every media event of
# a copy element with its state and the seq of the element's last op applied; each append's and
# remove's end with the buffer's ranges, the source's duration and the error if one; each play()'s
# answer. NaN and Infinity travel as strings.
MEDIA_SETUP = open(os.path.join(HERE, "http-viewer", "media.js")).read() + """
if (globalThis.mediaApply) return false;
const queue = globalThis.mediaQueue = [];
const media = createMrtMedia(window, () => globalThis.mirrorNodes || new Map(), () => globalThis.mirrorIds, m => queue.push(m));
globalThis.mediaApply = op => media.apply(op);
globalThis.mediaWatch = root => media.watchRoot(root);
return true;"""

# The owner's input in the bridge tab, caught for the runtime (realsite --interactive, bridge.js
# inputEvents): in the mirror sandbox, listeners at the window (capture) queue each trusted event the
# copy's nodes get, as its type, interface, target (the first node of its composed path, so inside
# shadow trees too), related nodes and the focused element by the copy's ids, and the fields of its
# interface as Firefox set them; a control's value and checkedness with input and change. Every event
# carries the tab's scroll offset and the number of the page's last scroll the tab applied (task
# 846d); the document's scroll and scrollend are sent too, those the page's own scroll gave the tab
# marked `echo` (the runtime fired its own); an element's scrolling is not (GAPS B155). `task`
# numbers the widget events (Gecko dispatches each one's events in one task: pointerdown, mousedown
# and the focus they move): one starts at a pointer event after other events, and at keydown, keyup
# and wheel; the compatibility mouse events, focus, input and change join the one before. The tab
# itself must not move: it cancels a primary click on a link or a submit button, and a submission.
# Its other default actions stay (focus, typing, scrolling, hover), as the tab is what the owner sees.
INPUT_CAPTURE = """if (globalThis.inputQueue) return false;
const queue = globalThis.inputQueue = [];
const doc = window.document;
const ids = globalThis.mirrorIds || (globalThis.mirrorIds = new WeakMap([[doc, 0]]));
const idOf = n => (n && ids.has(n) ? ids.get(n) : null);
const TYPES = ["pointerover", "pointerenter", "pointerdown", "pointermove", "pointerup", "pointercancel", "pointerout", "pointerleave",
  "gotpointercapture", "lostpointercapture", "mouseover", "mouseenter", "mousemove", "mousedown", "mouseup", "mouseout", "mouseleave",
  "click", "auxclick", "dblclick", "contextmenu", "wheel", "keydown", "keypress", "keyup", "focus", "blur", "focusin", "focusout",
  "beforeinput", "input", "change", "submit", "reset", "select", "scroll", "scrollend"];
// each interface's own fields, and its parent's (Gecko's WebIDL)
const OWN = {
  UIEvent: [null, ["detail", "which"]],
  MouseEvent: ["UIEvent", ["screenX", "screenY", "clientX", "clientY", "pageX", "pageY", "x", "y", "offsetX", "offsetY", "movementX", "movementY",
    "layerX", "layerY", "button", "buttons", "ctrlKey", "shiftKey", "altKey", "metaKey", "mozPressure", "mozInputSource"]],
  PointerEvent: ["MouseEvent", ["pointerId", "width", "height", "pressure", "tangentialPressure", "tiltX", "tiltY", "twist", "altitudeAngle",
    "azimuthAngle", "pointerType", "isPrimary"]],
  WheelEvent: ["MouseEvent", ["deltaX", "deltaY", "deltaZ", "deltaMode"]],
  KeyboardEvent: ["UIEvent", ["key", "code", "keyCode", "charCode", "location", "repeat", "isComposing", "ctrlKey", "shiftKey", "altKey", "metaKey"]],
  FocusEvent: ["UIEvent", []],
  InputEvent: ["UIEvent", ["data", "inputType", "isComposing"]],
  SubmitEvent: [null, []],
};
let task = 0, lastType = "";
const startsTask = type => (type.startsWith("pointer") && !lastType.startsWith("pointer")) || type === "keydown" || type === "keyup" || type === "wheel"
  || type === "scroll" || type === "scrollend";
const fieldsOf = iface => { const out = []; for (let i = iface; OWN[i]; i = OWN[i][0]) out.push(...OWN[i][1]); return out; };
const INTERACTIVE = "a[href], button, details, embed, iframe, input:not([type=hidden i]), label, select, textarea, audio[controls], video[controls], img[usemap], object[usemap]";
const isSubmit = n => (n.localName === "button" && (n.getAttribute("type") || "submit").toLowerCase() === "submit" && n.form)
  || (n.localName === "input" && ["submit", "image"].includes((n.getAttribute("type") || "").toLowerCase()) && n.form);
const listener = e => {
  if (!e.isTrusted) return;
  if (globalThis.mirrorPageFocus && ["focus", "blur", "focusin", "focusout"].includes(e.type)) return;
  const path = e.composedPath();
  const target = idOf(path[0]);
  if (target === null) return;
  // the document's scrolling only: an element's scroll container does not scroll in the runtime
  if ((e.type === "scroll" || e.type === "scrollend") && target !== 0) return;
  const iface = Object.prototype.toString.call(e).slice(8, -1);
  const fields = {};
  for (const f of fieldsOf(iface)) fields[f] = e[f];
  if (startsTask(e.type)) task++;
  lastType = e.type;
  // the tab's scroll offset with every event, and the page's last scroll the tab has applied
  let active = doc.activeElement;
  while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
  const ev = { type: e.type, iface, target, active: idOf(active), task, bubbles: e.bubbles,
    cancelable: e.cancelable, composed: e.composed, fields, scroll: [window.scrollX, window.scrollY],
    scrollSeq: globalThis.mirrorScrollSeq || 0, focusSeq: globalThis.mirrorFocusSeq || 0,
    pressUndone: globalThis.mirrorPressUndone || 0, at: Date.now() };
  // the owner's press, or key that moves the focus, and the focus before it, for a page that cancels
  // it (the "pc" op)
  const press = globalThis.mirrorPress;
  const movesFocus = e.type === "keydown" && !e.isComposing && e.keyCode !== 229 && !e.altKey && !e.ctrlKey && !e.metaKey
    && (e.key === "Tab" || (/^Arrow/.test(e.key) && path[0].localName === "input" && path[0].type === "radio"));
  if (movesFocus || e.type === "pointerdown" || (e.type === "mousedown" && press?.type !== "pointerdown")) globalThis.mirrorPress = { task, type: e.type, focus: active, moving: true };
  else if (e.type === "mousedown") press.type = "mousedown";
  else if (["focus", "blur", "focusin", "focusout"].includes(e.type)) { if (!press?.moving) globalThis.mirrorPress = null; }
  else if (press && e.type !== "change") press.moving = false;
  // the tab's events of the page's own scroll (MIRROR_APPLY), which the runtime fired itself: the
  // first scroll at the offset it went to, and the scrollend after it
  const echo = globalThis.mirrorScrollEcho;
  if (e.type === "scroll" && echo) {
    if (echo[0] === window.scrollX && echo[1] === window.scrollY) ev.echo = globalThis.mirrorScrollEndEcho = true;
    globalThis.mirrorScrollEcho = null;
  } else if (e.type === "scrollend" && globalThis.mirrorScrollEndEcho) {
    ev.echo = true;
    globalThis.mirrorScrollEndEcho = false;
  }
  if ("relatedTarget" in e) ev.related = idOf(e.relatedTarget);
  if (iface === "SubmitEvent") ev.submitter = idOf(e.submitter);
  // the tab's selection as the event found it (X's click on a post reads its text: none, it opens)
  const sel = window.getSelection();
  if (sel) ev.selection = [sel.type, sel.toString(), idOf(sel.anchorNode), sel.anchorOffset, idOf(sel.focusNode), sel.focusOffset];
  const t = path[0];
  if ((e.type === "input" || e.type === "change") && (t.localName === "input" || t.localName === "textarea")) {
    ev.value = [t.value, !!t.checked];
    // (a number input's text that is no number: its value is "")
    if (t.type === "number" && t.validity.badInput) ev.badInput = true;
  }
  // (a checkbox's or radio's click: what the tab toggled it to. It follows no link around the box in
  // Firefox, and canceled here it would be toggled back)
  const box = e.type === "click" && t.localName === "input" && ["checkbox", "radio"].includes(t.type);
  if (box) ev.value = [t.value, t.checked];
  queue.push(ev);
  if ((e.type === "click" && e.button === 0 && !box && path.some(n => n.nodeType === 1 && (((n.localName === "a" || n.localName === "area") && n.hasAttribute("href")) || isSubmit(n))))
      || e.type === "submit") e.preventDefault();
  // (a <details> is the runtime's to toggle, as in viewer.js togglesDetails: task 0e8e9)
  const summary = e.type === "click" ? path.findIndex(n => n.localName === "summary" && n.parentNode?.localName === "details") : -1;
  if (summary >= 0 && !path.slice(0, summary).some(n => n.nodeType === 1 && n.matches(INTERACTIVE))) e.preventDefault();
};
for (const type of TYPES) window.addEventListener(type, listener, true);
// the tab hidden or shown (task e83d): not an event for the page, but the driver's `hidden`, which
// hibernates or wakes the runtime
doc.addEventListener("visibilitychange", e => { if (e.isTrusted) queue.push({ type: "visibilitychange", hidden: doc.hidden, at: Date.now() }); }, true);
// an event that is not composed (mouseenter, pointerleave, change) stays in its shadow tree: caught
// at each open shadow root of the copy, now and as MIRROR_APPLY makes them
globalThis.inputWatch = root => { for (const type of TYPES) root.addEventListener(type, e => { if (!e.composed) listener(e); }, true); };
for (const node of (globalThis.mirrorNodes || new Map()).values()) if (node.nodeType === 11) globalThis.inputWatch(node);
return true;"""

# the tab's media elements at an INPUT_ACTIONS mark (task 753cc)
MEDIA_MARK = """const ids = globalThis.mirrorIds;
const els = [];
const walk = root => { for (const el of root.querySelectorAll("video, audio, *")) { if (el.localName === "video" || el.localName === "audio") els.push(el); if (el.shadowRoot) walk(el.shadowRoot); } };
walk(window.document);
// and the copies no longer in the document (a copy the mirror replaced keeps its own media)
for (const node of (globalThis.mirrorNodes || new Map()).values()) if (node.nodeType === 1 && (node.localName === "video" || node.localName === "audio") && !els.includes(node)) els.push(node);
return els.map(el => ({ id: ids && ids.has(el) ? ids.get(el) : null, connected: el.isConnected, paused: el.paused, ended: el.ended,
  t: Math.round(el.currentTime * 10) / 10, rs: el.readyState, ns: el.networkState, muted: el.muted, loop: el.loop, src: (el.getAttribute("src") || "").slice(0, 40), srcp: (el.src || "").slice(0, 40),
  error: el.error && el.error.message, buffered: Array.from({ length: el.buffered.length }, (_, i) => [el.buffered.start(i), el.buffered.end(i)].map(v => Math.round(v * 10) / 10)) }));"""

# the events caught since the last call
INPUT_TAKE = """const q = globalThis.inputQueue || [], mq = globalThis.mediaQueue || [];
return q.splice(0, q.length).concat(mq.splice(0, mq.length));"""

# INPUT_ACTIONS=FILE: WebDriver actions done in the bridge tab from the page's first wait on, as the
# owner would, a few at each wait (input_actions.Steps; the bridge cases' input, firefox_probe.py
# does the same in Firefox's own tab)
INPUT_ACTIONS = os.environ.get("INPUT_ACTIONS")

# The bridge tab's document as bridge.js's mirrorDigest writes the runtime's, to compare the two
# (nonce values left out: Firefox hides them once a CSP applies, the runtime does not, GAPS B150).
MIRROR_DIGEST = """const XHTML = "http://www.w3.org/1999/xhtml";
const out = [];
const visit = (node, depth) => {
  const pad = " ".repeat(depth);
  if (node.nodeType === 3) out.push(pad + "#text " + JSON.stringify(node.data));
  else if (node.nodeType === 8) out.push(pad + "#comment " + JSON.stringify(node.data));
  else if (node.nodeType === 1) {
    const media = node.namespaceURI === XHTML && (node.localName === "video" || node.localName === "audio");
    const attrs = node.getAttributeNames().filter(a => !(a === "src" && media && (node.getAttribute(a) || "").startsWith("blob:")))
      .map(a => [a, a === "nonce" ? "" : node.getAttribute(a) ?? ""]).sort();
    out.push(pad + (node.namespaceURI === XHTML ? "" : node.namespaceURI + " ") + node.localName + " " + JSON.stringify(attrs));
    const root = node.shadowRoot;
    if (root) { out.push(pad + " #shadow-root " + root.mode); for (const k of root.childNodes) visit(k, depth + 2); }
    for (const k of (node.localName === "template" && node.namespaceURI === XHTML ? node.content : node).childNodes) visit(k, depth + 1);
  }
};
for (const k of window.document.childNodes) if (k.nodeType === 1 || k.nodeType === 8) visit(k, 0);
return out.join("\\n");"""


# Each runtime sheet's rule count against the tab's copy's, and the tab's fonts.
MIRROR_SHEETS = """const [sheets] = arguments;
const nodes = globalThis.mirrorNodes || new Map();
const out = sheets.map(([id, tag, n]) => {
  const el = nodes.get(id);
  let tab = null;
  try { tab = el && el.sheet ? el.sheet.cssRules.length : null; } catch (e) { tab = "error " + e.name; }
  return [id, tag, n, tab];
}).filter(([, , n, tab]) => n !== tab);
const fonts = [];
window.document.fonts.forEach(f => fonts.push(f.family + " " + f.weight + " " + f.status));
return { sheets_differing: out, sheets: sheets.length, fonts };"""


def mirror_check(m, name, digest, sheets=()):
    """The tab's copy against the runtime's document (bridge.js mirrorDigest): equal, or the first lines
    that differ; and a screenshot of the tab, realsites-mini/<site>-mirror.png."""
    tab = m.execute_script(MIRROR_DIGEST, sandbox="mirror", new_sandbox=False)
    shoot(m, os.path.join(OUT_DIR, name + "-mirror.png"))
    mine, theirs = digest.split("\n"), tab.split("\n")
    out = {"equal": mine == theirs, "runtime_lines": len(mine), "tab_lines": len(theirs)}
    out.update(m.execute_script(MIRROR_SHEETS, script_args=(list(sheets),), sandbox="mirror", new_sandbox=False))
    if mine != theirs:
        i = next((i for i, (a, b) in enumerate(zip(mine, theirs)) if a != b), min(len(mine), len(theirs)))
        out["first_difference"] = {"line": i, "runtime": mine[i:i + 3], "tab": theirs[i:i + 3]}
        open(os.path.join(OUT_DIR, name + "-mirror-runtime.txt"), "w").write(digest)
        open(os.path.join(OUT_DIR, name + "-mirror-tab.txt"), "w").write(tab)
    return out


def click_times(acts, timeline):
    """Each click or Enter of the owner's, with how long the tab took to show its effect, ms from the
    tab's event: `taken` (the driver took it from the tab), `first` (the first change applied after
    it), `url` (the first URL change after it, within 15 s), `settled` (the last change of the burst
    it began: changes less than 1 s apart, up to 15 s) and `flushes` in that burst."""
    out = []
    for a in acts:
        at = a["at"]
        if at is None:
            continue
        after = [f for f in timeline if f[0] >= at and f[0] - at <= 15000]
        r = {"type": a["type"], "taken": a["taken"] - at, "first": after[0][0] - at if after else None,
             "url": next((f[0] - at for f in after if f[2]), None)}
        last = after[0][0] if after else None
        n = 0
        for f in after:
            if f[0] - last > 1000:
                break
            last, n = f[0], n + 1
        r["settled"], r["flushes"] = (last - at if last else None), n
        out.append(r)
    return out


def shoot(m, path, full=False):
    """A screenshot of the current tab's viewport (or the whole page) to `path`."""
    import base64
    open(path, "wb").write(base64.b64decode(m.screenshot(full=full)))


def render(m, name, url, html):
    """Renders the mini runtime's DOM in a new tab and takes its screenshots; back to the bridge tab."""
    open(os.path.join(OUT_DIR, name + "-mini-dom.html"), "w").write(html)
    bridge = m.current_window_handle
    h = m.open(type="tab", focus=True)["handle"]
    m.switch_to_window(h)
    m.navigate("about:blank")
    chrome(m, JS_OFF)
    m.navigate(url)
    time.sleep(3)
    m.execute_script("window.scrollTo(0, 0)", sandbox="render")
    elements = m.execute_script(SWAP_DOM, script_args=(html,), sandbox="render")
    time.sleep(10)  # stylesheets, fonts and images
    shoot(m, os.path.join(OUT_DIR, name + "-mini.png"))
    shoot(m, os.path.join(OUT_DIR, name + "-mini-full.png"), full=True)
    height = m.execute_script("return document.documentElement.scrollHeight", sandbox="render")
    m.close()
    m.switch_to_window(bridge)
    return {"elements": elements, "height": height}


def chrome(m, script):
    m.set_context("chrome")
    try:
        return m.execute_script(script, sandbox="system")
    finally:
        m.set_context("content")


def chrome_async(m, script, args=()):
    m.set_context("chrome")
    try:
        m.timeout.script = 180
        return m.execute_async_script(script, script_args=args, sandbox="system")
    finally:
        m.set_context("content")
        if getattr(m, "mrt_script_timeout", None) is not None:
            m.timeout.script = m.mrt_script_timeout


# A GC and a CC in every process, and a memory report of every process (plain, or after "Minimize
# memory usage"), as bench/firefox_realsites.py takes them (GC_ALL, DUMP)
GC_ALL = """const done = arguments[arguments.length - 1];
Services.obs.notifyObservers(null, "child-gc-request");
Cu.forceGC(); Cu.forceCC();
Services.obs.notifyObservers(null, "child-cc-request");
setTimeout(() => { Services.obs.notifyObservers(null, "child-gc-request"); Cu.forceGC(); done(true); }, 2000);"""
DUMP = """const [path, minimize] = arguments; const done = arguments[arguments.length - 1];
Components.classes["@mozilla.org/memory-info-dumper;1"].getService(Components.interfaces.nsIMemoryInfoDumper)
  .dumpMemoryReportsToNamedFile(path, {callback() { done(true); }}, null, false, minimize);"""


def bridge_memory(m, name, bridge_url):
    """Firefox's processes while the runtime waits on its report: see BRIDGE_MEMORY. MB."""
    import gzip, re, tempfile
    mb = lambda x: round(x / 1048576, 2)
    key = "top(" + bridge_url.replace("/", "\\")
    out = {}
    if BRIDGE_IDB_STOP:
        # the transactions idb_bridge.js keeps open spin a request after another while the runtime
        # waits (task 4898): stopped, Firefox commits them, and the bridge is measured without that
        out["idb_stopped"] = m.execute_script(
            "const S = globalThis.__mrtIdb; if (!S) return null; S.stopSpin = true; "
            "return [...S.objs.values()].filter(o => o && 'spins' in o).map(o => o.spins);", sandbox="idb", new_sandbox=False)
        time.sleep(2)
    if PHONE and BRIDGE_SERIES:
        # the process with no report in between first (a report's own work is garbage in it)
        out["quiet"] = mrt_phone.quiet_series(m)
    states = [("plain", False), ("minimized", True)]
    if BRIDGE_SERIES:
        states[1:1] = [("plain-30s", False), ("plain-60s", False)]
    t_first = time.time()
    for state, minimize in states:
        if state.startswith("plain-"):
            time.sleep(max(0, t_first + int(state[6:-1]) - time.time()))
        ds = None
        if PHONE:
            # Fenix: the report through the app (adb cannot read its files), dumpsys meminfo right after
            reps, ds = mrt_phone.memory_reports(m, f"{name}-{state}", minimize)
        else:
            chrome_async(m, GC_ALL)
            time.sleep(1)
            tmp = tempfile.mkdtemp()
            path = os.path.join(tmp, f"{name}-{state}.json.gz")
            chrome_async(m, DUMP, (path, minimize))
            reps = json.load(gzip.open(path))["reports"]
            os.remove(path)
            os.rmdir(tmp)
        procs = {}
        for r in reps:
            d = procs.setdefault(r["process"], {"windows": set(), "window": {}, "images": 0, "single": {}, "explicit": {}})
            p = r["path"]
            if p.startswith("explicit/") and r["units"] == 0:
                # explicit by its first two levels (window-objects and js-non-window three)
                parts = p.split("/")
                n = 4 if parts[1] in ("js-non-window", "window-objects") else 3
                k = "/".join(re.sub(r"\(.*", "(...)", x) for x in parts[1:n])
                d["explicit"][k] = d["explicit"].get(k, 0) + r["amount"]
            if p in ("resident-unique", "heap-allocated", "explicit/heap-unclassified"):
                d["single"][p] = r["amount"]
            if p.startswith("explicit/images/") and r["units"] == 0:
                d["images"] += r["amount"]
            if p.startswith("explicit/window-objects/top("):
                top = p.split("/")[2]
                d["windows"].add(top[:120])
                if top.startswith(key):
                    parts = p.split("/")
                    wi = next((i for i, x in enumerate(parts) if x.startswith("window(")), None)
                    zi = next((i for i, x in enumerate(parts) if x.startswith("js-zone(")), None)
                    cat = "js-zone" if zi is not None else (re.sub(r"\(.*", "", parts[wi + 1]) if wi is not None and wi + 1 < len(parts) else "other")
                    d["window"][cat] = d["window"].get(cat, 0) + r["amount"]
        rows = []
        for pname, d in procs.items():
            pid = re.search(r"pid (\d+)", pname)
            split = None
            if pid and PHONE:
                split = mrt_phone.dumpsys_anon(ds.get(pname))
            elif pid:
                try:
                    split = firefox_process_files.split(int(pid.group(1)))
                except OSError:
                    pass
            rows.append({
                "process": re.sub(r"\s*\(pid \d+\)", "", pname)[:120], "pid": int(pid.group(1)) if pid else None,
                "unique": mb(split["unique"]) if split else None, "anonymous": mb(split["anonymous"]) if split else None,
                "heap_allocated": mb(d["single"].get("heap-allocated", 0)), "images": mb(d["images"]),
                "windows": sorted(d["windows"]), "bridge": bool(d["window"]),
                "bridge_window": {k: mb(v) for k, v in sorted(d["window"].items())},
                "bridge_window_total": mb(sum(d["window"].values())),
                "explicit": {k: mb(v) for k, v in sorted(d["explicit"].items(), key=lambda kv: -kv[1]) if v >= 262144} if d["window"] else None,
            })
            if split and "dumpsys" in split:
                rows[-1]["dumpsys"] = split["dumpsys"]
            if split and "smaps" in split:
                rows[-1]["smaps"] = split["smaps"]
        out[state] = rows
    if PHONE and BRIDGE_PRESS:
        out["pressure"] = mrt_phone.pressure_point(out["quiet"]["pid"] if "quiet" in out else m.execute_script(
            "return Services.appinfo.processID;", sandbox="system"))
    return out


# A script's source: browsers load <script src> without CORS, so it is fetched from the chrome side
# (system principal), with the cookies of its own site. (One with crossorigin is the page's own fetch, in
# CORS mode: chrome_fetched.) To the system principal no response is opaque, so one that is to the page
# is refused here when it has an integrity; so is a script's data: URL (mrt-api's fetch.rs).
SCRIPT_FETCH = """const [req] = arguments; const done = arguments[arguments.length - 1];
const t0 = Date.now();
fetch(req.url, {credentials: "include", integrity: req.integrity || ""}).then(async r => {
  const readable = url => new URL(url).origin === req.origin || (req.dest === "style" && url.startsWith("data:"));
  if (req.integrity && !(readable(req.url) && readable(r.url))) throw new TypeError("an opaque response does not match the request's integrity");
  const headers = [];
  r.headers.forEach((v, k) => headers.push([k, v]));
  const body = await r.text();
  return {status: r.status, statusText: r.statusText, url: r.url, redirected: r.redirected, headers, body, took: Date.now() - t0};
}).then(ok => done({ok}), e => done({err: String(e)}));"""
# On Fenix (MRT_ADB) the chrome window's own fetch fails for every URL (NetworkError, even data:), while
# a system-principal sandbox's works: the same fetch from such a sandbox, made once
SCRIPT_FETCH_PHONE = SCRIPT_FETCH.replace("const t0 = Date.now();", """const t0 = Date.now();
const sb = globalThis.__mrtFetchSandbox || (globalThis.__mrtFetchSandbox =
  Cu.Sandbox(Services.scriptSecurityManager.getSystemPrincipal(), {wantGlobalProperties: ["fetch"]}));
const fetch = Cu.evalInSandbox("fetch", sb);""", 1)


# IndexedDB in the bridge tab (SPEC decision 12): Firefox's side of the runtime's IndexedDB, with the
# value codec both sides share
IDB_SCRIPT = ("const CODEC = " + open(os.path.join(HERE, "..", "mrt-js", "glue", "clone_codec.js")).read() + ";\n"
              + open(os.path.join(HERE, "idb_bridge.js")).read())


# Web Crypto in the bridge tab (SPEC decision 21): Firefox's SubtleCrypto, with its keys cached by the
# runtime's ids; the runtime keeps every key's material
CRYPTO_SCRIPT = open(os.path.join(HERE, "crypto_bridge.js")).read()
# WebGL batches (task 23bb): the contexts and their objects live in their sandbox between calls
WEBGL_SCRIPT = open(os.path.join(HERE, "http-viewer", "webgl.js")).read() + open(os.path.join(HERE, "webgl_bridge.js")).read()


# WebSocket in the bridge tab (GAPS B70): the runtime's connections are real WebSockets of this window,
# kept in Marionette's content sandbox "ws" between calls. Each connection keeps the events Firefox
# fired at it, with their time since it was made, until the runtime asks for them. "open" waits for
# the first event (the connection made or failed) up to PENDING_MS, as a fetch waits for its answer.
WS_SCRIPT = """const [req] = arguments; const done = arguments[arguments.length - 1];
const PENDING_MS = """ + str(PENDING_MS) + """;
const QUICK_MS = 25;
const S = globalThis.__mrtWs || (globalThis.__mrtWs = {next: 1, socks: new Map()});
const take = s => s.events.splice(0);
// a binary message's bytes as base64, read through a view in the page's realm (the sandbox cannot
// read the page's ArrayBuffer)
const base64 = buf => {
  const b = new window.wrappedJSObject.Uint8Array(buf);
  let bin = "";
  for (let i = 0; i < b.length; i++) bin += String.fromCharCode(b[i]);
  return window.btoa(bin);
};
(async () => {
  switch (req.call) {
    case "open": {
      let ws;
      try { ws = req.protocols === undefined ? new window.WebSocket(req.url) : new window.WebSocket(req.url, req.protocols); }
      catch (e) {
        // (Gecko's Exception for an nsresult, CSP's NS_ERROR_CONTENT_BLOCKED: its result, and the
        // nsresult's text its stringifier shows)
        if (e.result !== undefined && !(e instanceof window.DOMException))
          return {throws: {name: String(e.name), result: e.result, message: (/^\\[Exception\\.\\.\\. "(.*?)"/.exec(String(e)) || [])[1] || ""}};
        return {throws: {name: String(e.name), message: String(e.message)}};
      }
      ws.binaryType = "arraybuffer";
      const s = {ws, t0: Date.now(), events: []};
      const id = S.next++;
      S.socks.set(id, s);
      // the driver's token for this call: a call it gave up on (op_at_bound) is handed over by it
      S.lastOpen = [req.tok, id];
      const at = () => Date.now() - s.t0;
      ws.onopen = () => s.events.push({type: "open", ms: at(), protocol: ws.protocol, extensions: ws.extensions});
      ws.onmessage = e => s.events.push(typeof e.data === "string" ? {type: "message", ms: at(), data: e.data}
                                                                 : {type: "message", ms: at(), binary: true, data: base64(e.data)});
      ws.onerror = () => s.events.push({type: "error", ms: at()});
      ws.onclose = e => s.events.push({type: "close", ms: at(), wasClean: e.wasClean, code: e.code, reason: e.reason});
      // In a hidden tab Gecko budget-throttles this window's timers by up to 15 s each, so the 5 ms
      // loop kept the runtime's thread in one bridge call for 17 s on average (Instagram's failing
      // reconnects in the background, task cc867). Waiting there for the connection to settle (open
      // or close, with the timer as the PENDING_MS bound) still held Facebook's thread for 247 s over
      // 105 opens in its 65 s background (task 80d08), so its cleanup never ran. A hidden tab's open
      // now waits only QUICK_MS, through message-port turns (not delayed in a hidden tab), and
      // returns: the runtime's poll (every 250 ms) takes what comes later, and each event keeps its
      // time from the open (`ms`), at which the runtime dispatches it. A visible tab keeps the 5 ms
      // loop: its timing is what the bridge cases compare.
      // On Android the hidden tab's window is suspended (dom.suspend_inactive.enabled) and its timers
      // stop altogether: an open that began visible and waited on the 5 ms loop as the tab was hidden
      // never returned, until Marionette's script timeout (90 s, Facebook, task 3ed91). Each 5 ms
      // wait also ends on visibilitychange, and the loop then takes the hidden tab's wait.
      const quick = () => new Promise(r => {
        const until = Date.now() + QUICK_MS;
        const ch = new window.MessageChannel();
        ch.port1.onmessage = () => {
          if (s.events.some(e => e.type === "open" || e.type === "close") || Date.now() >= until) { ch.port1.close(); r(); }
          else ch.port2.postMessage(0);
        };
        ch.port2.postMessage(0);
      });
      const turn = () => new Promise(r => {
        const end = () => { window.clearTimeout(t); window.document.removeEventListener("visibilitychange", end); r(); };
        const t = window.setTimeout(end, 5);
        window.document.addEventListener("visibilitychange", end);
      });
      if (window.document.hidden) await quick();
      else {
        while (!s.events.length && Date.now() - s.t0 < PENDING_MS) {
          await turn();
          if (window.document.hidden) { await quick(); break; }
        }
      }
      // handed over by the driver after its timeout: the runtime has the socket and polls it
      if (s.handed) return null;
      return {id, url: ws.url, events: take(s)};
    }
    case "poll": {
      const out = {};
      for (const id of req.ids) { const s = S.socks.get(id); if (s) out[id] = take(s); }
      return out;
    }
    case "send": {
      const s = S.socks.get(req.id);
      if (req.dataBase64 != null) {
        const bin = window.atob(req.dataBase64), bytes = new window.wrappedJSObject.Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
        s.ws.send(bytes);
      } else s.ws.send(req.data);
      return null;
    }
    case "close": {
      const s = S.socks.get(req.id);
      try {
        if (req.code === undefined) s.ws.close();
        else if (req.reason === undefined) s.ws.close(req.code);
        else s.ws.close(req.code, req.reason);
      } catch (e) { return {throws: {name: String(e.name), message: String(e.message)}}; }
      return null;
    }
    case "release": {
      // a closed window's connections (bridge.js windowClosed, task a02c9): Firefox closes them with
      // 1001, which a page cannot send; the nearest a page can is close() with no code
      for (const id of req.ids || []) {
        const s = S.socks.get(id);
        if (s) { try { s.ws.close(); } catch (e) {} }
      }
      return null;
    }
  }
  throw new Error("unknown ws call " + req.call);
})().then(ok => done({ok: ok === undefined ? null : ok}), e => done({err: String(e)}));"""

def trusted_types_policies(m):
    """The Trusted Types directives of the CSP of the document Marionette is in, as Firefox parsed it
    (the chrome-only Document.cspJSON, read from a system sandbox): for each policy that has one,
    {reportOnly, require (require-trusted-types-for 'script'), names (the trusted-types values, or
    None), text}. [] when there are none."""
    try:
        data = json.loads(m.execute_script("return document.cspJSON;", sandbox="system") or "{}")
    except Exception:
        return []
    out = []
    for p in data.get("csp-policies") or []:
        require, names = p.get("require-trusted-types-for"), p.get("trusted-types")
        if require is None and names is None:
            continue
        out.append({"reportOnly": bool(p.get("report-only")), "require": bool(require) and "'script'" in require,
                    "names": names, "text": "; ".join(k + " " + " ".join(v) for k, v in p.items() if isinstance(v, list))})
    return out


def no_store(headers):
    """Whether a response's Cache-Control has no-store (nsHttpResponseHead::NoStore)."""
    return any(part.strip().lower() == "no-store"
               for name, value in headers or [] if name.lower() == "cache-control" for part in value.split(","))


def kept_controls(controls, dropped):
    """The states a document's controls had, as the runtime sent them (bridge.js controlStates), as
    they are kept. Of a document sent with no-store (`dropped`), only its frames': each document's
    own header decides (nsDocShell::ShouldDiscardLayoutState)."""
    controls = controls if isinstance(controls, dict) else {}
    return {k: v for k, v in controls.items() if k.startswith("=frame>")} if dropped else controls


def same_origin(a, b):
    """Whether the documents of two URLs have the same origin, as far as the URLs tell."""
    return document_global(a, [])[0] == document_global(b, [])[0]


def left_entries(kept, history, page_url, document, referrer):
    """What the driver keeps of the tab's history entries as a page is left (GAPS B579): index ->
    {url, document, referrer, state, scroll, nav}.

    `nav` is [key, id, navigation state] for the Navigation API: an entry the page named none for gets
    a key and an id here, so that they are the same in every document that sees it.

    `history` is the page's own account (bridge.js startNavigation), `document` and `referrer` its
    Runtime's: all entries of a document have the referrer it was loaded with, as in Firefox. The page
    speaks only for its own entries, which must have its origin; what the others had is in `kept`, from
    when their documents were left."""
    out = {}
    of = lambda name, i: (history.get(name) or [])[i:i + 1]
    for i, url in enumerate(history.get("entries") or []):
        if of("own", i) == [True]:
            if same_origin(url, page_url):
                out[i] = {"url": url, "document": document, "referrer": referrer, "state": (of("states", i) or [None])[0], "scroll": (of("scrolls", i) or [None])[0],
                          "nav": entry_nav((of("nav", i) or [None])[0])}
        elif i in kept and kept[i]["url"] == url:
            out[i] = kept[i]
    return out


def entry_nav(given):
    """[key, id, navigation state] of a history entry as the page gave it, with a new key or id where it
    gave none."""
    key, ident, state = given if isinstance(given, list) and len(given) == 3 else (None, None, None)
    return [key if isinstance(key, str) else str(uuid.uuid4()), ident if isinstance(ident, str) else str(uuid.uuid4()),
            state if isinstance(state, str) else None]


def navigation_entries(kept, entries, index, dest, how, coming, left, crossed):
    """What the Navigation API of the new document `dest`, at the history entry `index`, gets: (`nav` of
    its env's `history`, `activation`).

    `nav`: for each entry [key, id, navigation state], or None for one it may not see: the page sees
    those of its own origin next to its own (nsSHistory::WalkContiguousEntries). `how`: "push", "replace",
    "reload" or "traverse"; `coming`: what the page that was left gave of a new entry; `left`: the index
    of the entry that was left. `crossed`: the document came through another origin, so it hears nothing
    of the page before it (`activation`'s `from`)."""
    seen = lambda i: kept[i] if i in kept and same_origin(kept[i]["url"], dest) else None
    before = None if crossed else seen(left)
    nav = [None] * len(entries)
    if how in ("reload", "traverse"):
        nav[index] = seen(index) and seen(index)["nav"]
    else:
        given = entry_nav(coming if before else None)
        if how == "replace" and before:
            given[0] = before["nav"][0]
        nav[index] = given
    for step in (-1, 1):
        i = index + step
        # (a push cuts off the entries after the new one)
        while 0 <= i < len(entries) and seen(i) and not (how == "push" and i >= index):
            nav[i] = seen(i)["nav"]
            i += step
    return nav, json.dumps({"type": how, "from": [before["url"], *before["nav"]] if before else None})


def returned_entries(kept, entries, index, dest):
    """For a page loaded again at the history entry `index` and shown at `dest`: (its document, what its
    env's `history` gets for the entries of that document), else (None, {}).

    A page never gets the states of another document's entries, nor any after a redirect to another origin."""
    entry = kept.get(index)
    if not entry or entry["url"] != entries[index] or not same_origin(entry["url"], dest):
        return None, {}
    own = [i in kept and kept[i]["document"] == entry["document"] for i in range(len(entries))]
    return entry["document"], {"own": own, "states": [kept[i]["state"] if o else None for i, o in enumerate(own)],
                               "scrolls": [kept[i]["scroll"] if o else None for i, o in enumerate(own)]}


def returned_referrer(kept, entries, index):
    """The document.referrer of the page last shown at the history entry `index`, which a reload or a
    traversal sends and shows again, as Gecko's session history entry keeps its referrer info."""
    entry = kept.get(index)
    return entry["referrer"] if entry and entry["url"] == entries[index] else ""


def next_name(kept, hist, entries, returns_to, name, was, dest, same, same_site, opener):
    """window.name of the page's next document at `dest`, as Firefox 162 gives it (task 05e6a32c).

    The name stays in a document of the same origin (`same`), and in any while the window has an `opener`.
    Another origin's document gets "" otherwise. The old name is then kept in `kept` (an entry's index ->
    (its URL, the name)) for the page's entry and those of its origin next to it, and a return to one of
    them gives it back, once. Without an opener a document of another site (not `same_site`) takes the
    name away from these too.

    `hist` has the entries and index of the page that is left, whose URL and name are `was` and `name`;
    `entries` is the new list, and `returns_to` the index in it that a traversal loads, else None."""
    def neighbours(urls, at):
        found = [at]
        for step in (-1, 1):
            i = at + step
            while 0 <= i < len(urls) and same_origin(urls[i], urls[at]):
                found.append(i)
                i += step
        return found
    if not same:
        urls, at = hist.get("entries") or [], int(hist.get("index") or 0)
        lost = not opener and not same_site
        if 0 <= at < len(urls) and same_origin(urls[at], was):
            for i in neighbours(urls, at):
                kept[i] = (urls[i], "" if lost else name)
        if not opener:
            name = ""
    if returns_to is not None and same_origin(entries[returns_to], dest):
        url, before = kept.get(returns_to, (None, ""))
        if before and url == entries[returns_to]:
            name = before
            for i in neighbours(entries, returns_to):
                kept.pop(i, None)
    return name


def moved_entries(was, tables):
    """The history tables of a page (each: an entry's index -> what is kept of it) as its entries are now.
    `was`: for each entry the index it had when the page's document started, or None for a new one; the
    page tells it, so a list that is not in order moves nothing. Entries go when a frame's do (GAPS B616)."""
    known = [i for i in was if i is not None] if isinstance(was, list) else [None]
    if not all(type(i) is int for i in known) or known != sorted(set(known)):
        return [dict(table) for table in tables]
    return [{i: table[w] for i, w in enumerate(was) if w in table} for table in tables]


def data_document(url):
    """The reply of a fetch of the data: URL `url` (RFC 2397, as Fetch reads it), or why there is none."""
    import base64, binascii
    from urllib.parse import unquote_to_bytes
    head, comma, body = url.partition("#")[0][len("data:"):].partition(",")
    if not comma:
        return {"err": "a data: URL without a comma"}
    raw, kind = unquote_to_bytes(body), head.strip()
    if (coded := re.search(r"(?i); *base64$", kind)):
        kind = kind[:coded.start()]
        try:
            text = re.sub(rb"[\t\n\f\r ]", b"", raw).rstrip(b"=")
            raw = base64.b64decode(text + b"=" * (-len(text) % 4), validate=True)
        except binascii.Error:
            return {"err": "a data: URL whose base64 is not valid"}
    if kind.split(";")[0].strip().lower() not in ("text/html", "application/xhtml+xml"):
        return {"err": f"a data: document of type {kind.split(';')[0] or 'text/plain'}, which the runtime does not show"}
    return {"ok": {"url": url, "headers": [["content-type", kind]], "body": raw.decode("utf-8", "replace"), "raw": raw, "referrer": ""}}


def posted_answer(ok, url):
    """A Runtime's `posted` for the document of the reply `ok`, which has the URL `url`: (the answer's
    id, the URL without its fragment, whether a reload sends the form again: reload_sends_form)."""
    ident = ok.get("postedAnswer")
    return (ident, url.partition("#")[0], not ok.get("redirected")) if ident else None


def answer_at(posted, url):
    """The id of the kept form's answer that a history entry of a document shows (`posted`: its
    Runtime's), or None. An entry with another URL, given by pushState or replaceState, shows none: it
    is asked for with GET. Another fragment is the same document (GAPS B526, as Firefox)."""
    return posted[0] if posted and str(url).partition("#")[0] == posted[1] else None


def reload_sends_form(posted, url, rewritten):
    """Whether Firefox would send a form again to reload the history entry with the URL `url` of a
    document (`posted`: its Runtime's), and so asks the user first (nsDocShell::ConfirmRepost). Not
    after a redirect, nor when pushState or replaceState made or changed the entry (`rewritten`),
    even with the same URL: Firefox asks for those with GET, without a question (3c740)."""
    return bool(answer_at(posted, url) and all(posted[2:]) and not rewritten)


# why such a reload is not made at once: the viewer's user is asked first (Frames.ask_to_send_form).
# bridge.js has the same text, for a frame's.
FORM_NOT_SENT_AGAIN = "this is the answer to a form, and a reload would send the form again"

# what the API process answers for a form's answer, or a form, that it did not keep, or no longer has
# (posted.rs)
ANSWER_NOT_KEPT = "the form's answer was not kept"

# The page shown after a Back to such a document, in place of Firefox's "Document Expired" error page.
# It is a document of the entry, so that a further Back goes on from it.
EXPIRED_PAGE = b"""<!doctype html><meta charset="utf-8"><title>Document expired</title>
<body style="font: 16px sans-serif; max-width: 40em; margin: 4em auto"><h1>Document expired</h1>
<p>This page was the answer to a form that you sent, and it was not kept.
<p>The form was not sent again. Reload asks for the page without the form's data.
"""
# the same while the form is still there (reload_sends_form)
EXPIRED_FORM_PAGE = EXPIRED_PAGE.replace(b"Reload asks for the page without the form's data.", b"Reload asks you whether to send it again.")


def document_url(response_url, requested):
    """The URL a document loaded from `requested` has: the response's URL with the fragment.

    A fetch's Response.url never has one, but a navigation keeps the requested URL's, across
    redirects too unless the redirect gives its own (Gecko's HttpBaseChannel::
    PropagateReferenceIfNeeded). Gmail's router reads location.hash: without "#inbox" it rewrites
    the URL to /chat/u/0/ and every relative request after that goes there (GAPS B58).
    """
    from urllib.parse import urldefrag
    url = response_url or requested
    fragment = urldefrag(requested).fragment
    if fragment and "#" not in url:
        url += "#" + fragment
    return url


def op(m, req):
    """Runs one request in the bridge tab; the reply as the mini runtime reads it.

    A fetch's reply carries `ms`, its network time (SPEC decision 20): the recorded duration the replay
    proxy put in its x-mrt-recorded-ms header (dropped here), else how long the bridge tab's fetch took
    (to the end of its body; the driver's round trip left out)."""
    if req["op"] != "fetch":
        reply = run_op(m, req)
        # IndexedDB's and images' time in Firefox (idb_bridge.js, the "image" request), none in the timing of before session 70
        if req["op"] in ("idb", "image") and os.environ.get("REPLAY_TIMING") == "instant" and isinstance(reply.get("ok"), dict):
            reply["ok"]["ms"] = 0
        return reply
    reply = run_op(m, req)
    ok = reply.get("ok")
    if isinstance(ok, dict) and not ok.get("pending"):
        recorded = None
        headers = []
        for k, v in ok.get("headers") or []:
            if k.lower() == RECORDED_MS:
                recorded = v
            else:
                headers.append([k, v])
        ok["headers"] = headers
        took = ok.pop("took", 0)
        if os.environ.get("REPLAY_TIMING") == "instant":
            # every answer at once, as before session 70 (replay.py)
            recorded, took = 0, 0
        try:
            ok["ms"] = max(0, int(recorded)) if recorded is not None else took
        except ValueError:
            ok["ms"] = took
    return reply


RECORDED_MS = "x-mrt-recorded-ms"


# The API process (SPEC decision 27): the op kinds mrt-api implements, and the ones API_PROCESS sends it
API_KINDS = ("crypto", "storage", "cookie", "fetch", "ws", "env", "image", "permissions", "mediaType", "idb", "webgl", "checkpointKeys", "cache")
API_BIN = os.environ.get("API_BIN", os.path.join(HERE, "..", "mrt-api", "target", "release", "mrt-api"))


def api_routed():
    """The kinds API_PROCESS names (`all`: API_KINDS); the run stops on one mrt-api does not implement."""
    value = os.environ.get("API_PROCESS", "all" if NO_FIREFOX else "")
    kinds = API_KINDS if value == "all" else tuple(k for k in value.split(",") if k)
    unknown = [k for k in kinds if k not in API_KINDS]
    if unknown:
        sys.exit(f"API_PROCESS: mrt-api does not implement {unknown}; it has {list(API_KINDS)}")
    # the API process's requests send and set its cookies: the page's jar must be the same one
    for k in ("fetch", "ws", "image"):
        if k in kinds and "cookie" not in kinds:
            sys.exit(f"API_PROCESS: {k} needs cookie too (the page's requests and document.cookie share one jar)")
    if "image" in kinds and "fetch" not in kinds:
        sys.exit("API_PROCESS: image needs fetch too (images and page requests share their network and cookie jar)")
    if "webgl" in kinds and "image" not in kinds:
        sys.exit("API_PROCESS: webgl needs image too (a texture's <img> is the image the page loaded)")
    return frozenset(kinds)


API_ROUTED = api_routed()
DIRECT_FETCH = NO_FIREFOX and os.environ.get("MRT_DIRECT_FETCH", "1" if VIEWER_HTTP else "0") == "1"
# Held documents (pilot b8ab4, default since task 4df38): a viewer runtime's document, first or a
# navigation's, taken from its API process over the direct channel; MRT_DIRECT_DOCUMENT=0 keeps the file
DIRECT_DOCUMENT = DIRECT_FETCH and bool(VIEWER_HTTP) and "fetch" in API_ROUTED and os.environ.get("MRT_DIRECT_DOCUMENT", "1") == "1"
# Direct WebGL batches (pilot f6d0a, default since task bd856): viewer runs whose API process has
# the contexts; MRT_DIRECT_WEBGL=0 keeps the launcher's route
DIRECT_WEBGL = DIRECT_FETCH and bool(VIEWER_HTTP) and "webgl" in API_ROUTED and os.environ.get("MRT_DIRECT_WEBGL", "1") == "1"
# Direct document.cookie (task ba430): a viewer window's reads and writes over its direct channel,
# answered from the same stores as the forwarded calls; MRT_DIRECT_COOKIE=0 keeps the driver's route
DIRECT_COOKIE = DIRECT_FETCH and bool(VIEWER_HTTP) and {"cookie", "fetch"} <= API_ROUTED and os.environ.get("MRT_DIRECT_COOKIE", "1") == "1"
# Direct Web Crypto (task 4ea38): every runtime's operations over its direct channel, served from the
# same key table as the forwarded calls; MRT_DIRECT_CRYPTO=0 keeps the driver's route. Headless runs
# have it with MRT_DIRECT_FETCH=1, which lets bench/test_no_firefox.py compare the crypto case's routes.
DIRECT_CRYPTO = DIRECT_FETCH and "crypto" in API_ROUTED and os.environ.get("MRT_DIRECT_CRYPTO", "1") == "1"
# Direct WebSocket calls (task 8b043): every runtime's opens, polls, sends and closes over its direct
# channel, on the API process's one connection table; MRT_DIRECT_WS=0 keeps the driver's route.
# Headless runs have it with MRT_DIRECT_FETCH=1, as crypto.
DIRECT_WS = DIRECT_FETCH and "ws" in API_ROUTED and os.environ.get("MRT_DIRECT_WS", "1") == "1"
# Direct localStorage (task fe183): every window's calls over its direct channel, on the same
# per-partition store as the forwarded calls; MRT_DIRECT_STORAGE=0 keeps the driver's route.
# Headless runs have it with MRT_DIRECT_FETCH=1, as crypto.
DIRECT_STORAGE = DIRECT_FETCH and "storage" in API_ROUTED and os.environ.get("MRT_DIRECT_STORAGE", "1") == "1"
# Direct IndexedDB (task 9a797): every window's and worker's calls over its direct channel, on the
# API process's one table of connections and transactions; MRT_DIRECT_IDB=0 keeps the driver's
# route. Headless runs have it with MRT_DIRECT_FETCH=1, as crypto.
DIRECT_IDB = DIRECT_FETCH and "idb" in API_ROUTED and os.environ.get("MRT_DIRECT_IDB", "1") == "1"
# Direct permissions (task 6a3e0): every window's and worker's permissions and navigator.storage calls
# over its direct channel, from the same per-partition store and saved decisions as the forwarded
# calls; MRT_DIRECT_PERMISSIONS=0 keeps the driver's route. Headless runs have it with
# MRT_DIRECT_FETCH=1, as crypto.
DIRECT_PERMISSIONS = DIRECT_FETCH and "permissions" in API_ROUTED and os.environ.get("MRT_DIRECT_PERMISSIONS", "1") == "1"
# Direct environment replies (pilot 3ff29, default since task 32cdd): viewer runtimes ask env over a
# grant made at their start; MRT_DIRECT_ENV=0 keeps the driver's route
DIRECT_ENV = DIRECT_FETCH and bool(VIEWER_HTTP) and os.environ.get("MRT_DIRECT_ENV", "1") == "1"
# Direct media loads (pilot 2b7f7, default since task a5bfb): the viewer's /media/ loads over the
# launcher's own connection; MRT_DIRECT_MEDIA=0 keeps the pipe route
DIRECT_MEDIA = DIRECT_FETCH and bool(VIEWER_HTTP) and "fetch" in API_ROUTED and os.environ.get("MRT_DIRECT_MEDIA", "1") == "1"
# API_ENV_CHECK=1: each routed env answer compared with the bridge tab's (`api_process.env_check`); it
# keeps the tab of before, so that there is one to ask
API_ENV_CHECK = os.environ.get("API_ENV_CHECK") == "1"
# Without a tab (DESIGN "Phase 6", SPEC decision 27): with the document's fetch and env in the API process,
# the run opens no bridge tab until the page makes a request only the tab serves; then a lean one
# (BRIDGE_LEAN's), as a dropped tab is made again. An interactive or rendered run, or the phone's, needs
# the tab from the start
TABLESS = "fetch" in API_ROUTED and "env" in API_ROUTED and not (INTERACTIVE or RENDER or PHONE or API_ENV_CHECK)
# env's recordings of the test profile's Firefox, one file per build (env_file)
API_ENV_DIR = os.path.join(HERE, "realsites-env")

if NO_FIREFOX and (not TABLESS or set(API_KINDS) != API_ROUTED):
    sys.exit("NO_FIREFOX=1 requires API_PROCESS=all and cannot use INTERACTIVE, RENDER, MRT_ADB or API_ENV_CHECK")


def standalone_env_file():
    """Explicit comparison recording only; an unset API_ENV selects the native defaults."""
    if "API_ENV" not in os.environ:
        return None
    path = os.environ["API_ENV"]
    data = load_env(path)
    viewport = data.get("viewport") if isinstance(data, dict) else None
    if (not isinstance(data, dict) or not isinstance(data.get("entries"), dict) or not data["entries"]
            or not isinstance(viewport, list) or len(viewport) != 2
            or any(type(n) not in (int, float) or not 0 < n < float("inf") for n in viewport)):
        raise ValueError(f"NO_FIREFOX=1: invalid environment recording {path}; expected entries and viewport")
    return os.path.abspath(path)


@functools.cache
def default_environment():
    """One native source of truth for the driver's viewport, network headers and context checks."""
    return json.loads(subprocess.check_output([API_BIN, "--default-env"], text=True))


def env_context(rt, viewer):
    """The launcher's part of runtime `rt`'s env reply, put over the profile's entry on both routes
    (serve_env, and the API process with MRT_DIRECT_ENV): its document's Trusted Types directives,
    navigation state, and what the viewer (`viewer`: an HTTP viewer run) and the driver offer it."""
    ctx = {"csp": rt.csp}
    if rt.facts:
        ctx["documentFacts"] = rt.facts
    if rt.navigation:
        ctx["navigation"] = rt.navigation
    if viewer:
        ctx["httpViewer"] = True
        # a frame runtime's document is a remote frame of the page's copy (B201): its mirror ids
        # and media ids start at its own base
        if rt.id is not None:
            ctx["remoteFrame"] = rt.id
        ctx["fetchAsync"] = "fetch" in API_ROUTED
        # (B218) images load in live jobs of the API process, as the page's fetches do
        ctx["imageAsync"] = "image" in API_ROUTED and "fetch" in API_ROUTED
        ctx["mediaReplayUnlimited"] = os.environ.get("VIEWER_MEDIA_REPLAY_UNLIMITED") == "1"
        # (task 6ba8a) the copy's display resources through the viewer service (bridge.js proxyURL)
        ctx["proxyResources"] = os.environ.get("VIEWER_PROXY_RESOURCES") == "1"
        # (task ded77) the ad frame pilot's rules, for every runtime (a frame runtime's frames too)
        if FRAME_AD_RULES:
            ctx["frameAdRules"] = FRAME_AD_RULES
            if FRAME_AD_EXPANDED:
                ctx["frameAdExpanded"] = True
        # (task 85de4) the scripted frame policy, for every runtime too
        if FRAME_POLICY_SCRIPT:
            ctx["framePolicyScript"] = FRAME_POLICY_SCRIPT["source"]
            ctx["framePolicyName"] = FRAME_POLICY_SCRIPT["name"]
    if BACKGROUND:
        # the background driver's control records run in the page (bridge.js runControl)
        ctx["driverControl"] = True
    if TESTDRIVER:
        # the WPT runner's WebDriver actions, done by the runtime (bridge.js __mrtTestDriver)
        ctx["testDriver"] = True
    return ctx


def scheme_args(rt):
    """realsite's arguments for the color scheme that frame runtime `rt`'s first window prefers."""
    return ["--prefers-dark"] if rt.prefers_dark else []


def env_grant(env, api, site, top, rt, gen):
    """MRT_DIRECT_ENV (task 3ff29): before viewer runtime `rt` starts, a grant of a connection to its
    API process with what env's reply needs that the process does not have (env_context, and the
    viewport it starts at), given to it in `env` as MRT_ENV_GRANT. Its first env request then needs
    no grant from the driver. Without one (MRT_DIRECT_ENV=0, or a refused grant) it asks the driver."""
    if not DIRECT_ENV:
        return
    env_reply = dict(env_context(rt, True), portScope=rt.port_scope)
    reply = api.grant_fetch(site, top, rt.doc, gen, rt.ancestor, env=env_reply, viewport=rt.viewport)
    if "ok" in reply:
        env["MRT_ENV_GRANT"] = json.dumps(reply)


def env_file(m, replayed):
    """The file of env's recording for the Firefox `m` drives (mrt-api's API_ENV): {firefox, viewport:
    the bridge tab's innerWidth and innerHeight, entries: by mrt-api env.rs key, what the tab's env
    answered (OP's env), without the window's inner size}. One per build, and apart for a replay's
    Firefox, whose prefs (replay.py) turn service workers off and so take their names away."""
    build = chrome(m, "return Services.appinfo.appBuildID;")
    return os.path.join(API_ENV_DIR, f"{build}{'-replay' if replayed else ''}.json")


def env_key(secure, isolated):
    """mrt-api env.rs key()"""
    return f"secure={int(bool(secure))},isolated={int(bool(isolated))}"


def load_env(path):
    if path is None:
        return default_environment()
    try:
        return json.load(open(path))
    except (OSError, ValueError):
        return {"entries": {}}


def record_env(m, path, top):
    """env asked of the bridge tab in the window Marionette is in, kept in `path` under its kind of
    global; `top`: that window is the tab's own, whose inner size is the page's viewport. The key."""
    reply = run_op(m, {"op": "env"})
    if "err" in reply:
        raise RuntimeError("env: " + reply["err"])
    entry = reply["ok"]
    secure, isolated = m.execute_script("return [window.isSecureContext, window.crossOriginIsolated];", sandbox="bridge")
    data = load_env(path)
    data["firefox"] = os.path.basename(path)[:-len(".json")].split("-")[0]
    w, h = entry.pop("innerWidth"), entry.pop("innerHeight")
    if top:
        data["viewport"] = [w, h]
    key = env_key(secure, isolated)
    data["entries"][key] = entry
    os.makedirs(API_ENV_DIR, exist_ok=True)
    json.dump(data, open(path, "w"), indent=1, sort_keys=True)
    return key


# Firefox's CSP directives (dom/webidl/CSPDictionaries.webidl's CSP), which Document.cspJSON lists, in
# the dictionary's order (WebIDL sorts its members); a <meta> policy drops the three it cannot carry
CSP_DIRECTIVES = sorted(["default-src", "script-src", "object-src", "style-src", "img-src", "media-src", "frame-src", "font-src",
                         "connect-src", "report-uri", "frame-ancestors", "base-uri", "form-action", "referrer", "manifest-src",
                         "upgrade-insecure-requests", "child-src", "block-all-mixed-content", "sandbox", "worker-src",
                         "script-src-elem", "script-src-attr", "require-trusted-types-for", "trusted-types", "report-to"])
CSP_META_IGNORED = ("frame-ancestors", "report-uri", "sandbox")


def csp_policies(headers, html, base):
    """A document's CSP as Firefox's cspJSON has it, from its response headers ([name, value] pairs)
    and the <meta http-equiv> policies of its head: [(report_only, {directive: [values]})]. Values are
    the tokens, with the quoted keywords lowercased and report-uri's URLs made absolute against the
    document's URL `base`, as nsCSPParser keeps them."""
    from urllib.parse import urljoin
    import re
    raw = []
    for k, v in headers or []:
        k = k.lower()
        if k in ("content-security-policy", "content-security-policy-report-only"):
            raw += [(k.endswith("report-only"), p, False) for p in v.split(",")]
    head = re.split(r"<body[\s>]|</head\s*>", html or "", maxsplit=1, flags=re.I)[0]
    for tag in re.findall(r"<meta\b[^>]*>", head, flags=re.I):
        attrs = {a.lower(): (b or c or d) for a, b, c, d in re.findall(r'([\w-]+)\s*=\s*(?:"([^"]*)"|'"'"r"([^']*)'|([^\s>]+))", tag)}
        if (attrs.get("http-equiv") or "").lower() == "content-security-policy" and attrs.get("content"):
            import html as html_mod
            raw.append((False, html_mod.unescape(attrs["content"]), True))
    out = []
    for report_only, text, meta in raw:
        directives = {}
        for part in text.split(";"):
            tokens = part.split()
            if not tokens:
                continue
            name = tokens[0].lower()
            if name not in CSP_DIRECTIVES or name in directives or (meta and name in CSP_META_IGNORED):
                continue
            values = [t.lower() if t.startswith("'") and not re.match(r"'(nonce|sha256|sha384|sha512)-", t, re.I) else t for t in tokens[1:]]
            directives[name] = [urljoin(base, v) for v in values] if name == "report-uri" else values
        if directives:
            out.append((report_only, directives))
    return out


def trusted_types_of(policies):
    """trusted_types_policies()'s answer for csp_policies()"""
    out = []
    for report_only, d in policies:
        require, names = d.get("require-trusted-types-for"), d.get("trusted-types")
        if require is None and names is None:
            continue
        out.append({"reportOnly": report_only, "require": bool(require) and "'script'" in require, "names": names,
                    "text": "; ".join(k + " " + " ".join(d[k]) for k in CSP_DIRECTIVES if k in d)})
    return out


REFERRER_POLICIES = ("no-referrer", "no-referrer-when-downgrade", "origin", "origin-when-cross-origin", "same-origin",
                     "strict-origin", "strict-origin-when-cross-origin", "unsafe-url")


def doc_policies(headers, html, base):
    """What a document set that the API process applies to its requests (mrt-api's policy.rs, GAPS
    B162): for each CSP policy of csp_policies() its connect-src and default-src tokens and whether
    it has upgrade-insecure-requests; its Referrer-Policy header (ReferrerPolicyFromHeaderString:
    the last valid token); its Cross-Origin-Embedder-Policy (NS_GetCrossOriginEmbedderPolicyFromHeader:
    a token, its parameters ignored)."""
    csp = [{"reportOnly": ro, "connect": d.get("connect-src"), "default": d.get("default-src"),
            "upgrade": "upgrade-insecure-requests" in d}
           for ro, d in csp_policies(headers, html, base)
           if "connect-src" in d or "default-src" in d or "upgrade-insecure-requests" in d]
    referrer = ""
    coep = ""
    for k, v in headers or []:
        k = k.lower()
        if k == "referrer-policy":
            for token in v.split(","):
                if token.strip().lower() in REFERRER_POLICIES:
                    referrer = token.strip().lower()
        elif k == "cross-origin-embedder-policy":
            token = v.split(";")[0].strip()
            coep = token if token in ("require-corp", "credentialless") else ""
    return {"csp": csp, "referrerPolicy": referrer, "coep": coep}


def document_global(url, headers):
    """A document's origin, secure context and cross-origin isolation, from its URL and response, as
    the tab's window has them: a potentially trustworthy URL (https, a loopback host) is a secure
    context; isolation is COOP same-origin with COEP require-corp or credentialless, in one."""
    from urllib.parse import urlsplit
    u = urlsplit(url)
    host = (u.hostname or "").lower()
    loopback = host == "localhost" or host.endswith(".localhost") or host.startswith("127.") or host == "::1"
    secure = u.scheme == "https" or (u.scheme == "http" and loopback)
    h = {k.lower(): v for k, v in headers or []}
    coop = (h.get("cross-origin-opener-policy") or "").split(";")[0].strip().lower()
    coep = (h.get("cross-origin-embedder-policy") or "").split(";")[0].strip().lower()
    isolated = secure and coop == "same-origin" and coep in ("require-corp", "credentialless")
    port = f":{u.port}" if u.port and u.port != {"http": 80, "https": 443}.get(u.scheme) else ""
    return f"{u.scheme}://{host}{port}", secure, isolated


PSL_SITES = {}


def psl_site(url):
    """A URL's site by the public suffix list, as mrt-api computes it (`mrt-api --site`, the same
    form as Services.eTLD.getSite), or None: for a run with no Firefox to ask (TABLESS)."""
    if url not in PSL_SITES:
        out = subprocess.run([API_BIN, "--site", url], capture_output=True, text=True).stdout.strip()
        PSL_SITES[url] = out or None
    return PSL_SITES[url]


class ApiProcesses:
    """The API processes of one site's run (SPEC decision 27): one mrt-api per site the runtimes
    belong to, started at that site's first call. A request goes as the runtime wrote it, with the
    site and the top-level site added (every store in mrt-api is keyed by both), one JSON line; the
    reply comes back as one, as the bridge tab's would."""

    def __init__(self, name, net_env=None, keep_store=False, logs=None):
        self.name = name
        self.logs = logs or name    # its processes' logs: <logs>-api-<n>.log
        # what its requests go through and say (fetch): the replay's proxy and CA, Firefox's
        # User-Agent and Accept-Language
        self.net_env = net_env or {}
        self.procs = {}             # site -> its mrt-api
        self.fetch_socket_dir = None
        self.interrupted = False
        self.started = 0            # processes started, the dropped ones included
        self.sites = []             # the sites they were started for
        self.dropped = 0            # times the processes were dropped with the bridge tab (bridgeDrop)
        self.env_check = []         # API_ENV_CHECK: env's answers that differed from the tab's
        self.calls = {}             # op kind -> calls
        self.ms = {}                # op kind -> the round trips' total, ms
        # The launcher keeps a native store across runs. Direct benchmarks use a fresh directory,
        # seeded from the profile Firefox started with.
        self.store = VIEWER_STORE or os.path.join(OUT_DIR, f"{name}-api-store")
        # (a navigation's set shares the page's store: its cookies, localStorage and databases)
        if not keep_store and not VIEWER_STORE:
            shutil.rmtree(self.store, ignore_errors=True)
        # the answers to forms the tab's documents were made from (mrt-api posted.rs, GAPS B526): for
        # this run only, whatever store it has
        self.posted = os.path.abspath(os.path.join(OUT_DIR, f"{name}-posted"))
        if not keep_store:
            self.forget_posted()
        # while fetch is the tab's: Firefox's jar copied back (syncs, rows that differed) and the
        # page's writes made in the tab too
        self.cookie_sync = {"syncs": 0, "changed": 0, "ms": 0.0, "writes_to_tab": 0}
        # One request at a time per process, and only per process: the runtimes' threads (the page's,
        # each frame runtime's) and an HTTP viewer's media loads (GAPS B172, the service's threads)
        # call at once. `lock` guards the table of processes and the counts, held briefly;
        # `site_locks` (site -> lock) each process's pipe for a whole request. With one lock for
        # every process (until task 1e33a), Yahoo's page waited up to 6 s for a document.cookie
        # behind its ad frames' media loads, and the bridge's waits are not the page's time, so its
        # clock, timers and animation frames almost stopped and its story stream never loaded more.
        # Order: a site's lock before `lock`, never the reverse.
        self.lock = threading.RLock()
        self.site_locks = {}

    def forget_posted(self, before=None):
        """Remove the kept answers to forms: all, or those last used before the time `before`."""
        if before is None:
            shutil.rmtree(self.posted, ignore_errors=True)
            return
        with contextlib.suppress(FileNotFoundError), os.scandir(self.posted) as files:
            for f in files:
                with contextlib.suppress(FileNotFoundError):
                    if f.stat().st_mtime < before:
                        os.unlink(f.path)

    def has_form(self, ident):
        """Whether the form of the answer `ident` is kept (only an answer without a redirect has one)."""
        return isinstance(ident, str) and len(ident) == 32 and ident.isalnum() and os.path.exists(os.path.join(self.posted, ident))

    def site_lock(self, site):
        """The lock of `site`'s process: held for each of its requests (made at its first call)."""
        with self.lock:
            return self.site_locks.setdefault(site, threading.RLock())

    def call(self, site, top, req):
        t = time.perf_counter()
        with self.site_lock(site):
            queued = (time.perf_counter() - t) * 1000
            reply = self._call(site, top, req)
        # API_SLOW_MS (task 79471): each call that held its caller that long, on stderr, with the
        # part spent waiting for the site's process to finish another runtime's request
        ms = (time.perf_counter() - t) * 1000
        if API_SLOW_MS and ms >= API_SLOW_MS:
            print(f"api-slow {time.time():.3f} {self.name} {site} {req.get('op')} {req.get('call') or ''} {ms:.0f} ms (queued {queued:.0f}) "
                  f"ctx={req.get('ctx')} {(req.get('url') or '')[:120]}", file=sys.stderr, flush=True)
        return reply

    def _call(self, site, top, req):
        with self.lock:
            if self.interrupted:
                return {"err": "mrt-api interrupted during shutdown"}
            proc = self.procs.get(site)
            if proc is None:
                log = open(os.path.join(OUT_DIR, f"{self.logs}-api-{self.started}.log"), "w")
                try:
                    env = dict(os.environ, API_STORE=self.store, API_POSTED=self.posted, API_PROFILE=PROFILE, **self.net_env)
                    env.pop("API_FETCH_SOCKET", None)
                    fetch_socket = None
                    if DIRECT_FETCH:
                        if self.fetch_socket_dir is None:
                            self.fetch_socket_dir = tempfile.TemporaryDirectory(prefix="mrt-fetch-")
                        fetch_socket = os.path.join(self.fetch_socket_dir.name, str(self.started))
                        env["API_FETCH_SOCKET"] = fetch_socket
                    proc = subprocess.Popen([API_BIN], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                            stderr=log, text=True, bufsize=1, env=env)
                    proc.fetch_socket = fetch_socket
                except OSError:
                    # (out of descriptors, B365: no process for the site; the next call tries again)
                    log.close()
                    raise
                self.sites.append(site)
                self.started += 1
                self.procs[site] = proc
        t = time.perf_counter()
        try:
            proc.stdin.write(json.dumps(dict(req, site=site, top=top)) + "\n")
            line = proc.stdout.readline()
        except (BrokenPipeError, OSError):
            line = ""
        kind = req["op"]
        with self.lock:
            self.calls[kind] = self.calls.get(kind, 0) + 1
            self.ms[kind] = self.ms.get(kind, 0.0) + (time.perf_counter() - t) * 1000
        if not line:
            return {"err": f"mrt-api for {site} ended (exit {proc.poll()})"}
        return json.loads(line)

    def grant_fetch(self, site, top, doc, gen, ancestor=False, **startup):
        """A one-time grant of a connection to the site's process for a document's fetch and image
        jobs (with `startup` env and viewport: env too, MRT_DIRECT_ENV): {"ok": {token, socket}}.
        `ancestor`: every call on the connection is in the foreign-ancestor partition (task d74f0)."""
        with self.site_lock(site):
            reply = self._call(site, top, {"op": "directFetchGrant", "doc": doc, "gen": gen,
                                           **({"ancestor": True} if ancestor else {}), **startup})
            if "ok" in reply:
                reply["ok"]["socket"] = self.procs[site].fetch_socket
            return reply

    def interrupt(self):
        """Unblock an initial fetch and refuse retries while the driver shuts down."""
        with self.lock:
            self.interrupted = True
            for proc in self.procs.values():
                proc.kill()

    def close(self):
        """End the processes. One with keepalive requests or beacons left to send says so with a last
        line and is not waited for: it ends by itself within 30 s (finish_requests in mrt-api), or
        with this driver (task 2d53b32c)."""
        for proc in self.procs.values():
            try:
                proc.stdin.close()
                # (poll: a descriptor may be over select()'s 1024)
                ended = select.poll()
                ended.register(proc.stdout, select.POLLIN)
                if ended.poll(5000) and proc.stdout.readline():
                    atexit.register(proc.kill)
                    threading.Thread(target=self.reap, args=(proc,), name="api-finishing", daemon=True).start()
                    continue
                proc.wait(timeout=5)
            except (OSError, subprocess.TimeoutExpired):
                proc.kill()
                proc.wait()
            finally:
                proc.stdout.close()
        self.procs = {}
        self.close_fetch_sockets()

    @staticmethod
    def reap(proc):
        proc.wait()
        atexit.unregister(proc.kill)

    def close_fetch_sockets(self):
        if self.fetch_socket_dir is not None:
            self.fetch_socket_dir.cleanup()
            self.fetch_socket_dir = None

    def drop(self):
        """The processes ended with the bridge tab (SPEC decision 14: the bridge is dropped before the
        pages it serves). Their stores are on disk; their WebSockets and crypto keys go, as the tab's
        did, and the next call of a site starts its process again. Each process ends between two of
        its requests: its site's lock is taken first (the lock order of call())."""
        while True:
            with self.lock:
                locks = dict(self.site_locks)
            with contextlib.ExitStack() as held:
                for lock in locks.values():
                    held.enter_context(lock)
                with self.lock:
                    # (a site's first call made its lock meanwhile: take that one too)
                    if self.site_locks.keys() == locks.keys():
                        self._drop()
                        return

    def _drop(self):
        if self.procs:
            self.dropped += 1
        for proc in self.procs.values():
            proc.kill()
            proc.wait()
        self.procs = {}
        self.close_fetch_sockets()

    def memory(self):
        """BRIDGE_MEMORY: each running process's unique and anonymous memory, MB, plain and after its
        `trim` op (the stores' caches, the idle connections and glibc's free pages given back, as
        memory pressure would), by site."""
        mb = lambda x: round(x / 1048576, 2)
        read = lambda pid: (lambda sp: {"unique": mb(sp["unique"]), "anonymous": mb(sp["anonymous"])})(firefox_process_files.split(pid))
        out = {}
        with self.lock:
            procs = list(self.procs.items())
        for site, proc in procs:
            try:
                plain = read(proc.pid)
                with self.site_lock(site):
                    proc.stdin.write(json.dumps({"op": "trim"}) + "\n")
                    proc.stdout.readline()
                out[site] = {"pid": proc.pid, "plain": plain, "trimmed": read(proc.pid)}
            except OSError as e:
                out[site] = {"error": repr(e)[:200]}
        return out

    def stats(self):
        out = {"kinds": sorted(API_ROUTED), "sites": sorted(set(self.sites)), "started": self.started, "calls": self.calls,
               "ms": {k: round(v, 1) for k, v in self.ms.items()}}
        if self.dropped:
            out["dropped"] = self.dropped
        if API_ENV_CHECK:
            out["env_check"] = self.env_check
        if "cookie" in API_ROUTED and "fetch" not in API_ROUTED:
            out["cookie_sync"] = dict(self.cookie_sync, ms=round(self.cookie_sync["ms"], 1))
        return out


# Firefox's cookies of a base domain, every partition (the API process keeps the ones of its own)
TAB_COOKIES = """
return Services.cookies.getCookiesWithOriginAttributes("{}", arguments[0]).map(c => ({
  name: c.name, value: c.value, host: c.host, path: c.path, expiry: c.expiry, lastAccessed: c.lastAccessed,
  creationTime: c.creationTime, isSecure: c.isSecure, isHttpOnly: c.isHttpOnly, sameSite: c.sameSite,
  schemeMap: c.schemeMap, isSession: c.isSession, partitionKey: c.originAttributes.partitionKey || ""}));"""
# the tab's ops after which Firefox's jar may hold cookies the API process has not seen: responses'
# Set-Cookie (the page's fetches and XHRs, images, a WebSocket's handshake, what the mirror loads)
TAB_NETWORK_OPS = ("fetch", "image", "ws", "mirror")


def firefox_site(m, url):
    """A URL's site as Firefox has it (nsIEffectiveTLDService.getSite: scheme and registrable
    domain, Fission's process key), or None (about:blank, a data: URL)."""
    m.set_context("chrome")
    try:
        return m.execute_script("try { return Services.eTLD.getSite(Services.io.newURI(arguments[0])); } catch (e) { return null; }",
                                script_args=(url,))
    finally:
        m.set_context("content")


def fetch_reply(reply):
    """A routed fetch's reply (SPEC decision 27) as op() gives the tab's: `took` (mrt-api's network
    time: the replay's recorded durations where it gave them) becomes `ms`."""
    ok = reply.get("ok")
    if isinstance(ok, dict) and not ok.get("pending"):
        took = ok.pop("took", 0)
        ok["ms"] = 0 if os.environ.get("REPLAY_TIMING") == "instant" else max(0, int(round(took or 0)))
    return reply


def api_job(api, site, top, req):
    """mrt-api's answer to `req`, a request that waits on the network (a `media` load, a frame's
    document), run as a live job in `site`'s API process: started, then polled every 20 ms with the
    site's lock free in between. The answer is the one the request gets served inline.

    Served inline such a request held the process for as long as the server took, and every other
    request of the site waited (B367: Yahoo's page waited 1-6 s for its fetch polls and
    document.cookie behind its ad frames' sync pixels and sync frames, 0.5-3 s each)."""
    reply = api.call(site, top, dict(req, call="start"))
    while isinstance(reply.get("ok"), dict) and reply["ok"].get("pending") and reply["ok"].get("job"):
        time.sleep(0.02)
        # (the job's owner: its site and top, which call() adds, its origin and ancestor bit)
        reply = api.call(site, top, {"op": req["op"], "call": "poll", "id": reply["ok"]["job"],
                                     **{k: req[k] for k in ("origin", "ancestor") if k in req}})
    return reply


def media_job(api, entry, rng):
    """The HTTP viewer's load for its copy (`entry`: a media element's resource or an <img> the copy
    could not load, `rng` its Range or None), as a job (api_job) in the page site's API process."""
    req = {"op": "media", "range": rng, **{k: v for k, v in entry.items() if k in ("url", "crossOrigin", "kind", "origin", "referrer", "metaReferrer", "referrerPolicy", "doc", "ancestor") and v is not None}}
    return api_job(api, entry["site"], entry["top"], req)


class DirectMediaLoad:
    """One /media/ response's loads over a connection of its own to the page site's API process
    (MRT_DIRECT_MEDIA, task 2b7f7), in place of media_job's start and 20 ms polls on the site's pipe.

    The connection's grant has role viewerMedia: the API process serves it op `media` jobs only (the
    viewer's no-cors bytes), and a runtime's connection never serves those. Each load starts a job
    and waits on it with `wait` polls (the API process holds each up to 50 ms), so the answer comes
    as soon as the job has it and no pipe lock is taken after the grant. Jobs stay op `media`: the
    viewer's queue, apart from the page's fetches and images. close() ends the connection, which
    drops its queued and unanswered jobs (a browser that closed the response). A grant or
    connection failure sends this and the later loads of the response by `pipe` (media_job), the
    reference route. `api` gives the current ApiProcesses (a committed navigation replaces it)."""

    def __init__(self, api, pipe, entry, stats=None):
        self.api, self.pipe, self.entry, self.stats = api, pipe, entry, stats if stats is not None else {}
        self.sock = self.reader = None
        self.failed = False

    def __call__(self, entry, rng):
        if not self.failed:
            try:
                return fetch_reply(self._load(entry, rng))
            except (OSError, ValueError, KeyError, TypeError) as e:
                self.failed = True
                self.stats["media_direct_fallbacks"] = self.stats.get("media_direct_fallbacks", 0) + 1
                if os.environ.get("MRT_MEDIA_TRACE"):
                    print(f"media-trace fallback {e!r}"[:300], file=sys.stderr, flush=True)
                self.close()
        self.stats["media_pipe_loads"] = self.stats.get("media_pipe_loads", 0) + 1
        return self.pipe(entry, rng)

    def _connect(self, entry):
        import socket
        # (MRT_TEST_MEDIA_GRANT_REFUSED=1: as if the grant failed, for the fallback's test)
        grant = ({"err": "refused for the test"} if os.environ.get("MRT_TEST_MEDIA_GRANT_REFUSED") == "1"
                 else self.api().grant_fetch(entry["site"], entry["top"], entry.get("doc"), None, bool(entry.get("ancestor")), role="viewerMedia"))
        ok = grant.get("ok")
        if not isinstance(ok, dict) or not ok.get("socket"):
            raise ValueError(f"no direct media grant: {grant.get('err')}")
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.settimeout(30)
        try:
            sock.connect(ok["socket"])
            sock.sendall((ok["token"] + "\n").encode())
        except OSError:
            sock.close()
            raise
        self.sock, self.reader = sock, sock.makefile("rb")

    def _ask(self, req):
        self.sock.sendall((json.dumps(req) + "\n").encode())
        report, line = self.reader.readline(), self.reader.readline()
        if not report or not line:
            raise ConnectionResetError("direct media connection closed")
        return json.loads(line)

    def _load(self, entry, rng):
        t = time.perf_counter()
        if self.sock is None:
            self._connect(entry)
        req = {"op": "media", "range": rng, **{k: v for k, v in entry.items() if k in ("url", "crossOrigin", "kind", "origin", "referrer", "metaReferrer", "referrerPolicy") and v is not None}}
        reply = self._ask(dict(req, call="start"))
        while isinstance(reply.get("ok"), dict) and reply["ok"].get("pending") and reply["ok"].get("job"):
            reply = self._ask({"op": "media", "call": "poll", "id": reply["ok"]["job"], "wait": 50,
                               **{k: req[k] for k in ("origin",) if k in req}})
        self.stats["media_direct_loads"] = self.stats.get("media_direct_loads", 0) + 1
        if os.environ.get("MRT_MEDIA_TRACE"):
            ok = reply.get("ok") if isinstance(reply.get("ok"), dict) else {}
            print(f"media-trace direct {entry.get('kind')} {rng} {ok.get('status')} {(time.perf_counter() - t) * 1000:.2f} ms", file=sys.stderr, flush=True)
        return reply

    def close(self):
        for part in (self.reader, self.sock):
            if part is not None:
                try:
                    part.close()
                except OSError:
                    pass
        self.sock = self.reader = None


def document_bytes(reply):
    """A document fetched with `bytes` (B282): its response's own bytes kept as ok["raw"], for realsite
    --bytes to decode as Gecko decodes a document, and ok["body"] their UTF-8 reading, which the policy
    scans (a CSP <meta>) and the windows opened from text (frameContext, a site's frame host) take as
    before. A reply without bytes (a bridge that sent text) is left as it is."""
    ok = reply.get("ok") if isinstance(reply, dict) else None
    if isinstance(ok, dict) and ok.get("bodyBase64") is not None and ok.get("raw") is None:
        import base64
        ok["raw"] = base64.b64decode(ok["bodyBase64"])
        if ok.get("body") is None:
            ok["body"] = ok["raw"].decode("utf-8", "replace")
    return reply


def header_of(ok, name):
    """The value of header `name`, in lower case, of a fetched document, "" when it has none."""
    return next((v for k, v in ok.get("headers") or [] if k.lower() == name), "")


def document_facts(ok, kind=0, unloads=False, made=False):
    """What a document's navigation entry says of its load (bridge.js startNavigationTiming), from the
    fetch reply `ok`. `kind`: performance.navigation.type; `unloads`: a document of its origin was
    unloaded for it; `made`: a script made the document, no server (a javascript: URL's string)."""
    crossed = bool(ok.get("crossOriginRedirect"))
    decoded = ok["length"] if ok.get("held") else len(ok["raw"]) if ok.get("raw") is not None else len((ok.get("body") or "").encode("utf-8", "replace"))
    return {"type": kind, "status": ok.get("status") or 200, "contentType": header_of(ok, "content-type").split(";")[0].strip().lower(),
            "redirects": 0 if crossed else ok.get("redirects", 1 if ok.get("redirected") else 0), "decoded": decoded,
            "encoded": ok.get("encodedLength", decoded), "unloads": bool(unloads) and not crossed, "made": made}


def navigation_type(req):
    """performance.navigation.type for the document of the navigation `req`, as Firefox gives it: 255
    (TYPE_RESERVED) for location.replace() and what counts as one, but 0 for a link or form that
    replaces the history entry."""
    if req.get("traverse") is not None:
        return 2
    if req.get("reload"):
        return 1
    return 255 if req.get("replace") and not req.get("link") and not req.get("form") else 0


def document_fields(ok):
    """What a runtime needs to load a fetched document itself: its Content-Language and, when it was
    fetched as bytes, those and its Content-Type (B282)."""
    fields = {"language": header_of(ok, "content-language")}
    if ok.get("bodyBase64") is not None:
        fields.update(bodyBase64=ok["bodyBase64"], type=header_of(ok, "content-type"))
    return fields


def document_answer(ok, url):
    """The document of the fetch reply `ok`, whose URL is `url`, for a runtime that shows it in a frame in a
    window of its own."""
    return {"url": url, "referrer": ok.get("referrer") or "", "body": ok["body"] or "", **document_fields(ok),
            "noStore": no_store(ok.get("headers")), "facts": document_facts(ok),
            **({"postedAnswer": ok["postedAnswer"], "redirected": bool(ok.get("redirected"))} if ok.get("postedAnswer") else {}),
            **({"crossOriginRedirect": True} if ok.get("crossOriginRedirect") else {})}


def header_args(ok):
    """realsite's arguments for the response headers its document needs. (A value that looks like an
    option is left out: the server chose it, and it is neither a type nor a language.)"""
    args = []
    for name in ("content-type", "content-language"):
        value = header_of(ok, name)
        if value and not value.startswith("--"):
            args += ["--" + name, value]
    return args


def write_document(path, ok):
    """Write a fetched document for realsite: its bytes when it has them, else its text; returns
    realsite's arguments for it (--bytes, and header_args)."""
    args = []
    if ok.get("raw") is not None:
        with open(path, "wb") as f:
            f.write(ok["raw"])
        args.append("--bytes")
    else:
        with open(path, "w") as f:
            f.write(ok.get("body") or "")
    return args + header_args(ok)


def held_document_args(api, site, ok, env, gen):
    """realsite's arguments for a document its API process holds (MRT_DIRECT_DOCUMENT, tasks b8ab4
    and 4df38), with a one-time grant for that process's partition added to `env`:
    (args, None), or (None, why not). `site`: the site and top-level site the fetch was made for."""
    grant = api.grant_fetch(site, site, None, gen)
    if "err" in grant:
        return None, "held document: " + grant["err"]
    held = ok["held"]
    refused = os.environ.get("MRT_TEST_HELD_DOCUMENT_REFUSED")
    if refused and refused in (ok.get("url") or ""):
        held = "0" * 32     # (bench/test_http_viewer.py: the take is refused)
    env["MRT_DOCUMENT_GRANT"] = json.dumps(grant)
    return ["--held-document", held] + header_args(ok), None


def held_document_ready(proc, ready, log_path, limit=60):
    """Wait until the first document's runtime `proc` has taken its held document (task 4df38): None,
    or why not. `ready`: the read end of the pipe whose write end realsite got as
    MRT_DOCUMENT_READY_FD. A runtime that cannot take it exits, closing the pipe empty; the reason is
    the last line of its log. A runtime that neither answers nor exits in `limit` s is killed."""
    import select
    try:
        if not select.select([ready], [], [], limit)[0]:
            proc.kill()
            proc.wait()
            return f"held document: not taken in {limit} s"
        if os.read(ready, 16).startswith(b"taken"):
            return None
    finally:
        os.close(ready)
    code = proc.wait()
    try:
        with open(log_path, errors="replace") as f:
            said = [line.strip() for line in f if line.startswith("realsite: held document:")]
    except OSError:
        said = []
    return said[-1][len("realsite: "):] if said else f"held document: its runtime exited (code {code})"


def api_net_env(m, proxy, recorded=None):
    """The environment of an mrt-api that makes the page's requests: through the replay's proxy, its CA
    trusted (bench/replay.py; mitmproxy's own CA); Firefox's User-Agent, and its Accept-Language from
    navigator.languages as Gecko writes it (rust_prepare_accept_languages: q=0.9, 0.8, ..., at least 0.1),
    asked of the tab or taken from env's recording (`recorded`, an entry of env_file)."""
    if recorded:
        ua, langs = recorded["navigator"]["userAgent"], recorded["navigator"]["languages"]
    else:
        ua, langs = m.execute_script("return [navigator.userAgent, Array.from(navigator.languages)];", sandbox="bridge")
    accept = ",".join(l + (f";q=0.{max(10 - min(10, i), 1)}" if i else "") for i, l in enumerate(langs))
    env = {"API_UA": ua, "API_ACCEPT_LANGUAGE": accept}
    if proxy:
        env["API_PROXY"] = f"http://127.0.0.1:{proxy.port}"
        env["API_CA"] = os.path.expanduser("~/.mitmproxy/mitmproxy-ca-cert.pem")
    return env


# Prepended to each bridge-tab op's script (task 3ed91): when it began running in the tab and whether
# the tab was hidden then, read back after a slow op (slow_tab_ops: a late start is the tab's event
# loop, a long run is the script's own wait)
OP_ENTRY = "try { globalThis.__mrtEntry = [Date.now(), window.document.hidden]; } catch (e) {}\n"
OP_SANDBOX = {"ws": "ws", "crypto": "crypto", "webgl": "webgl", "idb": "idb"}


def chrome_fetched(req):
    """Whether a request is a script's or a sheet's that the chrome side fetches (SCRIPT_FETCH)."""
    return req["op"] == "fetch" and bool(req.get("script")) and req.get("crossOrigin") is None


def op_entry(m, req):
    """[epoch ms the slow op's script began in the tab, hidden then], or None (see OP_ENTRY)."""
    if chrome_fetched(req):
        return None
    try:
        return m.execute_script("return globalThis.__mrtEntry || null;", sandbox=OP_SANDBOX.get(req["op"], "bridge"), new_sandbox=False)
    except Exception as e:
        return repr(e)[:120]


# The WebSocket open a timed-out ws call made (OP_HIDDEN_TIMEOUT_S), by the call's token: its id and
# the events so far, as the open would have returned them; the abandoned call, if it ever ends,
# then returns nothing (handed), so that it takes no event from the runtime's polls
WS_HANDOVER = """const S = globalThis.__mrtWs;
const last = S && S.lastOpen;
if (!last || last[0] !== arguments[0]) return null;
const s = S.socks.get(last[1]);
if (!s) return null;
s.handed = true;
return {id: last[1], url: s.ws.url, events: s.events.splice(0)};"""


def op_at_bound(m, req, reply):
    """A bridge op that timed out in a hidden tab (OP_HIDDEN_TIMEOUT_S), answered as it would have
    been at its own PENDING_MS bound, which the suspended window's timer never fired: a fetch, an
    image or a permission prompt still pending, a WebSocket open with what it has so far. Others,
    and an open whose script never began, keep the timeout's error. (reply, how) or (reply, None)."""
    err = reply.get("err") if isinstance(reply, dict) else None
    if not err or "Timed out after" not in err:
        return reply, None
    if req["op"] in ("fetch", "image"):
        return {"ok": {"pending": True}}, "pending"
    if req["op"] == "permissions" and req.get("call") in ("geolocation", "requestNotification", "persist"):
        return {"ok": {"pending": True, "ms": PENDING_MS}}, "pending"
    if req["op"] == "ws" and req.get("call") == "open":
        try:
            got = m.execute_script(WS_HANDOVER, script_args=(req.get("tok"),), sandbox="ws", new_sandbox=False)
        except Exception as e:
            got = None
            err = f"{err}; handover: {repr(e)[:100]}"
        if got:
            return {"ok": got}, "ws handed over"
    return reply, None


def run_op(m, req):
    try:
        if chrome_fetched(req):
            m.set_context("chrome")
            try:
                return m.execute_async_script(SCRIPT_FETCH_PHONE if PHONE else SCRIPT_FETCH, script_args=(req,), sandbox="system")
            finally:
                m.set_context("content")
        if req["op"] == "ws":
            # the connections live in their sandbox between calls, as IndexedDB's objects
            return m.execute_async_script(OP_ENTRY + WS_SCRIPT, script_args=(req,), sandbox="ws", new_sandbox=False)
        if req["op"] == "crypto":
            # Firefox's keys are kept in their sandbox between calls (a cache: the runtime has the material)
            return m.execute_async_script(OP_ENTRY + CRYPTO_SCRIPT, script_args=(req,), sandbox="crypto", new_sandbox=False)
        if req["op"] == "webgl":
            return m.execute_async_script(OP_ENTRY + WEBGL_SCRIPT, script_args=(req,), sandbox="webgl", new_sandbox=False)
        if req["op"] == "idb":
            # IndexedDB keeps Firefox's objects between calls: its own sandbox, never renewed
            return m.execute_async_script(OP_ENTRY + IDB_SCRIPT, script_args=(req,), sandbox="idb", new_sandbox=False)
        # BRIDGE_SANDBOX=reuse: one sandbox for the whole run, as a bridge that is not a test harness would keep
        return m.execute_async_script(OP_ENTRY + OP, script_args=(req,), sandbox="bridge", new_sandbox=BRIDGE_SANDBOX != "reuse")
    except errors.MarionetteException as e:
        return {"err": str(e).splitlines()[0][:300]}


# (GAPS B448) How long a runtime may take to reach its next wait, where it learns of a stop, after the
# HTTP viewer's session was told to stop; then it is killed, whatever its page's script does.
STOP_GRACE_S = 5


# (GAPS B495) How long a navigation waits for a frame runtime's control states: a frame whose script is
# running then keeps the states it gave when the navigation started, or none.
FRAME_CONTROLS_S = 0.25


# the driver's ops between the runtimes of a page's frames, answered empty however they end
def frame_submission(req, headers=()):
    """The method, body and headers of a frame's document request: a form's submission into the frame
    (frameOpen's or frameContext's `method`, `body` or `bodyBase64`, and `headers`; GAPS B462), else a GET;
    `postedAnswer`: the kept answer to one, taken in place of a request (GAPS B526); `postedForm`: the
    answer whose form is sent again (Frames.agreed_form)."""
    return {"method": "POST" if req.get("method") == "POST" else "GET", "body": req.get("body"), "bodyBase64": req.get("bodyBase64"),
            "headers": [*headers, *(req.get("headers") or [])], **({"initiator": req["initiator"]} if req.get("initiator") else {}),
            **{k: req[k] for k in ("postedAnswer", "postedForm") if req.get(k)}}


FRAME_OPS = ("frameMessage", "framePort", "frameLoaded", "frameResize", "frameClose", "frameNavigate", "frameControls", "tabHistory", "frameSession",
             "frameList", "frameSiblings", "frameChildren", "frameParent", "frameOpener", "frameEmbedder", "frameAncestors", "frameName", "frameURL", "userActivation")


def is_javascript_url(url):
    """Whether `url` is a javascript: URL. The scheme is read as the URL parser reads it: no control
    characters or spaces before it, no tabs or newlines in it."""
    scheme = str(url).translate({9: None, 10: None, 13: None}).lstrip("".join(map(chr, range(0x21))))
    return scheme.lower().startswith("javascript:")


def may_navigate(sender, target, url):
    """Whether a window of origin `sender` may set the location of a top-level window whose document is
    of origin `target` to `url`, as far as the URL goes. Only a javascript: URL can be refused: it runs
    in that document, so both must be of one origin (nsJSThunk::EvaluateScript; an opaque origin,
    "null", equals no other). Firefox ignores a refused one without an exception."""
    return not is_javascript_url(url) or (sender == target and sender not in (None, "null"))


def may_navigate_opener(sender, opener, above, site_of):
    """Whether a window whose document is of origin `sender` may navigate its opener, now of origin
    `opener`; `above` is the origin of the opener's own opener, or None. Firefox allows an opener of
    the window's site, which is in its process, and one whose own opener is of the window's origin
    (nsContentUtils::CanNavigate). User activation does not matter. A window may always navigate the
    windows it opened, until one sets opener = null: then this rule holds for that one, with no `above`."""
    if sender in (None, "null"):
        return False
    if sender in (opener, above):
        return True
    site = site_of(sender + "/")
    return site is not None and opener not in (None, "null") and site_of(opener + "/") == site


def may_navigate_frame(sender, origins):
    """Whether a window of another tab, whose document is of origin `sender`, may navigate a frame.
    `origins`: those of the frame's document and of each window above it. One must be the sender's
    (nsContentUtils::CanNavigate); in Firefox one of its site is not enough, unlike for an opener."""
    return sender not in (None, "null") and sender in origins


def hears_closed_window(sender, opener, site_of):
    """Whether an opener whose document is of origin `opener` gets a message that a window of origin
    `sender` posts after its own close(). In Firefox a message to another process goes through the
    parent process, which has discarded the window by then and drops it
    (ContentParent::RecvWindowPostMessage); an opener of the window's site is in its process. An
    origin with no known site (an opaque one) counts as the same: a lost message does more harm."""
    sites = [site_of(o + "/") if o not in (None, "null") else None for o in (sender, opener)]
    return None in sites or sites[0] == sites[1]


class Runtime:
    """A mini runtime the driver serves: the page's, or a cross-origin frame's (SPEC decision 15)."""

    def __init__(self, proc, frame_id, origin, fetches, parent):
        self.proc = proc
        self.id = frame_id          # None for the page
        self.origin = origin
        self.fetches = fetches
        self.parent = parent
        self.waiting = None         # its last step request, while it waits for its turn
        self.queue = []             # messages for it: tasks at their senders' times
        self.port_scope = os.urandom(16).hex() + "/"
        self.frame_ports = set()    # exported or imported MessagePort endpoints owned here
        self.time = 0.0             # its virtual time at its last turn
        self.report = None
        self.url = None
        self.done = False
        self.told_stop = False      # its wait was answered with the session's stop
        self.killed = False         # killed by the stop watch (Frames.watch_stop)
        self.ended_unloading = False    # its output ended in Frames.unload_page
        self.left_transition = None     # what its view transition captured for the next document (navigateDone's)
        self.error = None
        self.steps = 0              # step requests it sent
        self.since = 0              # when it began to wait (the driver's count of steps), for ties
        self.turns = 0              # turns it was given
        self.loaded = False         # a frame runtime: its load event has fired
        self.site = None            # its site (Firefox's): the frames of that site run in it
        self.frames = []            # the frames it runs: (frame id, URL), its first window's first
        # the frames of each of its windows, by the window's number in it (Frames.frame_list): in the order
        # of their indexes, each [its number, the frame's id or None, its name if it has no id]
        self.window_frames = {}
        # the number of each of those frames that runs in this runtime too -> its document's origin, as the
        # runtime says: it decides only who may navigate that frame (Frames.navigation_from_tab)
        self.window_origins = {}
        self.viewport = None        # its first window's inner size, [width, height] (env in the API process)
        self.prefers_dark = False   # whether its first window prefers a dark color scheme (its frame element's)
        self.csp = []               # its document's Trusted Types directives (env in the API process)
        self.doc = None             # its document's policies over its requests (doc_policies, the API process's fetch)
        # what its windows hold in an API process through the launcher's route, released when the driver
        # ends the runtime or closes one of its windows, which nothing else tells that process
        # (Frames.release, tasks a02c9, a3732feb): its WebSockets, as (bridge generation, id, the
        # window's bridge context), and its IndexedDB clients, (bridge generation, origin, client,
        # foreign-ancestor bit) -> the window's bridge context
        self.ws_ids = set()
        self.idb_clients = {}
        # an HTTP viewer navigation's runtime (Frames.navigate): its own API processes and top-level
        # site, what its env reply adds (`navigation`: referrer, history, sessionStorage, type), and
        # the first wait or startup navigation it sent, answered once it is the page
        self.api = None
        self.top = None
        self.navigation = None
        self.left_name = ""      # the page's window.name as it is left, for the next document (next_name)
        self.facts = None           # what its document's navigation entry says of the load (document_facts)
        self.no_store = False       # its document came with Cache-Control: no-store
        # its document is the answer to a form's POST: (the kept answer's id, the document's URL without
        # its fragment, whether a reload sends the form again), else None (posted_answer, GAPS B526). No
        # runtime is told the id of another's.
        self.posted = None
        # which of the tab's documents it is, for the page: a reload or a Back loads the same one again
        # (left_entries)
        self.document = 0
        self.referrer = ""          # the page's document.referrer, for its history entries (left_entries)
        self.asked_at = 0.0         # when its document was asked for (time.time(); a navigation's)
        # the control states kept for the frames its document opens in runtimes of their own, by the
        # id each frame had when its page was left (Frames.kept_frames)
        self.kept_frames = {}
        self.first_request = None
        self.log_path = None        # its stderr's file (its MRT_PID line on the phone)
        # a standalone frame runtime of the top-level site with another site's frame above it (an A
        # frame in a B frame in an A page): the partition key's foreign-ancestor bit, which the
        # launcher puts on its forwarded requests and in its direct-channel grants (task d74f0)
        self.ancestor = False
        # a standalone frame runtime: the origin of the window that navigated the frame to its document,
        # which a reload and a Back are requested from
        self.initiator = None
        self.sandboxed = False      # its frame element's sandbox lacks allow-same-origin: its origin is opaque
        self.successor = None       # the runtime that a frame runtime's own navigation replaced it with (navigate_frame)
        # The tab's history and the frames of other sites (GAPS B616). Of a page's runtime: the documents
        # that each such frame of the page had, by the frame's number (Frames.frame_documents), and the
        # page's last word on [its current index, the history's length]. Of a frame's: its number, its
        # document's number, and for a document without a server (about:blank, data:) what it inherited.
        self.tab_frames, self.tab_at = {}, None
        self.tab_frame, self.tab_document, self.inherited = None, 0, None
        self.unloading = False      # its document unloads for that navigation
        self.left = None            # what its unload listeners changed (its navigateDone)

    def next_time(self):
        times = [m["time"] for m in self.queue]
        if self.waiting is not None and self.waiting.get("next") is not None:
            times.append(self.waiting["next"])
        return min(times) if times else None

    def reply(self, value):
        self.proc.stdin.write(json.dumps(value) + "\n")
        self.proc.stdin.flush()

    def close(self):
        """Retire a runtime's OS resources, keeping its report/identity for diagnostics.

        Popen.wait() reaps the child but does not close its pipe objects. Frame records can
        outlive their documents, so relying on their garbage collection leaks descriptors.
        Called once serving has ended (or after the child was killed at navigation).
        Each stream is closed even when one before it fails: closing the stdin of a child that died
        with a reply unread raises BrokenPipeError (its descriptor is released all the same), and
        the stdout pipe and request log after it stayed open (task 1e33a: Yahoo's ad frames).
        """
        streams = []
        if self.proc is not None:
            if self.proc.poll() is None:
                self.proc.kill()
            self.proc.wait()
            streams += [self.proc.stdin, self.proc.stdout]
        streams.append(self.fetches)
        for stream in streams:
            if stream is not None:
                try:
                    stream.close()
                except OSError:
                    pass


class FrameSessions:
    """The sessionStorage of the tab's frames of other sites, which outlives their documents: a frame
    runtime sends each change (`frameSession`), and the next one of its site starts with what is kept.

    By partition, as Firefox's: the frame's site, the page's, and whether a frame of another site is
    between them (Runtime.ancestor); then by origin. A runtime gets the origins of its own site only."""

    QUOTA = 5 * 1024 * 1024     # an origin's keys and values, in characters (SessionStorageCache's)

    def __init__(self):
        self.lock = threading.Lock()
        self.partitions = {}    # partition -> {origin: {key: value}}, the keys in insertion order

    @staticmethod
    def partition(rt):
        # (the page above the frame, which is not yet the tab's page while it loads)
        page = rt
        while page.parent is not None:
            page = page.parent
        return rt.site or rt.origin, getattr(page, "top", None) or page.site or page.origin, bool(rt.ancestor)

    def change(self, rt, origin, req):
        """`rt`'s window of `origin` changed its storage: all of it cleared (`cleared`), then `items`,
        each [key, value]. A null value removes the key; a third element, true, puts the key last."""
        items = req.get("items")
        if not isinstance(items, list) or not all(isinstance(i, list) and len(i) in (2, 3) and isinstance(i[0], str)
                                                  and (i[1] is None or isinstance(i[1], str)) for i in items):
            return
        with self.lock:
            origins = self.partitions.setdefault(self.partition(rt), {})
            kept = {} if req.get("cleared") else dict(origins.get(origin, {}))
            for key, value, *last in items:
                if value is None or last:
                    kept.pop(key, None)
                if value is not None:
                    kept[key] = value
            # (each runtime keeps to the quota; two that write at once may not, together)
            if sum(len(k) + len(v) for k, v in kept.items()) <= self.QUOTA:
                origins[origin] = kept

    def of(self, rt):
        """What runtime `rt` starts with: [{origin, items}], as its navigation state has them."""
        with self.lock:
            origins = self.partitions.get(self.partition(rt), {})
            # (a document of an opaque origin has no storage)
            return [{"origin": origin, "items": [list(i) for i in kept.items()]} for origin, kept in origins.items() if kept and rt.origin != "null"]

    def clear(self):
        with self.lock:
            self.partitions = {}

    def state(self):
        """For a checkpoint's manifest: [[partition, [[origin, [[key, value]...]]...]]...]"""
        with self.lock:
            return [[list(partition), [[origin, [list(i) for i in kept.items()]] for origin, kept in origins.items()]]
                    for partition, origins in self.partitions.items()]

    def restore(self, state):
        with self.lock:
            self.partitions = {tuple(partition): {origin: dict(items) for origin, items in origins} for partition, origins in state}


class Frames:
    """The runtimes of a page and of its cross-origin frames, and the event loop they share
    (DESIGN, "Cross-origin frames in runtimes of their own"; SPEC decision 16). A frame runtime's
    requests are served in an <iframe> of its URL in the bridge tab, so that Firefox partitions its
    cookies and storage as a third-party frame's; one runtime runs at a time, the next one being the
    one with the earliest task or message, by virtual time."""

    def __init__(self, m, name, page, global_args, page_url=None):
        self.m = m
        self.name = name
        self.page = page
        self.page_url = page_url
        self.runtimes = [page]
        self.next_frame = 1
        # by the driver's frame id: the runtime that runs the frame, the one that embeds it, and the
        # origins of the frame and of the window that opened it (SPEC decision 19: a runtime runs
        # every frame of its site, so a frame is not a runtime)
        self.frame_host = {}
        self.frame_parent = {}
        self.frame_origin = {}
        self.frame_opener_origin = {}
        # the id of a frame that navigated itself -> (its embedder, the frame's id now): the embedder
        # names the old one until it has read `moved` (navigate_frame)
        self.frame_moved = {}
        # frame id -> its number in the runtime that embeds it, or None in a shadow tree; and the number
        # there of the window that embeds it (Runtime.window_frames)
        self.frame_places = {}
        # frame id -> the number of the frame's window in the runtime that runs it
        self.frame_windows = {}
        # frame id -> the name of its browsing context, which its embedder and its own script can change
        self.frame_names = {}
        self.frame_loaded = set()
        self.frame_ports = {}       # exported endpoint id -> (owning runtime, entangled id)
        self.context = None
        self.contexts = []          # the frame windows of another origin in a runtime: their URLs
        # by context number (mrt-ctx-N): the runtime whose window opened it and the window's origin,
        # as the driver resolved them (Frames.authorize: a request names only its own contexts)
        self.context_owner = {}
        # (ask_to_send_form) the user's last agreement, until it is used: its number -> (the runtime that
        # may send a form again, the id of the answer to it)
        self.form_grant, self.form_grants = 0, {}
        # (sent_navigation) the location changes that other tabs' windows made here: a token -> [the runtime
        # that got it, the origin of the window that made it, whether its document was asked for, what the
        # document's request has of that window (viewer_windows.sender_request; None: not known)]
        self.sent_navigations = {}
        self.context_jobs = {}      # frameContext jobs in flight (context_job), by their API job's id
        self.ipc_denied = {}        # requests refused by Frames.authorize, by op (result `ipc_denied`)
        self.refused = []           # frames Firefox did not load (tracking protection)
        self.serve = None
        # how a frame's document is fetched: in the bridge tab, or by the API process (API_PROCESS fetch)
        self.doc_fetch = lambda req: op(self.m, req)
        self.idle_since = None      # interactive: when the page first waited, and its tab
        self.bridge_handle = None
        self.stop_checked = 0.0     # interactive: when the last wait looked for a stop
        # interactive: the owner's input taken from the tab (INPUT_CAPTURE) and given to the page
        self.input = {"events": 0, "by_type": {}, "errors": 0}
        # interactive: what the tab's media elements did (MEDIA_SETUP), for the page's next wait
        self.media = []
        self.hidden = False         # interactive: the bridge tab is hidden (the runtime hibernates)
        self.actions = None
        self.finishing = False
        self.seq = 0
        # the bridge tab (SPEC decision 14; DESIGN "Bridge recovery, as tested"): its generation, which
        # every reply carries; dropped at the page's request (bridgeDrop) and made again, with its
        # frames, when a request needs it (setup_tab: the tab's first setup, done again)
        self.gen = 1
        self.dropped = False
        # interactive: the owner closed Firefox's window, and Firefox quit with it; the page is
        # measured without a tab (serve_without_firefox)
        self.firefox_quit = False
        self.setup_tab = None
        self.frame_url = {}         # frame id -> URL of its <iframe>, for a new tab
        self.frame_url_now = {}     # the same -> its document's URL, once pushState or the like changed it
        self.sessions = FrameSessions()     # the sessionStorage of the tab's frames of other sites
        self.frame_sizes = {}       # frame id -> the size, and whether it prefers dark, that a frameResize gave it while its document loaded (start_standalone)
        self.closing = False        # close() began: a frame whose document is still loading starts no runtime
        # each frame's opening and closing, wall time (the background driver's frame inventory, b720e)
        self.frame_log = []
        self.closed_contexts = set()  # the bridge contexts of root windows closed (close_frame, B254)
        self.context_loaded = set()  # the frame contexts Firefox loaded
        self.recovery = []          # what happened to the bridge tab: drops and rebuilds
        self.tabless = False         # the run began with no bridge tab (TABLESS)
        self.tab_made = None        # TABLESS: when the first tab was made, and for which request
        self.unsupported_ops = {}   # NO_FIREFOX: requests needing services outside mrt-api
        # NO_FIREFOX with the HTTP viewer (B201, task d0ea9): a frame's document fetched through the
        # API process, set by run(): (runtime, request, frame site, embedder) -> the fetch reply
        self.standalone_doc = None
        # MRT_DIRECT_ENV: set by run(): (runtime, its environment variables) -> env_grant for it
        self.env_grant = None
        # set by run(): (a frame runtime that ended, or one and the bridge context of its closed window) ->
        # what it holds in an API process through the launcher's route released (tasks a02c9, a3732feb)
        self.release = None
        # the frame runtimes on the real clock, each served by its own thread (open_standalone); the
        # lock keeps the frame state (ids, hosts, queues) consistent between those threads
        self.serving = threading.RLock()
        self.threads = []
        # (task 64af4) the checkpoint under way (Frames.checkpoint), guarded by `serving`
        self.ckpt = None
        self.checkpoint_retired = False
        self.ckpt_cv = threading.Condition(self.serving)
        self.page_doc = None
        # the frame closes of the standalone viewer, done in order by one thread (close_later), and
        # the lock that makes that thread once: not `serving`, which the frame runtimes' threads hold
        self.closes = None
        self.closes_lock = threading.Lock()
        self.viewer = None         # optional HTTP transport; runtime outlives viewer connections
        # an HTTP viewer navigation (DESIGN "Top-level navigation in the HTTP viewer"): run()'s
        # handler of the op, the destination's runtime once it is ready (until the old page has
        # unloaded), and run()'s switch to it
        self.navigate = None
        # the HTTP viewer's top-level windows (run()'s handler of openWindow and the window ops,
        # bench/viewer_windows.py)
        self.window_op = None
        # whether the page has an opener, a window of another tab, which it has not given up
        self.has_opener = lambda: False
        # page.clear_history's (run(); runtime_control.py): forget the tab's earlier documents, close
        # the windows and return (how many, those still running), and which windows are running
        self.forget_history = lambda: None
        self.close_windows = lambda timeout: (0, [])
        self.running_windows = lambda: []
        self.pending_page = None
        self.unloaded = False
        self.on_switch = None
        # (the old page's navigateDone): what its pagehide and unload listeners changed
        self.on_left = None
        # the files in the inputs of documents that were left (KeptFiles), with the HTTP viewer
        self.kept_files = None
        # the last question to the frame runtimes for their controls' states (ask_controls): its
        # number, when it was sent, and the answers by frame id
        self.controls_ask = (0, 0.0, {})
        self.controls_cv = threading.Condition()
        self.site_of = None         # a URL's site (run(): Firefox's or the public suffix list's)
        # Firefox's cookie jar changed since the API process last copied it (Phase 6.2, until fetch
        # moves): the tab's first load set cookies too
        self.cookies_changed = True
        # REAL_FRAMES: the page's thread and the frame runtimes' threads share one Marionette session,
        # used by one at a time (its frame context is the session's)
        self.mlock = TracedLock(self) if os.environ.get("LOCK_TRACE") == "1" else threading.RLock()
        self.loading = None         # a navigation's destination until it is ready (load_until_ready)
        self.stopping = False       # REAL_FRAMES: the page is to stop; the frame runtimes stop first
        # BACKGROUND (bench/background_driver.py): its control records for the page (bridge.js
        # runControl), their results by id, the cleanup and pageout asked of each runtime at its next
        # wait (by runtime), and the tab's visibility as the driver set it (None: the tab's own)
        self.background = None
        self.page_events = []
        self.control_results = {}
        self.control_cv = threading.Condition()
        self.flags = {}
        self.hidden_override = None
        # the background driver is hiding the tab, or it is hidden until the runtime woke (task 3ed91)
        self.leaving = False
        self.ws_tok = 0

    def use(self, rt, ctx=None):
        """Marionette in the context of a request of runtime `rt`: the bridge tab, or the <iframe> in
        it of the runtime's frame, or of the frame window `ctx` of another origin in the runtime
        (SPEC decision 19: a window keeps its own cookies and storage partition)."""
        want = ctx if ctx is not None else None if rt.id is None else f"mrt-frame-{rt.id}"
        if want == self.context:
            return
        self.m.switch_to_frame()
        if want:
            try:
                element = self.m.find_element("id", want)
            except errors.NoSuchElementException:
                # (the tab's copy of the document was rebuilt over it: INTERACTIVE's mirror) made again
                element = self.remake_frame(want)
            self.m.switch_to_frame(element)
        self.context = want

    def remake_frame(self, ctx):
        """A frame's <iframe> in the bridge tab that is gone, made again on its URL (its document
        loads again there), as a dropped tab's frames are (setup_tab); recorded in `recovery`."""
        url = None
        if ctx.startswith("mrt-frame-"):
            url = self.frame_url.get(int(ctx[len("mrt-frame-"):]))
        elif ctx.startswith("mrt-ctx-"):
            cid = int(ctx[len("mrt-ctx-"):])
            url = self.contexts[cid] if cid < len(self.contexts) else None
        if url is None:
            raise errors.NoSuchElementException(f"{ctx}: no URL to make its frame again")
        self.m.execute_script("const f = document.createElement('iframe'); f.id = arguments[0]; f.src = arguments[1]; "
                              "document.body.appendChild(f);", script_args=(ctx, url), sandbox="bridge")
        element = self.m.find_element("id", ctx)
        self.recovery.append({"frame_remade": ctx, "at": round(time.time(), 1)})
        print(f"  frame {ctx} made again in the bridge tab", flush=True)
        self.m.switch_to_frame(element)
        self.frame_navigated(FRAME_WAIT)
        self.m.switch_to_frame()
        return self.m.find_element("id", ctx)

    def open(self, parent, req):
        """frameOpen: an <iframe> of the URL in the bridge tab, its document fetched there, and the frame
        run where Firefox runs it (SPEC decision 19): in the runtime of its site if there is one, as a
        root window opened at that runtime's next turn; else in a new realsite of its own, run to its
        first step (its load is a task of the loop)."""
        if NO_FIREFOX:
            return self.open_standalone(parent, req)
        self.ensure_bridge(req)
        self.cookies_changed = True
        fid = self.next_frame
        self.next_frame += 1
        self.use(self.page)
        w, h = int(req.get("width", 300)), int(req.get("height", 150))
        self.m.execute_script("const f = document.createElement('iframe'); f.id = arguments[0]; f.src = arguments[1]; "
                              "f.width = arguments[2]; f.height = arguments[3]; document.body.appendChild(f);",
                              script_args=(f"mrt-frame-{fid}", req["url"], w, h), sandbox="bridge")
        self.use(parent, f"mrt-frame-{fid}")
        self.frame_parent[fid] = parent
        self.frame_opener_origin[fid] = req.get("origin") or parent.origin
        self.frame_names[fid] = str(req.get("name") or "")
        # Firefox refuses some frames before any request: tracking protection blocks a third-party
        # frame on its lists (CNN's m.stripe.network, a known fingerprinter). The frame stays at its
        # initial about:blank and its element gets no load event; the runtime's frame does the same
        if not self.frame_navigated(FRAME_WAIT):
            self.refused.append(req["url"])
            return {"ok": {"id": fid, "loaded": False}}
        self.frame_url[fid] = req["url"]
        # a frame of the page's site opened from another site's frame becomes a root window of the
        # page's runtime with that frame above it: its document loads in the partition with the
        # foreign-ancestor bit, as its requests will (bridge.js foreignAncestor)
        under = bool(req.get("ancestor")) or self.under_other_site(parent)
        doc = document_bytes(self.doc_fetch({"op": "fetch", "url": req["url"], "cache": "reload", "bytes": True,
                          **frame_submission(req, [["accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"]]),
                          "underOtherSite": under}))
        if "err" in doc:
            return {"err": "frame document: " + doc["err"]}
        origin, secure, isolated = self.m.execute_script("return [window.origin, window.isSecureContext, window.crossOriginIsolated];", sandbox="bridge")
        # (the <iframe> in the bridge tab is not sandboxed, or it could not fetch the document)
        sandboxed = bool(req.get("sandboxed"))
        if sandboxed:
            origin = "null"
        self.frame_origin[fid] = origin
        url = document_url(doc["ok"]["url"], req["url"])
        site = self.site(url)
        if self.page.site is None and self.page_url:
            self.page.site = self.site(self.page_url)
        host = next((r for r in self.runtimes if not r.done and r.site is not None and r.site == site), None)
        if FRAMES_IN_PAGE and not self.page.done:
            # the experiment of task b720e: every frame in the page's process, whatever its site
            host = self.page
        self.frame_log.append({"t": time.time(), "op": "open", "frame": fid, "url": url, "site": site,
                               "parent": parent.id, "host": host.id if host is not None else fid})
        if host is not None:
            # a root window in the site's runtime, opened at its next turn from the opener's time
            host.frames.append((fid, url))
            self.frame_host[fid] = host
            host.queue.append({"kind": "open", "frame": fid, "url": url, "html": doc["ok"]["body"] or "", **document_fields(doc["ok"]), "origin": origin,
                               "facts": document_facts(doc["ok"], req.get("type") or 0),
                               "secure": bool(secure), "isolated": bool(isolated), "width": w, "height": h,
                               "time": float(req.get("time") or parent.time), "name": str(req.get("name") or ""), "sandboxed": sandboxed})
            return {"ok": {"id": fid}}
        fetches = open(os.path.join(OUT_DIR, f"{self.name}-frame{fid}-requests.jsonl"), "w")
        rt = Runtime(None, fid, origin, fetches, parent)
        rt.url = req["url"]
        rt.site = site
        rt.frames.append((fid, url))
        rt.viewport = [w, h]
        rt.prefers_dark = bool(req.get("dark"))
        # (task 5f15f) what a checkpoint's manifest records of it, as _start_standalone keeps
        rt.secure, rt.isolated = bool(secure), bool(isolated)
        rt.ckpt_partition = f"{site or origin}^{self.page.site or site or origin}"
        # its browsing context's name, from its embedder (B390)
        rt.sandboxed = sandboxed
        rt.navigation = {"name": str(req.get("name") or ""), "referrer": doc["ok"].get("referrer") or "", "sandboxed": rt.sandboxed}
        rt.facts = document_facts(doc["ok"], req.get("type") or 0)
        rt.csp = trusted_types_of(csp_policies(doc["ok"].get("headers"), doc["ok"]["body"], url))
        rt.doc = doc_policies(doc["ok"].get("headers"), doc["ok"]["body"], url)
        self.runtimes.append(rt)
        self.frame_host[fid] = rt
        html_file = os.path.join(OUT_DIR, f"{self.name}-frame{fid}.html")
        doc_args = write_document(html_file, doc["ok"])
        args = [REALSITE, html_file, url, "--origin", origin, "--secure-context", str(int(bool(secure))),
                "--cross-origin-isolated", str(int(bool(isolated))), "--viewport", str(w), str(h), "--frame", str(req.get("time") or 0)] + scheme_args(rt) + doc_args
        args += shlex.split(os.environ.get("REALSITE_ARGS", "")) + (["--interactive"] if REAL_FRAMES else []) + checkpoint_args(rt.ckpt_partition)
        rt.log_path = os.path.join(OUT_DIR, f"{self.name}-frame{fid}.log")
        log = open(rt.log_path, "w")
        rt.proc = start_realsite(args, log)
        if REAL_FRAMES:
            # on the real clock beside the page, served by a thread of its own (serve_frame)
            thread = threading.Thread(target=self.serve_frame, args=(rt,), name=f"frame{fid}", daemon=True)
            self.threads.append(thread)
            thread.start()
            return {"ok": {"id": fid}}
        # its startup (bridge.js's first requests) until it waits for its first turn
        self.run_until_wait(rt)
        if rt.done:
            rt.error = rt.error or "ended before its first turn"
            return {"ok": {"id": fid, "loaded": False}}
        return {"ok": {"id": fid}}

    def open_context(self, rt, req):
        """frameContext: a frame of the runtime's site but another origin is a window in the runtime
        (SPEC decision 19); its requests are served in an <iframe> of its URL in the bridge tab, from
        which its document is fetched. Not loaded by Firefox (tracking protection): loaded false."""
        if NO_FIREFOX:
            return self.open_context_standalone(rt, req)
        self.ensure_bridge(req)
        self.cookies_changed = True
        cid = len(self.contexts)
        self.contexts.append(req["url"])
        ctx = f"mrt-ctx-{cid}"
        self.use(self.page)
        w, h = int(req.get("width", 300)), int(req.get("height", 150))
        self.m.execute_script("const f = document.createElement('iframe'); f.id = arguments[0]; f.src = arguments[1]; "
                              "f.width = arguments[2]; f.height = arguments[3]; document.body.appendChild(f);",
                              script_args=(ctx, req["url"], w, h), sandbox="bridge")
        self.use(rt, ctx)
        if not self.frame_navigated(FRAME_WAIT):
            return {"ok": {"loaded": False}}
        self.context_loaded.add(cid)
        doc = document_bytes(self.doc_fetch({"op": "fetch", "url": req["url"], "cache": "reload", "bytes": True,
                          **frame_submission(req, [["accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"]])}))
        if "err" in doc:
            return {"ok": {"loaded": False, "error": doc["err"]}}
        origin, secure, isolated = self.m.execute_script("return [window.origin, window.isSecureContext, window.crossOriginIsolated];", sandbox="bridge")
        self.context_owner[cid] = (rt, origin)
        return {"ok": {"ctx": ctx, "url": document_url(doc["ok"]["url"], req["url"]), "body": doc["ok"]["body"] or "", **document_fields(doc["ok"]),
                       "origin": origin, "secure": bool(secure), "isolated": bool(isolated)}}

    def context_job(self, rt, req):
        """frameContext as a job (B550): `call` start asks for the frame's document and answers {job},
        so that the page goes on while its server is slow, as Firefox's does; poll answers {job} until
        the document is there, then as open_context_standalone; cancel drops it. authorize has checked
        that a job polled or canceled is `rt`'s."""
        if req["call"] == "start":
            now = time.monotonic()
            # (jobs of runtimes that ended, or that nobody polls: the API process drops its own after 125 s)
            for ident, job in list(self.context_jobs.items()):
                if job["rt"].done or now - job["started"] > 125:
                    self.context_jobs.pop(ident, None)
            fetch_req = self.standalone_request(rt, req)
            reply = self.document_job(rt, fetch_req, "start")
            ident = (reply.get("ok") or {}).get("job")
            if ident is None:
                return {"ok": {"loaded": False, "error": reply.get("err") or "no job"}}
            self.context_jobs[ident] = {"rt": rt, "url": req["url"], "fetch": fetch_req, "started": now}
            return {"ok": {"job": ident}}
        job = self.context_jobs[req["id"]]
        reply = self.document_job(rt, job["fetch"], req["call"], req["id"])
        if req["call"] == "poll" and isinstance(reply.get("ok"), dict) and reply["ok"].get("job"):
            return {"ok": {"job": req["id"]}}
        self.context_jobs.pop(req["id"], None)
        if req["call"] == "cancel":
            return {"ok": None}
        return self.context_opened(rt, job["url"], self.standalone_answer(rt, job["fetch"], reply))

    def open_context_standalone(self, rt, req):
        """frameContext without Firefox (B201, task d0ea9): a frame of the runtime's site and another
        origin. Its document comes from the API process, as a frame's navigation in the runtime's
        partition; the window's later requests carry their own origin, and the context id only names
        the window (no bridge tab to switch into)."""
        if req.get("call") in ("start", "poll", "cancel"):
            return self.context_job(rt, req)
        return self.context_opened(rt, req["url"], self.standalone_doc(rt, req, None))

    def context_opened(self, rt, requested, doc):
        """frameContext's answer for the window whose document `doc` was fetched from `requested`."""
        cid = len(self.contexts)
        self.contexts.append(requested)
        if "err" in doc:
            return {"ok": {"loaded": False, "error": doc["err"], **({"noContent": True} if doc.get("noContent") else {})}}
        url = document_url(doc["ok"]["url"], requested)
        origin, secure, isolated = document_global(url, doc["ok"].get("headers"))
        self.context_loaded.add(cid)
        self.context_owner[cid] = (rt, origin)
        return {"ok": {"ctx": f"mrt-ctx-{cid}", **document_answer(doc["ok"], url), "origin": origin, "secure": bool(secure), "isolated": bool(isolated)}}

    def open_standalone(self, parent, req):
        """frameOpen without Firefox, with the HTTP viewer (B201, task d0ea9): the frame's document
        from the API process (a frame navigation in the frame site's partition under the page's site),
        run in a realsite of its own on the real clock (--interactive --frame), served by a thread of
        its own as Firefox's frame process runs beside the page's. Its document is shown in the page's
        viewer as a remote frame (http_viewer.py). Each frame gets a runtime of its own: the G3 grouping
        of a site's frames into one runtime is not built here."""
        if not self.viewer:
            kind = req["op"]
            self.unsupported_ops[kind] = self.unsupported_ops.get(kind, 0) + 1
            return {"err": f"NO_FIREFOX=1: {kind} needs the HTTP viewer (VIEWER_HTTP) or the Firefox bridge"}
        kept = None
        with self.serving:
            if parent.done:
                return {"ok": {"loaded": False}}
            if req.get("states") is not None:
                # (GAPS B496) the page was gone back to, and names a frame it had then: the document that
                # frame had is loaded, whose URL the page does not get
                kept = parent.kept_frames.pop(req["states"], None) if isinstance(req["states"], int) else None
                if kept is None:
                    return {"ok": {"missing": True}}
                req = dict(req, url=kept["url"], initiator={"origin": kept.get("initiator") or req.get("origin") or parent.origin, "referrer": kept["referrer"],
                           "referrerPolicy": "unsafe-url" if kept["referrer"] else "no-referrer", "metaReferrer": ""}, postedAnswer=kept.get("posted"))
            fid = self.next_frame
            self.next_frame += 1
            self.frame_parent[fid] = parent
            self.frame_opener_origin[fid] = req.get("origin") or parent.origin
            self.frame_names[fid] = str(req.get("name") or "")
        w, h = max(1, int(req.get("width") or 300)), max(1, int(req.get("height") or 150))
        site = self.site(req["url"])
        # The frame's document loads on the frame's own thread, as Firefox loads a frame beside its
        # embedder: the embedder goes on at once (task 1e33a: Yahoo's ad-sync frames' servers took
        # up to 30 s, and the page's thread waited for each document; the bridge's waits are not
        # page time, so its clock stopped). Its load (or the end of its runtime) unblocks the
        # embedder's load as before; a document that cannot be shown does with "gone". `fetching`: the
        # embedder is told when the document has come ("commit"), and keeps the old one until then.
        thread = threading.Thread(target=self.start_standalone, args=(parent, req, fid, site, w, h, kept), name=f"frame{fid}", daemon=True)
        self.threads.append(thread)
        thread.start()
        return {"ok": {"id": fid, "fetching": True}}

    def start_standalone(self, parent, req, fid, site, w, h, kept):
        """The frame thread of open_standalone's frame `fid` (_start_standalone). One that runs out
        of descriptors (EMFILE or ENFILE: its request log, the site lookup, an API process) before
        its runtime is registered ends as "gone", so that its embedder's load is not held (B365)."""
        try:
            self._start_standalone(parent, req, fid, site, w, h, kept)
        except OSError as e:
            if e.errno not in (errno.EMFILE, errno.ENFILE):
                raise
            print(f"  frame {fid}: not started: {e!r}"[:300], file=sys.stderr, flush=True)
            with self.serving:
                registered = fid in self.frame_host
                if not registered and not parent.done and self.frame_parent.get(fid) is parent:
                    parent.queue.append({"kind": "gone", "from": fid, "time": 0})
            if self.viewer and not registered:
                self.viewer.wake()

    def _start_standalone(self, parent, req, fid, site, w, h, kept):
        """open_standalone's frame `fid` of `parent`, on the frame's thread: its document fetched, its
        realsite started and served (serve_frame). Without a document to show (the fetch failed, or
        a type the runtime does not show in a frame) the embedder gets "gone", which unblocks its
        load; the frame keeps no runtime. `noContent` with it: a 204 or 205, after which the embedder's
        frame keeps the document it had. A frame closed (frameClose) or a parent ended meanwhile
        is not started. `kept`: what kept_frames has of the document, when the page was gone back to."""
        def gone(no_content=False):
            with self.serving:
                if not parent.done and self.frame_parent.get(fid) is parent:
                    parent.queue.append({"kind": "gone", "from": fid, "time": 0, **({"noContent": True} if no_content else {})})
            if self.viewer:
                self.viewer.wake()
        try:
            doc = self.standalone_doc(parent, req, site)
        except ValueError:
            # (the embedder's runtime was retired while the document loaded: its request log is
            # closed, and the frame has no embedder left)
            if parent.done or self.closing:
                return
            raise
        if parent.done:
            return
        if doc.get("noContent"):
            gone(no_content=True)
            return
        if "err" in doc:
            self.refused.append(req["url"])
            if kept and kept.get("posted"):
                # (the frame stays that document's: the next Back finds no answer either)
                with self.serving:
                    parent.kept_frames[fid] = kept
            gone()
            return
        url = document_url(doc["ok"]["url"], req["url"])
        rt = self.frame_runtime(parent, fid, doc["ok"], url, bool(req.get("sandboxed")))
        rt.initiator = (req.get("initiator") or {}).get("origin") or req.get("origin") or parent.origin
        # its browsing context's name, from its embedder: Google's SafeFrame reads its ad from it (B390)
        rt.navigation = {"name": str(req.get("name") or ""), "referrer": doc["ok"].get("referrer") or "", "sandboxed": rt.sandboxed}
        rt.facts = document_facts(doc["ok"], req.get("type") or 0)
        # (a redirect can lead to another document than the one the states are from)
        if kept and kept["url"] == url:
            rt.navigation.update(controls=kept["controls"], traversed=True)
            if "state" in kept:
                rt.navigation["state"] = kept["state"]
            rt.kept_frames = dict(kept["frames"])
        # (task f07c5) the frame is an ad's, by its embedder's rule: its own frames are held too
        # (task 85de4: and the scripted policy's facts say so)
        if (FRAME_AD_EXPANDED or FRAME_POLICY_SCRIPT) and isinstance(req.get("adFrame"), str) and req["adFrame"]:
            rt.navigation["adFrame"] = req["adFrame"]
        rt.prefers_dark = bool(req.get("dark"))
        started = self.launch_frame(rt, doc["ok"], w, h)
        if started is None:
            gone()
        elif started:
            self.serve_frame(rt)

    def top_site(self):
        """The site of the tab's page, or None before the page has a URL."""
        return self.page.site or (self.site(self.page_url) if self.page_url else None)

    def under_other_site(self, embedder):
        """Whether a frame that runtime `embedder` embeds has a frame of another site than the page's, or
        of an opaque origin, above it. The frame's own site does not count: the document request carries
        this as `underOtherSite`, and each URL of its redirects gets the cookie partition that follows
        from it (fetch.rs main_fetch)."""
        while embedder.parent is not None:
            if embedder.origin == "null" or embedder.site != self.top_site():
                return True
            embedder = embedder.parent
        return False

    def frame_runtime(self, parent, fid, ok, url, sandboxed=False):
        """A Runtime, not started, for frame `fid` of `parent` with the document of the fetch reply `ok`,
        whose URL is `url`: what follows from the document. `sandboxed`: its origin is opaque, though its
        requests stay in its site's partition."""
        origin, secure, isolated = document_global(url, ok.get("headers"))
        # (the site first: its lookup can fail for want of descriptors before the log is open, B365)
        frame_site = self.site(url) or origin
        if sandboxed:
            origin = "null"
        rt = Runtime(None, fid, origin, open(os.path.join(OUT_DIR, f"{self.name}-frame{fid}-requests.jsonl"), "w"), parent)
        rt.url = url
        rt.site = frame_site
        rt.sandboxed = sandboxed
        # (task 64af4) what a checkpoint's manifest records of it
        rt.secure, rt.isolated = bool(secure), bool(isolated)
        rt.ckpt_partition = f"{frame_site}^{self.page.site or frame_site}"
        # (by the document's final site, as the jar that the fetch used: redirects may come from any site)
        rt.ancestor = frame_site == self.top_site() and self.under_other_site(parent)
        rt.frames.append((fid, url))
        rt.no_store = no_store(ok.get("headers"))
        rt.posted = posted_answer(ok, url)
        rt.csp = trusted_types_of(csp_policies(ok.get("headers"), ok["body"], url))
        rt.doc = doc_policies(ok.get("headers"), ok["body"], url)
        return rt

    def launch_frame(self, rt, ok, w, h, replaces=None):
        """Start the realsite of frame runtime `rt` with the document of the fetch reply `ok`, in a frame
        of `w` by `h`, and register it: True, and the caller serves it (serve_frame). None when its files
        could not be written; False when the frame is gone, or its embedder. `replaces`: the frame's
        runtime until now, whose document navigated (navigate_frame)."""
        fid, parent, url = rt.id, rt.parent, rt.url
        rt.navigation["ofFrame"] = True
        html_file = os.path.join(OUT_DIR, f"{self.name}-frame{fid}.html")
        try:
            doc_args = write_document(html_file, ok)
            log = open(os.path.join(OUT_DIR, f"{self.name}-frame{fid}.log"), "w")
        except OSError as e:
            # Out of descriptors (EMFILE, B365) or disk: this frame fails, not the service.
            #
            # The frame has no runtime yet, so it ends as a document that cannot be shown does.
            print(f"  frame {fid}: not started: {e!r}"[:300], file=sys.stderr, flush=True)
            rt.fetches.close()
            return None
        env = dict(os.environ, MRT_DUMP_CONSOLE=os.path.join(CONSOLE_DIR, f"{self.name}-mini-frame{fid}.json"))
        # (before the grant, which carries it)
        rt.navigation["sessionStorage"] = self.sessions.of(rt)
        # The env grant (task 32cdd), made before `serving` is taken.
        #
        # It is a round trip to the frame's API process, which may wait for that process's lock;
        # under `serving` it held up every other frame thread and frame close meanwhile. It carries
        # the frame's size and bridge generation as of now. If either changed by the time the
        # runtime starts, the grant is dropped and the runtime asks the driver, whose reply is
        # always current. An unused grant expires in the API process after 30 s.
        granted = None
        if self.env_grant:
            rt.viewport = list(self.frame_sizes.get(fid, (w, h))[:2])
            granted = (list(rt.viewport), self.gen)
            self.env_grant(rt, env)
        with self.serving:
            # (the embedder ended, or closed the frame, while its document loaded)
            if (parent.done or self.stopping or self.closing or
                    (self.frame_parent.get(fid) is not parent if replaces is None else self.frame_host.get(replaces.id) is not replaces)):
                self.frame_sizes.pop(fid, None)
                rt.fetches.close()
                log.close()
                return False
            if replaces is None:
                w, h, rt.prefers_dark = self.frame_sizes.pop(fid, (w, h, rt.prefers_dark))
            else:
                (w, h), rt.prefers_dark = replaces.viewport, replaces.prefers_dark
            rt.viewport = [w, h]
            if granted != ([w, h], self.gen):
                env.pop("MRT_ENV_GRANT", None)
            args = [REALSITE, html_file, url, "--origin", rt.origin, "--secure-context", str(int(rt.secure)),
                    "--cross-origin-isolated", str(int(rt.isolated)), "--viewport", str(w), str(h), "--frame", "0"] + scheme_args(rt) + doc_args
            args += shlex.split(os.environ.get("REALSITE_ARGS", "")) + ["--interactive"] + checkpoint_args(rt.ckpt_partition)
            if replaces is not None:
                self.move_frame(replaces, rt)
            self.frame_origin[fid] = rt.origin
            self.frame_url[fid] = url
            self.frame_host[fid] = rt
            self.runtimes.append(rt)
            self.viewer.add_frame(fid)
            # (before anything the frame sends; the old document's runtime ends when the embedder sees it)
            parent.queue.append({"kind": "commit", "from": fid, "time": 0} if replaces is None else
                                {"kind": "moved", "from": replaces.id, "by": fid, "time": 0})
            if replaces is None:
                self.tell_page(rt, "at", doc=rt.tab_document)
            try:
                rt.proc = start_realsite(args, log, env)
            except OSError as e:
                # (no pipes or process for it, e.g. EMFILE, B365: serve_frame ends it at once,
                # as a runtime that exited, so its embedder's load is unblocked with "gone")
                rt.error = repr(e)[:300]
                print(f"  frame {fid}: realsite not started: {e!r}"[:300], file=sys.stderr, flush=True)
        self.viewer.wake()
        # (the child has its own copy of its stderr; this one would stay open while it is served)
        log.close()
        return True

    # ---- a frame of another site that navigates its own window (GAPS B608) ----
    #
    # The new document gets a runtime and a frame id of its own, as one of a new src does, so that input
    # and control records made for the old document cannot reach it. The embedder learns the new id with
    # `moved` and keeps the frame's window object; until then what it sends to the old id goes to the new
    # one (current_frame).

    def current_frame(self, rt, to):
        """The id now of the frame that `rt`, its embedder, calls `to`."""
        moved = self.frame_moved.get(to) if isinstance(to, int) else None
        return moved[1] if moved and moved[0] is rt else to

    def move_frame(self, old, new):
        """The frame of runtime `old` is runtime `new`'s from now on (under `serving`)."""
        was, parent = old.id, new.parent
        self.frame_parent[new.id] = parent
        self.frame_opener_origin[new.id] = self.frame_opener_origin.get(was)
        for ident, (embedder, now) in list(self.frame_moved.items()):
            if embedder.done:
                del self.frame_moved[ident]
            elif now == was:
                self.frame_moved[ident] = (embedder, new.id)
        self.frame_moved[was] = (parent, new.id)
        if was in self.frame_places:
            # (its embedder's list names the frame by its old id until it has heard of the new one)
            self.frame_places[new.id] = self.frame_places.pop(was)
        # (the frame keeps its name, and the new document has no frames yet)
        self.frame_names[new.id] = self.frame_names.pop(was, "")
        self.frame_windows.pop(was, None)
        for table in (self.frame_host, self.frame_parent, self.frame_url, self.frame_url_now):
            table.pop(was, None)
        self.frame_log.append({"t": time.time(), "op": "close", "frame": was})
        old.successor, old.done = new, True

    # ---- the tab's history and the frames of other sites (GAPS B616) ----
    #
    # The page's runtime keeps the history (bridge.js historyState), in which a frame's documents are
    # numbers. What the numbers mean stays here, so that the page never learns a frame's URLs: each frame
    # of another site has a number for as long as its element keeps it, and so has each of its documents.

    def page_of(self, rt):
        """The runtime of the page that frame runtime `rt` is in, at any depth."""
        while rt.parent is not None:
            rt = rt.parent
        return rt

    def frame_documents(self, rt):
        """What is kept of the documents that the frame of runtime `rt` had: {docs: number -> its URL,
        referrer, history.state, form answer and what it inherited; next: the next one's number; want:
        the one the tab's history went to, until it is there}."""
        frames = self.page_of(rt).tab_frames
        if rt.tab_frame is None:
            rt.tab_frame = max(frames, default=0) + 1
        return frames.setdefault(rt.tab_frame, {"docs": {}, "next": 1, "want": None})

    def tell_page(self, rt, do, **fields):
        """Queue for the page's runtime what the frame of `rt` did to the history (bridge.js
        frameHistoryChanged), under `serving`."""
        self.frame_documents(rt)
        self.page_of(rt).queue.append({"kind": "tabHistory", "do": do, "slot": rt.tab_frame, "time": 0, **fields})

    def not_traversed(self, rt, wanted=None):
        """The document that the tab's history went to (`wanted`, if it is known) did not load in the frame
        of `rt`: the history's current entry has the one that stayed. Not when the history has gone on
        since: the frame has been told where to."""
        if rt.tab_frame is None:
            return
        with self.serving:
            kept = self.frame_documents(rt)
            if kept["want"] is not None and wanted in (None, kept["want"]):
                kept["want"] = None
                self.tell_page(rt, "at", doc=rt.tab_document)
        self.viewer.wake()

    def tab_history(self, rt, req):
        """tabHistory: the page tells where it is in the history (`at`, `length`) or that it went to a
        place where frames had other documents (`traverse`: [frame, document] pairs); a frame's script
        called history.go (`go`), or asks for the history's length."""
        number = lambda n: type(n) is int and abs(n) < 1 << 31
        with self.serving:
            page = self.page_of(rt)
            if rt.id is not None:
                if number(req.get("go")):
                    page.queue.append({"kind": "tabHistory", "do": "go", "delta": req["go"], "time": 0})
                else:
                    return {"ok": page.tab_at[1] if page.tab_at is not None else 1}
            else:
                live = self.frames_of(rt)
                if number(req.get("at")) and number(req.get("length")):
                    rt.tab_at = [req["at"], req["length"]]
                for pair in req["traverse"] if isinstance(req.get("traverse"), list) else ():
                    for r in live:
                        if isinstance(pair, list) and len(pair) == 2 and r.tab_frame == pair[0] and r.tab_frame is not None:
                            self.frame_documents(r)["want"] = pair[1]
                            r.queue.append({"kind": "traverse", "doc": pair[1], "time": 0})
        if self.viewer:
            self.viewer.wake()
        return {"ok": None}

    def runs_in_embedder(self, rt, ok, url):
        """Whether the document of the fetch reply `ok`, asked for at `url` by the frame of runtime `rt`,
        belongs in the runtime of the frame's embedder: it is of the origin of the window that embeds the frame.

        One of another origin of that window's site stays in a runtime of its own: script of the embedder
        reaches no more of it in either place, and there the frame can navigate itself again (B52) and
        `contentWindow` stays the same object (B262)."""
        embedder = self.frame_opener_origin.get(rt.id)
        return not rt.sandboxed and embedder not in (None, "null") and document_global(document_url(ok["url"], url), ok.get("headers"))[0] == embedder

    def move_home(self, rt, req, ok, url, initiator, document, controls, before):
        """The frame of runtime `rt` navigated itself to a document of its embedder's origin, whose fetch
        reply is `ok`: the embedder shows it (`home`, bridge.js showFrameHome), as Firefox runs it in the
        embedder's process, where a page can use the frame of its origin (task 6ed4eeeb). `rt` ends.

        `initiator`: the origin that navigated the frame. The embedder learns it only if it is of its own
        site; any other is as opaque there as at a reload (kept_initiator). `document`: what the frame's old
        document is loaded again from (_navigate_frame), with the states of its `controls`; it stays here
        under the frame's id, which is all that the embedder gets for the frame's Back. `before`: rt.navigation."""
        parent, fid = rt.parent, rt.id
        kept = None
        if not rt.inherited:
            own = kept_controls(controls, rt.no_store)
            kept = {"url": document["url"], "referrer": document["referrer"], "controls": own, "initiator": document["initiator"],
                    "frames": self.kept_frames(rt, own, {})}
            if document["state"] is not None:
                kept["state"] = document["state"]
            if document["posted"]:
                kept["posted"] = document["posted"]
        # (a reload whose answer came from elsewhere takes the entry's place too)
        kind = 255 if req.get("reload") else 0 if req.get("kept") is not None else navigation_type(req)
        answer = document_answer(ok, document_url(ok["url"], url))
        answer["facts"]["type"] = kind
        with self.serving:
            if parent.done or self.frame_host.get(fid) is not rt:
                return {"err": "the frame is gone"}
            if kept:
                parent.kept_frames[fid] = kept
            parent.queue.append({"kind": "home", "from": fid, "time": 0, "answer": answer, "kept": fid if kept else None,
                                 "name": req["name"] if isinstance(req.get("name"), str) else before.get("name") or "",
                                 "replaces": kind == 255 or bool(req.get("replace")), "by": self.kept_initiator(parent, initiator)})
        # (after the lock: it calls the API process)
        self.close_frame(parent, {"to": fid})
        return None

    def navigate_frame(self, rt, req):
        """_navigate_frame; when a traversal of the tab's history does not load, the history is told."""
        reply = self._navigate_frame(rt, req)
        if reply is not None and req.get("kept") is not None:
            self.not_traversed(rt, req["kept"])
        return reply

    def _navigate_frame(self, rt, req):
        """A frame runtime's `navigate`, on the frame's own thread: the document is fetched as a navigation
        that the frame started, the old document unloads, and the new one runs in a runtime that serve_frame
        serves next (rt.successor). An answer that shows no document (an error, 204, a download) leaves the
        old one, as for the page.

        Returns the refusal, which answers `navigate`, or `navigateDone` if the document has unloaded; None
        when the runtime was replaced, or ended because its embedder runs the new document (move_home). The page's runtime then gets the new entry of the tab's history, unless
        this was a reload or a replace. `kept`: the number of an earlier document of the frame, which the tab's
        history went to (tab_history)."""
        url, parent = str(req.get("url") or ""), rt.parent
        if rt.unloading or not NO_FIREFOX:
            return {"err": "this frame cannot navigate itself now" if rt.unloading else "a frame of the Firefox bridge does not navigate itself"}
        documents, kept = self.frame_documents(rt), None
        if req.get("kept") is not None:
            kept = documents["docs"].get(req["kept"]) if req["kept"] == documents["want"] else None
            if kept is None:
                return {"err": "no such history entry"}
            req = {**req, "document": None, "method": None, "body": None, "bodyBase64": None, "contentType": None, "replace": False, "reload": False}
            url = kept["url"]
        blank, data = re.match(r"(?i)about:blank([?#]|$)", url), url.lower().startswith("data:")
        if not (blank or data or url.lower().startswith(("http:", "https:"))):
            return {"err": f"{url.split(':', 1)[0]}: URLs are not loaded"}
        before, reload = rt.navigation or {}, bool(req.get("reload"))
        site = self.site(url)
        inherit = req.get("document") is not None
        # what a document without a server has from the one that navigated to it; about:blank its origin too
        inherited = {k: getattr(rt, k) for k in ("origin", "site", "ancestor", "csp", "doc", "secure", "isolated", "no_store", "ckpt_partition")}
        if inherit and rt.inherited:
            inherited = rt.inherited
        if blank or data:
            inherited = (kept or {}).get("inherited") or (rt.inherited if reload else None) or (dict(inherited, origin="null") if data else inherited)
        if (blank or data) and not inherit:
            doc = data_document(url) if data else {"ok": {"url": url, "headers": [["content-type", "text/html;charset=utf-8"]], "body": "", "raw": b"", "referrer": ""}}
            if "err" in doc:
                return doc
            ok = doc["ok"]
        elif inherit:
            # (a javascript: URL's string: a document of this one's URL, origin and policies)
            raw = str(req["document"]).encode("utf-8", "surrogatepass").decode("utf-8", "replace").encode("utf-8")
            url = url if not rt.inherited and same_origin(url, rt.url) else rt.url
            ok = {"url": url, "headers": [["content-type", "text/html;charset=utf-8"]], "body": raw.decode("utf-8"), "raw": raw, "referrer": ""}
        else:
            by = {"origin": (kept["initiator"] if kept else rt.initiator if reload else None) or req.get("origin") or rt.origin, **{k: str(req.get(k) or "") for k in ("referrer", "referrerPolicy", "metaReferrer")}}
            if reload or kept:
                # (what is kept has been through the first load's policy already)
                referrer = (kept or before).get("referrer") or ""
                by.update(referrer=referrer, referrerPolicy="unsafe-url" if referrer else "no-referrer", metaReferrer="")
            asked = {"url": url, "method": req.get("method"), "body": req.get("body"), "bodyBase64": req.get("bodyBase64"), "user": req.get("user"),
                     "headers": [["content-type", req["contentType"]]] if req.get("contentType") else [], "initiator": by,
                     "cache": "reload" if reload else "default", "postedForm": req.get("postedForm"), "postedAnswer": (kept or {}).get("posted")}
            try:
                doc = self.standalone_doc(rt, asked, site, rt.parent)
            except ValueError:
                # (the frame was closed meanwhile, and its request log with it)
                if rt.done or self.closing:
                    return {"err": "the frame is gone"}
                raise
            if "err" in doc:
                return {"err": doc["err"]}
            ok = doc["ok"]
            if any(k.lower() == "content-disposition" and "attachment" in v.lower() for k, v in ok.get("headers") or []):
                return {"err": "a download (Content-Disposition: attachment)"}
        if rt.done:
            return {"err": "the frame is gone"}
        rt.unloading = True
        inherits = inherit or bool(blank) or data
        origin = rt.origin if inherit else "null" if inherits or rt.sandboxed else document_global(document_url(ok["url"], url), ok.get("headers"))[0]
        if not self.unload_page(rt, origin == rt.origin != "null" and not ok.get("crossOriginRedirect"), str(ok.get("url") or url)):
            return {"err": "the frame was stopped"}
        rt.unloading = False
        # what the old document leaves, as it is after its pagehide and unload listeners
        # (its sessionStorage is in `sessions` by now)
        left = {"controls": req.get("controls"), **(rt.left or {})}
        history = req.get("history") if isinstance(req.get("history"), dict) else {}
        now = int(history.get("index") or 0)
        entry, state = (((history.get(k) or [])[now:now + 1] or [None])[0] for k in ("entries", "states"))
        shown = entry if isinstance(entry, str) and not rt.inherited and same_origin(entry, rt.url) else rt.url
        with self.serving:
            fid = self.next_frame
            self.next_frame += 1
            # what the frame's document is loaded again from when the tab goes back to it
            documents["docs"][rt.tab_document] = {"url": shown, "referrer": before.get("referrer") or "", "state": left["state"] if "state" in left else state,
                                                  "posted": answer_at(rt.posted, shown), "inherited": rt.inherited, "initiator": rt.initiator}
            # (as many as Firefox keeps entries)
            for old in sorted(documents["docs"])[:-50]:
                del documents["docs"][old]
        if not inherits and self.runs_in_embedder(rt, ok, url):
            return self.move_home(rt, req, ok, url, by["origin"], documents["docs"][rt.tab_document], left["controls"], before)
        # (the frame element's sandbox attribute, as it was when the embedder last loaded a document in it)
        new = self.frame_runtime(parent, fid, ok, document_url(ok["url"], url), rt.sandboxed)
        if inherits:
            for k, v in inherited.items():
                setattr(new, k, v)
            # (a javascript: URL's document is loaded again from its URL)
            new.inherited = inherited if blank or data else rt.inherited
            new.initiator = rt.initiator
        else:
            new.initiator = by["origin"]
        new.tab_frame, pushes = rt.tab_frame, not (reload or kept or req.get("replace"))
        if kept:
            new.tab_document = req["kept"]
        elif reload:
            new.tab_document = rt.tab_document
        else:
            new.tab_document = documents["next"]
            documents["next"] += 1
        kind = 2 if kept else navigation_type(req)
        new.navigation = {"name": req["name"] if isinstance(req.get("name"), str) else before.get("name") or "",
                          "referrer": ok.get("referrer") or "", "sandboxed": new.sandboxed,
                          "type": kind,
                          **({"adFrame": before["adFrame"]} if before.get("adFrame") else {})}
        new.facts = document_facts(ok, kind, not inherits and req.get("loaded") and new.origin == rt.origin != "null", inherit)
        if rt.left_transition is not None:
            new.navigation["viewTransition"] = rt.left_transition
        if reload and same_origin(url, new.url):
            new.navigation["controls"] = kept_controls(left["controls"], rt.no_store)
            if state is not None:
                new.navigation["state"] = state
        if kept and kept["state"] is not None and same_origin(url, new.url):
            new.navigation["state"] = kept["state"]
        # the frames in the old document, before the new one can ask for the history's length
        for child in [f for f, embedder in list(self.frame_parent.items()) if embedder is rt]:
            self.close_frame(rt, {"to": child})
        with self.serving:
            if pushes:
                self.tell_page(new, "push", was=rt.tab_document, doc=new.tab_document)
                page = self.page_of(rt)
                if page.tab_at is not None:
                    # (until the page has read that, and tells it)
                    page.tab_at = [page.tab_at[0] + 1, page.tab_at[0] + 2]
            elif not kept and not reload:
                self.tell_page(new, "at", doc=new.tab_document)
        self.viewer.wake()
        started = self.launch_frame(new, ok, *rt.viewport, replaces=rt)
        if not started:
            # (closed meanwhile, perhaps before the page was told of the new document)
            with self.serving:
                self.tell_page(new, "drop", slots=[new.tab_frame])
            return {"err": "the frame is gone" if started is False else "its document could not be written"}
        with self.serving:
            # (the tab's history went on to another of the frame's documents meanwhile)
            if kept and documents["want"] != new.tab_document:
                new.queue.append({"kind": "traverse", "doc": documents["want"], "time": 0})
            else:
                documents["want"] = None
        self.viewer.wake()
        if self.release:
            self.release(rt)
        return None

    def close_later(self, rt, req):
        """frameClose with the standalone viewer: answered at once, the frame closed (close_frame)
        by one thread for every runtime's closes, in the order they came.

        Firefox discards a removed frame's browsing context without the embedder waiting for the
        frame's process; here the close waited for the frame state's lock and the viewer's, held by
        the frame runtimes' threads, and Yahoo's homepage waited up to 2.7 s for one ad frame it
        removed while its owner scrolled (B366). The page sees no difference: the reply was always
        empty, and a message it posts to the frame meanwhile goes to a runtime about to end.

        Its own lock, not `serving`: taking that one to start the thread, at every close, still held
        the page 175-460 ms for each ad frame Yahoo removed (B367)."""
        with self.closes_lock:
            if self.closes is None:
                self.closes = queue.SimpleQueue()
                closes = self.closes
                def drain():
                    # (until close() puts None)
                    while (item := closes.get()) is not None:
                        owner, request = item
                        try:
                            self.close_frame(owner, request)
                        except Exception as e:  # (one close failing must not stop the later ones)
                            print(f"  frameClose {request.get('to')}: {e!r}"[:300], file=sys.stderr, flush=True)
                self.closes_thread = threading.Thread(target=drain, name="frame-closes", daemon=True)
                self.closes_thread.start()
        self.closes.put((rt, req))
        return {"ok": None}

    def close_frame(self, rt, req):
        """frameClose: a frame element of `rt` took a new document (bridge.js
        replaceCrossOriginFrame, B253) or left its document (B249). The frame's old document ends,
        with its descendants, as Firefox discards the browsing context's old document:
          - a frame runtime that runs only that frame ends, with the frames it opened (recursively);
          - a frame run as a root window of its site's runtime (the Firefox bridge, DESIGN G3) is
            closed there (the driver's "close", bridge.js closeRootWindow, B254), and so is a frame
            runtime's first window while the runtime runs other frames as root windows (its main
            window, B257); that window's windowClosed hook sends frameClose for the cross-origin
            frames it opened. A runtime whose last window closes ends.
        Each leaves the viewer and runtime control at once, so that their pending operations fail and
        their frame and document ids are gone, and its <iframe> leaves the bridge tab (but a first
        window's, the context of the runtime's own requests, until the runtime ends)."""
        with self.serving:
            fid = self.current_frame(rt, req.get("to"))
            if self.frame_parent.get(fid) is not rt:
                return {"ok": None}
            # `closed`: the frames whose <iframe> leaves the bridge tab and the viewer
            ended, closed, todo = [], [], [fid]
            # a first window closed in a runtime that goes on: its <iframe> stays (the runtime's own context)
            viewer_only = []
            # the root windows closed in a runtime that goes on, as (runtime, bridge context)
            windows = []
            while todo:
                f = todo.pop()
                host = self.frame_host.pop(f, None)
                self.frame_parent.pop(f, None)
                for table in (self.frame_places, self.frame_windows, self.frame_names):
                    table.pop(f, None)
                self.frame_url.pop(f, None)
                self.frame_url_now.pop(f, None)
                self.frame_log.append({"t": time.time(), "op": "close", "frame": f})
                if host is None or host.done:
                    continue
                # (the page's runtime, which may run frames of its site too, never ends here)
                if host.id is not None and [g for g, _ in host.frames] == [f]:
                    ended.append(host)
                    closed += [g for g in (host.id, f) if g not in closed]
                    # the frames it opened, wherever they run
                    todo += [g for g, p in self.frame_parent.items() if p is host]
                else:
                    host.frames = [(g, u) for g, u in host.frames if g != f]
                    # messages still queued for it are dropped; an open not yet taken is taken back
                    opening = any(m.get("kind") == "open" and m.get("frame") == f for m in host.queue)
                    host.queue = [m for m in host.queue if m.get("to") != f and m.get("frame") != f]
                    if not opening:
                        host.queue.append({"kind": "close", "frame": f, "time": float(req.get("time") or rt.time),
                                           **({"main": True} if host.id == f else {})})
                    if host.id != f:
                        closed.append(f)
                        self.closed_contexts.add(f"mrt-frame-{f}")
                        windows.append((host, f"mrt-frame-{f}"))
                    else:
                        viewer_only.append(f)
            page = self.page_of(rt)
            gone = [r.tab_frame for r in ended if r.tab_frame is not None]
            for number in gone:
                page.tab_frames.pop(number, None)
            if gone and not page.done:
                page.queue.append({"kind": "tabHistory", "do": "drop", "slots": gone, "time": 0})
            for r in ended:
                r.error = r.error or "closed: its frame element took another document"
                r.waiting = None
                r.done = True
                self.close_runtime_ports(r)
                if r.proc and r.proc.poll() is None:
                    r.proc.kill()
        if self.release:
            for r in ended:
                self.release(r)
            for host, ctx in windows:
                self.release(host, ctx)
        for f in viewer_only:
            if self.viewer:
                self.viewer.remove_frame(f)
        for f in closed:
            if self.viewer:
                self.viewer.remove_frame(f)
            # its <iframe> in the bridge tab, which serves its requests (none without Firefox)
            if not NO_FIREFOX and not self.dropped:
                try:
                    self.use(self.page)
                    self.m.execute_script("document.getElementById(arguments[0])?.remove();", script_args=(f"mrt-frame-{f}",), sandbox="bridge")
                except errors.MarionetteException:
                    pass
        if self.viewer:
            self.viewer.wake()
        return {"ok": None}

    def read_request(self, rt, line):
        req = json.loads(line)
        fetch_calls = req.pop("directFetchCalls", 0)
        image_calls = req.pop("directImageCalls", 0)
        cookie_calls = req.pop("directCookieCalls", 0)
        crypto_calls = req.pop("directCryptoCalls", 0)
        ws_calls = req.pop("directWsCalls", 0)
        storage_calls = req.pop("directStorageCalls", 0)
        idb_calls = req.pop("directIdbCalls", 0)
        permissions_calls = req.pop("directPermissionsCalls", 0)
        reports = req.pop("directFetchReports", ())
        if fetch_calls or image_calls or cookie_calls or crypto_calls or ws_calls or storage_calls or idb_calls or permissions_calls or reports:
            self.report_direct_jobs(rt, fetch_calls, image_calls, reports, cookie_calls, crypto_calls, ws_calls, storage_calls, idb_calls,
                                    permissions_calls)
        return req

    def serve_frame(self, rt):
        """A frame's runtime served until it exits (serve_frame_runtime), then the one that its own
        navigation put in its place, and so on."""
        while rt is not None:
            self.serve_frame_runtime(rt)
            rt = rt.successor

    def serve_frame_runtime(self, rt):
        """A frame runtime on the real clock (open_standalone, or open with REAL_FRAMES): its requests
        served until it exits. Its waits go to its own channel of the viewer, with the messages
        queued for it; beside a bridge tab, to wait_frame_bridge, and its other requests are served
        in the tab one at a time with the page's (mlock). A runtime whose realsite could not be
        started (rt.proc None) ends at once."""
        try:
            while rt.proc is not None:
                line = rt.proc.stdout.readline()
                if not line:
                    break
                req = self.read_request(rt, line)
                if req["op"] == "wait":
                    rt.reply(self.wait_of(rt, req) if self.viewer else self.wait_frame_bridge(rt, req))
                elif req["op"] == "step":
                    # (a realsite without --interactive would step; this one never should)
                    rt.reply({"ok": {"go": True, "messages": self.take_messages(rt)}})
                elif self.viewer:
                    reply = self.handle(rt, req)
                    if rt.successor is not None or reply is None:
                        break
                    rt.reply(reply)
                else:
                    # a request that fails gets an error, as a page's would; the runtime goes on
                    with self.mlock:
                        try:
                            reply = self.handle(rt, req)
                        except Exception as e:
                            if isinstance(e, (BrokenPipeError, OSError)) and rt.proc.poll() is not None:
                                raise
                            reply = {"err": f"{req['op']}: {repr(e)[:300]}"}
                            rt.failed = getattr(rt, "failed", 0) + 1
                            print(f"  frame {rt.id}: {req['op']} failed: {repr(e)[:200]}", flush=True)
                    rt.reply(reply)
        except (BrokenPipeError, OSError, ValueError) as e:
            rt.error = rt.error or repr(e)[:300]
        finally:
            with self.serving:
                rt.done = True
                self.close_runtime_ports(rt)
                # the frames it ran that had not loaded no longer block their embedders' loads
                # (a frame that navigated itself is not gone: its next document takes that over)
                for fid, _ in rt.frames if rt.successor is None else ():
                    parent = self.frame_parent.get(fid)
                    if fid not in self.frame_loaded and parent and not parent.done:
                        parent.queue.append({"kind": "gone", "from": fid, "time": 0})
            try:
                if self.viewer:
                    self.viewer.remove_frame(rt.id)
                    self.viewer.wake()
            finally:
                rt.close()

    def wait_frame_bridge(self, rt, req):
        """A frame runtime's wait beside an interactive bridge page (REAL_FRAMES): answered when its
        next timer is due, when a message comes for it, when the driver asks for a cleanup or a
        pageout, or within 250 ms; with the page's tab visibility (the frame hibernates with it), and
        `stop` once the page is stopping. (task 5f15f) A checkpoint under way: it saves now, or is
        held here until all have, as wait_of does on the HTTP viewer's path."""
        turn = self.checkpoint_turn(rt)
        if turn is not None:
            return turn
        if not req.get("busy"):
            due = 0.25 if req.get("until") is None else (req["until"] - req["now"]) / 1000
            end = time.time() + min(max(0.0, due), 0.25)
            while time.time() < end and not (rt.queue or self.stopping or self.flags.get(id(rt)) or self.checkpoint_due(rt)):
                time.sleep(0.01)
        if self.checkpoint_due(rt):
            return self.checkpoint_turn(rt)
        if self.stopping:
            return {"ok": {"stop": True}}
        reply = {"ok": {"events": [], "hidden": self.tab_hidden(), "media": []}}
        reply["ok"].update(self.flags.pop(id(rt), {}))
        if rt.queue:
            reply["ok"]["messages"] = self.take_messages(rt)
        return reply

    def tab_hidden(self):
        return self.hidden if self.hidden_override is None else self.hidden_override

    def ask(self, rt, **flags):
        """BACKGROUND: a cleanup or a pageout (flags) at runtime `rt`'s next wait."""
        with self.serving:
            self.flags.setdefault(id(rt), {}).update(flags)

    def control(self, source, timeout=60):
        """BACKGROUND: run `source` (a function body returning a string) in the page's window as an
        input-ordered task (bridge.js runControl) and return {"value"} or {"error", "message"}; None
        when no answer came in `timeout` s. Never while the tab is hidden: it would wake the page."""
        with self.control_cv:
            self.control_seq = getattr(self, "control_seq", 0) + 1
            cid = f"bg{self.control_seq}"
        with self.serving:
            self.page_events.append({"type": "control", "id": cid, "source": source, "task": -1})
        end = time.time() + timeout
        with self.control_cv:
            while cid not in self.control_results and time.time() < end and not self.page.done:
                self.control_cv.wait(0.2)
            return self.control_results.pop(cid, None)

    # ---- persistent checkpoints across the page's runtimes (task 64af4) ----
    #
    # Every runtime waits on the real clock (realsite --interactive), so each is at a task boundary when
    # it asks for its next wait. A checkpoint answers each runtime's next wait with `checkpoint` and the
    # path of its image; the runtime saves and reports (checkpointSaved), then waits again and is held
    # there until every runtime has saved. A held runtime runs nothing, so it sends nothing; what the
    # others sent it meanwhile stays in its queue here, and the manifest records every queue once all
    # have saved: a message is in its sender's state as sent and in the manifest as not delivered, or in
    # its receiver's image. All images and the manifest are written to DIR.saving and published by
    # renaming it to DIR; one runtime that cannot save, or does not answer, and the directory is removed
    # instead: nothing is published, and every runtime goes on as it was.

    def checkpoint_due(self, rt):
        ck = self.ckpt
        return ck is not None and id(rt) in ck["paths"] and id(rt) not in ck["asked"]

    def checkpoint_turn(self, rt):
        """A wait's answer while a checkpoint is under way: `checkpoint` for a runtime that has not
        saved yet; for one that has, None once the checkpoint ended (it waits here until then)."""
        with self.ckpt_cv:
            ck = self.ckpt
            if ck is None or id(rt) not in ck["paths"]:
                return None
            if id(rt) not in ck["asked"]:
                ck["asked"].add(id(rt))
                return {"ok": {"checkpoint": ck["paths"][id(rt)]}}
            while self.ckpt is ck and not self.stopping:
                self.ckpt_cv.wait(0.1)
            return None

    def checkpoint_steps(self):
        """(task 5f15f) A checkpoint on the merged loop (the Firefox bridge without INTERACTIVE): drive()
        calls it at a step, when every runtime waits for its turn, so all are at a task boundary.
        Each live runtime's step is answered with its image's path; it saves, reports, and asks its
        step again (run_until_wait, its place among equal times kept). The loop is then held until the
        checkpoint is published or rolled back, so no queue changes while the manifest is written."""
        for rt in list(self.runtimes):
            if rt.done or rt.waiting is None or not self.checkpoint_due(rt):
                continue
            turn = self.checkpoint_turn(rt)
            if turn is None:
                continue
            since = rt.since
            rt.waiting = None
            rt.reply(turn)
            self.run_until_wait(rt)
            rt.since = since
        with self.ckpt_cv:
            while self.ckpt is not None and not self.stopping:
                self.ckpt_cv.wait(0.1)

    def checkpoint(self, directory, timeout=30.0, retire=False):
        """Save the page and every frame runtime together to `directory`: {"published": DIR, "runtimes":
        [...]} or {"error", "runtimes"}, each runtime's report as it gave it."""
        directory = os.path.abspath(directory)
        saving = directory + ".saving"
        shutil.rmtree(saving, ignore_errors=True)
        os.makedirs(saving)
        with self.ckpt_cv:
            if self.ckpt is not None:
                return {"error": "a checkpoint is under way"}
            if self.finishing:
                # (the merged loop: every runtime was told to finish, none steps again)
                shutil.rmtree(saving, ignore_errors=True)
                return {"error": "the runtimes are finishing"}
            live = [rt for rt in self.runtimes if rt.proc is not None and not rt.done]
            image = lambda rt: "page.ckpt" if rt.id is None else f"frame{rt.id}.ckpt"
            self.ckpt = ck = {"paths": {id(rt): os.path.join(saving, image(rt)) for rt in live}, "asked": set(), "outcome": {}}
            self.ckpt_cv.notify_all()
        if self.viewer:
            self.viewer.wake()
        end = time.time() + timeout
        with self.ckpt_cv:
            while any(id(rt) not in ck["outcome"] and not rt.done for rt in live) and time.time() < end:
                self.ckpt_cv.wait(0.1)
            reports = [dict(ck["outcome"].get(id(rt)) or {"error": "ended" if rt.done else "no answer"}, frame=rt.id) for rt in live]
            failed = [r for r in reports if "error" in r]
            try:
                if not failed:
                    # (every runtime saved and is held: the queues are what none of them has taken)
                    manifest = self.checkpoint_manifest(live, image)
                    with open(os.path.join(saving, "manifest.json"), "w") as f:
                        json.dump(manifest, f)
                        f.flush()
                        os.fsync(f.fileno())
                    old = directory + ".old"
                    shutil.rmtree(old, ignore_errors=True)
                    if os.path.exists(directory):
                        os.rename(directory, old)
                    os.rename(saving, directory)
                    shutil.rmtree(old, ignore_errors=True)
            except OSError as e:
                failed = [{"error": repr(e)[:300]}]
            finally:
                if failed:
                    shutil.rmtree(saving, ignore_errors=True)
                elif retire:
                    self.checkpoint_retired = self.stopping = True
                    for rt in live:
                        if self.release:
                            self.release(rt)
                        if rt.proc.poll() is None:
                            rt.proc.kill()
                self.ckpt = None
                self.ckpt_cv.notify_all()
        if failed:
            return {"error": failed[0]["error"], "runtimes": reports}
        return {"published": directory, "runtimes": reports}

    def checkpoint_manifest(self, live, image):
        """What the driver must know to start the runtimes again from their images (restore_frames):
        the page's document as the driver read it, each frame runtime's place (its id, its embedder's,
        its URL, origin, site, viewport, partition, policies, the frames it runs), the messages queued
        for each, and the counters the ids go on from."""
        def entry(rt):
            e = {"id": rt.id, "image": image(rt), "url": rt.url, "origin": rt.origin, "site": rt.site, "viewport": rt.viewport, "prefersDark": rt.prefers_dark,
                 "secure": getattr(rt, "secure", False), "isolated": getattr(rt, "isolated", False),
                 "partition": rt.ckpt_partition, "queue": rt.queue, "portScope": rt.port_scope, "time": rt.time, "posted": rt.posted,
                 "referrer": rt.referrer, "windowFrames": [[number, frames] for number, frames in sorted(rt.window_frames.items())],
                 "windowOrigins": sorted(rt.window_origins.items())}
            if rt.id is not None:
                parent = self.frame_parent.get(rt.id)
                e.update(parent=None if parent is None or parent.id is None else parent.id, frames=rt.frames, ancestor=rt.ancestor, noStore=rt.no_store, sandboxed=rt.sandboxed, initiator=rt.initiator,
                         navigation=rt.navigation, csp=rt.csp, doc=rt.doc, loaded=rt.id in self.frame_loaded,
                         openerOrigin=self.frame_opener_origin.get(rt.id))
            return e
        page = [rt for rt in live if rt.id is None]
        return {"version": 1, "profile": CHECKPOINT_PROFILE, "page": dict(entry(page[0]), doc=self.page_doc),
                "frames": [entry(rt) for rt in sorted((rt for rt in live if rt.id is not None), key=lambda rt: rt.id)],
                "nextFrame": self.next_frame, "contexts": self.contexts, "contextLoaded": sorted(self.context_loaded),
                # (task 19e0d) each window context of another origin: its number, the id of the runtime
                # that opened it (null: the page's) and the window's origin; a restore authorizes only these
                "contextOwners": [[cid, owner.id, origin] for cid, (owner, origin) in sorted(self.context_owner.items(), key=lambda c: c[0])
                                  if any(owner is r for r in live)],
                # the ports whose ends are in different runtimes: [endpoint, its runtime's id, its peer]
                "framePorts": [[ident, owner.id, peer] for ident, (owner, peer) in self.frame_ports.items()],
                # (task 5f15f) every frame the driver routes, a root window's included (the Firefox bridge
                # runs a frame of a site that has a runtime there, DESIGN G3): the runtime that runs it
                # and the one that embeds it (null: the page's), its origin, its opener's, its <iframe>'s
                # URL in the bridge tab, and whether it loaded
                "frameTable": [{"id": fid, "host": host.id, "parent": None if fid not in self.frame_parent or self.frame_parent[fid].id is None
                                else self.frame_parent[fid].id, "origin": self.frame_origin.get(fid), "openerOrigin": self.frame_opener_origin.get(fid),
                                "url": self.frame_url.get(fid), "loaded": fid in self.frame_loaded}
                               for fid, host in sorted(self.frame_host.items()) if not host.done],
                # (tasks 7f4cfbed, 3514e5bf) where each frame is in its embedder, the number of its window, and its name
                "framePlaces": [[fid, *place] for fid, place in sorted(self.frame_places.items()) if fid in self.frame_host],
                "frameWindows": [[fid, number] for fid, number in sorted(self.frame_windows.items()) if fid in self.frame_host],
                "frameURLs": [[fid, url] for fid, url in sorted(self.frame_url_now.items()) if fid in self.frame_host],
                "frameNames": [[fid, name] for fid, name in sorted(self.frame_names.items()) if fid in self.frame_host],
                "closedContexts": sorted(self.closed_contexts), "refused": self.refused,
                "frameSessions": self.sessions.state()}

    def restore_frames(self, manifest):
        """Start the frame runtimes of a checkpoint's manifest from their images, each under its id and
        in its place, as _start_standalone starts one from its document, and give each (the page too)
        the messages queued for it at the save.

        (task 5f15f) On the Firefox bridge, the bridge tab's <iframe>s of every frame and context are
        made first, under their ids, so that each runtime's first request is served in its own
        context; a frame runtime starts on the real clock (REAL_FRAMES) or in the merged loop, run to
        its first step; and each root window is routed to the runtime that runs it again."""
        self.page.queue = list(manifest["page"]["queue"])
        self.page.time = manifest["page"].get("time", 0.0)
        if manifest["page"].get("site"):
            self.page.site = manifest["page"]["site"]
        self.next_frame = manifest["nextFrame"]
        self.contexts = list(manifest["contexts"])
        self.context_loaded = set(manifest["contextLoaded"])
        # (task 19e0d) the contexts each runtime opened, given to it again as it is made: the page's
        # now, a frame runtime's before it starts; one of a runtime not restored is no one's
        owners = {}
        for cid, owner, origin in manifest["contextOwners"]:
            owners.setdefault(owner, []).append((cid, origin))
        self.context_owner = {cid: (self.page, origin) for cid, origin in owners.get(None, ())}
        table = manifest.get("frameTable") or []
        self.closed_contexts = set(manifest.get("closedContexts") or [])
        self.refused = list(manifest.get("refused") or [])
        self.sessions.restore(manifest.get("frameSessions") or [])
        self.page.window_frames = dict(manifest["page"].get("windowFrames") or [])
        self.page.window_origins = dict(manifest["page"].get("windowOrigins") or [])
        self.frame_places = {fid: (number, window) for fid, number, window in manifest.get("framePlaces") or []}
        self.frame_windows = dict(manifest.get("frameWindows") or [])
        self.frame_names = dict(manifest.get("frameNames") or [])
        self.frame_url_now = dict(manifest.get("frameURLs") or [])
        if not NO_FIREFOX:
            for f in table:
                if f["url"] is not None and f"mrt-frame-{f['id']}" not in self.closed_contexts:
                    self.frame_url[f["id"]] = f["url"]
            if not self.dropped and not self.tabless:
                with self.mlock:
                    made, loaded = self.make_bridge_frames()
                print(f"  checkpoint: {len(made)} frames made again in the bridge tab, {loaded} loaded", flush=True)
        for e in manifest["frames"]:
            fid = e["id"]
            parent = self.page if e["parent"] is None else self.frame_host[e["parent"]]
            fetches = open(os.path.join(OUT_DIR, f"{self.name}-frame{fid}-requests.jsonl"), "w")
            rt = Runtime(None, fid, e["origin"], fetches, parent)
            rt.url, rt.site, rt.viewport, rt.ancestor = e["url"], e["site"], e["viewport"], e["ancestor"]
            rt.prefers_dark = bool(e.get("prefersDark"))
            rt.secure, rt.isolated, rt.ckpt_partition = e["secure"], e["isolated"], e["partition"]
            rt.frames = [tuple(f) for f in e["frames"]]
            rt.navigation, rt.csp, rt.doc = e["navigation"], e["csp"], e["doc"]
            rt.no_store = bool(e.get("noStore"))
            rt.sandboxed = bool(e.get("sandboxed"))
            rt.initiator = e.get("initiator")
            rt.posted = tuple(e["posted"]) if e.get("posted") else None
            rt.queue = list(e["queue"])
            rt.window_frames = dict(e.get("windowFrames") or [])
            rt.window_origins = dict(e.get("windowOrigins") or [])
            rt.time = e.get("time", 0.0)
            rt.loaded = e["loaded"]
            # (its ports keep their ids, which carry its scope)
            rt.port_scope = e["portScope"]
            log = open(os.path.join(OUT_DIR, f"{self.name}-frame{fid}.log"), "w")
            env = dict(os.environ, MRT_DUMP_CONSOLE=os.path.join(CONSOLE_DIR, f"{self.name}-mini-frame{fid}.json"))
            # (its environment as its source's came: the API process's grant, _start_standalone's)
            if self.env_grant:
                self.env_grant(rt, env)
            w, h = e["viewport"] or (300, 150)
            args = [REALSITE, "-", e["url"], "--origin", e["origin"], "--secure-context", str(int(bool(e["secure"]))),
                    "--cross-origin-isolated", str(int(bool(e["isolated"]))), "--viewport", str(w), str(h), "--frame", "0"] + scheme_args(rt)
            # (the merged loop of the Firefox bridge steps its frame runtimes: task 5f15f)
            real_clock = NO_FIREFOX or REAL_FRAMES
            args += shlex.split(os.environ.get("REALSITE_ARGS", "")) + (["--interactive"] if real_clock else []) + checkpoint_args(e["partition"], e["image"])
            with self.serving:
                self.frame_parent[fid] = parent
                if e["openerOrigin"] is not None:
                    self.frame_opener_origin[fid] = e["openerOrigin"]
                if e["loaded"]:
                    self.frame_loaded.add(fid)
                self.frame_origin[fid] = e["origin"]
                self.frame_url[fid] = e["url"]
                self.frame_host[fid] = rt
                self.context_owner.update({cid: (rt, origin) for cid, origin in owners.get(fid, ())})
                self.runtimes.append(rt)
                if self.viewer:
                    self.viewer.add_frame(fid)
                rt.proc = start_realsite(args, log, env)
                rt.log_path = log.name
            log.close()
            if not real_clock:
                # (its requests until its first step, served here before the page's loop starts)
                self.run_until_wait(rt)
                if rt.done:
                    rt.error = rt.error or "ended before its first step"
                continue
            thread = threading.Thread(target=self.serve_frame, args=(rt,), name=f"frame{fid}", daemon=True)
            self.threads.append(thread)
            thread.start()
        if manifest["frames"]:
            # (this driver does not know the tab's history yet: Runtime.tab_at)
            with self.serving:
                self.page.queue.append({"kind": "tabHistory", "do": "tell", "time": 0})
        # (task 5f15f) the root windows: each frame the driver routes to a runtime other than its own
        with self.serving:
            by_id = {r.id: r for r in self.runtimes}
            self.page.frames = [(f["id"], f["url"]) for f in table if f["host"] is None]
            for f in table:
                host, parent = by_id.get(f["host"]), by_id.get(f["parent"])
                if host is None or parent is None or f["id"] in self.frame_host:
                    continue
                self.frame_host[f["id"]] = host
                self.frame_parent[f["id"]] = parent
                if f["origin"] is not None:
                    self.frame_origin[f["id"]] = f["origin"]
                if f["openerOrigin"] is not None:
                    self.frame_opener_origin[f["id"]] = f["openerOrigin"]
                if f["loaded"]:
                    self.frame_loaded.add(f["id"])
        # the ports whose ends are in different runtimes, each with its runtime again
        with self.serving:
            for ident, owner, peer in manifest["framePorts"]:
                host = self.page if owner is None else self.frame_host.get(owner)
                if host is not None:
                    self.frame_ports[ident] = host, peer
                    host.frame_ports.add(ident)

    def ask_controls(self):
        """Ask every frame runtime of the page for its controls' states (bridge.js takeStep's
        "controls"), without waiting. Returns the question, whose answers frame_controls puts in."""
        with self.controls_cv:
            ask = self.controls_ask = (self.controls_ask[0] + 1, time.monotonic(), {})
        with self.serving:
            for r in self.frames_of(self.page):
                r.queue.append({"kind": "controls", "ask": ask[0], "time": r.time})
        self.viewer.wake()
        return ask

    def frames_of(self, page):
        """The live frame runtimes of `page`'s document, at any depth (under `serving`)."""
        def of(rt):
            while rt.parent is not None:
                rt = rt.parent
            return rt is page
        return [r for r in self.runtimes if r.id is not None and not r.done and of(r)]

    def frame_controls(self, rt, req):
        """frameControls: a frame runtime's answer to ask_controls."""
        with self.controls_cv:
            number, _, answers = self.controls_ask
            if req.get("ask") == number and rt.id is not None and isinstance(req.get("states"), dict):
                answers[rt.id] = req["states"]
                self.controls_cv.notify_all()
        return {"ok": None}

    def collect_controls(self, first):
        """The states of the page's frame runtimes as its document is left, by frame id. `first`: the
        question sent when the navigation started. A frame that has not answered that one by now runs
        a script and is not waited for; the others are asked again, for what changed meanwhile."""
        ask = self.ask_controls()
        with self.serving:
            live = self.frames_of(self.page)
        end = ask[1] + FRAME_CONTROLS_S
        with self.controls_cv:
            while (now := time.monotonic()) < end:
                if all(r.done or r.id in ask[2] or (r.id not in first[2] and now > first[1] + FRAME_CONTROLS_S) for r in live):
                    break
                self.controls_cv.wait(min(end - now, 0.05))
            return {**first[2], **ask[2]}

    def kept_frames(self, owner, controls, answers):
        """What to keep of the frames that `controls`, the states of runtime `owner`'s document, names by
        id: {id: {url, referrer, initiator, controls, state: its history.state if it has one (bridge.js
        encodedState), frames: the same for the frames in it, and `posted` when the document is the
        answer to a form: its kept answer's id}}.

        A runtime is untrusted: only a frame it embeds counts, and an answer only for a URL of the
        origin that runtime has; without one, the frame's document is kept as it was opened, with no
        states. All this stays here: a page's runtime gets ids, never the URL of another site's frame or
        the values of its controls (SPEC decision 15)."""
        kept = {}
        for key, state in (controls.items() if isinstance(controls, dict) else ()):
            if not key.startswith("=frame>") or not isinstance(state, dict):
                continue
            fid = state.get("remote")
            if fid is None:
                kept.update(self.kept_frames(owner, state.get("controls"), answers))
                continue
            if not isinstance(fid, int):
                continue
            with self.serving:
                host = self.frame_host.get(fid) if self.frame_parent.get(fid) is owner else None
                if host is None and fid in owner.kept_frames:
                    # (a form's answer that was gone at the Back before, _start_standalone)
                    kept[fid] = owner.kept_frames[fid]
            if host is None or host.inherited:
                # (about:blank and data: documents: the frame loads its src)
                continue
            answer = answers.get(fid)
            if answer is None or document_global(str(answer.get("url") or ""), [])[0] != host.origin:
                answer = {"url": host.url}
            own = kept_controls(answer.get("controls"), host.no_store)
            kept[fid] = {"url": answer["url"], "referrer": (host.navigation or {}).get("referrer") or "", "controls": own, "initiator": host.initiator,
                         "frames": self.kept_frames(host, own, answers)}
            if "state" in answer:
                # (no-store drops the controls' states only)
                kept[fid]["state"] = answer["state"]
            if answer_at(host.posted, answer["url"]):
                kept[fid]["posted"] = host.posted[0]
        return kept

    def take_messages(self, rt):
        with self.serving:
            messages, rt.queue = rt.queue, []
        return messages

    def wait_of(self, rt, req):
        """A runtime's wait on the real clock with frame runtimes beside it: the viewer's answer (the
        page's, or the frame's channel), with the messages queued for it since (frameMessage,
        frameLoaded), which wake it."""
        # (task 64af4) a checkpoint under way: this runtime saves now, or waits here until all have
        turn = self.checkpoint_turn(rt)
        if turn is not None:
            return turn
        pending = lambda: bool(rt.queue) or self.checkpoint_due(rt)
        if rt.id is None:
            reply = self.viewer.wait(req, pending=pending)
        else:
            reply = self.viewer.wait_frame(rt.id, req, pending=pending)
        if self.checkpoint_due(rt):
            # (asked while it waited: it saves first, its answer's input waits for the next one)
            return self.checkpoint_turn(rt)
        if "ok" in reply and rt.queue:
            reply["ok"]["messages"] = self.take_messages(rt)
        if "ok" in reply and reply["ok"].get("stop"):
            rt.told_stop = True
        return reply

    def watch_stop(self):
        """HTTP viewer: once the session is told to stop, kill each runtime that does not get to its next
        wait in STOP_GRACE_S (GAPS B448): its thread is in a page script, and the driver would wait for
        it as long as that runs. One that was told goes on to its report. A destination still loading
        is killed first, and the page that waits for it gets the same time again. Ends with the run,
        whose cleanup stops the viewer too."""
        self.viewer.stop_event.wait()
        while True:
            end = time.monotonic() + STOP_GRACE_S
            while time.monotonic() < end:
                if self.closing or self.page.done:
                    return
                time.sleep(0.05)
            loading = self.loading
            late = [loading] if loading is not None else [r for r in list(self.runtimes) if not r.done and not r.told_stop]
            for rt in late:
                if rt.proc and rt.proc.poll() is None:
                    rt.killed = True
                    rt.error = f"a page script did not end within {STOP_GRACE_S} s of the stop"
                    print(f"  runtime {rt.id}: {rt.error}; killed", file=sys.stderr, flush=True)
                    rt.proc.kill()
            if loading is None:
                return

    def tab_pid(self):
        """The pid of the content process of the bridge tab (the selected one)."""
        return chrome(self.m, "return gBrowser.selectedBrowser.browsingContext.currentWindowGlobal?.osPid ?? null;")

    def drop(self, req):
        """bridgeDrop: the bridge tab closed, as under memory pressure; nothing is made until a request
        needs a tab (ensure_bridge). Marionette keeps a blank tab to be in meanwhile."""
        self.m.switch_to_frame()
        self.context = None
        old_pid = self.tab_pid()
        old = self.m.current_window_handle
        new = self.m.open(type="tab", focus=True)["handle"]
        self.m.switch_to_window(old)
        self.m.close()
        self.m.switch_to_window(new)
        self.gen += 1
        self.dropped = True
        # whether the tab's content process ended with it (Fission keeps none for a site no tab has)
        end = time.time() + 10
        while os.path.exists(f"/proc/{old_pid}") and time.time() < end:
            time.sleep(0.2)
        self.recovery.append({"drop": req.get("t"), "gen": self.gen, "old_pid": old_pid,
                              "old_process_ended": not os.path.exists(f"/proc/{old_pid}") if old_pid else None})

    def ensure_bridge(self, req):
        """A request needs the bridge tab: made again if it was dropped, its frames' <iframe>s
        included, under the same ids."""
        if NO_FIREFOX:
            raise RuntimeError(f"NO_FIREFOX=1: {req['op']} requires the Firefox bridge")
        if not self.dropped:
            return
        t0 = time.time()
        self.setup_tab()
        self.cookies_changed = True
        self.context = None
        made, loaded = self.make_bridge_frames()
        self.dropped = False
        made_by = {"by": {k: req.get(k) for k in ("op", "call", "url", "area") if req.get(k) is not None}, "pid": self.tab_pid(), "wall_s": round(time.time() - t0, 1)}
        if self.tabless and self.tab_made is None:
            self.tab_made = {"made": req.get("t"), "gen": self.gen, **made_by}
        else:
            self.recovery.append({"rebuild": req.get("t"), "gen": self.gen, **made_by, "frames": len(made), "frames_loaded": loaded})

    def make_bridge_frames(self):
        """The <iframe>s of a new bridge tab, under their ids: each frame's (mrt-frame-N, root windows'
        included) and each loaded context's (mrt-ctx-N), on their URLs, each waited for as Frames.open
        waits. Returns how many were made and how many loaded."""
        made = [(f"mrt-frame-{fid}", url) for fid, url in self.frame_url.items()]
        made += [(f"mrt-ctx-{cid}", self.contexts[cid]) for cid in sorted(self.context_loaded)]
        loaded = 0
        for element_id, url in made:
            self.m.switch_to_frame()
            self.m.execute_script("const f = document.createElement('iframe'); f.id = arguments[0]; f.src = arguments[1]; document.body.appendChild(f);",
                                  script_args=(element_id, url), sandbox="bridge")
            self.m.switch_to_frame(self.m.find_element("id", element_id))
            loaded += self.frame_navigated(FRAME_WAIT)
        self.m.switch_to_frame()
        self.context = None
        return made, loaded

    def site(self, url):
        return self.site_of(url)

    def frame_navigated(self, wait):
        """Whether the frame Marionette is in has left its initial about:blank within `wait` seconds."""
        end = time.time() + wait
        while True:
            try:
                if self.m.execute_script("return location.href;", sandbox="bridge") != "about:blank":
                    return True
            except errors.MarionetteException:
                pass  # the frame's document is being replaced
            if time.time() > end:
                return False
            time.sleep(0.25)

    def load_until_ready(self, rt, limit=60):
        """Serve a destination until its first wait or startup navigation, held unanswered until
        it is the page. A wait follows parsing/DOMContentLoaded; a script can navigate earlier.
        The old page has unloaded and waits for its `navigateDone` reply. Returns None, or why it did not
        get there: it exited, or `limit` seconds passed (then it is killed)."""
        late = []
        timer = threading.Timer(limit, lambda: (late.append(True), rt.proc.kill()))
        timer.start()
        self.loading = rt
        try:
            while True:
                line = rt.proc.stdout.readline()
                if not line:
                    rt.done = True
                    return f"did not load in {limit} s" if late else f"its runtime exited (code {rt.proc.wait()}) while loading"
                req = self.read_request(rt, line)
                if req["op"] in ("wait", "navigate"):
                    # Startup redirects belong to this destination. Dispatching
                    # one before commit would reject it as a non-current runtime.
                    rt.first_request = req
                    return None
                if req["op"] == "step":
                    # (one runtime: its turn at once)
                    rt.reply({"ok": {"go": True, "messages": []}})
                    continue
                rt.reply(self.handle(rt, req))
        finally:
            self.loading = None
            timer.cancel()

    def unload_page(self, rt, same_origin, url):
        """Answer the page's `navigate` now and serve the page until its pagehide and unload listeners
        have run. Its `navigateDone` stays unanswered: the caller's answer is that one's. Returns
        whether the navigation goes on: not if the stop watch killed the page meanwhile. A page that
        ended by itself is left all the same (rt.ended_unloading).

        `same_origin`: the next document is of the page's origin and came by no other, so there can be a
        view transition between the two, and the page is told its `url`; what the page captured for it is then in rt.left_transition."""
        try:
            rt.reply({"ok": {"committed": True, "sameOrigin": same_origin, **({"url": url} if same_origin else {})}})
            while line := rt.proc.stdout.readline():
                req = self.read_request(rt, line)
                reply = self.handle(rt, req)
                if req["op"] == "navigateDone":
                    rt.left_transition = req["viewTransition"] if isinstance(req.get("viewTransition"), str) else None
                    return True
                rt.reply(reply)
        except BrokenPipeError:
            pass
        rt.ended_unloading = True
        return not rt.killed

    def switch_page(self):
        """The navigation's commit: the old page has unloaded (or ended); run() kills it and makes the
        new runtime the page, whose held request is answered now. Returns it."""
        new, self.pending_page, self.unloaded = self.pending_page, None, False
        old = self.page
        self.page = new
        def belongs_to_new(rt):
            while rt.parent is not None:
                rt = rt.parent
            return rt is new

        with self.serving:
            old.done = True
            self.close_runtime_ports(old)
            # A destination can open its own frames while it loads. Retire only the old
            # document's runtimes; their serving threads release their pipes/logs in finally.
            for r in self.runtimes[1:]:
                if not belongs_to_new(r):
                    r.done = True
                    self.close_runtime_ports(r)
                    if r.proc and r.proc.poll() is None:
                        r.proc.kill()
            self.runtimes = [new] + [r for r in self.runtimes[1:] if belongs_to_new(r)]
            retired = [fid for fid, parent in self.frame_parent.items() if not belongs_to_new(parent)]
            for fid in retired:
                for table in (self.frame_host, self.frame_parent, self.frame_origin,
                              self.frame_opener_origin, self.frame_url, self.frame_url_now, self.frame_places,
                              self.frame_windows, self.frame_names):
                    table.pop(fid, None)
                self.frame_loaded.discard(fid)
            self.frame_moved = {fid: moved for fid, moved in self.frame_moved.items() if belongs_to_new(moved[0])}
            # (task 19e0d) the old document's windows of other origins are no one's now
            self.context_owner = {cid: owner for cid, owner in self.context_owner.items()
                                  if any(owner[0] is r for r in self.runtimes)}
        # Remove stale viewer/control channels before publishing the new main document.
        # Waiting for each serving thread's finally races page.info and new input.
        if self.viewer:
            for fid in retired:
                self.viewer.remove_frame(fid)
        self.on_switch(old, new)
        request, new.first_request = new.first_request, None
        reply = self.wait(request) if request["op"] == "wait" else self.handle(new, request)
        try:
            new.reply(reply)
        except BrokenPipeError:
            # (its startup navigation unloaded it, and it ended or was killed: drive() finds its output's end)
            if not new.killed and not new.ended_unloading:
                raise
        return new

    def run_until_wait(self, rt):
        """Serve `rt` until it waits for a turn (a step) or exits."""
        while True:
            line = rt.proc.stdout.readline()
            if not line:
                rt.done = True
                self.close_runtime_ports(rt)
                return
            req = self.read_request(rt, line)
            if req["op"] == "step":
                rt.waiting = req
                self.seq += 1
                rt.since = self.seq
                return
            rt.reply(self.handle(rt, req))

    def handle(self, rt, req):
        """A request other than a step (API_SLOW_MS: one served that long is logged, task 79471).
        One that fails for want of descriptors (EMFILE or ENFILE: a pipe, file or subprocess it
        needed) gets an error, as a page's request would, instead of ending the page's loop and
        with it the service (B365)."""
        if not API_SLOW_MS:
            return self._handle_or_fail(rt, req)
        t = time.perf_counter()
        reply = self._handle_or_fail(rt, req)
        ms = (time.perf_counter() - t) * 1000
        if ms >= API_SLOW_MS:
            print(f"handle-slow {time.time():.3f} rt={rt.id} {req.get('op')} {req.get('call') or ''} {ms:.0f} ms {(req.get('url') or '')[:120]}",
                  file=sys.stderr, flush=True)
        return reply

    def _handle_or_fail(self, rt, req):
        if req.get("op") == "slowScript":
            # (GAPS B448) a page script past the limit asks each second whether to end; without the
            # HTTP viewer it goes on, as it always did
            return {"ok": {"stop": bool(self.viewer) and not rt.told_stop and self.viewer.slow_script(rt.id, req["ms"], bool(req.get("worker")))}}
        try:
            return self._handle(rt, req)
        except OSError as e:
            if e.errno not in (errno.EMFILE, errno.ENFILE):
                raise
            print(f"  runtime {rt.id}: {req.get('op')} failed: {e!r}"[:300], file=sys.stderr, flush=True)
            return {"err": f"{req.get('op')}: {e!r}"[:300]}

    def window_origin(self, rt, ctx):
        """The origin of the window of runtime `rt` whose requests carry bridge context `ctx`, from
        the driver's own records, or None when `ctx` is not one of `rt`'s windows: no context is the
        runtime's first window; mrt-frame-<id> a frame the runtime runs (its first window or a root
        window), until the frame closes; mrt-ctx-<n> a window of another origin of its site that
        the runtime opened (frameContext)."""
        if ctx is None:
            return rt.origin
        if not isinstance(ctx, str):
            return None
        if ctx.startswith("mrt-frame-") and ctx[len("mrt-frame-"):].isdigit():
            fid = int(ctx[len("mrt-frame-"):])
            if self.frame_host.get(fid) is rt:
                return self.frame_origin.get(fid) or (rt.origin if fid == rt.id else None)
            return None
        if ctx.startswith("mrt-ctx-") and ctx[len("mrt-ctx-"):].isdigit():
            owner = self.context_owner.get(int(ctx[len("mrt-ctx-"):]))
            if owner is not None and owner[0] is rt:
                return owner[1]
        return None

    def authorize(self, rt, req):
        """Why runtime `rt` may not make request `req`, or None when it may (SPEC "Runtime IPC
        authorization"; DESIGN "Authorization for runtime IPC", task 19e0d).

        A runtime is untrusted: it names its window's bridge context, its origin, the frame it
        speaks for and the frame it addresses, and may name another runtime's. The driver's
        records decide each of them instead:
          - the context must be one of `rt`'s windows (window_origin); the origin of that window is
            the request's, and a claimed origin must be it or the opaque "null", which holds less;
            the request is rewritten to carry the window's origin;
          - a frame a request speaks for (frameMessage, frameLoaded, frameNavigate) must run in `rt`;
          - a message to a frame, a resize or location change of one, must come from the runtime
            that embeds it (by the id it had before it navigated itself, too: current_frame); a
            message or location change for "parent" goes to the embedder the
            driver recorded, if any;
          - a message to any other window of the tab names it by its number among the frames of the
            sender's embedder or in the runtime that embeds it (window_called): script reaches every
            window of its tab, and targetOrigin says who may read the message. The window that a
            message says it comes from (`window`) must be one that runs in `rt`, also for a message
            to another top-level window (windowMessage), and so must the one that userActivation is about;
          - frameContext opens a window of the requesting window's own site only;
          - frameList tells of frames that `rt` embeds only (frame_list), as the frames of a window
            that runs in `rt`; frameSiblings, frameEmbedder and frameAncestors ask about the windows
            above a frame that runs in `rt`, and frameChildren and frameParent about a frame that `rt`
            embeds or, by its number, another window of the tab; frameOpener tells only whether a window
            is the page's and has an opener;
          - frameName names a frame that runs in `rt` or that `rt` embeds;
          - frameURL gives the URL of a frame that runs in `rt`, of the origin it had (frame_url_changed);
          - frameSession changes the sessionStorage of the requesting window's origin only, and an
            opaque origin has none;
          - the window a frame's navigation comes from (`initiator`) must be one of `rt`'s, and the
            request is rewritten to carry that window's origin; for a location change that a window of
            another tab made, the origin is the one recorded then (sent_navigation). For a reload or a
            Back it is the one that the runtime kept with the document (`by`), if that is of its site.
        frameClose and framePort check their frame and port ownership themselves."""
        ctx = req.get("ctx")
        origin = self.window_origin(rt, ctx)
        if origin is None:
            return f"context {ctx!r} is not this runtime's"
        claimed = req.get("origin")
        if claimed is not None and claimed != origin and claimed != "null":
            return f"origin {claimed!r} is not its window's"
        if "origin" in req or req["op"] in ("frameSession", "frameMessage", "frameOpen", "frameContext", "windowMessage", "windowNavigate", "frameNavigate", "userActivation"):
            req["origin"] = claimed if claimed == "null" else origin
        op_ = req["op"]
        if op_ in ("frameMessage", "frameNavigate", "frameResize", "frameChildren", "frameParent", "frameName"):
            req["to"] = self.current_frame(rt, req.get("to"))
        # (GAPS B462) the window whose link or form navigates a frame, when it is not the frame's
        # parent: one of `rt`'s windows too, whose origin the frame's document request then carries
        self.agreed_form(rt, req)
        req.pop("initiatorSite", None)
        req.pop("underOtherSite", None)
        token = req.pop("sent", None)
        if op_ == "navigate":
            req.pop("doc", None)
        if op_ == "navigate" and token is not None:
            request = self.navigation_request(rt, token)
            sender = req["origin"] = self.navigation_sender(rt, token)
            req.update(request)
            req["initiatorSite"] = (self.site(sender + "/") if sender != "null" else None) or sender
        initiator = req.pop("initiator", None)
        if initiator is not None:
            token = initiator.get("sent") if isinstance(initiator, dict) else None
            if token is not None:
                by = self.navigation_sender(rt, token, req.get("call"))
            else:
                by = self.window_origin(rt, initiator.get("ctx")) if isinstance(initiator, dict) else None
            if by is None or not (op_ in ("frameOpen", "frameContext") or (op_ == "fetch" and req.get("navigate") and req.get("frame"))):
                return "the request's initiator is not a window of this runtime"
            if initiator.get("by") is not None:
                by = self.kept_initiator(rt, initiator["by"])
            elif initiator.get("origin") == "null":
                by = "null"
            req["initiator"] = {"origin": by,
                                **{k: str(initiator.get(k) or "") for k in ("referrer", "referrerPolicy", "metaReferrer")}}
        if op_ in ("frameMessage", "frameLoaded", "frameNavigate", "frameSiblings", "frameChildren", "frameParent", "frameOpener", "frameEmbedder", "frameAncestors", "frameName", "frameURL", "userActivation"):
            sender = req.get("frame")
            if sender is not None and self.frame_host.get(sender) is not rt:
                return f"frame {sender!r} does not run in this runtime"
        by_number = op_ in ("frameMessage", "frameChildren", "frameParent") and self.window_numbers(req.get("to")) is not None
        if op_ in ("frameMessage", "windowMessage", "userActivation") and req.get("window") is not None:
            source = self.window_in(rt, req["window"])
            if source is not None and not isinstance(source, tuple) and self.frame_host.get(source) is not rt:
                return f"window number {req['window']!r} does not run in this runtime"
        if op_ in ("frameMessage", "frameNavigate") and req.get("to") != "parent" and not by_number and self.frame_parent.get(req.get("to")) is not rt:
            return f"frame {req.get('to')!r} is not embedded by this runtime"
        if (op_ == "frameResize" or (op_ in ("frameChildren", "frameParent") and not by_number) or (op_ == "frameName" and req.get("to") is not None)) and self.frame_parent.get(req.get("to")) is not rt:
            return f"frame {req.get('to')!r} is not embedded by this runtime"
        if op_ == "frameSession" and (claimed == "null" or rt.id is None):
            return "this window's sessionStorage is not a frame's of another site"
        if op_ == "frameContext" and req.get("call") in ("poll", "cancel"):
            job = self.context_jobs.get(req.get("id")) if isinstance(req.get("id"), str) else None
            if job is None or job["rt"] is not rt:
                return "the frame document's job is not this runtime's"
        elif op_ == "frameContext":
            # (a window of an opaque origin, sandboxed or a data: document, is of its runtime's site)
            if self.site(req.get("url") or "") != (self.site(origin + "/") if origin != "null" else rt.site):
                return "frameContext is for a window of the requesting window's site"
        return None

    def sent_navigation(self, rt, change):
        """`change`, a windowNavigate for runtime `rt`, with a token (`sent`) by which the request for the
        document names the window that made the change (navigation_sender). Firefox sends Sec-Fetch-Site and
        the SameSite cookies by that window's origin, which is not one of `rt`'s.

        The change's `request` (viewer_windows.sender_request) stays here, for navigation_request: `rt` may be
        of another site, which must not see a form's data. It is told only the method, as a POST to the URL that
        its document has is no navigation to a fragment."""
        request = change.pop("request", None)
        if request is not None and request.get("method"):
            change["method"] = request["method"]
        sent = self.sent_navigations
        for old in [t for t, (owner, *_) in sent.items() if owner.done]:
            del sent[old]
        # (changes that never asked for a document; a token dropped here gives no origin, as a forged one)
        while len(sent) >= 1000:
            del sent[next(iter(sent))]
        token = os.urandom(16).hex()
        sent[token] = [rt, change.get("origin") or "null", False, request]
        return {**change, "sent": token}

    def navigation_request(self, rt, token):
        """What the request for the location change `token` has of the window that made it, before
        navigation_sender takes the token, instead of what runtime `rt` says. A form's data goes only to the URL
        that it was submitted to. A GET without a body for a change that has none here, or is not `rt`'s."""
        entry = self.sent_navigations.get(token) if isinstance(token, str) else None
        request = None
        if entry is not None and entry[0] is rt:
            request, entry[3] = entry[3], None
        return {"method": "GET", "body": None, "bodyBase64": None, "contentType": None, **(request or {})}

    def navigation_sender(self, rt, token, call=None):
        """The origin of the window that made the location change `token`, for the one request of its
        document by runtime `rt`, and for the calls that poll or cancel that request. "null", an origin
        that every site is foreign to, for any other token: never an origin of `rt`'s own."""
        entry = self.sent_navigations.get(token) if isinstance(token, str) else None
        if entry is None or entry[0] is not rt or entry[2] != (call in ("poll", "cancel")):
            return "null"
        entry[2] = True
        return entry[1]

    def kept_initiator(self, rt, by):
        """The origin `by` that runtime `rt` kept with a frame's document as the one that navigated the
        frame there, if it is of the runtime's own site, else "null". A runtime can open windows of every
        origin of its site and make the request from them, so this gives it nothing more. A document that a
        window of another site navigated the frame to has "null" there from the start (move_home)."""
        if not isinstance(by, str) or not re.fullmatch(r"https?://[^\s/?#@\\]+", by):
            return "null"
        own = rt.site or self.site(rt.origin + "/")
        return by if own is not None and self.site(by + "/") == own else "null"

    def agreed_form(self, rt, req):
        """The form that `req` sends again, as its `postedForm` (the answer's id): only for a reload with
        the number of a user's agreement (`resend`) that was given to runtime `rt`, once. One a runtime
        names itself is dropped: a page must not send a form again by itself."""
        req.pop("postedForm", None)
        grant = req.pop("resend", None)
        if grant is None or req.get("call") in ("poll", "cancel") or not (
                req["op"] in ("navigate", "frameContext") or (req["op"] == "fetch" and req.get("navigate") and req.get("frame"))):
            return
        grants = self.form_grants
        owner, answer = grants.get(grant, (None, None)) if type(grant) is int else (None, None)
        if owner is rt:
            grants.pop(grant, None)
            req.update(postedForm=answer, method="POST")

    def ask_to_send_form(self, rt, url, answer, frame):
        """Ask the viewer's user whether to send the form of `answer` (its id) again, for the reload of
        the page of runtime `rt`, or of a `frame` in it, at `url`. If they agree, the runtime is told to
        make the reload again, with a number that lets it (agreed_form)."""
        def agreed():
            self.form_grant += 1
            # (one question at a time: what an earlier one allowed and was not used is void)
            self.form_grants = {self.form_grant: (rt, answer)}
            return {"type": "viewer-resend", "frame": frame, "grant": self.form_grant}
        self.viewer.ask_to_send_form(rt.id, url, agreed)

    def _handle(self, rt, req):
        """A request other than a step."""
        if req["op"] in ("idb", "ws") and req.get("call") == "release" and req.get("ctx") in self.closed_contexts:
            # a closed root window's own release (bridge.js windowClosed): close_frame made it already,
            # as the frame is no longer the runtime's by now
            return {"ok": None}
        denied = self.authorize(rt, req)
        if denied is not None:
            self.ipc_denied[req["op"]] = self.ipc_denied.get(req["op"], 0) + 1
            print(f"  runtime {rt.id}: {req['op']} refused: {denied}"[:300], file=sys.stderr, flush=True)
            # (the frame ops answer as for a frame that is gone, which they did before: a window may
            # still post to a frame its element just lost; the page sees nothing either way)
            return {"ok": None} if req["op"] in FRAME_OPS else {"err": "not authorized: " + denied}
        if req["op"] == "checkpointSaved":
            # (task 64af4) a runtime's save, for Frames.checkpoint
            with self.ckpt_cv:
                if self.ckpt is not None:
                    self.ckpt["outcome"][id(rt)] = req
                    self.ckpt_cv.notify_all()
            return {"ok": None}
        if NO_FIREFOX and req["op"] not in API_ROUTED and req["op"] not in (
                "site", "report", "bridgeDrop", "directFetchConnect", "directFetchReports",
                "frameMessage", "framePort", "frameLoaded", "frameNavigate", "frameControls", "frameSession", "frameList", "frameSiblings", "frameChildren", "frameParent", "frameOpener", "frameEmbedder", "frameAncestors", "frameName", "frameURL", "userActivation",
                "tabHistory", "keptFiles", "navigate", "navigateDone",
                "frameOpen", "frameContext", "frameResize", "frameClose", "controlResult", "pressHandled",
                "openWindow", "windowMessage", "windowClose", "windowNavigate", "windowFrames", "windowOpener", "windowDisown") and not (self.viewer and req["op"] in ("mirror", "mirrorCheck", "webgl", "mediaResource", "filePiece")):
            kind = req["op"]
            self.unsupported_ops[kind] = self.unsupported_ops.get(kind, 0) + 1
            return {"err": f"NO_FIREFOX=1: {kind} requires the Firefox bridge"}
        if req["op"] == "controlResult":
            # a control record's result (bench/runtime_control.py), for the broker
            observer = self.viewer.observer if self.viewer else None
            if observer is not None:
                observer.control_result(rt.id, req)
            elif BACKGROUND:
                with self.control_cv:
                    self.control_results[req.get("id")] = {k: v for k, v in req.items() if k in ("value", "error", "message")}
                    self.control_cv.notify_all()
            return {"ok": None}
        if req["op"] == "pressHandled":
            if self.viewer:
                self.viewer.press_handled(rt.id, req.get("task"), req.get("refused") is True)
            return {"ok": None}
        if req["op"] in ("openWindow", "windowMessage", "windowClose", "windowNavigate", "windowFrames", "windowOpener", "windowDisown"):
            # Any window of the tab may use the windows of other tabs. To open one, to close this one and
            # to give up the opener is for the page, or the document replacing it, whose scripts run
            # before it is the page.
            of_page = req["op"] in ("openWindow", "windowDisown") or req.get("to") == "self"
            if self.window_op is None or (rt is not self.page and rt is not self.loading and (of_page or rt not in self.runtimes)):
                return {"err": "new windows need the HTTP viewer's page (VIEWER_HTTP; GAPS B188)"}
            return self.window_op(rt, req)
        if req["op"] == "frameSession":
            self.sessions.change(rt, req["origin"], req)
            return {"ok": None}
        if req["op"] == "frameControls":
            return self.frame_controls(rt, req)
        if req["op"] == "tabHistory":
            return self.tab_history(rt, req)
        if req["op"] == "keptFiles":
            if self.kept_files is None:
                return {"err": "no document is loaded again without the HTTP viewer"}
            return self.kept_files.handle(self.window_origin(rt, req.get("ctx")), req)
        answer = {"frameList": self.frame_list, "frameSiblings": self.frame_siblings, "frameChildren": self.frames_of_frame,
                  "frameParent": self.parent_of_frame, "frameOpener": self.opener_of_frame, "frameEmbedder": self.frame_embedder, "frameAncestors": self.frame_ancestors, "frameName": self.frame_name, "frameURL": self.frame_url_changed}.get(req["op"])
        if answer:
            with self.serving:
                return {"ok": answer(rt, req)}
        if req["op"] == "userActivation":
            with self.serving:
                notice = self.user_activation(rt, req)
            if self.viewer:
                self.viewer.wake()
            return {"ok": notice}
        if req["op"] == "frameOpen":
            return self.open(rt, req)
        if req["op"] == "frameClose":
            if NO_FIREFOX and self.viewer:
                return self.close_later(rt, req)
            return self.close_frame(rt, req)
        if req["op"] == "frameContext":
            return self.open_context(rt, req)
        if req["op"] == "site":
            return {"ok": self.site(req["url"])}
        if req["op"] == "frameResize":
            # a frame element of another runtime laid out at a new size: that runtime's viewport, when
            # the frame is its first window (B201; across the bridge's runtimes not built, GAPS B75)
            with self.serving:
                req["to"] = self.current_frame(rt, req.get("to"))
                target = self.frame_host.get(req.get("to"))
                if self.viewer and target is not None and target.id == req.get("to") and not target.done:
                    target.viewport = [max(1, int(req["width"])), max(1, int(req["height"]))]
                    target.prefers_dark = bool(req.get("dark"))
                    self.viewer.frame_viewport(target.id, target.viewport, target.prefers_dark)
                elif self.viewer and target is None and req.get("to") in self.frame_parent:
                    # (its runtime starts once its document loaded, at this size)
                    self.frame_sizes[req.get("to")] = [max(1, int(req["width"])), max(1, int(req["height"])), bool(req.get("dark"))]
            return {"ok": None}
        if req["op"] in ("frameMessage", "framePort", "frameLoaded", "frameNavigate"):
            # (a frame runtime's thread and the page's loop share the frame state; a message for a
            # runtime on the real clock wakes its wait)
            with self.serving:
                reply = self.frame_event(rt, req)
            if self.viewer:
                self.viewer.wake()
            return reply
        return self.handle_rest(rt, req)

    # ---- the windows of the tab, across its runtimes (tasks 7f4cfbed, b99e8b26, 3514e5bf) ----
    #
    # Here a window is its frame's id, if it runs in another runtime than the window that embeds it, else
    # (its runtime, its number there); None: not known. A runtime calls it (window_name) by
    #   "parent"       the embedder of the frame that asks
    #   an id          a frame that the runtime embeds
    #   "sibling:N"    the frame of number N of the asking frame's embedder
    #   "window:R:N"   any other: the frame of number N in the runtime R (0: the page's) that embeds it,
    #                  or the page's own window, 0:0
    # The number stays the frame's when its document changes, also to one in another runtime.

    @staticmethod
    def window_numbers(to):
        """The numbers in "sibling:N", as (None, N), or in "window:R:N", as (R, N); None for another name."""
        match = re.fullmatch("(?:sibling|window:([0-9]{1,15})):([0-9]{1,15})", to) if isinstance(to, str) else None
        return match and (None if match[1] is None else int(match[1]), int(match[2]))

    def frames_beside(self, fid):
        """The frames of the window that embeds frame `fid` (Runtime.window_frames), itself among them."""
        embedder, place = self.frame_parent.get(fid), self.frame_places.get(fid)
        return embedder.window_frames.get(place[1], []) if embedder and place else []

    def window_in(self, rt, number, asker=None):
        """The window of `number` in runtime `rt`. `asker`: the frame that asks, which may not be in its
        element yet (its embedder has not read `commit`)."""
        if asker is not None and self.frame_parent.get(asker) is rt and self.frame_places.get(asker, (None,))[0] == number:
            return asker
        for frames in rt.window_frames.values():
            for n, fid, _ in frames:
                if n == number:
                    fid = self.current_frame(rt, fid)
                    return (rt, number) if fid is None else fid
        for fid, own in self.frame_windows.items():
            if own == number and self.frame_host.get(fid) is rt:
                return fid
        if number != 0:
            return None
        return (rt, 0) if rt.id is None else rt.id if self.frame_host.get(rt.id) is rt else None

    def window_embedder(self, window):
        """Where the window that embeds `window` runs: (its runtime, its number there); None in either if
        it is not known, or `window` is the page's."""
        if isinstance(window, tuple):
            rt, number = window
            return rt, next((up for up, frames in rt.window_frames.items() if any(e[0] == number for e in frames)), None)
        return self.frame_parent.get(window), self.frame_places.get(window, (None, None))[1]

    def window_parent(self, window):
        """The window that embeds `window`, or None for the page's."""
        rt, up = self.window_embedder(window)
        return None if rt is None or up is None else self.window_in(rt, up)

    def is_window_inside(self, window, rt, number):
        """Whether `window` is a frame, at any depth, of the window of `number` in runtime `rt`."""
        while window is not None:
            embedder, up = self.window_embedder(window)
            if embedder is None or up is None:
                return False
            if (embedder, up) == (rt, number):
                return True
            window = self.window_in(embedder, up)
        return False

    def user_activation(self, rt, req):
        """userActivation: the owner's input activated the window of number `window` in `rt`, or script there
        used the activation up (`used`). `frame`: the frame of `rt` that it is in, at any depth (None: the
        one `rt` was started for). `isNew`: the input counts for the close watchers too.

        Queues for each other runtime of the tab what concerns its windows (bridge.js applyActivation), and
        returns the same for `rt`, or None. As in Gecko an activation reaches the windows around that one
        and the frames of its origin in it (Document::NotifyUserGestureActivation), and a use every window
        (WindowContext::ConsumeTransientUserGestureActivation). Only the windows of its site hear that it is
        new: Gecko tells the close watchers of its own process only."""
        page = self.page_of(rt)
        tab = [r for r in (page, *self.frames_of(page)) if not r.done]
        if req.get("used"):
            for r in tab:
                if r is not rt:
                    r.queue.append({"kind": "userActivation", "used": True, "time": r.time})
            return None
        origin, notices = req["origin"], {}
        def notice(r):
            return notices.setdefault(r, {"above": [], "below": [], "origin": origin, "isNew": bool(req.get("isNew")) and r.site == rt.site})
        above = self.window_parent(req["frame"] if req.get("frame") is not None else rt.id)
        while above is not None:
            if isinstance(above, tuple):
                notice(above[0])["above"].append({"window": above[1]})
            elif self.frame_host.get(above) is not None:
                host = self.frame_host[above]
                notice(host)["above"].append({"frame": None if above == host.id else above})
            above = self.window_parent(above)
        for fid, host in self.frame_host.items():
            # (the windows of an origin are all in runtimes of its site)
            if origin != "null" and host.site == rt.site and self.is_window_inside(fid, rt, req.get("window")):
                notice(host)["below"].append(None if fid == host.id else fid)
        for r, found in notices.items():
            if r in tab and r is not rt:
                r.queue.append({"kind": "userActivation", **found, "time": r.time})
        return notices.get(rt)

    def window_called(self, rt, asker, to):
        """The window that frame `asker`, which runs in `rt`, calls `to`: an id, "sibling:N" or "window:R:N"."""
        numbers = self.window_numbers(to)
        if numbers is None:
            return to
        where, number = numbers
        if where is None:
            known = any(e[0] == number for e in self.frames_beside(asker))
            return self.window_in(self.frame_parent[asker], number, asker) if known else None
        page = self.page_of(rt)
        host = page if where == 0 else next((r for r in self.runtimes if r.id == where and self.page_of(r) is page), None)
        return host and self.window_in(host, number, asker)

    def window_name(self, rt, asker, window):
        """What `rt` calls `window` when its frame `asker` asks (None: a window that is not a frame of
        another runtime's); None for one in a shadow tree, which no script reaches."""
        if isinstance(window, tuple):
            embedder, number = window
            up = next((up for up, frames in embedder.window_frames.items() if any(e[0] == number for e in frames)), None)
        else:
            embedder = self.frame_parent.get(window)
            number, up = self.frame_places.get(window, (None, None))
        if asker in self.frame_places:
            if window == self.window_parent(asker):
                return "parent"
            if number is not None and embedder is self.frame_parent.get(asker) and up == self.frame_places[asker][1]:
                return f"sibling:{number}"
        if embedder is rt and not isinstance(window, tuple):
            return window
        return None if number is None or embedder is None else f"window:{embedder.id or 0}:{number}"

    def message_to_window(self, window, source, target_origin, message):
        """The receiving runtime, its window's origin and the message, when window `source` (None: one
        that no script reaches) posts `message` to `window`. The driver does not know the origin of a
        window that runs in its embedder's runtime: that runtime gets the message with `toFrame`, the
        window's number, and checks targetOrigin."""
        if isinstance(window, tuple):
            rt, number = window
            name = None if source is None else self.window_name(rt, None, source)
            return rt, target_origin, {**message, "toFrame": number, "targetOrigin": target_origin,
                                       **({"from": name} if isinstance(name, int) else {"from": None, "source": name})}
        rt = self.frame_host.get(window)
        if rt is None:
            return None, None, None
        name = None if source is None else self.window_name(rt, window, source)
        numbers = self.window_numbers(name)
        named = {} if name == "parent" else {"sibling": numbers[1]} if numbers and numbers[0] is None else {"source": name}
        return rt, self.frame_origin.get(window), {**message, "from": "parent", "to": window, **named}

    def frame_list(self, rt, req):
        """frameList: a window of `rt` tells the frames it has (`frames`, Runtime.window_frames' form), and
        which frames that run in other runtimes it embeds (`askers`: [frame id, its number or None]).
        `own`: the window is the one of `rt`'s frame `frame`, None: the one `rt` was started for. Only
        `rt`'s own frames count. `origins`: [number, origin] of those that run in `rt`."""
        def own(fid):
            fid = self.current_frame(rt, fid) if type(fid) is int else None
            return fid if fid is not None and self.frame_parent.get(fid) is rt else None
        def entries(name, size):
            return [e for e in req.get(name) or [] if isinstance(e, list) and len(e) == size]
        window = req.get("window")
        if type(window) is not int:
            return
        frames = [[number, own(fid), str(name)] for number, fid, name in entries("frames", 3) if type(number) is int]
        # (a removed frame's windows are gone)
        gone = [e[0] for e in rt.window_frames.get(window, []) if all(e[0] != f[0] for f in frames)]
        for number in [e[0] for e in rt.window_frames.get(window, [])]:
            rt.window_origins.pop(number, None)
        while gone:
            inner = [e[0] for e in rt.window_frames.pop(gone.pop(), [])]
            for number in inner:
                rt.window_origins.pop(number, None)
            gone += inner
        rt.window_frames[window] = frames
        here = {number for number, fid, _ in frames if fid is None}
        rt.window_origins.update((number, str(origin)) for number, origin in entries("origins", 2) if type(number) is int and number in here)
        for fid, number in entries("askers", 2):
            if own(fid) is not None:
                self.frame_places[own(fid)] = number, window
        teller = req.get("frame") if req.get("frame") is not None else rt.id
        if req.get("own") and self.frame_host.get(teller) is rt:
            self.frame_windows[teller] = window

    def frame_name(self, rt, req):
        """frameName: the name of `rt`'s frame `frame` (None: the one `rt` was started for), set by its own
        script, or of the frame `to` that `rt` embeds, set by its element's attribute. The last one counts."""
        fid = req["to"] if req.get("to") is not None else req["frame"] if req.get("frame") is not None else rt.id
        if fid in self.frame_host or fid in self.frame_parent:
            self.frame_names[fid] = str(req.get("name") or "")

    def frame_url_changed(self, rt, req):
        """frameURL: pushState, replaceState or a traversal gave the document of `rt`'s frame `frame` (None:
        the one `rt` was started for) another URL. One of another origin is not taken: a document cannot
        have it."""
        fid, url = req["frame"] if req.get("frame") is not None else rt.id, req.get("url")
        if fid in self.frame_url and isinstance(url, str) and same_origin(url, self.frame_url[fid]):
            self.frame_url_now[fid] = url

    @staticmethod
    def asking_frame(rt, req):
        """The frame of `rt` whose window asks: None for a window that runs in its embedder's runtime, or
        the page's, which gives its number in `window`."""
        return None if req.get("window") is not None else req["frame"] if req.get("frame") is not None else rt.id

    def window_entry(self, rt, asker, window):
        """What `rt` may know of `window`: [its id if it is a frame that runs in `rt` too, else None;
        whether it is `rt`'s first window; its name for `asker` (window_name)]."""
        here = not isinstance(window, tuple) and self.frame_host.get(window) is rt
        return [window if here else None, here and window == rt.id, self.window_name(rt, asker, window)]

    def frames_for(self, rt, asker, embedder, frames):
        """`frames` (Runtime.window_frames' form) of a window of runtime `embedder`, as `rt` may know them:
        each is [its number, its id if it runs in `rt` too, else None, whether it is `rt`'s first window,
        its browsing context's name, what `rt` calls its window]."""
        out = []
        for number, _, name in frames:
            window = self.window_in(embedder, number, asker)
            here, first, called = self.window_entry(rt, asker, window)
            out.append([number, here, first, name if isinstance(window, tuple) else self.frame_names.get(window, ""), called])
        return out

    def frames_of_frame(self, rt, req):
        """frameChildren: the frames of the window that `rt` calls `to` (frames_for)."""
        asker = self.asking_frame(rt, req)
        window = self.window_called(rt, asker, req["to"])
        host, number = window if isinstance(window, tuple) else (self.frame_host.get(window), self.frame_windows.get(window, 0))
        return self.frames_for(rt, asker, host, host.window_frames.get(number, [])) if host else []

    def parent_of_frame(self, rt, req):
        """frameParent: the window that embeds the one that `rt` calls `to` (window_entry), or None for the
        page's window."""
        asker = self.asking_frame(rt, req)
        window = self.window_called(rt, asker, req["to"])
        up = None if window is None else self.window_parent(window)
        return None if up is None else self.window_entry(rt, asker, up)

    def opener_of_frame(self, rt, req):
        """frameOpener: whether the window that `rt` calls `to` has an opener: only the page's can."""
        asker = self.asking_frame(rt, req)
        window = self.window_parent(asker) if req["to"] == "parent" else self.window_called(rt, asker, req["to"])
        return window == (self.page_of(rt), 0) and self.has_opener()

    def frame_siblings(self, rt, req):
        """frameSiblings: the frames of the window that embeds `rt`'s frame `frame` (None: the one `rt` was
        started for), in the order of their indexes (frames_for): `rt` learns no more of the others."""
        asker = req.get("frame") if req.get("frame") is not None else rt.id
        return self.frames_for(rt, asker, self.frame_parent.get(asker), self.frames_beside(asker))

    def frame_embedder(self, rt, req):
        """frameEmbedder: which of `rt`'s frames `others` is embedded by the window that embeds its frame
        `frame` (None in either: the one `rt` was started for): the index of the first, or None."""
        def embedder(fid):
            fid = rt.id if fid is None else fid
            if self.frame_host.get(fid) is not rt or fid not in self.frame_places:
                return None
            return self.frame_parent.get(fid), self.frame_places[fid][1]
        mine = embedder(req.get("frame"))
        return next((i for i, fid in enumerate(req.get("others") or []) if mine is not None and embedder(fid) == mine), None)

    def frame_ancestors(self, rt, req):
        """frameAncestors: the numbers of the windows above `rt`'s frame `frame` (None: the one `rt` was
        started for) that run in `rt` too, the nearest first: `rt` learns nothing of the others."""
        numbers, window = [], self.window_parent(req["frame"] if req.get("frame") is not None else rt.id)
        while window is not None:
            runs_in, number = window if isinstance(window, tuple) else (self.frame_host.get(window), self.frame_windows.get(window))
            if runs_in is rt and number is not None:
                numbers.append(number)
            window = self.window_parent(window)
        return numbers

    # Another tab that has a WindowProxy of this one (window.open, window.opener) calls a frame here by its
    # place, "window:R:N", whichever window asks; the page's own window has none (None).

    def place_of(self, rt, number):
        """What another tab adds to a message of the window of `number` in runtime `rt`: its place as
        `source`, None if no script reaches it; nothing for the page's own window."""
        window = self.window_in(rt, number)
        return {} if window == (rt, 0) and rt.id is None else {"source": None if window is None else self.window_name(None, None, window)}

    def frames_at(self, page, place):
        """What another tab may know of the window at `place` in the tab of `page`: its frames, each
        [its browsing context's name, its place], and the place of its parent (None: the page's window)."""
        window = (page, 0) if place is None else self.window_called(page, None, place) if self.window_numbers(place) else None
        if window is None:
            return {"frames": [], "parent": None}
        host, number = window if isinstance(window, tuple) else (self.frame_host.get(window), self.frame_windows.get(window, 0))
        frames = self.frames_for(None, None, host, host.window_frames.get(number, [])) if host else []
        up = self.window_parent(window)
        return {"frames": [[name, called] for _, _, _, name, called in frames],
                "parent": None if up is None or up == (page, 0) else self.window_name(None, None, up)}

    def message_from_tab(self, page, place, target_origin, message):
        """The runtime that gets `message` of another tab for the frame at `place`, and the message as it
        gets it; None if there is no such frame or its origin is not `target_origin`. A window that runs in
        its embedder's runtime checks that itself (message_to_window)."""
        window = self.window_called(page, None, place) if self.window_numbers(place) else None
        if isinstance(window, tuple):
            rt, routed = window[0], {"toFrame": window[1]}
        else:
            rt, routed = self.frame_host.get(window), {"to": window}
            if target_origin != "*" and (target_origin != self.frame_origin.get(window) or target_origin == "null"):
                return None
        if rt is None or rt.done:
            return None
        return rt, {**message, **routed}

    def navigation_from_tab(self, page, place, navigation):
        """The answer to a window of another tab that sets the location of the frame at `place`, and what
        makes the change: the runtime and its message. ({"refused": True}, None) is a SecurityError there;
        ({}, None) a change that is dropped, for a frame that is gone and for a javascript: URL that the
        frame's document may not run."""
        window = self.window_called(page, None, place) if self.window_numbers(place) else None
        rt, routed = (window[0], {"toFrame": window[1]}) if isinstance(window, tuple) else (self.frame_host.get(window), {"to": window})
        if rt is None or rt.done:
            return {}, None
        origins, up = [], window
        while up is not None:
            origins.append(self.frame_origin.get(up) if not isinstance(up, tuple) else up[0].origin if up == (page, 0) else up[0].window_origins.get(up[1]))
            up = self.window_parent(up)
        sender, url = navigation.get("origin"), navigation.get("url")
        if is_javascript_url(url):
            if not may_navigate(sender, origins[0], url):
                return {}, None
        elif not may_navigate_frame(sender, origins):
            return {"refused": True}, None
        return {}, (rt, self.sent_navigation(rt, {"kind": "windowNavigate", "origin": sender, "url": url, "referrer": navigation.get("referrer") or "",
                                                  "replace": bool(navigation.get("replace")), "activated": bool(navigation.get("activated")), **routed}))

    def move_frame_ports(self, sender, target, envelope):
        """Update ownership before queueing an envelope, including ports in its queued messages."""
        moves = {}
        pending = [envelope]
        while pending:
            for port in pending.pop().get("t", ()):
                ident, peer = port["id"], port["other"]
                known = self.frame_ports.get(ident)
                if known and known != (sender, peer):
                    return False
                if not known and not ident.startswith(sender.port_scope):
                    return False
                partner = self.frame_ports.get(peer)
                if partner and partner[1] != ident:
                    return False
                if not partner and not peer.startswith(sender.port_scope):
                    return False
                moves[ident] = peer
                pending.extend(port["held"])
        for ident, peer in moves.items():
            if peer not in self.frame_ports:
                self.frame_ports[peer] = sender, ident
                sender.frame_ports.add(peer)
        for ident, peer in moves.items():
            sender.frame_ports.discard(ident)
            target.frame_ports.add(ident)
            self.frame_ports[ident] = target, peer
        return True

    def forget_frame_port(self, ident):
        entry = self.frame_ports.pop(ident, None)
        if entry:
            entry[0].frame_ports.discard(ident)
        return entry

    def close_runtime_ports(self, rt):
        for ident in list(rt.frame_ports):
            entry = self.forget_frame_port(ident)
            if not entry:
                continue
            peer = entry[1]
            entangled = self.forget_frame_port(peer)
            if entangled and not entangled[0].done:
                entangled[0].queue.append({"kind": "framePort", "id": peer, "message": {"c": 1}, "time": rt.time})

    def frame_event(self, rt, req):
        """Queue a window message, a port message, or a frame load for its receiving runtime."""
        if req["op"] == "frameMessage":
            sender = req.get("frame") if req.get("frame") is not None else rt.id
            origin = req.get("origin") or rt.origin
            time_ = float(req.get("time") or rt.time)
            message = {"kind": "message", "origin": origin, "data": req["data"], "time": time_}
            if req["to"] == "parent":
                # from a frame to its embedder: the window that opened it gets it (takeStep's owners)
                target, target_origin = self.frame_parent.get(sender), self.frame_opener_origin.get(sender)
                message["from"] = sender
            else:
                # from an embedder to its frame, wherever the frame runs, or to any other window
                window = self.window_called(rt, sender, req["to"])
                source = sender if req.get("window") is None else self.window_in(rt, req["window"])
                if source is None and window == req["to"]:
                    source = self.window_parent(window)    # (a sender in a shadow tree is seen as the embedder)
                target, target_origin, message = self.message_to_window(window, source, req.get("targetOrigin"), message)
            # postMessage's targetOrigin: "*", or the target's origin; else dropped (Window::PostMessage).
            # (an opaque origin, "null", is only its own window's)
            wanted = req.get("targetOrigin")
            if (target and not target.done and (wanted == "*" or (wanted == target_origin and wanted != "null"))
                    and self.move_frame_ports(rt, target, req["data"])):
                target.queue.append(message)
            return {"ok": None}
        if req["op"] == "framePort":
            ident, envelope = req["id"], req["message"]
            destination = self.frame_ports.get(ident)
            if destination:
                target, peer = destination
                if (not target.done and self.frame_ports.get(peer) == (rt, ident)
                        and self.move_frame_ports(rt, target, envelope)):
                    target.queue.append({"kind": "framePort", "id": ident, "message": envelope,
                                         "time": float(req.get("time") or rt.time)})
                    if envelope.get("c"):
                        self.forget_frame_port(ident)
                        self.forget_frame_port(peer)
            return {"ok": None}
        if req["op"] == "frameNavigate":
            # a frame's script set its embedder's location (its top as the frame runtime has it,
            # GAPS B443): the window that opened the frame navigates, as a task. The URL is resolved
            # and the referrer is the frame's document; `activated`, whether the frame's script had
            # user activation (unactivated, it is a replace while the top loads, GAPS B444).
            #
            # For a frame that this runtime embeds, only a navigation within the frame's document is made
            # here, by the frame's window, as a location change from another tab is. The answer to any other
            # is the frame's id, and the embedder loads the document (bridge.js navigateRemoteWindow).
            if req.get("to") == "parent":
                sender = req.get("frame") if req.get("frame") is not None else rt.id
                target = self.frame_parent.get(sender)
                if target and not target.done and isinstance(req.get("url"), str):
                    target.queue.append({"kind": "navigate", "from": sender, "url": req["url"],
                                         "referrer": req.get("referrer") if isinstance(req.get("referrer"), str) else "",
                                         "replace": bool(req.get("replace")), "activated": bool(req.get("activated")),
                                         "time": rt.time})
                return {"ok": None}
            url, target = req.get("url"), self.frame_host.get(req["to"])
            now = self.frame_url_now.get(req["to"]) or self.frame_url.get(req["to"])
            if not isinstance(url, str) or is_javascript_url(url) or target is None or target.done:
                return {"ok": None}
            if "#" not in url or not now or url.split("#")[0] != now.split("#")[0]:
                return {"ok": req["to"]}
            target.queue.append({**self.sent_navigation(target, {
                "kind": "windowNavigate", "to": req["to"], "origin": req["origin"], "url": url,
                "referrer": req.get("referrer") if isinstance(req.get("referrer"), str) else "",
                "replace": bool(req.get("replace")), "activated": bool(req.get("activated"))}), "time": rt.time})
            return {"ok": None}
        if req["op"] == "frameLoaded":
            fid = req.get("frame") if req.get("frame") is not None else rt.id
            self.frame_loaded.add(fid)
            if fid == rt.id:
                rt.loaded = True
            parent = self.frame_parent.get(fid)
            if parent and not parent.done:
                parent.queue.append({"kind": "load", "from": fid, "time": rt.time})
            return {"ok": None}

    def handle_rest(self, rt, req):
        if req["op"] == "navigate":
            # a refusal is only recorded; without the HTTP viewer the bridge tab keeps the document
            if self.navigate is None:
                return {"ok": None} if req.get("refused") else {"err": "navigation needs the HTTP viewer (VIEWER_HTTP); the bridge tab keeps the document (GAPS B151)"}
            return self.navigate(rt, req)
        if req["op"] == "navigateDone" and rt.id is not None:
            # (a frame's document: navigate_frame waits for it. It is not the page's)
            rt.left = {k: req[k] for k in ("controls", "state") if k in req}
            return {"ok": None}
        if req["op"] == "navigateDone":
            # the old page has unloaded: drive() switches to the new one once that is ready
            self.unloaded = True
            if self.on_left:
                self.on_left(req)
            return {"ok": None}
        if self.firefox_quit:
            return self.serve_without_firefox(rt, req)
        try:
            return self.serve(rt, req)
        except Exception:
            if not (INTERACTIVE and self.firefox_ended()):
                raise
            # the owner closed the window: the page stops at its next wait and is measured
            print(f"  interactive: Firefox quit (its window closed) at a {req['op']} request; measuring without it", flush=True)
            self.firefox_quit = self.dropped = True
            return self.serve_without_firefox(rt, req)

    def firefox_ended(self):
        """Whether the bridge Firefox's process has exited (the owner closed its last window). Called
        after a Marionette call failed: a Firefox that is shutting down gets up to 10 s to exit."""
        end = time.time() + 10
        while True:
            try:
                if not self.m.instance.runner.is_running():
                    return True
            except Exception:
                return False
            if time.time() >= end:
                return False
            time.sleep(0.2)

    def serve_without_firefox(self, rt, req):
        """A request after Firefox quit: the report, the mirror check and the API process's kinds are
        served as with a dropped tab; a mirror flush is dropped; what needs the tab gets an error."""
        if req["op"] == "mirror":
            return {"ok": None}
        if req["op"] in ("report", "mirrorCheck") or req["op"] in API_ROUTED:
            try:
                return self.serve(rt, req)
            except Exception as e:
                return {"err": repr(e)[:300]}
        return {"err": "Firefox quit: no bridge tab"}

    def turn(self):
        """Every runtime waits: the one with the earliest task or message runs one task; or, past the
        limit everywhere, all are told to finish."""
        live = [r for r in self.runtimes if not r.done and r.waiting is not None]
        if not live:
            return None
        limit = max(float(r.waiting.get("limit") or 15000) for r in live)
        best = None
        for r in live:
            t = r.next_time()
            # at equal times, the one that has waited longest (a loop of tasks at one time must not
            # keep the other runtimes from theirs)
            if t is not None and t <= limit and (best is None or (t, r.since) < (best[0], best[1].since)):
                best = (t, r)
        if best is None or self.finishing:
            self.finishing = True
            for r in live:
                r.waiting = None
                r.reply({"ok": {"finish": True}})
            return "finish"
        t, r = best
        messages, r.queue = r.queue, []
        r.waiting, r.time = None, t
        r.turns += 1
        r.reply({"ok": {"go": True, "messages": messages}})
        return r

    def drive(self, t0):
        """Serve the page's runtime, and its frames' once it has opened any, until the page exits."""
        active = self.page
        if self.viewer:
            threading.Thread(target=self.watch_stop, name="stop-watch", daemon=True).start()
        while True:
            if not INTERACTIVE and not self.viewer and time.time() - t0 > WALL_LIMIT:
                for r in self.runtimes:
                    if r.proc and not r.done:
                        r.proc.kill()
                return
            # (again if the new page's startup navigation has unloaded it already)
            while self.unloaded and self.pending_page is not None and active is self.page:
                active = self.switch_page()
            if active.done:
                return
            line = active.proc.stdout.readline()
            if not line:
                active.done = True
                self.close_runtime_ports(active)
                if active is self.page and self.pending_page is not None:
                    # the old page ended while unloading: the navigation commits all the same
                    active = self.switch_page()
                    continue
                if active is self.page:
                    return
                # the frames it ran that had not loaded no longer block their embedders' loads (Gecko
                # unblocks the owner document when a frame's load ends in any way)
                for fid, _ in active.frames:
                    parent = self.frame_parent.get(fid)
                    if fid not in self.frame_loaded and parent and not parent.done:
                        parent.queue.append({"kind": "gone", "from": fid, "time": active.time})
                # a frame runtime ended: the turn goes on among those left (the page waits for one)
                nxt = self.turn() if not self.finishing else "finish"
                active = (self.next_after_finish() or self.page) if nxt in (None, "finish") else nxt
                continue
            req = self.read_request(active, line)
            if req["op"] == "wait":
                reply = self.wait(req)
                if self.checkpoint_retired:
                    return
                active.reply(reply)
                continue
            if req["op"] == "step":
                active.steps += 1
                active.waiting = req
                self.seq += 1
                active.since = self.seq
                if self.ckpt is not None and not self.finishing:
                    self.checkpoint_steps()
                if self.checkpoint_retired:
                    return
                if self.finishing:
                    active.waiting = None
                    active.reply({"ok": {"finish": True}})
                    continue
                nxt = self.turn()
                if nxt == "finish":
                    # each one runs to its report: the frames first, the page last
                    active = self.next_after_finish() or self.page
                elif nxt is not None:
                    active = nxt
                continue
            with self.mlock:
                reply = self.handle(active, req)
            try:
                active.reply(reply)
            except BrokenPipeError:
                if not active.killed and not active.ended_unloading:
                    raise
                continue  # (the stop watch killed it, or it ended as it unloaded: its output ends next)

    def take_input(self):
        """The owner's input caught in the bridge tab since the last call (INPUT_CAPTURE)."""
        try:
            # the queue is the top window's: a frame's bridge op leaves Marionette in its <iframe>
            # (use()), where a read finds no queue; on Gmail and Docs the in-page frames' ops kept the
            # reads there for seconds after the tab's reselect (task 40579)
            self.use(self.page)
            t_take = time.time()
            events = self.m.execute_script(INPUT_TAKE, sandbox="mirror", new_sandbox=False)
            if os.environ.get("LOCK_TRACE") == "1" and (self.leaving or self.hidden or self.hidden_override is not None):
                takes = self.input.setdefault("takes_watched", [])
                if len(takes) < 20000:
                    takes.append((round(t_take, 3), round((time.time() - t_take) * 1000), len(events), self.context))
        except Exception as e:
            self.input["errors"] += 1
            self.input["last_error"] = repr(e)[:300]
            if self.leaving or self.hidden or self.hidden_override is not None:
                errs = self.input.setdefault("errors_watched", [])
                if len(errs) < 200:
                    errs.append({"t": round(time.time(), 3), "error": repr(e)[:160]})
            return []
        # the tab hidden or shown (INPUT_CAPTURE's visibilitychange): the wait's `hidden`, not an event
        for ev in events:
            if ev["type"] == "visibilitychange":
                self.hidden = ev["hidden"]
                self.input.setdefault("visibility", []).append({"hidden": ev["hidden"], "at": ev.get("at"), "taken": round(time.time() * 1000)})
        events = [ev for ev in events if ev["type"] != "visibilitychange"]
        # the media elements' events and answers: the wait's `media`, not input
        media = [ev for ev in events if ev["type"] == "media"]
        if media:
            self.media += media
            by = self.input.setdefault("media", {})
            for ev in media:
                key = ev["k"] + (" " + ev["ev"] if ev.get("ev") else "")
                by[key] = by.get(key, 0) + 1
                # the first appends' and removes' ends, and every one that failed
                if ev["k"] == "sb" and (ev.get("error") or len(self.input.setdefault("media_sb", [])) < 12):
                    if len(self.input.setdefault("media_sb", [])) < 40:
                        self.input["media_sb"].append({k: ev.get(k) for k in ("sb", "n", "buffered", "dur", "error")})
            events = [ev for ev in events if ev["type"] != "media"]
        self.input["events"] += len(events)
        for ev in events:
            self.input["by_type"][ev["type"]] = self.input["by_type"].get(ev["type"], 0) + 1
            # the owner's clicks and Enter keys, with the tab's time: click_times() measures when the
            # tab showed what each did
            if ev["type"] == "click" or (ev["type"] == "keydown" and ev["fields"].get("key") == "Enter"):
                self.input.setdefault("acts", []).append({"type": ev["type"], "at": ev.get("at"), "taken": round(time.time() * 1000)})
        return events

    def wait(self, req):
        """An interactive page waits (realsite --interactive): answer with the owner's input as soon
        as the tab has some (looked for every 30 ms), else when the page's next timer is due, or
        within 250 ms to look for a stop: the bridge tab closed, or INTERACTIVE_S seconds since the
        page first went idle. A busy page's wait (`busy`) is answered at once with what input there
        is. The first wait starts catching input in the tab, and does INPUT_ACTIONS there.

        With REAL_FRAMES the answer carries the messages of the frame runtimes (which run beside the
        page), and a stop waits until they have stopped and sent their reports. With BACKGROUND the
        first wait starts the background driver, whose control records, cleanup and pageout go to
        the page with the next answer, and which says when to stop. Marionette is used under mlock,
        never while the wait sleeps."""
        if self.viewer:
            return self.wait_of(self.page, req)
        # (task 5f15f) a checkpoint under way: the page saves now, or is held here until all have
        turn = self.checkpoint_turn(self.page)
        if turn is not None:
            return turn
        if self.leaving or self.hidden or self.hidden_override is not None:
            # the page's waits while the tab is hidden or being shown (LOCK_TRACE, task 40579)
            waits = self.input.setdefault("waits_watched", [])
            if os.environ.get("LOCK_TRACE") == "1" and len(waits) < 20000:
                waits.append(round(time.time(), 3))
        if self.idle_since is None:
            self.idle_since = time.time()
            with self.mlock:
                self.bridge_handle = self.m.current_window_handle
                print(f"  interactive: {self.name} loaded; close its tab to measure it and stop", flush=True)
                try:
                    self.m.execute_script(INPUT_CAPTURE, sandbox="mirror", new_sandbox=False)
                except Exception as e:
                    self.input["errors"] += 1
                    self.input["last_error"] = repr(e)[:300]
            if INPUT_ACTIONS:
                import input_actions
                self.actions = input_actions.Steps(json.load(open(INPUT_ACTIONS)), self.on_mark)
            if BACKGROUND:
                import background_driver
                self.background = background_driver.Driver(self)
                self.background.start()
        if self.firefox_quit:
            return self.stop_reply()
        if self.actions and not self.actions.finished():
            with self.mlock:
                try:
                    self.actions.advance(self.m)
                except Exception as e:
                    self.actions.failed = repr(e)[:300]
            self.input["actions"] = {"done": self.actions.done, "of": len(self.actions.steps), "failed": self.actions.failed}
        if req.get("busy") and time.time() - self.stop_checked < 0.25:
            with self.mlock:
                events = self.take_input()
            return {"ok": self.answer(events)}
        self.stop_checked = time.time()
        stop = (INTERACTIVE_S is not None and time.time() - self.idle_since > INTERACTIVE_S) or bool(self.background and self.background.finished)
        events = []
        if not stop:
            with self.mlock:
                stop = not self.bridge_open()
        if not stop:
            due = 0.25 if req.get("until") is None else (req["until"] - req["now"]) / 1000
            end = time.time() + min(max(0.0, due), 0.25)
            while True:
                with self.mlock:
                    events = self.take_input()
                if events or self.media or self.page_events or (REAL_FRAMES and self.page.queue) or self.flags.get(id(self.page)) or time.time() >= end:
                    break
                if self.checkpoint_due(self.page):
                    break
                time.sleep(min(0.03, max(0.0, end - time.time())))
        if stop:
            return self.stop_reply()
        if self.checkpoint_due(self.page):
            # (asked while it waited: it saves first; the input taken goes with the next answer)
            with self.serving:
                self.page_events = events + self.page_events
            return self.checkpoint_turn(self.page)
        if os.environ.get("INTERACTIVE_DEBUG"):
            print(f"  wait {req} stop={stop} dropped={self.dropped}", flush=True)
        return {"ok": self.answer(events)}

    def answer(self, events):
        """A wait's answer to the page: the tab's input and visibility, the tab's media events, and
        (REAL_FRAMES, BACKGROUND) the frame runtimes' messages and the driver's records and asks."""
        with self.serving:
            events = events + self.page_events
            self.page_events = []
        out = {"events": events, "hidden": self.tab_hidden(), "media": self.take_media()}
        out.update(self.flags.pop(id(self.page), {}))
        # (without REAL_FRAMES the frame runtimes stay at their first step, and the page's wait has
        # never carried their messages)
        if REAL_FRAMES and self.page.queue:
            out["messages"] = self.take_messages(self.page)
        return out

    def stop_reply(self):
        """The page's stop: with REAL_FRAMES, the frame runtimes stop first and send their reports
        (up to 120 s); then back to the bridge tab, where the page's report is served."""
        if REAL_FRAMES:
            self.stopping = True
            end = time.time() + 120
            while time.time() < end and any(not r.done for r in self.runtimes[1:]):
                time.sleep(0.1)
        if not self.firefox_quit:
            with self.mlock:
                if not self.dropped and self.bridge_open():
                    # the report's requests are served there
                    try:
                        self.m.switch_to_window(self.bridge_handle)
                        self.context = None
                    except Exception:
                        self.bridge_open()
        return {"ok": {"stop": True}}

    def bridge_open(self):
        """Whether the bridge tab is still open; if not, it counts as dropped, and when Firefox has quit
        with the owner's window, as quit too (the report needs no tab)."""
        try:
            if self.bridge_handle in self.m.window_handles:
                return True
        except Exception:
            self.firefox_quit = self.firefox_ended()
        self.dropped = True
        return False

    def take_media(self):
        media, self.media = self.media, []
        return media

    def on_mark(self, label):
        """An INPUT_ACTIONS mark: the page runtime's unique memory and CPU time, the bridge Firefox's
        memory (proc_uss), and a screenshot of the tab as realsites-mini/<label>-mirror.png."""
        import proc_uss
        pid = self.page.proc.pid
        mark = {"t": round(time.time() - self.idle_since, 1), "runtime_uss": proc_uss.uss_mb(pid), "runtime_cpu_s": proc_uss.cpu_s(pid),
                "firefox": proc_uss.firefox_mb(self.m.process_id), "url": self.m.get_url()}
        self.input.setdefault("marks", {})[label] = mark
        # the tab's media elements then (task 753cc): each one's copy id, whether it is in the document,
        # and its state
        try:
            mark["media"] = self.m.execute_script(MEDIA_MARK, sandbox="mirror", new_sandbox=False)
        except Exception as e:
            mark["media"] = repr(e)[:200]
        try:
            shoot(self.m, os.path.join(OUT_DIR, f"{label}-mirror.png"))
        except Exception as e:
            mark["shot_error"] = repr(e)[:200]
        print(f"  mark {label}: {mark}", flush=True)

    def close(self):
        """End the frame runtimes still running when the page's is done: one left alive would share
        the binaries' pages with the next site's runtime and lower its unique memory."""
        with self.serving:
            self.closing = True
        for r in self.runtimes[1:]:
            if r.proc and r.proc.poll() is None:
                r.proc.kill()
                r.proc.wait()
            r.done = True
        for thread in self.threads:
            thread.join(timeout=5)
        if self.closes is not None:
            self.closes.put(None)
            self.closes_thread.join(timeout=5)
        for r in self.runtimes[1:]:
            # its request list: the script ends with os._exit, which would leave it unwritten
            r.close()

    def next_after_finish(self):
        for r in self.runtimes[1:]:
            if not r.done:
                return r
        return None

    def frame_reports(self):
        """One entry per frame runtime (a process: its site's frames), and the frames Firefox refused."""
        out = [{"id": r.id, "url": r.url, "origin": r.origin, "site": r.site, "frames": [u for _, u in r.frames],
                "steps": r.steps, "turns": r.turns, **({"report": r.report} if r.report else {"error": r.error or "no report"})}
               for r in self.runtimes[1:]]
        return out + [{"url": u, "error": "not loaded by Firefox: its frame in the bridge tab stayed at about:blank"} for u in self.refused]

    def loop_stats(self):
        """The merged loop: steps and turns of the page's runtime, and whether it ended by finishing."""
        return {"page_steps": self.page.steps, "page_turns": self.page.turns, "finished": self.finishing}


def start_realsite(args, log, env=None, pass_fds=()):
    """realsite with `args`, its stderr to `log`: here, or on the phone (MRT_ADB). `pass_fds`: kept
    open in it (held_document_ready's pipe)."""
    if PHONE:
        extra = {k: v for k, v in (env or {}).items() if k.startswith("MRT_") and k not in os.environ}
        # MRT_PAGEOUT for the page's runtime only (env given): a frame's runtime ends before the page's report
        extra.update({k: v for k, v in os.environ.items() if k.startswith("MRT_") and k != "MRT_ADB" and (env or k != "MRT_PAGEOUT")})
        extra.pop("MRT_DIRECT_FETCH", None)
        return mrt_phone.popen(args, log, extra)
    if DIRECT_FETCH or "MRT_DIRECT_FETCH" in os.environ:
        env = dict(os.environ if env is None else env, MRT_DIRECT_FETCH="1" if DIRECT_FETCH else "0")
    if DIRECT_WEBGL or "MRT_DIRECT_WEBGL" in os.environ:
        env = dict(os.environ if env is None else env, MRT_DIRECT_WEBGL="1" if DIRECT_WEBGL else "0")
    if DIRECT_COOKIE or "MRT_DIRECT_COOKIE" in os.environ:
        env = dict(os.environ if env is None else env, MRT_DIRECT_COOKIE="1" if DIRECT_COOKIE else "0")
    if DIRECT_CRYPTO or "MRT_DIRECT_CRYPTO" in os.environ:
        env = dict(os.environ if env is None else env, MRT_DIRECT_CRYPTO="1" if DIRECT_CRYPTO else "0")
    if DIRECT_WS or "MRT_DIRECT_WS" in os.environ:
        env = dict(os.environ if env is None else env, MRT_DIRECT_WS="1" if DIRECT_WS else "0")
    if DIRECT_STORAGE or "MRT_DIRECT_STORAGE" in os.environ:
        env = dict(os.environ if env is None else env, MRT_DIRECT_STORAGE="1" if DIRECT_STORAGE else "0")
    if DIRECT_IDB or "MRT_DIRECT_IDB" in os.environ:
        env = dict(os.environ if env is None else env, MRT_DIRECT_IDB="1" if DIRECT_IDB else "0")
    if DIRECT_PERMISSIONS or "MRT_DIRECT_PERMISSIONS" in os.environ:
        env = dict(os.environ if env is None else env, MRT_DIRECT_PERMISSIONS="1" if DIRECT_PERMISSIONS else "0")
    if DIRECT_ENV or "MRT_DIRECT_ENV" in os.environ:
        env = dict(os.environ if env is None else env, MRT_DIRECT_ENV="1" if DIRECT_ENV else "0")
    return subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, text=True, bufsize=1, env=env, pass_fds=pass_fds)


def run(name, url, app=None):
    """One site's run. `app`: runtime control's Application (VIEWER_CONTROL), which owns the viewer
    listener; the runtime is served through it and the listener stays when the run ends."""
    os.makedirs(OUT_DIR, exist_ok=True)
    proxy = replay.start(name, "mini")
    m = api = viewer_service = frames = None
    proc = None
    if PHONE:
        m = mrt_phone.bridge(proxy)
    elif not NO_FIREFOX:
        # MARIONETTE_PORT: another port than 2828, for a run beside another harness's Firefox
        m = Marionette(bin=BIN, prefs={**PREFS, **(proxy.prefs if proxy else {})}, profile=PROFILE, port=int(os.environ.get("MARIONETTE_PORT", "2828")))
        m.start_session(proxy.capabilities if proxy else None)
    t0 = time.time()
    try:
        if m is not None:
            m.set_context("content")
            if not PHONE:
                m.set_window_rect(width=VIEW_W + 40, height=VIEW_H + 120)
            m.timeout.page_load = 120
            set_script_timeout(m, SCRIPT_TIMEOUT_S)
        # one visit with JS on first, as a user's: it passes bot checks that need script (Amazon's
        # interstitial reloads the page after a JS challenge) and sets their cookies. Not in replay:
        # the recording already passed them, and the visit would use up recorded answers. Not for a test
        # page (START_AT_URL): its scripts would leave databases, storage and cookies in this profile
        # before the runtime runs them
        # the bridge tab goes to where that visit ended: a bot check's page (Reddit's JS challenge,
        # served at the site's URL with CSP default-src 'none') refuses the bridge's fetches, and with
        # JS off it never moves on to the real page. In replay, where Firefox's recorded run ended
        page_url = url
        if not NO_FIREFOX and replay.MODE != "replay" and not START_AT_URL:
            m.navigate(url)
            time.sleep(10)
            page_url = m.get_url()
        elif replay.MODE == "replay":
            recorded = os.path.join(HERE, "firefox_realsites_replay.json")
            if os.path.exists(recorded):
                page_url = json.load(open(recorded)).get(name, {}).get("final_url") or url
        reference = None
        if RENDER:
            if replay.MODE == "replay" or START_AT_URL:
                m.navigate(url)
                time.sleep(10)
            # the real page as Firefox renders it, at the top, for the comparison with the mini DOM
            m.execute_script("window.scrollTo(0, 0)")
            time.sleep(1)
            shoot(m, os.path.join(OUT_DIR, name + "-firefox.png"))
            shoot(m, os.path.join(OUT_DIR, name + "-firefox-full.png"), full=True)
            reference = {"height": m.execute_script("return document.documentElement.scrollHeight"),
                         "elements": m.execute_script("return document.querySelectorAll('*').length")}
        def setup_tab(url=page_url, lean=BRIDGE_LEAN):
            """The bridge tab: the selected tab, JS off, on the page's URL or the lean bridge's; its URL."""
            m.navigate("about:blank")
            chrome(m, mrt_phone.JS_OFF if PHONE else JS_OFF)
            if lean:
                # never the page itself: a small document of its origin, from which the document is fetched
                from urllib.parse import urlsplit
                u = urlsplit(url)
                m.navigate(f"{u.scheme}://{u.netloc}/__mrt_lean_bridge__")
                time.sleep(2)
                return url
            m.navigate(url)
            time.sleep(5)
            return m.get_url()
        if TABLESS:
            # no bridge tab: Marionette's blank one stays as it is until a request needs the tab
            if m is not None:
                m.navigate("about:blank")
            final, js_off = page_url, None
        else:
            final = setup_tab()
            # with JS off, <noscript> content is parsed as elements: proof that the site's code did not run
            js_off = m.execute_script("const n = document.querySelector('noscript'); return n ? n.children.length > 0 : null;", sandbox="bridge")
        # env from the API process: its recording of this Firefox, made from the bridge tab on the page
        # the first time (TABLESS: a tab opened for that, and closed)
        env_path = standalone_env_file() if NO_FIREFOX else env_file(m, proxy is not None) if "env" in API_ROUTED else None

        def record_page_env():
            if NO_FIREFOX:
                raise ValueError(f"NO_FIREFOX=1: {env_path} has no environment for this document's secure/isolated context")
            if TABLESS:
                setup_tab(final)
            try:
                return record_env(m, env_path, top=True)
            finally:
                if TABLESS:
                    m.navigate("about:blank")
        if env_path and not load_env(env_path)["entries"]:
            record_page_env()
        recorded = next(iter(load_env(env_path)["entries"].values())) if NO_FIREFOX or env_path else None
        api = ApiProcesses(name, api_net_env(m, proxy, recorded) if "fetch" in API_ROUTED else None)
        if env_path:
            api.net_env["API_ENV"] = env_path
        # a URL's site: Firefox's (Services.eTLD), or with env in the API process the public suffix
        # list's, as mrt-api has it (a run without a tab has no Firefox to ask)
        site_of = psl_site if "env" in API_ROUTED else (lambda u: firefox_site(m, u))
        # from the server (or the replay proxy), not the HTTP cache: the bridge tab's own load cached
        # it, and a bridge case changed since would be read as it was
        doc_req = {"op": "fetch", "url": final, "method": "GET", "cache": "reload", "bytes": True, "headers": [["accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"]], "body": None}
        if "fetch" in API_ROUTED:
            # the API process fetches the document too, so its Set-Cookie lands in the page's jar: as the
            # tab's fetch did, from the tab's document (its origin and URL; with no tab, the page's own)
            if TABLESS:
                tab_origin, tab_url = document_global(final, [])[0], final
            else:
                tab_origin, tab_url = m.execute_script("return [window.origin, document.URL];", sandbox="bridge")
            doc_site = site_of(final) or tab_origin
            if TABLESS:
                # (task 59fba) no tab loaded it: the page's first document is a load the browser starts,
                # as a typed URL is (document/navigate, Sec-Fetch-Site none, Sec-Fetch-User, no
                # Referer). Google Accounts answers a non-navigation fetch of ServiceLogin with 401.
                # (The script-source fallback below is sent the same way: a navigation already follows
                # redirects across origins, and a script source's no-cors mode would undo it.)
                doc_fetch = lambda r: fetch_reply(api.call(doc_site, doc_site, dict(
                    {k: v for k, v in r.items() if k != "script"}, navigate=True, browser=True, user=True, origin="null", referrer="")))
            else:
                doc_fetch = lambda r: fetch_reply(api.call(doc_site, doc_site, dict(r, origin=tab_origin, referrer=tab_url)))
        else:
            doc_fetch = lambda r: op(m, r)
        if CHECKPOINT_MANIFEST is not None:
            # (task 64af4) the page is made from its image: its document is not fetched again; what the
            # driver reads of its response (URL, headers) is the manifest's
            doc = {"ok": dict(CHECKPOINT_MANIFEST["page"]["doc"], body="")}
        elif WINDOW is not None:
            # a new window's first document: a navigation request from its opener (method, body,
            # referrer and policy, Sec-Fetch-Site from the initiator, Sec-Fetch-User), as a navigation's
            # destination is fetched (load_destination)
            nav_req = {"op": "fetch", "navigate": True, "url": final, "method": WINDOW.get("method") or "GET",
                       "headers": [["content-type", WINDOW["contentType"]]] if WINDOW.get("contentType") else [],
                       "body": WINDOW.get("body"), "bodyBase64": WINDOW.get("bodyBase64"), "origin": WINDOW.get("origin") or "null", "referrer": WINDOW.get("referrer") or "",
                       "referrerPolicy": WINDOW.get("referrerPolicy") or "", "metaReferrer": WINDOW.get("metaReferrer") or "",
                       "initiatorSite": WINDOW.get("initiatorSite"), "user": bool(WINDOW.get("user")), "cache": "default", "bytes": True}
            if WINDOW.get("doc"):
                nav_req["doc"] = WINDOW["doc"]
            if DIRECT_DOCUMENT:
                nav_req["hold"] = True
            doc = document_bytes(fetch_reply(api.call(doc_site, doc_site, nav_req)))
            why = doc.get("err")
            if "ok" in doc:
                got_headers = {k.lower(): v for k, v in doc["ok"].get("headers") or []}
                kind_of = got_headers.get("content-type", "").split(";")[0].strip().lower()
                if doc["ok"].get("status") in (204, 205):
                    why = f"HTTP {doc['ok']['status']}: no content"
                elif "attachment" in got_headers.get("content-disposition", "").lower():
                    why = "a download (Content-Disposition: attachment)"
                elif kind_of and kind_of not in ("text/html", "application/xhtml+xml"):
                    why = f"a {kind_of} document, which the runtime does not show"
            if why:
                return {"url": url, "error": "document: " + why}
        else:
            opening = app.opening_document(api.interrupt) if VIEWER_MCP_STDIO else contextlib.nullcontext()
            # (MRT_DIRECT_DOCUMENT, task 4df38: the bytes stay in the API process for the runtime)
            held = {"hold": True} if DIRECT_DOCUMENT else {}
            with opening:
                doc = document_bytes(doc_fetch(dict(doc_req, **held)))
                if "err" in doc:
                    # Docs' recording first answers its document with a redirect to the login page and back, which
                    # a fetch of the page's origin cannot follow across origins (task 6da8; a profile without the
                    # login cookies, as Fenix's fresh one, gets it): fetched as a script source is, from the chrome side
                    doc = doc_fetch({"op": "fetch", "url": final, "method": "GET", "headers": [], "body": None, "script": True, **held})
        if "err" in doc:
            return {"url": url, "error": "document: " + doc["err"]}
        if doc["ok"].get("held"):
            # (the policy scans read the document's head, which is all the reply carries)
            doc["ok"]["body"] = doc["ok"].get("head") or ""
        html_file = os.path.join(OUT_DIR, name + ".html")
        doc_env = {}
        if doc["ok"].get("held"):
            doc_args, why = held_document_args(api, doc_site, doc["ok"], doc_env, 1)
            if why:
                return {"url": url, "error": "document: " + why}
        else:
            doc_args = write_document(html_file, doc["ok"])
        log_path = os.path.join(OUT_DIR, name + ".log")
        log = open(log_path, "w")
        # REALSITE_WRAP: a command to run realsite under, e.g. "heaptrack -o FILE" (with
        # MRT_EXIT_AFTER_REPORT=1, its leak list is what the page held when measured)
        # the page's global is made from Firefox's own answers for the page (mrt_js_new); with no tab,
        # from its document's URL and response, as Firefox makes them
        if TABLESS:
            origin, secure, isolated = document_global(document_url(doc["ok"]["url"], final), doc["ok"].get("headers"))
        else:
            origin, secure, isolated = m.execute_script("return [window.origin, window.isSecureContext, window.crossOriginIsolated];", sandbox="bridge")
        if env_path and env_key(secure, isolated) not in load_env(env_path)["entries"]:
            record_page_env()
        global_args = ["--origin", origin, "--secure-context", str(int(bool(secure))), "--cross-origin-isolated", str(int(bool(isolated)))]
        # lay out at the bridge tab's viewport, which is Firefox's for the page (GAPS B28); with no tab,
        # the recorded tab's
        if TABLESS:
            view_w, view_h = load_env(env_path)["viewport"]
            if app is not None and app.open_viewport:
                view_w, view_h = app.open_viewport
        else:
            view_w, view_h = m.execute_script("return [window.innerWidth, window.innerHeight];", sandbox="bridge")
        # VIEWPORTS: Firefox's layout viewport for the page instead (task 32794), given before the runtime
        # starts, so before the page is parsed or laid out; its innerWidth/innerHeight are set in env below
        bridge_viewport = [view_w, view_h]
        forced_viewport, forced_inner, viewport_source = viewport_override(name)
        if forced_viewport:
            view_w, view_h = forced_viewport
        global_args += ["--viewport", str(view_w), str(view_h)]
        # the response's bytes (realsite --bytes decodes them, B282) and type: an XML MIME type makes an
        # XML document (realsite --content-type)
        global_args += doc_args
        args = shlex.split(os.environ.get("REALSITE_WRAP", "")) + [REALSITE, html_file, document_url(doc["ok"]["url"], final)] + global_args + shlex.split(os.environ.get("REALSITE_ARGS", "")) + (["--render"] if RENDER else []) + (["--interactive"] if INTERACTIVE or VIEWER_HTTP else [])
        # (task 64af4) persistent checkpoints: the page's partition is its site, as its own top-level site
        page_partition = f"{site_of(origin) or origin}^{site_of(origin) or origin}"
        args += checkpoint_args(page_partition, CHECKPOINT_MANIFEST["page"]["image"] if CHECKPOINT_MANIFEST else None)
        dom_file = os.path.join(OUT_DIR, name + ".dom")
        # the runtime's console, next to Firefox's from firefox_realsites.py (GAPS B20; not in git)
        os.makedirs(CONSOLE_DIR, exist_ok=True)
        env = dict(os.environ, MRT_DUMP_CONSOLE=os.path.join(CONSOLE_DIR, name + "-mini" + ("-" + os.path.basename(os.path.normpath(os.environ["MINI_DIR"])) if os.environ.get("MINI_DIR") else "") + ".json"))
        if HEAP_SCAN:
            env["MRT_DUMP_DOM"] = dom_file
        fetches = open(os.path.join(OUT_DIR, name + "-requests.jsonl"), "w")
        page = Runtime(None, None, origin, fetches, None)
        page.viewport = [view_w, view_h]
        if CHECKPOINT_MANIFEST is not None:
            # (task 64af4) its ports keep their ids, which carry its scope
            page.port_scope = CHECKPOINT_MANIFEST["page"]["portScope"]
        # the Trusted Types directives of its CSP: the tab's (env) or its document's, read here
        page.csp = trusted_types_of(csp_policies(doc["ok"].get("headers"), doc["ok"]["body"], document_url(doc["ok"]["url"], final)))
        page.doc = doc_policies(doc["ok"].get("headers"), doc["ok"]["body"], document_url(doc["ok"]["url"], final))
        # (a restored page's are in its image)
        page.facts = document_facts(doc["ok"]) if CHECKPOINT_MANIFEST is None else None
        if WINDOW is not None:
            # (its referrer, a one-entry history, its opener's sessionStorage if of its origin, its name)
            kept = WINDOW.get("sessionStorage") or {}
            page.navigation = {"referrer": doc["ok"].get("referrer") or "", "type": 0,
                               "history": {"entries": [document_url(doc["ok"]["url"], final)], "index": 0},
                               "sessionStorage": {"origin": origin, "items": (kept.get("items") or []) if kept.get("origin") == origin else []},
                               "auxiliary": True, "opener": bool(WINDOW.get("opener")), "name": WINDOW.get("name") or ""}
        # (its site as api_site(page) finds it, and the first bridge generation, Frames.gen)
        env_grant(env, api, site_of(origin) or origin, site_of(origin) or origin, page, 1)
        ready = None
        if doc_env:
            # (task 4df38) the runtime says on this pipe when it has taken its held document
            ready, ready_w = os.pipe()
            env.update(doc_env, MRT_DOCUMENT_READY_FD=str(ready_w))
        started_at = time.time()
        try:
            proc = start_realsite(args, log, env, pass_fds=(ready_w,) if ready is not None else ())
        except OSError:
            if ready is not None:
                os.close(ready)
                os.close(ready_w)
            raise
        if ready is not None:
            os.close(ready_w)
            why = held_document_ready(proc, ready, log_path)
            if why:
                # as a failed document fetch: no viewer, no runtime left
                log.close()
                fetches.close()
                api.close()
                return {"url": url, "error": "document: " + why}
        page.proc = proc
        heap = bridge_mem = api_mem = None
        tab_ops = {}            # op kind -> [calls, ms]: the requests the bridge tab served (Marionette round trips)
        # IndexedDB calls by kind (task 80d08): [calls, round trip ms, Firefox's ms, pending replies]
        idb_calls = {}
        idb_log = []            # IDB_LOG=1: every IndexedDB call in order, the first 20,000
        ws_calls = {}           # WebSocket calls by kind: [calls, round trip ms] (task 80d08)
        slow_ops = []           # tab ops over SLOW_OP_MS (task 3ed91)
        at_bound = {}           # hidden-tab ops that timed out, answered as at their bound (task 3ed91)
        pageout = {}
        report, requests, rendered = None, {}, None
        mirrored = {"flushes": 0, "ops": 0, "errors": 0}
        page.log_path = log_path
        page.started_at = started_at
        frames = Frames(m, name, page, global_args, page_url=document_url(doc["ok"]["url"], final))
        frames.site_of = site_of
        # (task 64af4) what a checkpoint's manifest records of the page
        page.url = document_url(doc["ok"]["url"], final)
        page.site = page.site or site_of(origin) or origin
        page.ckpt_partition = page_partition
        page.secure, page.isolated = bool(secure), bool(isolated)
        frames.page_doc = {"url": doc["ok"]["url"], "status": doc["ok"].get("status", 200), "headers": doc["ok"].get("headers") or []}
        if VIEWER_HTTP:
            import http_viewer
            frames.viewer = http_viewer.Viewer(name, document_url(doc["ok"]["url"], final), [view_w, view_h],
                                               tools_keep_visible=os.environ.get("VIEWER_MCP_KEEP_VISIBLE") == "1",
                                               media_cache=os.path.join(VIEWER_STORE, "media-types.json") if VIEWER_STORE else None,
                                               **({"gl_max_batches": int(os.environ["VIEWER_GL_MAX_BATCHES"])} if os.environ.get("VIEWER_GL_MAX_BATCHES") else {}))
            frames.viewer.runtime_pid = proc.pid
            if app is not None:
                app.runtime_started(frames.viewer, frames)
            else:
                if os.environ.get("VIEWER_FRONTEND") == "asgi":
                    import viewer_asgi
                    viewer_service = viewer_asgi.Service(VIEWER_HTTP, frames.viewer).start()
                else:
                    viewer_service = http_viewer.Service(VIEWER_HTTP, frames.viewer).start()
            if "fetch" in API_ROUTED:
                # the page's media resources, and the images its copy could not load itself, as its
                # origin and jar get them (GAPS B172, B229)
                def pipe_media(entry, rng):
                    t = time.perf_counter()
                    reply = fetch_reply(media_job(api, entry, rng))
                    if os.environ.get("MRT_MEDIA_TRACE"):
                        ok = reply.get("ok") if isinstance(reply.get("ok"), dict) else {}
                        print(f"media-trace pipe {entry.get('kind')} {rng} {ok.get('status')} {(time.perf_counter() - t) * 1000:.2f} ms", file=sys.stderr, flush=True)
                    return reply
                frames.viewer.media_fetch = pipe_media
                if DIRECT_MEDIA:
                    # (task 2b7f7) each /media/ response's loads over a connection of its own
                    frames.viewer.media_loader = lambda entry: DirectMediaLoad(lambda: api, pipe_media, entry, frames.viewer.stats)
            if app is None:
                print(f"VIEWER_URL {viewer_service.url}", flush=True)
            if OPENER_LINK is not None:
                OPENER_LINK.send({"kind": "ready", "viewer": viewer_service.url, "url": frames.viewer.page_url, "pid": proc.pid})
        if TABLESS:
            frames.dropped = frames.tabless = True
        sites = {}
        environment_errors = []
        if "fetch" in API_ROUTED:
            # a frame's document from the API process too: as the tab fetched it, from the frame's own
            # document there (its origin and URL), in the frame site's partition under the page's
            def frame_doc(req):
                origin, url = m.execute_script("return [window.origin, document.URL];", sandbox="bridge")
                # (GAPS B462) a link's or form's: a navigation from the window it was made in
                submission = {"navigate": True, "frame": True, **req["initiator"]} if req.get("initiator") else {}
                return fetch_reply(api.call(frames.site(req["url"]) or origin, doc_site, {**req, "origin": origin, "referrer": url, **submission}))
            frames.doc_fetch = frame_doc

        def standalone_request(rt, req, embedder=None):
            """The request for a frame's document without Firefox (B201, task d0ea9): a navigation of
            the frame (destination iframe), from the window `rt`: the embedder, unless the frame
            navigates itself and `embedder` is another runtime."""
            fetch_req = {"op": "fetch", "navigate": True, "frame": True, "url": req["url"], **frame_submission(req), "bytes": True,
                         "origin": req.get("origin") or rt.origin, "referrer": req.get("referrer") or rt.url or "",
                         "referrerPolicy": req.get("referrerPolicy") or "", "metaReferrer": req.get("metaReferrer") or "",
                         "initiatorSite": api_site(rt), "cache": "reload" if req.get("cache") == "reload" else "default", "user": bool(req.get("user")),
                         "underOtherSite": frames.under_other_site(embedder or rt), **(req.get("initiator") or {})}
            if rt.doc:
                fetch_req["doc"] = rt.doc
            return fetch_req

        def standalone_answer(rt, fetch_req, reply):
            """The document of the API process's reply to standalone_request, or an error."""
            reply = document_bytes(fetch_reply(reply))
            log_fetch(rt, fetch_req, reply)
            if "err" in reply:
                return reply
            if reply["ok"].get("status") in (204, 205):
                # (No Content, Reset Content: the frame keeps the document it has, as in Firefox)
                return {"err": f"HTTP {reply['ok']['status']}: no content", "noContent": True}
            kind = {k.lower(): v for k, v in reply["ok"].get("headers") or []}.get("content-type", "").split(";")[0].strip().lower()
            if kind and kind not in ("text/html", "application/xhtml+xml"):
                return {"err": f"a {kind} document, which the runtime does not show in a frame"}
            return reply

        def standalone_doc(rt, req, frame_site, embedder=None):
            """A frame's document without Firefox, waited for, in the frame site's partition under the
            page's top-level site; `frame_site` None for a window of `rt`'s own site. `embedder`: as for
            standalone_request."""
            fetch_req = standalone_request(rt, req, embedder)
            # (a job, B367: a sync frame's redirects can take seconds, and the site's other runtimes,
            # the page among them, must not wait for them)
            return standalone_answer(rt, fetch_req, api_job(api_of(rt), frame_site or api_site(rt), top_of(rt), fetch_req))

        def document_job(rt, fetch_req, call, ident=None):
            """One call (start, poll or cancel) of the job for a document of `rt`'s own site (context_job)."""
            # (the job's owner: its site and top, and its origin)
            req = dict(fetch_req, call="start") if call == "start" else {"op": "fetch", "call": call, "id": ident, "origin": fetch_req["origin"]}
            return api_of(rt).call(api_site(rt), top_of(rt), req)
        frames.standalone_doc = standalone_doc
        frames.standalone_request, frames.standalone_answer, frames.document_job = standalone_request, standalone_answer, document_job

        def serve_env(rt, req):
            """env from the API process (its recording, at the runtime's viewport), the Trusted Types
            directives of the runtime's document added; a kind of global not recorded yet is recorded
            from the bridge tab first. API_ENV_CHECK: compared with the tab's answer."""
            if env_key(req.get("secure"), req.get("isolated")) not in load_env(env_path)["entries"]:
                if NO_FIREFOX:
                    message = f"NO_FIREFOX=1: {env_path} has no {env_key(req.get('secure'), req.get('isolated'))}"
                    environment_errors.append(message)
                    return {"err": message}
                frames.ensure_bridge(req)
                frames.use(rt, req.get("ctx"))
                record_env(m, env_path, top=False)
            reply = api_of(rt).call(api_site(rt), top_of(rt), dict(req, viewport=rt.viewport))
            if "ok" not in reply:
                return reply
            reply["ok"].update(env_context(rt, bool(frames.viewer)))
            if API_ENV_CHECK and not frames.dropped:
                frames.use(rt, req.get("ctx"))
                tab = run_op(m, {"op": "env"}).get("ok") or {}
                tab["csp"] = trusted_types_policies(m)
                differ = sorted(k for k in set(tab) | set(reply["ok"]) if tab.get(k) != reply["ok"].get(k))
                api.env_check.append({"runtime": rt.id, "differ": {k: {"tab": tab.get(k), "api": reply["ok"].get(k)} for k in differ}})
            return reply

        def api_site(rt):
            """A runtime's site as Firefox has it (Fission's key): a frame runtime's own, else its origin's."""
            if rt.site:
                return rt.site
            if rt.origin not in sites:
                sites[rt.origin] = frames.site(rt.origin) or rt.origin
            return sites[rt.origin]

        def api_of(rt):
            """The API processes a runtime's requests go to: a navigation's new runtime has its own
            until it is the page (Frames.navigate)"""
            return rt.api or api

        def top_of(rt):
            """A runtime's top-level site: a navigation's new runtime is its own top-level document"""
            return rt.top or api_site(page)

        def with_ancestor(rt, req):
            """`req` of runtime `rt` with its foreign-ancestor bit, the launcher's (task d74f0), as its
            direct-channel grant carries it; a request's own bit is kept (the bridge tab's root
            windows of the page's runtime, bridge.js becomeRootFrame)."""
            return dict(req, ancestor=True) if rt.ancestor and not req.get("ancestor") else req

        def cookie_beside_tab(rt, req):
            """document.cookie in the API process while fetch is still the tab's (Phase 6.2): the two
            jars kept the same. Firefox's is copied in first if the tab used the network since the
            last copy (its responses' Set-Cookie), and a write is made in the tab too (Firefox's
            fetches send what the page set)."""
            site, top = api_site(rt), api_site(page)
            if frames.cookies_changed:
                t = time.perf_counter()
                from urllib.parse import urlsplit
                m.set_context("chrome")
                try:
                    cookies = m.execute_script(TAB_COOKIES, script_args=(urlsplit(site).hostname or "",), sandbox="system")
                finally:
                    m.set_context("content")
                synced = api.call(site, top, {"op": "cookie", "call": "sync", "cookies": cookies})
                api.cookie_sync["syncs"] += 1
                api.cookie_sync["changed"] += (synced.get("ok") or {}).get("changed", 0)
                api.cookie_sync["ms"] += (time.perf_counter() - t) * 1000
                frames.cookies_changed = False
            reply = api.call(site, top, req)
            if "value" in req and "err" not in reply:
                frames.ensure_bridge(req)
                frames.use(rt, req.get("ctx"))
                op(m, {"op": "cookie", "value": req["value"]})
                api.cookie_sync["writes_to_tab"] += 1
            return reply

        def log_fetch(rt, req, reply):
            ok = reply.get("ok") or {}
            if req.get("call") in ("poll", "body") and ok.get("pending"):
                return
            rt.fetches.write(json.dumps({"t": req.get("t"), "method": req.get("method") or "GET", "url": req.get("url") or ok.get("url"), "script": bool(req.get("script")),
                                         "call": req.get("call"), "job": req.get("id") or ok.get("job"), "pending": ok.get("pending"),
                                         "status": ok.get("status"), "ms": ok.get("ms"), "err": reply.get("err"),
                                         # the request's header names, not their values (X's carry the login's tokens)
                                         "headers": sorted(h[0].lower() for h in req.get("headers") or [])}) + "\n")

        def log_ws(rt, req, reply):
            ok = reply.get("ok") or {}
            if req.get("call") == "poll":
                # handshakes that ended after their open returned (B551; ws.rs gives those events the
                # URL): each a line of its own, `late`, and an outcome as the open's reply would be
                for events in ok.values():
                    ended = next((e for e in events if e.get("url")), None)
                    if ended:
                        rt.fetches.write(json.dumps({"method": "WEBSOCKET", "url": ended["url"], "events": [ended["type"]], "late": True}) + "\n")
                        request_outcome(rt, {"op": "ws", "call": "open", "url": ended["url"]}, {"ok": {"events": [ended]}})
                return
            rt.fetches.write(json.dumps({"method": "WEBSOCKET", "url": req["url"], "events": [e["type"] for e in ok.get("events") or []],
                                         "throws": (ok.get("throws") or {}).get("name"), "err": reply.get("err")}) + "\n")

        def request_outcome(rt, req, reply):
            """A network request's reply, for runtime control's page.diagnostics (failed requests);
            only the page's and its frames' runtimes, not a navigation's destination before it commits"""
            observer = frames.viewer.observer if frames.viewer else None
            if observer is not None and (rt is frames.page or rt in frames.runtimes[1:]):
                observer.request_outcome(rt.id, req["op"], req, reply)

        def log_image(rt, req, reply):
            ok = reply.get("ok") or {}
            if req.get("call") == "cancel" or ok.get("pending"):
                return
            rt.fetches.write(json.dumps({"t": req.get("t"), "method": "IMAGE", "url": req.get("url"), "job": req.get("id"),
                                         "ok": ok.get("ok"), "size": [ok.get("width"), ok.get("height")],
                                         "ms": ok.get("ms"), "err": reply.get("err")}) + "\n")

        def report_direct_jobs(rt, fetch_calls, image_calls, reports, cookie_calls=0, crypto_calls=0, ws_calls=0, storage_calls=0, idb_calls=0,
                               permissions_calls=0):
            for op, count in (("fetch", fetch_calls), ("image", image_calls), ("cookie", cookie_calls), ("crypto", crypto_calls), ("ws", ws_calls),
                              ("storage", storage_calls), ("idb", idb_calls), ("permissions", permissions_calls)):
                if count:
                    requests[op] = requests.get(op, 0) + count
            for report in reports:
                if "env" in report:
                    # env answered by the API process over the startup grant (MRT_DIRECT_ENV)
                    requests["env"] = requests.get("env", 0) + 1
                    continue
                if "webgl" in report:
                    # a batch the API process already ran over the direct channel (task f6d0a): the
                    # viewer journals and draws it
                    requests["webgl"] = requests.get("webgl", 0) + 1
                    if frames.viewer:
                        frames.viewer.webgl_record(report["webgl"])
                    continue
                req, reply = report["request"], report["reply"]
                if req["op"] == "fetch":
                    log_fetch(rt, req, reply)
                elif req["op"] == "ws":
                    # a WebSocket the API process opened over the direct channel (task 8b043), or a poll
                    # that brought the end of its handshake
                    log_ws(rt, req, reply)
                else:
                    log_image(rt, req, reply)
                request_outcome(rt, req, reply)

        frames.report_direct_jobs = report_direct_jobs

        def release(rt, ctx=None):
            """What a frame runtime the driver ended, or its closed root window with bridge context
            `ctx`, holds in its API process through the launcher's route goes as a discarded window's
            does: its WebSockets close (1001, ws.rs release; task a02c9), and so do its IndexedDB
            connections, with its transactions and waiting opens (idb.rs release; task a3732feb).
            Those of a direct channel went with the channel; those of an API process the bridge drop
            ended went with it (an older generation: a new process's ids would name other
            connections), and a process not running has none."""
            ids = sorted(i for g, i, c in list(rt.ws_ids) if g == frames.gen and ctx in (None, c))
            clients = [k for k, c in list(rt.idb_clients.items()) if ctx in (None, c)]
            rt.ws_ids.difference_update([w for w in list(rt.ws_ids) if ctx in (None, w[2])])
            for k in clients:
                rt.idb_clients.pop(k, None)
            calls = [{"op": "ws", "call": "release", "ids": ids, "gen": frames.gen}] if ids else []
            calls += [{"op": "idb", "call": "release", "origin": origin, "client": client, "gen": g, **({"ancestor": True} if ancestor else {})}
                      for g, origin, client, ancestor in clients if g == frames.gen]
            for call in calls:
                if call["op"] not in API_ROUTED or api_of(rt).procs.get(api_site(rt)) is None:
                    continue
                try:
                    api_of(rt).call(api_site(rt), top_of(rt), call)
                except Exception as e:
                    print(f"  {call['op']} release of frame {rt.id}: {e!r}"[:300], file=sys.stderr, flush=True)

        frames.release = release
        frames.env_grant = lambda rt, env: env_grant(env, api_of(rt), api_site(rt), top_of(rt), rt, frames.gen)

        def serve(rt, req):
            """A request of runtime `rt` that is not about the merged event loop: its reply."""
            reply = serve_request(rt, req)
            if req["op"] in ("fetch", "image", "ws") and isinstance(reply, dict):
                request_outcome(rt, req, reply)
            if req["op"] == "env" and isinstance(reply, dict) and isinstance(reply.get("ok"), dict):
                # (env_context's driver part: also for env from the bridge tab, which serve_env does not answer)
                reply["ok"]["portScope"] = rt.port_scope
                reply["ok"].update({k: True for k, on in (("driverControl", BACKGROUND), ("testDriver", TESTDRIVER)) if on})
            return reply

        def serve_request(rt, req):
            nonlocal report, heap, bridge_mem, api_mem, rendered, mirrored
            if req["op"] == "directFetchReports":
                return {"ok": None}
            if req["op"] == "directFetchConnect":
                if not DIRECT_FETCH:
                    return {"err": "direct fetch is disabled"}
                return api_of(rt).grant_fetch(api_site(rt), top_of(rt), rt.doc, frames.gen, rt.ancestor)
            requests[req["op"]] = requests.get(req["op"], 0) + 1
            if frames.viewer and req["op"] == "mediaType":
                return frames.viewer.media_type(req)
            if frames.viewer and req["op"] == "webgl":
                # the API process's contexts answer (GAPS B169); the viewer draws
                native = (lambda r: api_of(rt).call(api_site(rt), top_of(rt), with_ancestor(rt, dict(r, doc=rt.doc) if rt.doc else r))) if "webgl" in API_ROUTED else None
                return frames.viewer.webgl(req, native=native)
            if frames.viewer and req["op"] == "mirror":
                frames.viewer.publish(req["ops"], req.get("snapshot"), frame=rt.id)
                return {"ok": None}
            if frames.viewer and req["op"] == "mirrorCheck":
                return {"ok": None}
            if frames.viewer and req["op"] == "filePiece":
                return frames.viewer.file_piece(rt.id, req)
            if frames.viewer and req["op"] == "mediaResource":
                # a media element's resource, loaded by the viewer through the API process (GAPS B172)
                return frames.viewer.media_resource(req, {"site": api_site(rt), "top": top_of(rt), "doc": rt.doc,
                                                          **({"ancestor": True} if rt.ancestor else {})})
            if req["op"] == "cookie" and "cookie" in API_ROUTED and "fetch" not in API_ROUTED:
                return cookie_beside_tab(rt, req)
            # Browser-backed mediaType was routed above for HTTP viewers;
            # privileged Firefox mode keeps its reference backend too. The
            # native API alone reports an empty set because it has no player.
            if req["op"] in API_ROUTED and not (req["op"] == "mediaType" and not NO_FIREFOX):
                # a kind the API process serves never reaches the bridge tab, nor makes a dropped one again;
                # the processes go with the tab, so a global that talked to older ones first gives up
                # what lived there, as for the tab (bridge.js)
                if req.get("gen") is not None and req["gen"] != frames.gen:
                    return {"bridgeNew": frames.gen}
                # a request of the runtime's document (not a worker's from the network) under its policies
                if (req["op"] in ("fetch", "image", "webgl") or (req["op"] == "ws" and req.get("call") == "open")) and rt.doc and not req.get("docless"):
                    req = dict(req, doc=rt.doc)
                req = with_ancestor(rt, req)
                if req.get("initiator"):
                    # (GAPS B462) a frame's document asked for by a link or form of another window
                    req = dict(req, **req["initiator"])
                if req["op"] == "idb" and req.get("client"):
                    client = (frames.gen, req.get("origin"), req["client"], bool(req.get("ancestor")))
                    if req.get("call") == "release":
                        rt.idb_clients.pop(client, None)
                    else:
                        rt.idb_clients[client] = req.get("ctx")
                reply = serve_env(rt, req) if req["op"] == "env" else api_of(rt).call(api_site(rt), top_of(rt), req)
                reply["gen"] = frames.gen
                if req["op"] == "fetch":
                    fetch_reply(reply)
                    log_fetch(rt, req, reply)
                elif req["op"] == "ws" and req.get("call") == "open":
                    log_ws(rt, req, reply)
                    if isinstance(reply.get("ok"), dict) and reply["ok"].get("id") is not None:
                        rt.ws_ids.add((frames.gen, reply["ok"]["id"], req.get("ctx")))
                elif req["op"] == "ws" and req.get("call") == "poll":
                    log_ws(rt, req, reply)
                elif req["op"] == "image":
                    log_image(rt, req, reply)
                # (its frame was closed while the call was under way, after close_frame's release)
                if req["op"] in ("idb", "ws") and (rt.done or req.get("ctx") in frames.closed_contexts):
                    release(rt, None if rt.done else req["ctx"])
                return reply
            if req["op"] == "bridgeDrop":
                # the page's bridge tab dropped (SPEC decision 14), and the API processes before it; a
                # frame runtime shares them
                if rt is page:
                    if not frames.dropped:
                        frames.drop(req)
                    elif API_ROUTED and api.procs:
                        # no tab to drop (TABLESS, none made yet): the API processes alone
                        frames.gen += 1
                        frames.recovery.append({"drop": req.get("t"), "gen": frames.gen, "tab": False})
                    api.drop()
                return {"ok": None}
            if req["op"] == "mirrorCheck" and frames.firefox_quit:
                pass  # no tab to check against, nor to make again; the owner's input is kept below
            elif req["op"] not in ("report", "render"):
                # a global that last talked to an older tab first gives up what lived there (bridge.js)
                if req.get("gen") is not None and req["gen"] != frames.gen:
                    return {"bridgeNew": frames.gen}
                # a request of a root window already closed (close_frame), still running until its
                # close task: its <iframe> left the bridge tab, as Firefox's discarded document has none
                if req.get("ctx") in frames.closed_contexts:
                    return {"err": "its frame was closed"}
                frames.ensure_bridge(req)
                frames.use(rt, req.get("ctx"))
            elif not frames.dropped:
                # (a report needs no bridge tab: a dropped one is not made again for it)
                frames.use(rt, req.get("ctx"))
            if req["op"] == "report":
                if rt is not page:
                    rt.report = req["data"]
                    return {"ok": None}
                report = req["data"]
                # the runtime waits for this reply, so its memory is still while it is read
                if HEAP_SCAN and PHONE:
                    pid = mrt_phone.pid_in(log_path)
                    mrt_phone.fetch(dom_file)
                    heap = {"pid": pid, **mrt_phone.scan(pid), "dom": heap_compress.compress_file(dom_file)}
                elif HEAP_SCAN:
                    heap = {"pid": proc.pid, **heap_compress.scan(proc.pid), "dom": heap_compress.compress_file(dom_file)}
                if PHONE and PAGEOUT:
                    # zram's use now, and once the runtime has paged itself out after this reply
                    pageout["zram_before"] = mrt_phone.zram()
                    pageout["thread"] = mrt_phone.watch_pageout(log_path, pageout)
                if BRIDGE_MEMORY and API_ROUTED:
                    api_mem = api.memory()
                if BRIDGE_MEMORY and not frames.dropped:
                    try:
                        bridge_mem = bridge_memory(m, name, m.get_url())
                    except Exception as e:
                        bridge_mem = {"error": repr(e)[:300]}
                return {"ok": None}
            if req["op"] == "mirror":
                # the runtime's document copied into the bridge tab (INTERACTIVE); what it loads
                # (images, sheets, media) may set cookies
                frames.cookies_changed = True
                mirrored["flushes"] += 1
                mirrored["ops"] += len(req["ops"])
                flushed = [len(req["ops"]), any(o[0] == "u" for o in req["ops"])]
                for o in req["ops"]:
                    mirrored.setdefault("by_kind", {})[o[0]] = mirrored.setdefault("by_kind", {}).get(o[0], 0) + 1
                    # the document's URLs, as pushState moved it (opening a post on X)
                    if o[0] == "u" and len(mirrored.setdefault("urls", [])) < 20:
                        mirrored["urls"].append([round(time.time() - t0, 1), o[1]])
                try:
                    if not mirrored.get("media_setup"):
                        mirrored["media_setup"] = m.execute_script(MEDIA_SETUP, sandbox="mirror", new_sandbox=False)
                    done = m.execute_script(MIRROR_APPLY, script_args=(req["ops"],), sandbox="mirror", new_sandbox=False)
                    # when the tab had applied it (click_times)
                    if len(mirrored.setdefault("timeline", [])) < 50000:
                        mirrored["timeline"].append([round(time.time() * 1000)] + flushed)
                    # rules Firefox refused to take from the runtime's sheets (insertRule)
                    mirrored["rules_refused"] = mirrored.get("rules_refused", 0) + done["refused"]["count"]
                    if done["refused"]["examples"] and len(mirrored.setdefault("refused_examples", [])) < 10:
                        mirrored["refused_examples"] += done["refused"]["examples"]
                    # media ops the tab's MediaSource or element threw on (task 753cc)
                    mirrored["media_refused"] = mirrored.get("media_refused", 0) + done["mediaRefused"]["count"]
                    if done["mediaRefused"]["examples"] and len(mirrored.setdefault("media_refused_examples", [])) < 10:
                        mirrored["media_refused_examples"] += done["mediaRefused"]["examples"]
                except Exception as e:
                    mirrored["errors"] += 1
                    mirrored["last_error"] = repr(e)[:300]
                return {"ok": None}
            if req["op"] == "mirrorCheck":
                # the owner's input: as the driver took it from the tab, and as the page got it
                mirrored["input"] = dict(frames.input, page=req.get("input"))
                if frames.firefox_quit:
                    mirrored["check"] = {"skipped": "Firefox quit"}
                    return {"ok": None}
                try:
                    mirrored["check"] = mirror_check(m, name, req["digest"], req.get("sheets") or [])
                except Exception as e:
                    mirrored["check"] = {"error": repr(e)[:300]}
                return {"ok": None}
            if req["op"] == "render":
                if rt is not page:
                    return {"ok": None}
                try:
                    rendered = render(m, name, final, req["html"])
                    return {"ok": None}
                except Exception as e:
                    rendered = {"error": repr(e)[:300]}
                    return {"err": repr(e)[:300]}
            # a hidden (or hiding) bridge tab's op under the short script timeout (task 3ed91)
            suspendable = bool(frames.hidden or frames.leaving or frames.hidden_override)
            if not chrome_fetched(req):
                set_script_timeout(m, OP_HIDDEN_TIMEOUT_S if suspendable else SCRIPT_TIMEOUT_S)
            if req["op"] == "ws" and req.get("call") == "open":
                frames.ws_tok += 1
                req["tok"] = frames.ws_tok
            t_op = time.perf_counter()
            sent_ms = time.time() * 1000
            reply = op(m, req)
            if suspendable:
                reply, how = op_at_bound(m, req, reply)
                if how:
                    key = f"{req['op']} {req.get('call') or ''}".strip()
                    at_bound.setdefault(key, {}).setdefault(how, 0)
                    at_bound[key][how] += 1
            # the tab's ops by kind: calls and their Marionette round trips, beside api_process's
            tab_ops.setdefault(req["op"], [0, 0.0])
            tab_ops[req["op"]][0] += 1
            tab_ops[req["op"]][1] += (time.perf_counter() - t_op) * 1000
            # each tab op over SLOW_OP_MS, the first 200 (task 3ed91): which call held the runtime's
            # thread, since the runtime's trace (MRT_LOOP_TRACE) times its bridge calls but not by op
            op_ms = (time.perf_counter() - t_op) * 1000
            if op_ms >= SLOW_OP_MS and len(slow_ops) < 200:
                slow_ops.append({"t": round(time.time() - t0, 1), "op": req["op"], "call": req.get("call"), "method": req.get("method"),
                                 "url": (req.get("url") or "")[:160] or None, "ms": round(op_ms), "err": (reply.get("err") or None) and str(reply["err"])[:200]})
                entry = op_entry(m, req)
                if isinstance(entry, list) and len(entry) == 2:
                    slow_ops[-1].update(start_ms=round(entry[0] - sent_ms), hidden_at_start=entry[1])
                else:
                    slow_ops[-1]["entry"] = entry
                print(f"{name}: slow tab op at {slow_ops[-1]['t']} s: {req['op']} {req.get('call') or req.get('method') or ''} {round(op_ms)} ms {(req.get('url') or '')[:100]} (began {slow_ops[-1].get('start_ms')} ms after sending, hidden {slow_ops[-1].get('hidden_at_start')})", flush=True)
            if req["op"] == "ws":
                row = ws_calls.setdefault(req.get("call"), [0, 0.0])
                row[0] += 1
                row[1] += (time.perf_counter() - t_op) * 1000
            if req["op"] == "idb":
                ok = reply.get("ok") if isinstance(reply.get("ok"), dict) else {}
                v = ok.get("value")
                row = idb_calls.setdefault(req.get("call"), [0, 0.0, 0, 0])
                row[0] += 1
                row[1] += (time.perf_counter() - t_op) * 1000
                pending = isinstance(v, dict) and (v.get("pending") is not None or (v.get("state") or {}).get("kind") == "pending")
                row[3] += pending
                # a pending open's ms is when to ask again (idb_bridge.js), not Firefox's time
                row[2] += 0 if pending else (ok.get("ms") or 0)
                if os.environ.get("IDB_LOG") == "1" and len(idb_log) < 20000:
                    idb_log.append([round(time.time() - t0, 3), req.get("call"), req.get("tx", req.get("id", req.get("req", req.get("db")))),
                                    req.get("method"), round((time.perf_counter() - t_op) * 1000, 1), ok.get("ms"), bool(pending),
                                    (v.get("state") or {}).get("kind") if isinstance(v, dict) and isinstance(v.get("state"), dict) else None])
            reply["gen"] = frames.gen
            if req["op"] in TAB_NETWORK_OPS:
                frames.cookies_changed = True
            if req["op"] == "env" and "ok" in reply:
                # the document's Trusted Types directives, as Firefox parsed its CSP (GAPS B91)
                reply["ok"]["csp"] = trusted_types_policies(m)
                # its navigation state, as env_context gives it on the API route (a cross-site frame's
                # name, B390)
                if rt.navigation and "navigation" not in reply["ok"]:
                    reply["ok"]["navigation"] = rt.navigation
                if rt.facts and "documentFacts" not in reply["ok"] and not req.get("ctx"):
                    reply["ok"]["documentFacts"] = rt.facts
                # VIEWPORTS (task 32794): the page's top window has Firefox's innerWidth/innerHeight, not the
                # bridge tab's own; a frame window's stays its frame element's size
                if forced_viewport and rt is page and not req.get("ctx"):
                    reply["ok"]["innerWidth"], reply["ok"]["innerHeight"] = forced_inner
            if req["op"] == "fetch":
                log_fetch(rt, req, reply)
            elif req["op"] == "image":
                ok = reply.get("ok") or {}
                rt.fetches.write(json.dumps({"t": req.get("t"), "method": "IMAGE", "url": req["url"], "ok": ok.get("ok"),
                                             "size": [ok.get("width"), ok.get("height")], "ms": ok.get("ms"), "err": reply.get("err")}) + "\n")
            elif req["op"] == "ws" and req.get("call") == "open":
                log_ws(rt, req, reply)
            return reply

        frames.serve = serve

        # ---- navigation in the HTTP viewer (DESIGN "Top-level navigation in the HTTP viewer") ----
        navigations = []        # each navigation's outcome, for the report
        tab_session = {}        # origin -> the sessionStorage items the tab's last document of it left
        # a history entry's index -> (its URL, the states its document's form controls had when it was
        # left (kept_controls), those of its frames of other sites (Frames.kept_frames)), given back
        # when a reload or a traversal loads that URL there again
        entry_controls = {}
        # a history entry's index -> its document, referrer, history.state and scroll offsets (left_entries)
        entry_states = {}
        page.url = document_url(doc["ok"]["url"], final)
        page.no_store = no_store(doc["ok"].get("headers"))
        # a history entry's index -> the id of the form's answer its document is (answer_at)
        entry_posted = {}
        # a history entry's index -> (its URL, the window.name that a return to it gives back) (next_name)
        entry_names = {}
        saved_posted = CHECKPOINT_MANIFEST["page"].get("posted") if CHECKPOINT_MANIFEST is not None else None
        page.posted = tuple(saved_posted) if saved_posted else posted_answer(doc["ok"], page.url)
        page.referrer = (page.navigation or {}).get("referrer") or ""
        if CHECKPOINT_MANIFEST is not None:
            page.referrer = CHECKPOINT_MANIFEST["page"].get("referrer") or ""

        def load_destination(rt, req, new_api, n):
            """The destination of runtime `rt`'s navigation `req`, fetched through `new_api` (a set of
            API processes on the page's store) and loaded into a new runtime, served until its first
            wait or startup navigation: (that Runtime, None), or (None, why not)."""
            import re
            url = req["url"]
            if not re.match(r"(?i)https?:", url):
                return None, f"{url.split(':', 1)[0]}: URLs are not loaded"
            hist = req.get("history") or {"entries": [rt.url], "index": 0}
            entries, index = list(hist["entries"]), int(hist["index"])
            if req.get("traverse") is not None:
                index, kind = int(req["traverse"]), 2
                if not 0 <= index < len(entries):
                    return None, "no such history entry"
            elif req.get("replace"):
                kind = 1 if req.get("reload") else 0
            else:
                entries, index, kind = entries[:index + 1] + [url], index + 1, 0
            dest_site = site_of(url) or document_global(url, [])[0]
            if req.get("document") is not None:
                # a javascript: URL's string result (DESIGN "javascript: URLs", B296): a text/html
                # UTF-8 document at the old document's URL, with no fetch
                raw = req["document"].encode("utf-8", "surrogatepass").decode("utf-8", "replace").encode("utf-8")
                got = {"url": url, "status": 200, "headers": [["content-type", "text/html;charset=utf-8"]],
                       "body": raw.decode("utf-8"), "raw": raw, "referrer": rt.referrer}
                return start_destination(rt, req, new_api, n, got, entries, index, kind, inherit=True)
            fetch_req = {"op": "fetch", "navigate": True, "url": url, "method": req.get("method") or "GET",
                         "headers": [["content-type", req["contentType"]]] if req.get("contentType") else [],
                         "body": req.get("body"), "bodyBase64": req.get("bodyBase64"), "origin": req.get("origin") or rt.origin, "referrer": req.get("referrer") or "",
                         "referrerPolicy": req.get("referrerPolicy") or "", "metaReferrer": req.get("metaReferrer") or "",
                         "initiatorSite": req.get("initiatorSite") or api_site(rt), "user": bool(req.get("user")), "cache": "reload" if req.get("reload") else "default", "bytes": True}
            # (the policies of the document that navigates: another window's, authorize)
            if req.get("doc") or rt.doc:
                fetch_req["doc"] = req.get("doc") or rt.doc
            if req.get("postedForm"):
                fetch_req["postedForm"] = req["postedForm"]
            answer = None
            if req.get("traverse") is not None or req.get("reload"):
                # (what is kept has been through the first load's policy already)
                referrer = returned_referrer(entry_states, entries, index)
                fetch_req.update(referrer=referrer, referrerPolicy="unsafe-url" if referrer else "no-referrer", metaReferrer="")
            if req.get("traverse") is not None:
                answer = entry_posted.get(index)
                if answer:
                    fetch_req["postedAnswer"] = answer
            if DIRECT_DOCUMENT:
                # (the bytes stay in the API process; the reply has the <head> for the policy scan)
                fetch_req["hold"] = True
            t = time.perf_counter()
            reply = document_bytes(fetch_reply(new_api.call(dest_site, dest_site, fetch_req)))
            fetch_ms = (time.perf_counter() - t) * 1000
            log_fetch(rt, fetch_req, reply)
            if answer and ANSWER_NOT_KEPT in str(reply.get("err")):
                # (its id stays with it: a later Back to it does not ask the server either)
                # Without the form a reload asks with GET, as after a redirect; the text says which.
                form_kept = api.has_form(answer)
                text = EXPIRED_FORM_PAGE if form_kept else EXPIRED_PAGE
                got = {"url": url, "status": 200, "headers": [["content-type", "text/html;charset=utf-8"], ["cache-control", "no-store"]],
                       "body": text.decode(), "raw": text, "referrer": "", "postedAnswer": answer, "redirected": not form_kept}
                return start_destination(rt, req, new_api, n, got, entries, index, kind)
            if "err" in reply:
                return None, reply["err"]
            got = reply["ok"]
            got["fetchMs"] = fetch_ms
            if got.get("held"):
                got.update(body=got.get("head") or "", heldSite=dest_site)
            headers = {k.lower(): v for k, v in got.get("headers") or []}
            if got.get("status") in (204, 205):
                return None, f"HTTP {got['status']}: no content, the document stays"
            if "attachment" in headers.get("content-disposition", "").lower():
                return None, "a download (Content-Disposition: attachment)"
            kind_of = headers.get("content-type", "").split(";")[0].strip().lower()
            if kind_of and kind_of not in ("text/html", "application/xhtml+xml"):
                return None, f"a {kind_of} document, which the runtime does not show"
            return start_destination(rt, req, new_api, n, got, entries, index, kind)

        def start_destination(rt, req, new_api, n, got, entries, index, kind, inherit=False):
            """load_destination's second half: the response `got` written and loaded into a new
            runtime, served until ready. `inherit`: the document keeps `rt`'s origin and policies (a
            javascript: URL's result)."""
            url = req["url"]
            dest = document_url(got["url"], url)
            origin, secure, isolated = document_global(dest, got.get("headers"))
            if env_key(secure, isolated) not in load_env(env_path)["entries"]:
                return None, f"{env_path} has no {env_key(secure, isolated)} environment"
            html = os.path.join(OUT_DIR, f"{name}-nav{n}.html")
            env = dict(os.environ, MRT_DUMP_CONSOLE=os.path.join(CONSOLE_DIR, f"{name}-mini-nav{n}.json"))
            t = time.perf_counter()
            if got.get("held"):
                # The runtime takes its document from the API process that fetched it, once, with a
                # grant for that process's partition; the file is not written. A refused take ends
                # the runtime before its first wait: load_until_ready fails the navigation.
                doc_args, why = held_document_args(new_api, got["heldSite"], dict(got, url=dest), env, frames.gen)
                if why:
                    return None, why
            else:
                doc_args = write_document(html, got)
            handoff_ms = (time.perf_counter() - t) * 1000
            # The old document unloads before the new one's scripts run, which get what its pagehide and
            # unload listeners left in storage (B529) and controls (B497), as in Firefox. Only now: what
            # can refuse the response is behind.
            if not frames.unload_page(rt, origin == rt.origin != "null" and not got.get("crossOriginRedirect"), dest):
                return None, "the page was stopped"
            kept_url, controls, kept_frames = entry_controls.get(index, (None, None, {}))
            if kind == 0 or kept_url != entries[index]:
                controls = None
            document, returned = returned_entries(entry_states, entries, index, dest) if kind else (None, {})
            window_name = next_name(entry_names, req.get("history") or {}, entries, index if kind == 2 else None, rt.left_name, rt.url, dest,
                                    origin == rt.origin != "null", site_of(rt.url) == site_of(dest), frames.has_opener())
            entries[index] = dest
            width, height = frames.viewer.viewport
            args = [REALSITE, html, dest, "--origin", origin, "--secure-context", str(int(bool(secure))),
                    "--cross-origin-isolated", str(int(bool(isolated))), "--viewport", str(width), str(height)] + doc_args + shlex.split(os.environ.get("REALSITE_ARGS", "")) + ["--interactive"]
            new = Runtime(None, None, origin, open(os.path.join(OUT_DIR, f"{name}-nav{n}-requests.jsonl"), "w"), None)
            new.viewport = [width, height]
            new.made_by_page = inherit
            new.document_route = {"route": "held" if got.get("held") else "file", "fetch_ms": round(got.get("fetchMs") or 0, 1),
                                  "handoff_ms": round(handoff_ms, 1), "bytes": got.get("length") if got.get("held") else len(got.get("raw") or b"")}
            if inherit:
                new.csp, new.doc = rt.csp, rt.doc
            else:
                new.csp = trusted_types_of(csp_policies(got.get("headers"), got.get("body"), dest))
                new.doc = doc_policies(got.get("headers"), got.get("body"), dest)
            new.api, new.top, new.url = new_api, site_of(dest) or origin, dest
            new.no_store = no_store(got.get("headers"))
            new.posted = posted_answer(got, dest)
            new.document = n if document is None else document
            new.referrer = got.get("referrer") or ""
            how = "traverse" if kind == 2 else "reload" if kind == 1 else "replace" if req.get("replace") else "push"
            nav, activation = navigation_entries(entry_states, entries, index, dest, how, req.get("coming"), int((req.get("history") or {}).get("index") or 0),
                                                 bool(got.get("crossOriginRedirect")))
            new.navigation = {"referrer": new.referrer, "history": {"entries": entries, "index": index, "nav": nav, **returned}, "type": navigation_type(req),
                              "name": window_name,
                              "activation": activation,
                              "sessionStorage": {"origin": origin, "items": tab_session.get(origin, [])}}
            new.facts = document_facts(got, navigation_type(req), not inherit and req.get("loaded") and origin == rt.origin != "null", inherit)
            # (what the old document captured for the new one's view transition, task f2ecb: bridge.js pageSwap)
            if rt.left_transition is not None:
                new.navigation["viewTransition"] = rt.left_transition
            # (a redirect can lead to another origin than the one the states are from)
            if controls and same_origin(kept_url, dest):
                new.navigation["controls"] = controls
                # (a reload loads the frames anew: bridge.js names none of these then)
                new.kept_frames = dict(kept_frames)
            if WINDOW is not None:
                # (a window keeps its opener across its navigations)
                new.navigation.update(auxiliary=True, opener=frames.has_opener())
            # (the replacing document's own env: its viewport, CSP and navigation state)
            env_grant(env, new_api, api_site(new), top_of(new), new, frames.gen)
            new.proc = start_realsite(args, open(os.path.join(OUT_DIR, f"{name}-nav{n}.log"), "w"), env)
            reach(new)
            why = frames.load_until_ready(new)
            if why:
                if new.proc.poll() is None:
                    new.proc.kill()
                new.proc.wait()
                new.close()
                return None, why
            return new, None

        def navigate(rt, req):
            """A runtime's `navigate`: a refusal is recorded and shown; else the destination is fetched,
            the old page is told to unload (`committed`, in start_destination), and the destination is
            loaded into a new runtime, which Frames.switch_page makes the page once it is ready. A
            failure leaves the old document, and the viewer says why.

            What this returns answers the old page's `navigate` if the destination was refused before
            the page unloaded, else its `navigateDone`. If the new runtime fails after that, the old
            document stays too, with its pagehide and unload run."""
            viewer = frames.viewer
            hist = req.get("history") or {}
            current = hist["entries"][hist["index"]] if hist.get("entries") else rt.url
            # (of the runtime's own first window: a refusal can be of a frame in it)
            own_window = (rt is page or rt.id is not None) and not req.get("refused")
            form = req.get("form") if req.get("refused") else None
            if own_window and req.get("reload"):
                sends = reload_sends_form(rt.posted, current, req.get("rewritten"))
                if req.get("postedForm") and not (sends and req["postedForm"] == rt.posted[0]):
                    # (never the URL with GET in its place: the user agreed to something else)
                    req = {"url": req.get("url"), "refused": "the page changed after you were asked"}
                elif sends and not req.get("postedForm"):
                    form = rt.posted[0]
                    req = {"url": req.get("url"), "refused": FORM_NOT_SENT_AGAIN}
            if req.get("refused"):
                if rt.id is not None:
                    frames.not_traversed(rt)
                if len(navigations) < 200:
                    navigations.append({"url": req.get("url"), "refused": req["refused"]})
                kept = form is not None and api.has_form(form)
                why = req["refused"] + (", whose data is no longer kept" if form is not None and not kept else "")
                # (a page.navigate gets the refusal: an agent does not decide this for the user, nor do
                # they get a question they did not cause)
                if not viewer.navigation_notice(f"Not navigated to {req.get('url')}: {why}", req.get("url")) and kept:
                    frames.ask_to_send_form(rt, req.get("url"), form, not own_window)
                return {"ok": None}
            if rt.id is not None:
                return frames.navigate_frame(rt, req)
            if rt is not page or frames.pending_page is not None:
                return {"err": "another navigation is committing"}
            def keep_session(req):
                kept = req.get("sessionStorage") or {}
                if kept.get("origin"):
                    tab_session[kept["origin"]] = kept.get("items") or []
            keep_session(req)
            tables = (entry_controls, entry_states, entry_posted, entry_names)
            rt.left_name = req["name"] if isinstance(req.get("name"), str) else ""
            as_before = [dict(table) for table in tables]
            def keep_entries(kept):
                for table, now in zip(tables, kept):
                    table.clear()
                    table.update(now)
            keep_entries(moved_entries(hist.get("was"), tables))
            leaving = int(hist.get("index") or 0)
            entry_controls[leaving] = (current, kept_controls(req.get("controls"), rt.no_store), {})
            # (`own`: which entries are this document's; the others' answers are known from when they were left)
            own_entries = hist.get("own") or []
            for i, entry_url in enumerate(hist.get("entries") or []):
                if i == leaving or own_entries[i:i + 1] == [True]:
                    entry_posted[i] = answer_at(rt.posted, entry_url)
            states = left_entries(entry_states, hist, rt.url, rt.document, rt.referrer)
            entry_states.clear()
            entry_states.update(states)
            record = {"from": current, "url": req["url"], "method": req.get("method") or "GET",
                      "how": "traverse" if req.get("traverse") is not None else "reload" if req.get("reload") else "replace" if req.get("replace") else "push"}
            t = time.time()
            viewer.navigation_started(req["url"])

            def left(done):
                # what the old document's pagehide and unload listeners changed (its navigateDone)
                keep_session(done)
                if isinstance(done.get("name"), str):
                    rt.left_name = done["name"]
                if "state" in done and leaving in entry_states:
                    entry_states[leaving] = dict(entry_states[leaving], state=done["state"])
                if isinstance(done.get("controls"), dict) and leaving in entry_controls:
                    entry_controls[leaving] = (current, kept_controls(done["controls"], rt.no_store), entry_controls[leaving][2])
            frames.on_left = left
            # (asked now too: a frame that is busy when the page is left has then answered once)
            asked = frames.ask_controls() if record["how"] in ("push", "traverse") else None
            n = len([r for r in navigations if "refused" not in r]) + 1
            new_api = ApiProcesses(name, dict(api.net_env), keep_store=True, logs=f"{name}-nav{n}")
            try:
                new, why = load_destination(rt, req, new_api, n)
            except Exception as e:
                new, why = None, repr(e)[:300]
            record["ms"] = round((time.time() - t) * 1000)
            if new is None:
                reach(page)
                new_api.close()
                frames.unloaded, frames.on_left = False, None
                record["error"] = why
                # (the page stays, and with it its places in the history)
                keep_entries(as_before)
                navigations.append(record)
                viewer.navigation_failed(req["url"], why)
                return {"err": why}
            new.asked_at = t
            record.update(url=new.url, origin=new.origin, pid=new.proc.pid, document=new.document_route)
            navigations.append(record)
            frames.pending_page = new
            # (the entries a new document replaced or cut off are gone)
            if record["how"] in ("push", "replace"):
                for entry_table in (entry_controls, entry_posted, entry_names):
                    for i in [i for i in entry_table if i > leaving or (i == leaving and record["how"] == "replace")]:
                        del entry_table[i]
            if asked and leaving in entry_controls:
                own = entry_controls[leaving][1]
                entry_controls[leaving] = (current, own, frames.kept_frames(rt, own, frames.collect_controls(asked)))
            return {"ok": {"committed": True}}

        def switch(old, new):
            """The commit's end: the old runtime and its API processes (its sockets, contexts and jobs)
            end, and the new runtime, with its processes, is the page."""
            nonlocal page, proc, api
            if old.proc.poll() is None:
                old.proc.kill()
            old.proc.wait()
            old.done = True
            old.close()
            old_api, api = api, new.api
            new.api = None
            old_api.close()
            page, proc = new, new.proc
            frames.viewer.navigation_committed(new.url, new.proc.pid, new.made_by_page)

        if frames.viewer:
            frames.navigate, frames.on_switch = navigate, switch
            frames.kept_files = kept_files.KeptFiles(os.path.join(OUT_DIR, f"{name}-kept-files"))

        # ---- top-level windows (DESIGN "Top-level windows in the HTTP viewer", GAPS B188) ----
        windows = None
        # in a window another page opened: the origins of its opener's page and of the windows above that
        # one, as the opener's driver last told them, None after the last ([None, None] without window.opener)
        opener_origins = (WINDOW.get("openerOrigins") if WINDOW and WINDOW.get("opener") else None) or [None, None]
        # the document other windows reach. A navigation's destination is it from the start of its
        # scripts, as in Firefox, where it is committed by then; here it is the page only later
        window_page = page
        disowned = False            # this window's page set opener = null, which lasts across its navigations
        closed_itself = False       # this window's page called close(); its script may still run

        def reach(rt):
            """Make `rt` the document other windows reach: a navigation's destination that is about to
            run, or the page again when that one did not load."""
            nonlocal window_page
            if rt is window_page:
                return
            window_page = rt
            tell_disowned()
            if windows is not None:
                windows.tell_origins()

        def tell_disowned():
            """Tell the opener's driver that this window gave up its opener, and the origin by which that
            page may still navigate it."""
            if disowned and OPENER_LINK is not None:
                OPENER_LINK.send({"kind": "disowned", "origin": window_page.origin})

        def deliver_window(msg):
            """A message about another top-level window for the document here, a task of its window. A
            postMessage's targetOrigin is checked against the page's origin now (Window::PostMessage
            checks it at dispatch: the window may have navigated), and so is the sender's origin for
            a location change: this page may have navigated since the sender's driver checked it."""
            target = window_page        # (one document for the check and the queue: a navigation may start meanwhile)
            if msg.pop("afterClose", False) and not hears_closed_window(msg.get("origin"), target.origin, frames.site):
                return
            place = msg.pop("frame", None)
            if place is not None:
                with frames.serving:
                    found = frames.message_from_tab(target, place, msg.get("targetOrigin"), msg)
                    if found:
                        found[0].queue.append(dict(found[1], time=0.0))
                frames.viewer.wake()
                return
            if msg["kind"] == "windowMessage" and msg.get("targetOrigin") not in ("*", target.origin):
                return
            if msg["kind"] == "windowNavigate":
                if not may_navigate(msg.get("origin"), target.origin, msg.get("url")):
                    return
                # (its opener may always navigate this window, and one it opened by the opener's origin,
                # but not once it gave that up)
                if (msg["from"] != "opener" or disowned) and not may_navigate_opener(
                        msg.get("origin"), target.origin, None if disowned else opener_origins[0], frames.site):
                    return
            with frames.serving:
                if msg["kind"] == "windowNavigate":
                    msg = frames.sent_navigation(target, msg)
                # Every runtime of the tab may use the window that closed. The page's is one of them while
                # its destination loads: it stays if that does not load.
                told = [target, *(rt for rt in frames.runtimes if rt is not target and not rt.done)] if msg["kind"] == "windowClosed" else [target]
                for rt in told:
                    rt.queue.append(dict(msg, time=0.0))
            frames.viewer.wake()

        def origins_above():
            """opener_origins, or those of a window without an opener once this one gave its up"""
            return [None, None] if disowned else opener_origins

        def frames_here(place, navigation=None):
            """The answer to another tab's ask for the frames of the window at `place` here and whether this
            page has an opener, or to its location change `navigation` of that window, which is a task of it.
            Only a window more than one opener away asks for a change of the page's own window (None)."""
            if navigation is not None and place is None:
                if not is_javascript_url(navigation.get("url")) and not may_navigate_opener(
                        navigation.get("origin"), window_page.origin, origins_above()[0], frames.site):
                    return {"refused": True}
                deliver_window({"kind": "windowNavigate", "from": None, "origin": navigation.get("origin"), "url": navigation.get("url"),
                                "referrer": navigation.get("referrer") or "", "replace": bool(navigation.get("replace")),
                                "activated": bool(navigation.get("activated"))})
                return {}
            with frames.serving:
                if navigation is None:
                    return {**frames.frames_at(window_page, place), "opener": frames.has_opener()}
                answer, change = frames.navigation_from_tab(window_page, place, navigation)
                if change:
                    change[0].queue.append(dict(change[1], time=0.0))
            if change:
                frames.viewer.wake()
            return answer

        def message_between_tabs(rt, req):
            """The message of windowMessage `req` for the other driver."""
            with frames.serving:
                source = {} if req.get("window") is None else frames.place_of(rt, req["window"])
            return {"kind": "message", "origin": req.get("origin") or rt.origin, "data": req.get("data"), "targetOrigin": req.get("targetOrigin"),
                    **source, **({} if req.get("place") is None else {"frame": req["place"]})}

        def location_change(rt, req):
            """The message of windowNavigate `req`, of a page's window in runtime `rt`, for the other driver."""
            return {"kind": "navigate", "origin": req["origin"], "url": req.get("url"),
                    "replace": bool(req.get("replace")), "activated": bool(req.get("activated")),
                    "request": {"referrer": req.get("referrer") or "", "referrerPolicy": "", "metaReferrer": str(req.get("metaReferrer") or ""), "doc": rt.doc}}

        def window_op(rt, req):
            """openWindow and the ops on a window: `to` a number this page got, or (in a window another
            page opened) "opener" or "self", or the steps to a window more than one opener away
            (viewer_windows.window_steps). A location change that is not allowed answers
            {"refused": True}, a SecurityError in the page. `place`: a frame of that window (windowMessage,
            windowFrames, windowNavigate: the other driver decides about that one)."""
            nonlocal windows, closed_itself, disowned
            kind, to = req["op"], req.get("to")
            if kind == "windowDisown":
                # (a proxy of the opener that script kept still works, as in Firefox)
                disowned = True
                tell_disowned()
                if windows is not None:
                    windows.tell_origins()
                return {"ok": None}
            if kind == "openWindow":
                if windows is None:
                    import viewer_windows
                    windows = viewer_windows.Windows(OUT_DIR, os.path.abspath(__file__), name, os.path.abspath(api.store), deliver_window, lambda: frames.viewer,
                                                     lambda: [window_page.origin, *origins_above()], frames_here,
                                                     OPENER_LINK if WINDOW and WINDOW.get("opener") else None)
                return windows.open(rt, req, api_site(rt))
            if to == "self":
                if kind == "windowClose" and OPENER_LINK is not None:
                    closed_itself = True
                    frames.viewer.close_window()
                return {"ok": None}
            import viewer_windows
            steps = viewer_windows.window_steps(to)
            if steps is None:
                return {"ok": None}
            to, *hops = steps
            farther = {"hops": hops} if hops else {}
            if kind == "windowOpener" and to == "opener":
                # (the opener's driver tells of every window above it: nobody is asked)
                above = origins_above()
                return {"ok": len(above) > len(steps) and above[len(steps)] is not None}
            if kind == "windowFrames" or (hops and kind in ("windowOpener", "windowNavigate")) or (kind == "windowNavigate" and req.get("place") is not None):
                # (no lock is held: the other driver may ask this one meanwhile)
                asked = [req.get("place")]
                if kind == "windowNavigate":
                    asked.append({k: req.get(k) for k in ("origin", "url", "referrer", "replace", "activated")})
                if to == "opener":
                    answer = OPENER_LINK.ask(*asked, hops=hops) if OPENER_LINK is not None and WINDOW.get("opener") else None
                else:
                    answer = windows.ask(to, *asked, hops=hops) if windows is not None else None
                return {"ok": bool(answer and answer.get("opener")) if kind == "windowOpener" else answer}
            if kind == "windowOpener":
                # (whether a window that the page opened still has the page as its opener)
                return {"ok": windows is not None and not windows.disowned(to)[0]}
            if to == "opener":
                if OPENER_LINK is not None and WINDOW.get("opener"):
                    if kind == "windowMessage":
                        # (Firefox still makes a location change set after close(), whatever the site)
                        if closed_itself and not hops and not hears_closed_window(req["origin"], opener_origins[0], frames.site):
                            return {"ok": None}
                        # (the origin of a farther window may be unknown here: its driver decides)
                        OPENER_LINK.send({**message_between_tabs(rt, req), **farther, **({"afterClose": True} if closed_itself and hops else {})})
                    elif kind == "windowNavigate":
                        # (a javascript: URL is dropped by the other driver, without an exception)
                        if not is_javascript_url(req.get("url")) and not may_navigate_opener(req["origin"], *opener_origins[:2], frames.site):
                            return {"ok": {"refused": True}}
                        OPENER_LINK.send(location_change(rt, req))
                return {"ok": None}
            if windows is not None:
                if kind == "windowMessage":
                    windows.send(to, {**message_between_tabs(rt, req), **farther})
                elif kind == "windowNavigate":
                    gone, origin = windows.disowned(to)
                    if gone and not is_javascript_url(req.get("url")) and not may_navigate_opener(req["origin"], origin, None, frames.site):
                        return {"ok": {"refused": True}}
                    windows.send(to, location_change(rt, req))
                elif kind == "windowClose":
                    windows.send(to, {"kind": "close", **farther})
            return {"ok": None}

        def forget_history():
            """page.clear_history: what this driver keeps of the tab's earlier documents. The page's
            runtime forgets its own first, so a navigation it starts later brings none of it back."""
            tab_session.clear()
            frames.sessions.clear()
            page.referrer = ""
            entry_controls.clear()
            entry_states.clear()
            entry_posted.clear()
            entry_names.clear()
            frames.kept_files.clear()
            # (what the page now shown and its frames are made from was used since it was asked for)
            api.forget_posted(before=page.asked_at)
            for r in list(frames.runtimes):
                r.kept_frames = {}
            for frame in page.tab_frames.values():
                frame.update(docs={}, want=None)

        if frames.viewer:
            frames.window_op = window_op
            frames.has_opener = lambda: bool(WINDOW and WINDOW.get("opener")) and not disowned
            frames.forget_history = forget_history
            frames.close_windows = lambda timeout: windows.close_open(timeout) if windows is not None else (0, [])
            frames.running_windows = lambda: windows.running() if windows is not None else []
        if OPENER_LINK is not None:
            def from_opener(msg):
                nonlocal opener_origins, disowned
                kind = msg.get("kind")
                if msg.get("hops"):
                    if windows is not None:
                        windows.pass_down(msg)
                elif kind == "message":
                    deliver_window(dict(msg, kind="windowMessage", **{"from": viewer_windows.window_called(["opener", *(msg.get("via") or [])])}))
                elif kind == "navigate":
                    if msg.get("opener") and disowned:
                        disowned = False
                        if windows is not None:
                            windows.tell_origins()
                    deliver_window({"kind": "windowNavigate", "from": "opener", "origin": msg.get("origin"), "url": msg.get("url"),
                                    "request": msg.get("request"), "replace": bool(msg.get("replace")),
                                    # (window.open by the window's name says nothing of it: always a new entry)
                                    "activated": bool(msg.get("activated", True))})
                elif kind == "origins":
                    if WINDOW.get("opener"):
                        opener_origins = msg["origins"]
                        if windows is not None:
                            windows.tell_origins()
                elif kind == "close":
                    frames.viewer.close_window()
            OPENER_LINK.on_message = from_opener
            OPENER_LINK.on_ask = frames_here
            OPENER_LINK.on_farther_ask = lambda ask: windows.ask_below(ask) if windows is not None else None
            # (the opener's driver ended: so does this window)
            OPENER_LINK.on_end = frames.viewer.close_window
            OPENER_LINK.start()
        # a new bridge tab, after a drop: as this one, on the URL it ended at; with no tab at the start,
        # a lean one (SPEC decision 27: one that renders nothing)
        frames.setup_tab = (lambda: setup_tab(final, lean=True)) if TABLESS else (lambda: setup_tab(final))
        # (task 64af4) a page made from a checkpoint: its frame runtimes too, with their routes
        if CHECKPOINT_MANIFEST is not None:
            frames.restore_frames(CHECKPOINT_MANIFEST)
        checkpoint_thread = None
        if CHECKPOINT_SAVE:
            def save_later():
                time.sleep(CHECKPOINT_SAVE_AFTER)
                result = frames.checkpoint(CHECKPOINT_SAVE, timeout=CHECKPOINT_TIMEOUT, retire=os.environ.get("CHECKPOINT_EXIT") == "1")
                print(f"CHECKPOINT {json.dumps(result)}", flush=True)
            checkpoint_thread = threading.Thread(target=save_later, name="checkpoint", daemon=True)
            checkpoint_thread.start()
        try:
            frames.drive(t0)
        finally:
            if frames.checkpoint_retired and checkpoint_thread:
                checkpoint_thread.join()
            # A failed driver must not keep accepting input while process cleanup runs.
            # In particular EMFILE can leave the listener alive but no runtime-serving loop.
            if frames.viewer:
                frames.viewer.stop()
            frames.close()
            api.close()
            if windows is not None:
                windows.close_all()
        rc = proc.wait()
        fetches.close()
        page.close()
        if pageout:
            pageout.pop("thread").join()
        if PHONE:
            mrt_phone.fetch(env["MRT_DUMP_CONSOLE"])
        out = {"url": url, "document_url": doc["ok"]["url"], "bridge_tab_js_off": js_off,
               "document_bytes": doc["ok"]["length"] if doc["ok"].get("held") else len(doc["ok"]["body"] or ""),
               "document_route": "held" if doc["ok"].get("held") else "file",
               "exit": rc, "wall_s": round(time.time() - t0), "requests": requests}
        if RENDER:
            out["render"] = {"firefox": reference, "mini": rendered}
        if INTERACTIVE:
            if mirrored.get("input", {}).get("acts"):
                mirrored["input"]["acts"] = click_times(mirrored["input"]["acts"], mirrored.get("timeline", []))
            mirrored.pop("timeline", None)
            out["mirror"] = mirrored
            if frames.firefox_quit:
                out["firefox_quit"] = True
        if API_ROUTED:
            out["api_process"] = api.stats()
        if api_mem:
            out["api_memory"] = api_mem
        out["tab_ops"] = {k: {"calls": n, "ms": round(ms, 1)} for k, (n, ms) in sorted(tab_ops.items())}
        if idb_log:
            out["idb_log"] = idb_log
        out["slow_tab_ops"] = slow_ops
        out["ops_at_bound"] = at_bound
        out["ws_calls"] = {k: {"calls": n, "ms": round(ms, 1)} for k, (n, ms) in sorted(ws_calls.items(), key=lambda kv: str(kv[0]))}
        out["idb_calls"] = {k: {"calls": n, "ms": round(ms, 1), "firefox_ms": f, "pending": p} for k, (n, ms, f, p) in sorted(idb_calls.items(), key=lambda kv: str(kv[0]))}
        # whether the run had a bridge tab: from the start, or made at the first request that needed one
        out["bridge_tab"] = (frames.tab_made or {"made": False}) if TABLESS else {"made": "at start"}
        if frames.viewer:
            out["viewer"] = dict(frames.viewer.stats, runtime_pid=proc.pid)
            out["navigations"] = navigations
            out["final_url"] = page.url
            if windows is not None:
                out["windows"] = windows.log
        if frames.ipc_denied:
            out["ipc_denied"] = frames.ipc_denied
        if NO_FIREFOX:
            out["firefox_started"] = False
            out["environment_file"] = env_path
            out["unsupported_ops"] = frames.unsupported_ops
        if heap:
            out["heap_scan"] = heap
        if pageout:
            out["pageout"] = pageout
        if frames.background:
            out["background"] = frames.background.result()
        if PHONE:
            out["phone"] = {"bridge": "release Fenix (Marionette over adb)", "viewport": [view_w, view_h]}
        if forced_viewport:
            out["viewport_source"] = {**viewport_source, "viewport": [view_w, view_h], "inner": forced_inner,
                                      "bridge_viewport": bridge_viewport}
        if bridge_mem:
            out["bridge_memory"] = bridge_mem
        if proxy:
            out["replay"] = {"mode": replay.MODE, "log": os.path.relpath(proxy.log, HERE)}
        if frames.recovery:
            out["bridge_recovery"] = frames.recovery
        if len(frames.runtimes) > 1 or frames.refused:
            out["frames"] = frames.frame_reports()
            out["frame_loop"] = frames.loop_stats()
        if report:
            out.update(report)
        else:
            out["error"] = page.error if page.killed else f"no report (exit {rc}; see {os.path.relpath(OUT_DIR, HERE)}/{name}.log)"
        if NO_FIREFOX and environment_errors:
            out["environment_errors"] = environment_errors
            out["error"] = environment_errors[0]
        if NO_FIREFOX and frames.unsupported_ops:
            out["error"] = "Firefox-only operations requested: " + ", ".join(sorted(frames.unsupported_ops))
        return out
    finally:
        if viewer_service is not None:
            viewer_service.close()
        if frames is not None and frames.kept_files is not None:
            frames.kept_files.clear()
        if proc is not None and proc.poll() is None:
            proc.kill()
            proc.wait()
        if proc is not None:
            for stream in (proc.stdin, proc.stdout):
                if stream is not None:
                    stream.close()
        if api is not None:
            api.close()
            api.forget_posted()
        if m is not None:
            if PHONE:
                mrt_phone.close_bridge(m)
            else:
                firefox_exit.close(m)
        if proxy:
            proxy.close()


out_file = os.path.join(HERE, os.environ.get("MINI_OUT", "mini_realsites_replay.json" if replay.MODE else "mini_realsites.json"))
results = json.load(open(out_file)) if os.path.exists(out_file) else {}
if CONTROL_ENABLED:
    # runtime control: the listener first, then each runtime opened into its slot, run here
    import http_viewer, runtime_control
    # page.evaluate's helper (runtime_control.js) runs before the page's scripts in every runtime of
    # the service, the frames' too (they inherit this environment); a caller's own script after it
    helper = os.path.join(HERE, "runtime_control.js")
    if os.environ.get("MRT_EVAL_BEFORE"):
        os.makedirs(OUT_DIR, exist_ok=True)
        combined = os.path.join(OUT_DIR, "control-eval-before.js")
        with open(combined, "w") as f:
            f.write(open(helper).read() + "\n;\n" + open(os.environ["MRT_EVAL_BEFORE"]).read())
        helper = combined
    os.environ["MRT_EVAL_BEFORE"] = helper
    if VIEWER_MCP:
        # the MCP endpoint at /mcp, beside the viewer on the ASGI frontend; its own bearer token
        import mcp_service, viewer_asgi
        service = viewer_asgi.Service(VIEWER_HTTP, http_viewer.Viewer.idle())
        app = runtime_control.Application(service, VIEWER_MCP)
        os.makedirs(OUT_DIR, exist_ok=True)
        service.mcp = mcp_service.Endpoint(app, service, log_file=os.path.join(OUT_DIR, "mcp.log"))
    else:
        service = http_viewer.Service(VIEWER_HTTP, http_viewer.Viewer.idle())
        app = runtime_control.Application(service, None if VIEWER_MCP_STDIO else VIEWER_CONTROL)
    app.broker.file_folders = runtime_control.FileFolders(json.loads(os.environ.get("VIEWER_MCP_FILES", "[]")))
    service.start(on_signal=app.stop)
    print(f"VIEWER_URL {service.url}", flush=True)
    if VIEWER_MCP:
        print(f"MCP {service.origin}/mcp token file {VIEWER_MCP}", flush=True)
    elif VIEWER_CONTROL:
        print(f"CONTROL {service.origin}/control/ token file {VIEWER_CONTROL}", flush=True)
    if NAMES:
        app.request_open(SITES[NAMES[0]])

    def run_slot(url):
        name = NAMES[0] if NAMES else "page"
        result = run(name, url, app)
        results[name] = result
        json.dump(results, open(out_file, "w"), indent=1)
        return result
    stdio_failed = threading.Event()
    if VIEWER_MCP_STDIO:
        import anyio, mcp_service

        def run_mcp_stdio():
            try:
                anyio.run(mcp_service.serve_stdio, app, mcp_stdin, mcp_stdout, os.path.join(OUT_DIR, "mcp.log"))
            except Exception:
                stdio_failed.set()
                raise
            finally:
                app.stop()

        threading.Thread(target=run_mcp_stdio, name="mcp-stdio", daemon=True).start()
    app.serve(run_slot)
    os._exit(1 if stdio_failed.is_set() else 0)
for name in NAMES:
    # RESUME=1: a site already in the results without an error is kept, not run again (a collection
    # of many sites taken up where it stopped)
    if os.environ.get("RESUME") == "1" and isinstance(results.get(name), dict) and "error" not in results[name] \
            and not (results[name].get("background") or {}).get("error"):
        print(name, "kept (RESUME=1)", flush=True)
        continue
    try:
        results[name] = run(name, SITES[name])
    except Exception as e:
        import traceback
        traceback.print_exc()
        results[name] = {"url": SITES[name], "error": repr(e)[:300]}
    if OPENER_LINK is not None:
        # a new window's end (GAPS B188): its document did not load, or it closed
        if not OPENER_LINK.ready_sent:
            OPENER_LINK.send({"kind": "failed", "why": results[name].get("error") or "the window ended before it was shown"})
        OPENER_LINK.send({"kind": "closed"})
    if PHONE and mrt_phone.SCRATCH:
        # the bridge app's scratch profile: its tabs at the start, what was closed and removed
        results[name]["scratch"] = dict(mrt_phone.SCRATCH_STATE)
        mrt_phone.SCRATCH_STATE.clear()
    r = results[name]
    print(name, "error" if "error" in r else "ok", r.get("error", ""), "| uss", r.get("uss_mb"), "js", r.get("js_mb"), "dom", r.get("dom_mb"),
          "elements", r.get("elements_all"), "scripts", r.get("scripts"), "errors", r.get("js_errors"), "wall", r.get("wall_s"), flush=True)
    json.dump(results, open(out_file, "w"), indent=1)
if PHONE and mrt_phone.SCRATCH:
    # the phone's GeckoView config, debug app and forwards as the first scratch run found them, the
    # scratch profiles removed from the app side (the harness's scratch_fenix.restore)
    results["_scratch_restore"] = mrt_phone.scratch_fenix.restore()
    print("scratch restore", json.dumps(results["_scratch_restore"])[:500], flush=True)
    json.dump(results, open(out_file, "w"), indent=1)
os._exit(1 if NO_FIREFOX and any("error" in results[name] for name in NAMES) else 0)
