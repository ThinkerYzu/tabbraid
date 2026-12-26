#!/usr/bin/env python3
"""Run the Python tests (bench/test_*.py and tools/test_*.py) in parallel:

    python3 tools/run_tests.py                            every test that needs no Firefox
    python3 tools/run_tests.py --browser                  those that drive Firefox too
    python3 tools/run_tests.py test_api_idb test_http_viewer.Protocol
    python3 tools/run_tests.py -k frame_ad --browser      tests with "frame_ad" in their names
    python3 tools/run_tests.py --list [TEST ...]          only print the names

Each test runs in a process and a temporary folder of its own, --jobs of them at once. Then
the timing checks (TIMING), as a busy machine can fail them: those that mostly wait a few at once
(WAITING), then most others two at once, then the most sensitive one at a time (ALONE). Then each test
that failed runs again, alone. A test ends in one of these groups:

    passed          passed the first time
    failed twice    failed, and failed again alone
    unreliable      failed, then passed alone: this is not a pass, and its first log is kept
    skipped         with the reason it gave

A test that ends without a result (a crash, --timeout, a failed setUpClass) failed; so did a file that
cannot be loaded, as FILE.File.cannot_be_loaded. The exit status is 1
when a test failed twice, 2 when the run is not valid (nothing selected, interrupted, or the build or
the tests changed meanwhile), else 0; unreliable tests alone give 0, and are named at the end.
If TASKTREE_FAILED or TASKTREE_UNRELIABLE names a file, the names of the tests that failed twice, or of
the unreliable ones, are written there, one per line.

--browser needs FIREFOX_BIN and a Python with marionette_driver (Firefox's ./mach python). Marionette
always listens on port 2828, so each of these tests gets a network of its own (unshare); without that
they run one at a time. The MCP tests need tools/requirements-mcp.txt: --mcp-python names a Python that
has it, when this one does not.

Everything is written under --work (or TABBRAID_TEST_WORK, or the system's temporary folder): scratch
files, deleted at the end, and logs/<run>/ with results.json and the log of each failure. Only the timing
checks have their scratch files in memory (--timing-work): on a busy hard disk, making or renaming a file
can wait for many seconds, and a check then fails on its limit. With eatmydata
installed, fsync does nothing in the tests: Firefox and SQLite call it often, and on a hard disk several
Firefox at once then wait mostly for each other.
"""
import argparse
import concurrent.futures
import ctypes
import fnmatch
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]

# The checks that fail when the machine is slow to answer, by file: a method, or Class.method. A test that only gives up waiting after a generous time is not one of them.
TIMING = {
    # an answer within 0.5 or 1 s, while something else is slow on purpose
    "test_api_processes": ["test_other_site_does_not_wait", "test_media_job_leaves_the_site_free",
                           "test_close_does_not_wait_for_the_frame_state"],
    # an answer within 0.5 s; keys sent within 8 ms; a policy script's budget of a few ms
    "test_http_viewer": ["test_one_poll_waits_while_other_calls_answer", "test_browser_keydown_sent_at_once",
                         "test_frame_ad_policy_script", "test_frame_ad_policy_script_overrun",
                         "test_frame_ad_policy_script_setup_loop",
                         # a page still visible 0.3 s after a page tool's call
                         "test_page_tools_keep_page_visible"],
    # answers within 2 s, or often enough, while a page's script never ends; a whole page read in one
    # call, which stops after 0.3 s and leaves the rest for the next
    # (and no pause of 1 s in a page's 50 ms timer while a server holds its scripts back)
    "test_mcp": ["test_flow", "test_slow_written_scripts_do_not_hold_the_page",
                 "test_slow_written_loads_do_not_hold_the_page"],
    # (and a 100 ms timer's ticks while page tools keep the page visible)
    "test_mcp_service": ["test_runaway_script_terminates_only_the_runtime", "test_read", "test_page_tools_keep_page_visible"],
    # a turn's limit within 0.5 s; loops over a page within 500 ms; whole pages read in one call; a
    # script that never ends stopped within 15 s, with answers within 1 s meanwhile
    "test_runtime_control": ["test_synchronous_turn_limit", "test_reading_selected_of_each_option",
                             "test_setting_selected_of_each_option", "test_writing_an_attribute_of_each_member",
                             "Read.*", "test_synchronous_loop_terminates_the_runtime",
                             "test_microtask_flood_terminates_the_runtime"],
    # when the slow script notice comes, goes and does not come again, by the clock
    "test_slow_script": ["*"],
}

