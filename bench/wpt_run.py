"""Upstream Web Platform Tests in the mini runtime, standalone (NO_FIREFOX=1: no renderer, no bridge).

WPT's own server, wptserve, serves the tree (bench/wpt_serve.py, in a process of its own): the
`.any.js` / `.window.js` / `.worker.js` wrappers and their worker variants, `.sub.` templates,
`.headers` files, the Python handlers (`redirect.py`, `echo.py`, ...) and the stash. Its hosts are
localhost.localdomain with its www/www1/www2 subdomains (one site, as web-platform.test is for
wptrunner) and the alt host localhost (another site), on two HTTP ports each; systemd-resolved maps
every `*.localhost` and `*.localhost.localdomain` name to the loopback, so no hosts file is needed.
/resources/testharnessreport.js is the reporter in bench/wpt/serve/, which prints each test's result
on the console. The tests are the testharness tests of WPT's manifest rules (tools/manifest), with
the URLs wptrunner gives them. Each test file runs in its own `realsite` through mini_realsites.py.
Results are machine-readable JSON (wpt-results format: one entry per test file with its harness
status and subtests), and a summary is printed.

usage:
  python3 -S bench/wpt_run.py [paths ...]       paths relative to the WPT root; default: dom webidl
  WPT_ROOT=...      the WPT tree (default: firefox-hibernate's testing/web-platform/tests)
  WPT_OUT=...       results JSON (default: bench/wpt/results.json)
  WPT_JOBS=N        tests run at once (default 8)
  WPT_TIMEOUT=S     wall seconds per test file (default 60)
  WPT_FILTER=re     only test files whose path matches
  WPT_HIBERNATE=1   the hibernate/wake pass: each page hibernates and wakes before its first task
                    after load (realsite MRT_HIBERNATE_AT=0 MRT_WAKE_AT=0), so every test's
                    asynchronous part runs on a woken page; compare with a run without it
  WPT_CHECKPOINT=1  the persistent checkpoint pass (task 4726a): each page is prepared for
                    checkpoints, saved before its first task after load and made again from the
                    image in a fresh process image (realsite MRT_CHECKPOINT_AT=0: exec with
                    --restore), so every test's asynchronous part runs on a restored page; a page
                    the save refuses runs on in its source process, and its entry names the reason
                    (`checkpoint`: restored, refused: <reason>, or none: no task after load)
  WPT_CHECKPOINT_JSON=1  with WPT_CHECKPOINT, save JSON images (format 35, realsite --checkpoint-json)
                    instead of binary ones, to compare the formats (task dbd7c)
  WPT_KEEP=1        keep the work dir in /tmp (logs, per-file results, wptserve's files; about
                    80 MB a run); without it the dir is removed when the run ends
The task: 3ac91 (DOM and Web IDL conformance), stage 11 df66f; TESTING-GUIDE "DOM and Web IDL conformance".
"""
import concurrent.futures
import json
import os
from pathlib import Path
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request

HERE = Path(__file__).resolve().parent
WPT_ROOT = Path(os.environ.get("WPT_ROOT", "/home/thinker/progm/firefox-hibernate/testing/web-platform/tests"))
OUT = Path(os.environ.get("WPT_OUT", HERE / "wpt" / "results.json"))
JOBS = int(os.environ.get("WPT_JOBS", "8"))
TIMEOUT = int(os.environ.get("WPT_TIMEOUT", "60"))
FILTER = re.compile(os.environ.get("WPT_FILTER", ""))
HIBERNATE = os.environ.get("WPT_HIBERNATE") == "1"
CHECKPOINT = os.environ.get("WPT_CHECKPOINT") == "1"
CHECKPOINT_JSON = os.environ.get("WPT_CHECKPOINT_JSON") == "1"
KEEP = os.environ.get("WPT_KEEP") == "1"
# wptserve's python: any python3 with its site packages (the tree brings its own third-party modules)
SERVE_PYTHON = os.environ.get("WPT_SERVE_PYTHON", "/usr/bin/python3")

# testharness.js status codes
TEST_STATUS = ["PASS", "FAIL", "TIMEOUT", "NOTRUN", "PRECONDITION_FAILED"]
HARNESS_STATUS = ["OK", "ERROR", "TIMEOUT", "PRECONDITION_FAILED"]

# The browser's host and the alt host (wptserve config `browser_host`, `alternate_hosts`).
HOST = "localhost.localdomain"
ALT_HOST = "localhost"


