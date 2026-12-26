"""Pages that need the bridge (stage 6's realsite, bridge.js), against release Firefox: each case in
bench/bridge-cases/ runs in Firefox (firefox_probe.py) and in the mini runtime (mini_realsites.py),
from a local server, and the two logs it writes to `window.__log` are diffed. The binding cases
(tests/bindings.rs) cover what runs without the bridge.

A case is NAME.html there. Its settings, and what it covers, are in NAME.case.json beside it (every key is
optional, and so is the file), so that a new case changes no file that another one does; --list prints them:

  about                what the case covers
  host                 the page's host, when not localhost (permissions-profile: a subdomain of a subdomain, so that
                       its parent a.localhost is not the base domain's public suffix)
  doc                  true: the document needs response headers, so ws_echo.py's /doc/ serves it, with
                       NAME.html.headers
  url_suffix           what follows the path: a fragment, which the document keeps (location, GAPS D71), or the ports
                       of the other servers, as {other}, {ws} and {ws2}
  env                  environment for the runtime's side (class-strings: no missing-API log, whose proxies sit in the
                       prototype chains the case walks; form-target: requests as navigations, which a tab's fetch is not)
  profile              the profile for both sides: "perms", rows of moz_perms ({page} in an origin is the port; "why" is
                       a comment), and "prefs", user.js preferences
  seed                 true: Firefox first makes the profile by running NAME-seed.html on a fresh one; what that page
                       stores (idb-profile: IndexedDB databases) is then in each side's copy
  interactive_seconds  how long a case with input (NAME.actions.json) runs in the runtime, when 8 s is not enough
  probe_every          when Firefox's tab is read (firefox_probe.py's EVERY, twice), for a case that runs longer
                       than 12 s; the runtime's side may then run as long after load, when that is more than 15 s

Each case has its own servers, ports, profile copies and logs, so --jobs cases run at once, and so can two
runs of this script. A case file NAME.in is served as NAME with the ports filled in: @PAGE_PORT@,
@OTHER_PORT@, @WS_PORT@ and @WS2_PORT@ (Ports).

usage (from a Firefox source tree):
  FIREFOX_BIN=.../firefox xvfb-run -a ./mach python /path/to/bench/compare_bridge.py [--jobs N] [--logs DIR] [--list] [CASE ...]
Prints each case's diff (a line count when the logs agree) and exits 1 if any differs; with API_PROCESS, a case the
runtime ran without a bridge tab says so, and one that made a tab names the request that needed it.
"""
import argparse, collections, concurrent.futures, difflib, json, os, re, shutil, socket, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
CASES = os.path.join(HERE, "bridge-cases")
sys.path.insert(0, os.path.join(HERE, "..", "tools"))
import run_tests

# The ports of a case's own servers, which the kernel picks: `page` serves the case, `other` the same
# files as another origin of the site (sframes), `ws` is bench/ws_echo.py (websocket, a case with `doc`) and
# `ws2` a second one, another origin of the site that takes POSTs (form-target).
Ports = collections.namedtuple("Ports", "page other ws ws2")


def lines(text, tag):
    for line in reversed(text.splitlines()):
        if tag in line:
            return json.loads(line.split(tag, 1)[1].strip())
    return None


# How often Firefox's tab is read, and the seconds before each time without a case's `probe_every`
PROBE_STEPS, PROBE_EVERY = 2, 6
SETTINGS = {"about", "host", "doc", "url_suffix", "env", "profile", "seed", "interactive_seconds", "probe_every"}


def timer_limit(of):
    """How long after load the runtime runs a case's tasks at most, in ms (realsite's --timer-limit), from the
    case's settings `of`: until Firefox's tab is read the last time, and never less than realsite's own 15 s.
    A run ends sooner when no task is left. An interactive run has no such limit (interactive_seconds)."""
    return max(15_000, round(PROBE_STEPS * of.get("probe_every", PROBE_EVERY) * 1000))


def settings(case):
    """What <case>.case.json says of a case (the module's comment lists the keys); {} without the file"""
    try:
        with open(os.path.join(CASES, case + ".case.json"), encoding="utf-8") as f:
            found = json.load(f)
    except FileNotFoundError:
        return {}
    if unknown := set(found) - SETTINGS:
        raise ValueError(f"{case}.case.json: no such setting: {', '.join(sorted(unknown))}")
    return found