# Those of TIMING that mostly wait, and whose limits are seconds: --waiting-jobs of them run at once.
# The others of TIMING run --timing-jobs at once, except those in ALONE.
WAITING = {
    "test_mcp": ["test_flow", "test_slow_written_scripts_do_not_hold_the_page",
                 "test_slow_written_loads_do_not_hold_the_page"],
    "test_mcp_service": ["test_page_tools_keep_page_visible"],
    "test_slow_script": ["*"],
}

# Those of TIMING that a delay of a fraction of a second fails, one at a time: most compare what one page.read gives, which stops after 0.3 s.
ALONE = {
    "test_mcp_service": ["test_read"],
    "test_runtime_control": ["Read.test_click_by_reference", "Read.test_default_values_are_sanitized", "Read.test_form_fields",
                             "Read.test_long_page_and_cursors", "Read.test_no_page_code_runs", "Read.test_shadow_trees",
                             "Read.test_text_links_and_buttons"],
}


def listed(table, stem, name):
    """The patterns of `table` (TIMING, WAITING, ALONE) that name this test"""
    return [p for p in table.get(stem, ()) if fnmatch.fnmatch(name if "." in p else name.split(".")[1], p)]


# Every test of these files starts Firefox; elsewhere such a test is skipped without VIEWER_BROWSER=1.
FIREFOX_FILES = ("test_checkpoints_firefox",)
# WebGL does not work in a headless Firefox: these get an X server (xvfb-run) instead.
NEEDS_DISPLAY = "test_browser_webgl*"

# A folder in memory, where there is one: the default of --timing-work.
MEMORY = f"/dev/shm/tabbraid-tests-{os.getuid()}" if os.access("/dev/shm", os.W_OK) else ""

UNLOADED = "File.cannot_be_loaded"  # stands for the tests of a file that Python cannot import
MARK = "TABBRAID_TEST_PIECE"  # in the environment of everything a test starts
NO_FSYNC = ["eatmydata"] if shutil.which("eatmydata") else []
OWN_NETWORK = ["unshare", "--map-current-user", "--keep-caps", "-n", "sh", "-c",
               'ip link set lo up && exec setpriv --inh-caps=-all --ambient-caps=-all "$@"', "sh"]


# ---- the process of one test, or of a file's listing

def load(path):
    import importlib
    sys.path.insert(0, str(Path(path).parent))
    return importlib.import_module(Path(path).stem)


def cases(suite):
    import unittest
    for test in suite:
        if isinstance(test, unittest.TestSuite):
            yield from cases(test)
        else:
            yield test


def list_file(path, out):
    """Write the names of a file's tests, and which of them are skipped without VIEWER_BROWSER"""
    import unittest
    found = []
    for test in cases(unittest.defaultTestLoader.loadTestsFromModule(load(path))):
        method = getattr(test, test._testMethodName)
        reason = next((o.__unittest_skip_why__ for o in (type(test), method) if getattr(o, "__unittest_skip__", False)), "")
        found.append([f"{type(test).__name__}.{test._testMethodName}", "VIEWER_BROWSER" in reason])
    # (a class with two names in its file is listed twice, but it is one test)
    Path(out).write_text(json.dumps(list(dict(found).items())))