def reserve_ports(n):
    """n sockets on free TCP ports of the loopback, which keep the ports for wptserve while they are open.

    They are bound but do not listen, with SO_REUSEADDR as wptserve's own sockets: so wptserve can bind
    the ports, and the kernel gives them to nobody who asks for any free port."""
    socks = []
    for _ in range(n):
        s = socket.socket()
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        s.bind(("127.0.0.1", 0))
        socks.append(s)
    return socks


def accepts(port):
    """Whether a server listens on the loopback's `port`."""
    try:
        socket.create_connection(("127.0.0.1", port), timeout=1).close()
        return True
    except OSError:
        return False


def start_server(work, tries=3):
    """wptserve over WPT_ROOT; returns (process, its HTTP port, its HTTPS port). Its config: the
    hosts above, two ports per scheme that tests name (`ports[http][1]`, get-host-info.sub.js's
    https ports), the reporter and testdriver aliases, and certificates for the hosts that wptserve
    makes with openssl (its `openssl` mode: a CA of its own in the work dir, which the runtime's
    API process trusts through API_CA).

    It returns once every port answers. The ports stay reserved until stop_server: when one of
    wptserve's servers cannot bind its port, wptserve ends the others too, some seconds later. wptserve
    chooses one more port itself (its stash) and ends at once when another program takes that one first:
    then it is started again, `tries` times in all."""
    reserved = reserve_ports(10)
    p = [s.getsockname()[1] for s in reserved]
    config = {
        "browser_host": HOST, "alternate_hosts": {"alt": ALT_HOST}, "server_host": "127.0.0.1",
        "check_subdomains": False,
        "ports": {"http": p[0:2], "https": p[2:4], "http-local": [p[4]], "http-public": [p[5]],
                  "https-local": [p[6]], "https-public": [p[7]], "ws": [p[8]], "wss": [p[9]],
                  "webtransport-h3": [], "dns": []},
        "aliases": [{"url-path": "/resources/testharnessreport.js", "local-dir": str(HERE / "wpt" / "serve")},
                    {"url-path": "/resources/testdriver-vendor.js", "local-dir": str(HERE / "wpt" / "serve")},
                    # the runner's own equivalents of upstream files it cannot run (bench/wpt/tests)
                    {"url-path": "/mrt-tests/", "local-dir": str(HERE / "wpt" / "tests")}],
        "logging": {"level": "warning", "suppress_handler_traceback": False},
        "ssl": {"type": "openssl", "openssl": {"openssl_binary": "openssl", "base_path": str(work / "certs"),
                                               "password": "web-platform-tests", "force_regenerate": True,
                                               "duration": 30, "base_conf_path": None}},
    }
    cfg = work / "wptserve.json"
    cfg.write_text(json.dumps(config, indent=1))
    log = open(work / "wptserve.log", "w")
    proc = subprocess.Popen([SERVE_PYTHON, str(HERE / "wpt_serve.py"), "serve", str(WPT_ROOT), str(cfg)],
                            stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
    proc.reserved_ports = reserved
    url = f"http://{HOST}:{p[0]}/resources/testharnessreport.js"
    for _ in range(300):
        if proc.poll() is not None:
            stop_server(proc)
            if tries > 1:
                return start_server(work, tries - 1)
            raise SystemExit(f"wptserve ended (exit {proc.returncode}); see {work / 'wptserve.log'}")
        try:
            urllib.request.urlopen(url, timeout=1).read()
            if all(accepts(port) for port in p):
                return proc, p[0], p[2]
        except OSError:
            pass
        time.sleep(0.1)
    silent = [port for port in p if not accepts(port)]
    stop_server(proc)
    raise SystemExit(f"wptserve did not answer {url} or its ports {silent}; see {work / 'wptserve.log'}")


def stop_server(proc):
    try:
        os.killpg(proc.pid, signal.SIGTERM)
        proc.wait(timeout=10)
    except (ProcessLookupError, subprocess.TimeoutExpired):
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        proc.wait()
    for s in proc.reserved_ports:
        s.close()


# Firefox's WPT preferences that change what the page sees (testing/profiles/unittest-features/user.js
# dom.w3c_touch_events.enabled=1, and testing/web-platform/meta/dom/events/__dir__.ini's
# dom.w3c_touch_events.legacy_apis.enabled): TouchEvent and the ontouch* handlers. The runtime takes
# them from its environment recording's names (bridge.js touchEnabled), so the runner gives it the
# native default environment with those names added.
TOUCH_HANDLERS = ["ontouchstart", "ontouchend", "ontouchmove", "ontouchcancel"]


def write_environment(work):
    """API_ENV for every test: mrt-api's default environment as Firefox's WPT profile changes it."""
    api = os.environ.get("API_BIN", str(HERE.parent / "mrt-api" / "target" / "release" / "mrt-api"))
    env = json.loads(subprocess.check_output([api, "--default-env"], text=True))
    for entry in env["entries"].values():
        names = entry.setdefault("names", {})
        for owner in ("HTMLElement", "Document", "window"):
            names[owner] = sorted(set(names.get(owner, [])) | set(TOUCH_HANDLERS))
    path = work / "wpt-env.json"
    path.write_text(json.dumps(env, indent=1))
    return path


def test_files(paths):
    """The testharness test URLs under `paths`, as wptrunner names them (bench/wpt_serve.py list)."""
    return [t["url"] for t in test_list(paths)]


def test_list(paths):
    """[{url, timeout, testdriver}] under `paths` (bench/wpt_serve.py list)."""
    out = subprocess.run([SERVE_PYTHON, str(HERE / "wpt_serve.py"), "list", str(WPT_ROOT), *paths],
                         capture_output=True, text=True, check=True).stdout
    return json.loads(out)


# How long after its load a test's runtime runs its timers at most (realsite --timer-limit, 15 s by
# default): past testharness.js's own timeout, 10 s, or 60 s for a test the manifest marks long, so a
# test that waits for something that never comes ends as TIMEOUT with its results, not with none. The
# clock is real (task 8586b): a test that reports ends there (MRT_END_ON_CONSOLE), as in wptrunner.
TIMER_LIMIT_MS = {None: 15_000, "long": 65_000}


def run_one(test, ports, work, timeout=None):
    """One test file in its own runtime; returns its result entry."""
    case = re.sub(r"[^A-Za-z0-9]+", "_", test).strip("_")[-150:]
    # (an .https. file over https, as wptrunner loads it: its document is a secure context)
    https = ".https." in test.split("?", 1)[0].rsplit("/", 1)[-1]
    url = f"https://{HOST}:{ports[1]}{test}" if https else f"http://{HOST}:{ports[0]}{test}"
    out = work / (case + "-result.json")
    logs = work / "logs"
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(("MRT_", "API_", "REALSITE", "REPLAY", "BRIDGE_", "MINI_", "WPT_"))
           and k not in ("INTERACTIVE", "INTERACTIVE_S", "RENDER", "HEAP_SCAN", "DISPLAY", "WAYLAND_DISPLAY")}
    env.update(NO_FIREFOX="1", FIREFOX_BIN="/nonexistent/firefox",
               REALSITES_PROFILE=str(work / "empty-profile"), ONLY=case,
               EXTRA_SITES=json.dumps({case: url}), MINI_OUT=str(out), MINI_DIR=str(logs),
               REALSITE_ARGS=f"--console --timer-limit {TIMER_LIMIT_MS.get(timeout, 15_000)}" + (" --checkpoint-json" if CHECKPOINT and CHECKPOINT_JSON else ""), WALL_LIMIT=str(TIMEOUT), API_ENV=str(work / "wpt-env.json"), API_CA=str(work / "certs" / "cacert.pem"), TESTDRIVER="1",
               MISSING_LOG="0",   # its proxies would sit in the prototype chains the tests walk
               MRT_END_ON_CONSOLE="WPTRESULT ")
    if HIBERNATE:
        env.update(MRT_HIBERNATE_AT="0", MRT_WAKE_AT="0")
    if CHECKPOINT:
        (work / "images").mkdir(exist_ok=True)
        env.update(CHECKPOINT_PROFILE="wpt-checkpoint", MRT_CHECKPOINT_AT="0", MRT_CHECKPOINT_IMAGE=str(work / "images" / (case + ".ckpt")))
    logs.mkdir(exist_ok=True)
    logfile = logs / (case + ".log")
    driver_log = logs / (case + ".driver.log")
    # An earlier run of the same page must not answer for this one.
    logfile.unlink(missing_ok=True)
    out.unlink(missing_ok=True)
    t0 = time.time()
    # Its own process group, so a timeout also ends the realsite and mrt-api it started.
    with open(driver_log, "w") as driver_err:
        proc = subprocess.Popen([sys.executable, "-S", str(HERE / "mini_realsites.py")], env=env,
                                stdout=subprocess.DEVNULL, stderr=driver_err, start_new_session=True)
    try:
        rc = proc.wait(timeout=TIMEOUT + 30)
    except subprocess.TimeoutExpired:
        rc = "timeout"
    finally:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        proc.wait()
    entry = {"test": test, "subtests": [], "status": "TIMEOUT" if rc == "timeout" else "CRASH", "message": None,
             "duration": round(time.time() - t0, 2)}
    log = logfile.read_text(errors="replace") if logfile.exists() else ""
    if HIBERNATE:
        # (a page with no task after its load never hibernates: its whole test ran during the load)
        entry["hibernated"] = "woken before the task" in log
    if CHECKPOINT:
        refused = [l.split("checkpoint: refused: ", 1)[1] for l in log.splitlines() if "checkpoint: refused: " in l]
        entry["checkpoint"] = ("restored" if "realsite: restored from" in log else "restore failed") if "checkpoint: restoring by exec" in log else \
            "refused: " + refused[0] if refused else "none"
    m = None
    # (not splitlines: a test's name can hold U+2028 or U+0085, which JSON.stringify leaves as they are)
    for line in log.split("\n"):
        if "WPTRESULT " in line:
            m = line.split("WPTRESULT ", 1)[1]
    if m:
        try:
            res = json.loads(m)
            entry["status"] = HARNESS_STATUS[res["status"]]
            entry["message"] = res["message"]
            entry["subtests"] = [{"name": t["name"], "status": TEST_STATUS[t["status"]], "message": t["message"]}
                                 for t in res["tests"]]
        except (ValueError, KeyError, IndexError) as e:
            entry["message"] = f"unparsable result: {e}"
    else:
        tail = [l for l in log.splitlines() if "rror" in l][-3:]
        entry["message"] = f"no result (exit {rc}); " + " | ".join(driver_error(out, case, driver_log) + tail)[:600]
    return entry