def make_profile(spec, path, ports):
    """A profile with the permissions and preferences of `spec` (a case's `profile`), in Firefox's schema 13"""
    import sqlite3
    os.makedirs(path)
    db = sqlite3.connect(os.path.join(path, "permissions.sqlite"))
    db.executescript("""CREATE TABLE moz_perms ( id INTEGER PRIMARY KEY,origin TEXT,type TEXT,permission INTEGER,expireType INTEGER,expireTime INTEGER,modificationTime INTEGER);
        CREATE TABLE moz_hosts ( id INTEGER PRIMARY KEY,host TEXT,type TEXT,permission INTEGER,expireType INTEGER,expireTime INTEGER,modificationTime INTEGER,isInBrowserElement INTEGER);
        CREATE TABLE moz_origin_interactions ( origin TEXT PRIMARY KEY,lastInteractionTime INTEGER);
        PRAGMA user_version = 13;""")
    db.executemany("INSERT INTO moz_perms (origin, type, permission, expireType, expireTime, modificationTime) VALUES (?, ?, ?, ?, ?, 0)",
                   [(p["origin"].format(**ports._asdict()), p["type"], p["action"], p["expireType"], p["expireTime"]) for p in spec["perms"]])
    db.commit()
    db.close()
    with open(os.path.join(path, "user.js"), "w") as f:
        for name, value in spec["prefs"].items():
            f.write(f"user_pref({json.dumps(name)}, {json.dumps(value)});\n")


def seed_profile(case, path, ports, env):
    os.makedirs(path + ".empty")
    probe = path + ".probe.js"
    open(probe, "w").write("return window.wrappedJSObject.__log ? Array.from(window.wrappedJSObject.__log) : null;")
    out = subprocess.run([*run_tests.NO_FSYNC, sys.executable, os.path.join(HERE, "firefox_probe.py"), case + "-seed", f"http://localhost:{ports.page}/{case}-seed.html", probe],
                         cwd=os.path.dirname(path),
                         env=dict(env, STEPS="2", EVERY="4", SAVE_PROFILE=path, REALSITES_PROFILE=path + ".empty"), capture_output=True, text=True)
    if not os.path.isdir(path) or "seeded" not in out.stdout:
        raise RuntimeError(f"the seed page did not finish in Firefox:\n{out.stdout}{out.stderr[-2000:]}")


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def site(tmp):
    """The cases' files, as links; <name>.in is the file <name> with the case's ports to fill in"""
    root = os.path.join(tmp, "site")
    shutil.copytree(CASES, root, copy_function=os.symlink)
    return root


def fill_ports(root, ports):
    for name in os.listdir(root):
        if name.endswith(".in"):
            text = open(os.path.join(root, name)).read()
            for key, port in ports._asdict().items():
                text = text.replace(f"@{key.upper()}_PORT@", str(port))
            open(os.path.join(root, name[:-3]), "w").write(text)


def start_servers(root, servers):
    """Start the case's four servers on `root`, adding each process to `servers`; returns their ports"""
    page = [sys.executable, "-u", "-m", "http.server", "0", "-d", root]
    echo = [sys.executable, "-u", os.path.join(HERE, "ws_echo.py"), "0", root]
    for command in (page, page, echo, echo):
        servers.append(subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True))
    # (each prints a line with its port once it listens)
    return Ports(*(int(re.search(r"port (\d+)", s.stdout.readline())[1]) for s in servers))