def run_one(path, name, out, timeout):
    """Run one test and write its status and the reason of a skip"""
    import faulthandler
    import unittest
    faulthandler.dump_traceback_later(timeout, exit=False)

    class Result(unittest.TextTestResult):
        skip = None

        def addSkip(self, test, reason):
            super().addSkip(test, reason)
            self.skip = reason

    suite = unittest.defaultTestLoader.loadTestsFromName(name, load(path))
    result = unittest.TextTestRunner(verbosity=2, resultclass=Result).run(suite)
    if not result.wasSuccessful():  # (an unexpected success too)
        status = "failed"
    elif result.skip is not None:
        status = "skipped"
    else:
        status = "passed" if result.testsRun == 1 else "failed"
    Path(out).write_text(json.dumps({"status": status, "reason": result.skip}))


# ---- the runner

class Test:
    def __init__(self, path, name, browser):
        self.path, self.name, self.browser = path, name, browser
        self.id = f"{path.stem}.{name}"
        self.timing = bool(listed(TIMING, path.stem, name))
        self.waiting = self.timing and bool(listed(WAITING, path.stem, name))
        self.alone = self.timing and bool(listed(ALONE, path.stem, name))
        self.display = browser and fnmatch.fnmatch(name.split(".")[1], NEEDS_DISPLAY)
        self.first = self.second = None  # {"status", "reason", "seconds", "log"}

    @property
    def group(self):
        if self.first is None:
            return "not run"
        if self.first["status"] != "failed":
            return self.first["status"]
        if self.second is None:
            return "not run again"
        return "unreliable" if self.second["status"] == "passed" else "failed twice"


def marked(mark):
    """The processes a test started that still run, and their children (a Firefox content process
    does not let its environment be read)."""
    want, parent, found = f"{MARK}={mark}".encode(), {}, set()
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            stat = (entry / "stat").read_text().rpartition(")")[2].split()
            if stat[0] in "ZX":
                continue
            parent[int(entry.name)] = int(stat[1])
            if want in (entry / "environ").read_bytes().split(b"\0"):
                found.add(int(entry.name))
        except OSError:
            continue
    while True:
        more = {p for p, up in parent.items() if up in found} - found
        if not more:
            return found
        found |= more


def end_processes(mark, grace):
    """End what a test left running; returns the names of what still ran after `grace` seconds."""
    end = time.monotonic() + grace
    while (left := marked(mark)) and time.monotonic() < end:
        time.sleep(0.1)
    names = []
    for pid in left:
        try:
            names.append(Path(f"/proc/{pid}/comm").read_text().strip())
        except OSError:
            pass
    end = time.monotonic() + 10
    while left and time.monotonic() < end:
        for pid in left:
            try:
                os.kill(pid, signal.SIGKILL)
            except OSError:
                pass
        time.sleep(0.05)
        left = marked(mark)
    return sorted(names)


def fingerprint():
    """What a run tests: the two binaries, and the sources Python and the runtime read"""
    digest = hashlib.sha256()
    for path in (Path(os.environ.get("REALSITE_BIN", ROOT / "mrt-js/target/release/realsite")),
                 Path(os.environ.get("API_BIN", ROOT / "mrt-api/target/release/mrt-api")),
                 *sorted(p for d in ("bench", "tools") for p in (ROOT / d).iterdir() if p.suffix in (".py", ".js"))):
        digest.update(str(path).encode())
        digest.update(path.read_bytes() if path.is_file() else b"missing")
    return digest.hexdigest()