def driver_error(out, case, driver_log):
    """Why mini_realsites.py ended without a page, as a list of at most one line: the error in its
    result file (such as a document that could not be fetched, when no runtime was started and the
    page has no log), else the last line it wrote on stderr."""
    try:
        error = json.loads(out.read_text())[case].get("error")
    except (OSError, ValueError, KeyError):
        error = None
    if error:
        return [error]
    return driver_log.read_text(errors="replace").strip().splitlines()[-1:]


def main():
    paths = sys.argv[1:] or ["dom", "webidl"]
    listed = [t for t in test_list(paths) if FILTER.search(t["url"])]
    tests = [t["url"] for t in listed]
    timeouts = {t["url"]: t["timeout"] for t in listed}
    work = Path(tempfile.mkdtemp(prefix="mrt-wpt-"))
    # (kept when wptserve does not start: the error names its log in the work dir)
    write_environment(work)
    server, http_port, https_port = start_server(work)
    results = []
    print(f"{len(tests)} test files, {JOBS} at a time; work dir {work}"
          f"{' (kept: WPT_KEEP=1)' if KEEP else ' (removed at the end; WPT_KEEP=1 keeps it)'}", flush=True)
    try:
        with concurrent.futures.ThreadPoolExecutor(JOBS) as pool:
            futures = {pool.submit(run_one, t, (http_port, https_port), work, timeouts[t]): t for t in tests}
            for i, fut in enumerate(concurrent.futures.as_completed(futures), 1):
                r = fut.result()
                results.append(r)
                p = sum(s["status"] == "PASS" for s in r["subtests"])
                print(f"[{i}/{len(tests)}] {r['status']:8} {p}/{len(r['subtests'])} {r['test']}", flush=True)
    finally:
        stop_server(server)
        # About 80 MB a run; hundreds of them filled the /tmp quota (EDQUOT) in task 5bd41.
        if not KEEP:
            shutil.rmtree(work, ignore_errors=True)
    results.sort(key=lambda r: r["test"])
    rev = subprocess.run(["git", "-C", str(HERE.parent), "rev-parse", "--short", "HEAD"], capture_output=True, text=True).stdout.strip()
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps({"run_info": {"product": "mini-runtime realsite (NO_FIREFOX=1)", "revision": rev, "server": "wptserve", "host": HOST, "hibernate_wake": HIBERNATE, "checkpoint": CHECKPOINT,
                                            "wpt_root": str(WPT_ROOT), "paths": paths,
                                            "date": time.strftime("%Y-%m-%dT%H:%M:%S%z")},
                               "results": results}, indent=1) + "\n")
    sub = [s for r in results for s in r["subtests"]]
    files_ok = sum(r["status"] == "OK" for r in results)
    print(f"files: {len(results)}, harness OK {files_ok}; subtests: {len(sub)}, "
          f"PASS {sum(s['status'] == 'PASS' for s in sub)}; written {OUT}")
    if CHECKPOINT:
        outcomes = {}
        for r in results:
            outcomes[r.get("checkpoint")] = outcomes.get(r.get("checkpoint"), 0) + 1
        print("checkpoint: " + ", ".join(f"{n} {k}" for k, n in sorted(outcomes.items(), key=lambda kv: -kv[1])))


if __name__ == "__main__":
    main()