def run(case, tmp, ports):
    """The case's log in Firefox and in the mini runtime (None when one wrote none). A case with
    <case>.actions.json gets that input (input_actions.py): in Firefox's tab after load, and in the
    bridge tab of an interactive run (INTERACTIVE_S seconds) for the runtime.

    Everything a side writes is in `tmp`: Firefox's copy of the profile (Marionette makes one for each
    start) through TMPDIR, gecko.log through the current folder, the runtime's logs through MINI_DIR."""
    of = settings(case)
    host = of.get("host", "localhost")
    url = (f"http://localhost:{ports.ws}/doc/{case}.html" if of.get("doc") else f"http://{host}:{ports.page}/{case}.html") + of.get("url_suffix", "").format(**ports._asdict())
    work = os.path.join(tmp, "tmp")
    os.makedirs(work)
    logs = os.path.join(tmp, "logs")
    # Marionette's port: firefox_probe.py and mini_realsites.py run one after the other
    env = dict(os.environ, TMPDIR=work, MARIONETTE_PORT=str(free_port()), **{run_tests.MARK: tmp})
    for key in ("FIREFOX_BIN", "REALSITES_PROFILE", "REALSITE_BIN", "API_BIN"):  # (paths, and the current folder changes)
        if env.get(key):
            env[key] = os.path.abspath(env[key])
    # one copy for each side: Firefox writes to its profile
    profile, mini_profile = {}, {}
    if "profile" in of:
        profile = dict(REALSITES_PROFILE=os.path.join(tmp, "profile-firefox"))
        mini_profile = dict(REALSITES_PROFILE=os.path.join(tmp, "profile-mini"))
        for side in (profile, mini_profile):
            make_profile(of["profile"], side["REALSITES_PROFILE"], ports)
    if of.get("seed"):
        seeded = os.path.join(tmp, "profile-seeded")
        seed_profile(case, seeded, ports, env)
        profile = dict(REALSITES_PROFILE=os.path.join(tmp, "profile-firefox"))
        mini_profile = dict(REALSITES_PROFILE=os.path.join(tmp, "profile-mini"))
        for side in (profile, mini_profile):
            shutil.copytree(seeded, side["REALSITES_PROFILE"])
    actions = os.path.join(CASES, case + ".actions.json")
    with_input = dict(INPUT_ACTIONS=actions) if os.path.exists(actions) else {}
    probe = os.path.join(tmp, "probe.js")
    open(probe, "w").write("const l = window.wrappedJSObject.__log; return l ? 'CASELOG ' + JSON.stringify(Array.from(l)) : null;")
    probe_log = os.path.join(tmp, "firefox.log")
    with open(probe_log, "w") as log:
        subprocess.run([*run_tests.NO_FSYNC, sys.executable, os.path.join(HERE, "firefox_probe.py"), case, url, probe], cwd=tmp,
                       env=dict(env, STEPS=str(PROBE_STEPS), EVERY=str(of.get("probe_every", PROBE_EVERY)), **with_input, **profile), stdout=log, stderr=log)
    # firefox_probe.py prints "<seconds> <JSON of what the probe returned>"; the last log wins
    firefox = None
    for line in open(probe_log, errors="replace"):
        try:
            value = json.loads(line.split(" ", 1)[1])
        except (IndexError, ValueError):
            continue
        if isinstance(value, str) and value.startswith("CASELOG "):
            firefox = json.loads(value[len("CASELOG "):])
    after = os.path.join(tmp, "after.js")
    open(after, "w").write('(function(){ console.log("CASELOG " + JSON.stringify(window.__log || null)); })();')
    with open(os.path.join(tmp, "mini.log"), "w") as log:
        subprocess.run([*run_tests.NO_FSYNC, sys.executable, os.path.join(HERE, "mini_realsites.py")], cwd=tmp, stdout=log, stderr=log,
                       env=dict(env, **mini_profile, EXTRA_SITES=json.dumps({case: url}), START_AT_URL="1", ONLY=case, MINI_OUT=os.path.join(tmp, "mini.json"),
                                MINI_DIR=logs, MRT_CONSOLE_DIR=os.path.join(tmp, "console"), MRT_EVAL_AFTER=after, REALSITE_ARGS=f"--console --timer-limit {timer_limit(of)}", WALL_LIMIT="300", **of.get("env", {}),
                                **(dict(with_input, INTERACTIVE="1", INTERACTIVE_S=str(of.get("interactive_seconds", 8))) if with_input else {})))
    try:
        mini = lines(open(os.path.join(logs, case + ".log"), errors="replace").read(), "CASELOG ")
    except FileNotFoundError:
        mini = None
    # whether the runtime's side had a bridge tab (with API_PROCESS, a run may need none)
    try:
        tab = json.load(open(os.path.join(tmp, "mini.json")))[case].get("bridge_tab")
    except (OSError, ValueError, KeyError):
        tab = None
    return firefox, mini, tab