class Run:
    def __init__(self, args):
        self.args = args
        base = Path(args.work).resolve()
        # (short: a Unix socket's path in it has at most 107 bytes)
        self.scratch = self.scratch_in(base)
        self.timing_scratch = self.scratch_in(Path(args.timing_work).resolve()) if args.timing_work else self.scratch
        self.logs = base / "logs" / (time.strftime("%Y%m%d-%H%M%S") + f"-{os.getpid()}")
        self.count = 0
        self.lock = threading.Lock()
        self.stopping = False
        if args.mcp_python:
            self.mcp_packages = subprocess.run([args.mcp_python, "-c", "import mcp, os; print(os.path.dirname(os.path.dirname(mcp.__file__)))"],
                                               capture_output=True, text=True, check=True).stdout.strip()
        self.own_network = subprocess.run([*OWN_NETWORK, "true"], capture_output=True).returncode == 0

    def scratch_in(self, base):
        """Make this run's scratch folder in `base`, and delete those of runs that were killed"""
        base.mkdir(parents=True, exist_ok=True)
        for old in base.glob("s[0-9]*"):
            if old.name[1:].isdigit() and not Path("/proc", old.name[1:]).exists():
                end_processes_of(old)
                shutil.rmtree(old, ignore_errors=True)
        scratch = base / f"s{os.getpid()}"
        scratch.mkdir(exist_ok=True)
        return scratch

    def clean(self):
        """End what still runs, and delete the scratch files"""
        for scratch in {self.scratch, self.timing_scratch}:
            end_processes_of(scratch)
            shutil.rmtree(scratch, ignore_errors=True)

    def child(self, tag, arguments, timeout, path, network=False, display=False, env=(), timing=False):
        """Run this script again for one test or listing: (exit status, folder, seconds, processes left)"""
        with self.lock:
            self.count += 1
            folder = (self.timing_scratch if timing else self.scratch) / str(self.count)
        tmp = folder / "t"
        tmp.mkdir(parents=True)
        env = {**os.environ, "TMPDIR": str(tmp), MARK: str(folder), "PYTHONDONTWRITEBYTECODE": "1", **dict(env)}
        python = sys.executable
        if self.args.mcp_python and network:  # Marionette is in this Python: it gets the other's packages too
            env["PYTHONPATH"] = os.pathsep.join(filter(None, [self.mcp_packages, env.get("PYTHONPATH")]))
        elif self.args.mcp_python and path.stem.startswith("test_mcp"):
            python = self.args.mcp_python
        command = [*NO_FSYNC, python, str(Path(__file__).resolve()), tag, str(path), str(folder / "out.json"), *arguments]
        if display:
            for key in ("MOZ_HEADLESS", "HEADLESS"):
                env.pop(key, None)
            command = ["xvfb-run", "-a", "-s", "-screen 0 1600x1000x24", *command]
        if network and self.own_network:
            command = [*OWN_NETWORK, *command]
        start = time.monotonic()
        with open(folder / "log", "wb") as log:
            # (the folder is the current one, for the gecko.log Marionette writes there)
            proc = subprocess.Popen(command, cwd=tmp, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)
            try:
                while True:
                    try:
                        code = proc.wait(0.2)
                        break
                    except subprocess.TimeoutExpired:
                        if self.stopping or time.monotonic() - start > timeout:
                            code = None
                            break
                seconds = time.monotonic() - start
            finally:
                left = end_processes(str(folder), 0 if self.stopping or proc.poll() is None else 2)
                proc.kill()
                proc.wait()
            if code is None:
                log.write(f"\nEnded by run_tests.py after {seconds:.0f} s\n".encode())
        return code, folder, seconds, left

    def discover(self, path):
        code, folder, _, _ = self.child("--list-file", [], 60, path, env={"VIEWER_BROWSER": ""})
        if code != 0:  # one test that fails, for the file: its log says why
            say(f"{path.name} cannot be loaded: " + ((folder / "log").read_text(errors="replace").strip().splitlines() or ["no output"])[-1])
            return [Test(path, UNLOADED, False)]
        found = json.loads((folder / "out.json").read_text())
        return [Test(path, name, browser or path.stem in FIREFOX_FILES) for name, browser in found]

    def run(self, test, attempt):
        if self.stopping:
            return
        code, folder, seconds, left = self.child(
            "--run-one", [test.name, str(self.args.timeout)], self.args.timeout + 5, test.path, network=test.browser, display=test.display,
            env={"VIEWER_BROWSER": "1"} if test.browser else {}, timing=test.timing)
        if self.stopping:
            return
        try:
            out = json.loads((folder / "out.json").read_text()) if code == 0 else {"status": "failed", "reason": f"no result (exit status {code})"}
        except (OSError, ValueError):
            out = {"status": "failed", "reason": "no result"}
        out.update(seconds=round(seconds, 1), processes_left=left, log=None)
        if out["status"] == "failed":
            self.logs.mkdir(parents=True, exist_ok=True)
            kept = self.logs / f"{test.id}.{attempt}.log"
            shutil.copyfile(folder / "log", kept)
            for gecko in (folder / "t").glob("gecko.log"):
                with open(kept, "ab") as f:
                    f.write(b"\n---- gecko.log\n" + gecko.read_bytes()[-200_000:])
            out["log"] = str(kept)
        shutil.rmtree(folder, ignore_errors=True)
        setattr(test, attempt, out)
        if out["status"] == "failed" or attempt == "second" or self.args.verbose:
            say(f"{out['status']:8} {test.id} ({attempt} run, {seconds:.1f} s)" + (f": {out['log']}" if out["log"] else ""))

    def together(self, tests, seconds):
        """The longest first, so that none is left to run by itself at the end. The tests with
        Firefox have workers of their own: --browser-jobs of the --jobs, but one is left for the others."""
        tests = sorted(tests, key=lambda t: -seconds.get(t.id, 5))
        browser = [t for t in tests if t.browser]
        others = [t for t in tests if not t.browser]
        n = min(self.args.browser_jobs if self.own_network else 1, len(browser), self.args.jobs - (1 if others else 0))
        if browser and self.args.jobs == 1:
            pools = [(1, tests)]
        else:
            pools = [(n, browser), (self.args.jobs - n, others)]
        with concurrent.futures.ThreadPoolExecutor(self.args.jobs + 1) as pool:
            def worker(queue):
                while not self.stopping:
                    with self.lock:
                        if not queue:
                            return
                        test = queue.pop(0)
                    self.run(test, "first")
            # (once no test with Firefox is left, their workers take the others)
            futures = [pool.submit(lambda q=queue: (worker(q), worker(others))) for count, queue in pools for _ in range(count if queue else 0)]
            self.watch(futures)

    def timed(self, tests, jobs, seconds):
        """Timing checks, `jobs` at once, the longest first. Those with Firefox run one at a time if
        they cannot have a network of their own."""
        if any(t.browser for t in tests) and not self.own_network:
            jobs = 1
        with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
            self.watch([pool.submit(self.run, t, "first") for t in sorted(tests, key=lambda t: -seconds.get(t.id, 5))])

    def watch(self, futures):
        try:
            for f in futures:
                f.result()
        except BaseException:
            self.stopping = True
            raise