def compare(case, keep, folders):
    """Run a case with servers and a folder of its own: (whether the sides are the same, what to print).
    The logs of a case that is not the same go to `keep`/<case>."""
    tmp = tempfile.mkdtemp(prefix="cb-")
    folders.add(tmp)
    servers = []
    same = False
    try:
        root = site(tmp)
        ports = start_servers(root, servers)
        fill_ports(root, ports)
        firefox, mini, tab = run(case, tmp, ports)
        if firefox is None or mini is None:
            text = f"{case}: no log from " + " and ".join(name for name, log in (("firefox", firefox), ("the mini runtime", mini)) if log is None)
        else:
            diff = list(difflib.unified_diff(firefox, mini, "firefox", "mini", lineterm=""))
            made = (tab or {}).get("made")
            note = "" if made in (None, "at start") else " (no bridge tab)" if made is False else f" (a bridge tab made for {tab['by'].get('op')})"
            text = f"{case}{note}: " + ("\n".join(diff) if diff else f"{len(firefox)} lines, the same on both sides")
            same = not diff
    except Exception as e:
        text = f"{case}: {type(e).__name__}: {e}"
    finally:
        run_tests.end_processes(tmp, 2)
        for server in servers:
            server.kill()
            server.wait()
            server.stdout.close()
        if keep and not same:
            kept = os.path.join(keep, case)
            os.makedirs(kept, exist_ok=True)
            for name in ("firefox.log", "mini.log", "mini.json", "gecko.log", os.path.join("logs", case + ".log")):
                if os.path.exists(os.path.join(tmp, name)):
                    shutil.copyfile(os.path.join(tmp, name), os.path.join(kept, "runtime.log" if name.startswith("logs") else name))
            text += f"\n(logs: {kept})"
        shutil.rmtree(tmp, ignore_errors=True)
        folders.discard(tmp)
    return same, text


def main():
    p = argparse.ArgumentParser(description="Compare the cases of bench/bridge-cases/ in Firefox and in the mini runtime. Two runs can go on at once.")
    p.add_argument("cases", nargs="*", metavar="CASE")
    p.add_argument("-j", "--jobs", type=int, default=3, help="cases at once, each with one Firefox (%(default)s)")
    p.add_argument("--logs", metavar="DIR", help="keep the logs of a case that differs or gives none, in DIR/CASE")
    p.add_argument("--list", action="store_true", help="print what the cases cover, and run none")
    args = p.parse_intermixed_args()
    # a page named *-child.html or *-middle.html is loaded by a case (a frame's src), and *-seed.html makes a case's
    # profile (the setting `seed`): not cases; controls-restore needs a driver that reloads (test_runtime_control.py)
    names = {f.removesuffix(".in")[:-5] for f in os.listdir(CASES) if f.endswith((".html", ".html.in"))}
    cases = args.cases or sorted(n for n in names if not n.endswith(("-child", "-middle", "-seed")) and not n.startswith("controls-restore"))
    unknown = [c for c in cases if c not in names]
    if unknown:
        p.error("no such case: " + ", ".join(unknown))
    if args.list:
        for case in cases:
            print(f"{case}: {settings(case).get('about', '(no description)')}")
        return 0
    run_tests.stop_on_signals()
    failed = 0
    folders = set()
    with concurrent.futures.ThreadPoolExecutor(max(1, args.jobs)) as pool:
        waiting = [pool.submit(compare, case, args.logs and os.path.abspath(args.logs), folders) for case in cases]
        try:
            for future in waiting:
                same, text = future.result()
                print(text, flush=True)
                failed += not same
        except KeyboardInterrupt:
            print("interrupted: the cases that follow have no result", flush=True)
            for future in waiting:
                future.cancel()
            while not all(future.done() for future in waiting):
                for tmp in list(folders):
                    run_tests.end_processes(tmp, 0)
                time.sleep(0.1)
            return 2
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