def stop_on_signals():
    """End this process with a KeyboardInterrupt when it, or the process that started it, is ended"""
    def stop(*_):
        # (only the first: another would end the cleanup)
        for number in (signal.SIGTERM, signal.SIGHUP, signal.SIGINT):
            signal.signal(number, signal.SIG_IGN)
        raise KeyboardInterrupt
    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGHUP, stop)
    signal.signal(signal.SIGINT, stop)
    ctypes.CDLL(None).prctl(1, signal.SIGTERM)  # PR_SET_PDEATHSIG: `mach python` does not pass its signals on


def end_processes_of(scratch):
    for folder in scratch.iterdir():
        end_processes(str(folder), 0)


def say(text):
    print(text, flush=True)


def select(tests, names, keywords):
    """The tests the command names: a file (its path or stem), file.Class or file.Class.test"""
    chosen, unknown = [], []
    for name in names:
        stem = re.sub(r"^.*/|\.py(?=$|\.)", "", name)
        found = [t for t in tests if t.id == stem or t.id.startswith(stem + ".")]
        chosen += found
        if not found:
            unknown.append(name)
    chosen = set(chosen) if names else set(tests)
    for word in keywords:
        if not any(word in t.id for t in tests):
            unknown.append(f"-k {word}")
    if unknown:
        raise SystemExit("no such test: " + ", ".join(unknown))
    return [t for t in tests if t in chosen and (not keywords or any(k in t.id for k in keywords))]


def report(run, tests, seconds, problems):
    groups = {}
    for t in tests:
        groups.setdefault(t.group, []).append(t)
    run.logs.mkdir(parents=True, exist_ok=True)
    (run.logs / "results.json").write_text(json.dumps({
        "seconds": round(seconds, 1), "jobs": run.args.jobs, "browser_jobs": run.args.browser_jobs, "problems": problems,
        "tests": {t.id: {"group": t.group, "timing": t.timing, "browser": t.browser, "first": t.first, "second": t.second} for t in tests}}, indent=1))
    reasons = {}
    for t in groups.get("skipped", []):
        reasons.setdefault(t.first["reason"], []).append(t.id)
    say("")
    for reason, ids in reasons.items():
        say(f"skipped, {reason}: {len(ids)}" + (" (" + ", ".join(ids) + ")" if len(ids) <= 5 else ""))
    for t in tests:
        for attempt in (t.first, t.second):
            if attempt and attempt["processes_left"]:
                say(f"left {', '.join(attempt['processes_left'])} running, ended: {t.id}")
                break
    for group in ("not run", "not run again", "unreliable", "failed twice"):
        if groups.get(group):
            say(f"\n{group.upper()}" + (" (failed, then passed alone; not a pass)" if group == "unreliable" else "") + ":")
        for t in groups.get(group, []):
            say(f"  {t.id}" + "".join(f"\n      {a['log']}" for a in (t.first, t.second) if a and a["log"]))
    for problem in problems:
        say(f"\nTHIS RUN IS NOT VALID: {problem}")
    say(f"\n{len(tests)} tests in {seconds:.0f} s: " + ", ".join(
        f"{len(groups.get(g, []))} {g}" for g in ("passed", "failed twice", "unreliable", "skipped", "not run", "not run again")
        if g in groups or g in ("passed", "failed twice", "unreliable")))
    say(f"Results: {run.logs / 'results.json'}")
    for variable, group in (("TASKTREE_FAILED", "failed twice"), ("TASKTREE_UNRELIABLE", "unreliable")):
        if os.environ.get(variable):
            Path(os.environ[variable]).write_text("".join(f"{t.id}\n" for t in groups.get(group, [])))
    return 2 if problems else 1 if "failed twice" in groups else 0


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("tests", nargs="*", metavar="TEST", help="a file, FILE.Class or FILE.Class.test; all when none is named")
    p.add_argument("-k", dest="keywords", action="append", default=[], metavar="TEXT", help="only tests with TEXT in FILE.Class.test (any of several)")
    p.add_argument("-j", "--jobs", type=int, default=max(1, (os.cpu_count() or 4) // 4), help="tests at once, those with Firefox included (%(default)s)")
    p.add_argument("--browser", action="store_true", help="run the tests that drive Firefox too")
    p.add_argument("--browser-jobs", type=int, default=8, help="how many of the jobs may run Firefox (%(default)s)")
    p.add_argument("--waiting-jobs", type=int, default=min(4, max(1, (os.cpu_count() or 4) // 8)), help="timing checks at once, of those that mostly wait (%(default)s)")
    p.add_argument("--timing-jobs", type=int, default=min(2, max(1, (os.cpu_count() or 4) // 8)), help="the other timing checks at once, except ALONE (%(default)s)")
    p.add_argument("--timeout", type=int, default=240, help="seconds one test may take (%(default)s)")
    p.add_argument("--work", default=os.environ.get("TABBRAID_TEST_WORK") or os.path.join(tempfile.gettempdir(), "tabbraid-tests"), help="folder for scratch files and logs (%(default)s)")
    p.add_argument("--timing-work", metavar="PATH", default=MEMORY, help="folder for the timing checks' scratch files; empty for that of --work (%(default)s)")
    p.add_argument("--mcp-python", metavar="PATH", help="a Python with tools/requirements-mcp.txt, for test_mcp*.py and the tests with Firefox")
    p.add_argument("--files", nargs="+", metavar="FILE", help="look for tests in these files instead")
    p.add_argument("--list", action="store_true", help="print the names of the tests, and run none")
    p.add_argument("-v", "--verbose", action="store_true", help="a line for each test, not only for failures")
    args = p.parse_intermixed_args()
    if min(args.jobs, args.browser_jobs, args.waiting_jobs, args.timing_jobs) < 1:
        p.error("at least one job")
    if args.browser and not os.environ.get("FIREFOX_BIN"):
        p.error("--browser needs FIREFOX_BIN")
    stop_on_signals()

    start = time.monotonic()
    run = Run(args)
    tests, problems = [], []
    try:
        files = [Path(f).resolve() for f in args.files] if args.files else sorted(p for d in ("bench", "tools") for p in (ROOT / d).glob("test_*.py"))
        with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
            found = [t for part in pool.map(run.discover, files) for t in part]
        if not args.files:
            for title, table in (("TIMING", TIMING), ("WAITING", WAITING), ("ALONE", ALONE)):
                used = {(t.path.stem, p) for t in found if t.timing for p in listed(table, t.path.stem, t.name)}
                stale = [f"{stem}: {p}" for stem, patterns in table.items() for p in patterns
                         if (stem, p) not in used and not any(t.path.stem == stem and t.name == UNLOADED for t in found)]
                if stale:
                    raise SystemExit(f"run_tests.py's {title} names tests that do not exist or are not in TIMING: " + ", ".join(stale))
        chosen = select(found, args.tests, args.keywords)
        if not chosen:
            raise SystemExit("no test selected")
        if args.list:
            for t in chosen:
                say(t.id + (" [timing]" if t.timing else "") + (" [firefox]" if t.browser else ""))
            return 0
        tests = chosen
        for t in tests:
            if t.browser and not args.browser:
                t.first = {"status": "skipped", "reason": "drives Firefox (--browser)", "seconds": 0, "processes_left": [], "log": None}
        todo = [t for t in tests if t.first is None]
        timing = [t for t in todo if t.timing]
        build = fingerprint()
        times_file = Path(args.work, "seconds.json")
        try:
            seconds = json.loads(times_file.read_text())
        except (OSError, ValueError):
            seconds = {}
        say(f"{len(todo) - len(timing)} tests, {args.jobs} at once" + (f", at most {min(args.browser_jobs, args.jobs) if run.own_network else 1} with Firefox" if args.browser else ""))
        run.together([t for t in todo if not t.timing], seconds)
        for kind, checks, jobs in (("that mostly wait", [t for t in timing if t.waiting], args.waiting_jobs),
                                   ("of short times", [t for t in timing if not t.waiting and not t.alone], args.timing_jobs),
                                   ("of the shortest times", [t for t in timing if t.alone], 1)):
            if checks:
                say(f"{time.monotonic() - start:.0f} s. {len(checks)} timing checks {kind}, {jobs} at once")
                run.timed(checks, jobs, seconds)
        failed = [t for t in todo if t.first["status"] == "failed"]
        if failed:
            say(f"{time.monotonic() - start:.0f} s. {len(failed)} failed: each again, alone")
        for t in failed:
            run.run(t, "second")
        if fingerprint() != build:
            problems.append("the build or the tests' sources changed while it ran")
        seconds.update({t.id: t.first["seconds"] for t in todo})
        partial = times_file.with_suffix(f".{os.getpid()}")
        partial.write_text(json.dumps(seconds))
        partial.replace(times_file)
        return report(run, tests, time.monotonic() - start, problems)
    except KeyboardInterrupt:
        run.stopping = True
        if not tests:
            return 2
        return report(run, tests, time.monotonic() - start, ["it was interrupted"])
    except SystemExit as e:
        if isinstance(e.code, str):
            print(e.code, file=sys.stderr)
            return 2
        raise
    finally:
        run.stopping = True
        run.clean()


if __name__ == "__main__":
    if sys.argv[1:2] == ["--list-file"]:
        list_file(sys.argv[2], sys.argv[3])
    elif sys.argv[1:2] == ["--run-one"]:
        run_one(sys.argv[2], sys.argv[4], sys.argv[3], int(sys.argv[5]))
    else:
        sys.exit(main())
