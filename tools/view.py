#!/usr/bin/env python3
"""Open an HTTP(S) site in the standalone HTTP viewer using a native mini-runtime profile."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]


def port_number(value):
    try:
        port = int(value)
    except ValueError:
        raise argparse.ArgumentTypeError('port must be an integer') from None
    if not 0 <= port <= 65535:
        raise argparse.ArgumentTypeError('port must be between 0 and 65535')
    return port


def site_url(value):
    try:
        parsed = urlsplit(value)
        if parsed.scheme not in ('http', 'https') or not parsed.hostname or any(c.isspace() for c in value):
            raise ValueError()
        parsed.port  # Validate a supplied port before starting a session.
    except ValueError:
        raise argparse.ArgumentTypeError('site must be an absolute http:// or https:// URL') from None
    return value


def xdg_home(name, fallback):
    value = os.environ.get(name)
    path = Path(value) if value else fallback
    return path if path.is_absolute() else fallback


def mcp_missing(option):
    """Return setup instructions if this interpreter cannot serve the requested MCP transport."""
    install = (f'Install the pinned MCP packages into a virtual environment and run the launcher with its Python:\n'
               f'  python3 -m venv ~/.local/share/mini-runtime/mcp-venv\n'
               f'  ~/.local/share/mini-runtime/mcp-venv/bin/pip install -r {ROOT / "tools/requirements-mcp.txt"}\n'
               f'  ~/.local/share/mini-runtime/mcp-venv/bin/python {ROOT / "tools/view.py"} {option} [URL]\n')
    if sys.version_info < (3, 11):
        return f'{option} needs Python 3.11 or later (this is {sys.version.split()[0]}).\n' + install
    import importlib.util
    packages = ('mcp', 'anyio', 'jsonschema')
    if option == '--mcp':
        packages += ('uvicorn', 'websockets')
    absent = [name for name in packages if importlib.util.find_spec(name) is None]
    if absent:
        return f'{option} needs packages this Python does not have: {", ".join(absent)}.\n' + install
    return None


def main():
    if "--application-runtime" in sys.argv or "--host-rpc-fd" in sys.argv:
        if (sys.platform != "linux" or len(sys.argv) != 4 or
                sys.argv[1:3] != ["--application-runtime", "--host-rpc-fd"] or
                not sys.argv[3].isdecimal() or int(sys.argv[3]) <= 2):
            raise SystemExit(2)
        fd = int(sys.argv[3])
        try:
            os.set_inheritable(fd, True)
            os.execv(sys.executable, [sys.executable, "-IS", str(ROOT / "tools/application.py"), str(fd)])
        finally:
            os.close(fd)
    data = xdg_home('XDG_DATA_HOME', Path.home() / '.local/share')
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('url', type=site_url, nargs='?', help='site to visit, for example https://en.wikipedia.org/wiki/Main_Page')
    default_profile = data / 'mini-runtime/profiles/default'
    parser.add_argument('--profile', type=Path, default=default_profile,
                        help='native profile directory (default: %(default)s)')
    parser.add_argument('--port', type=port_number, default=0, help='loopback viewer port; 0 chooses a free port (default)')
    parser.add_argument('--environment', type=Path, help='optional comparison environment recording instead of built-in defaults')
    parser.add_argument('--frame-ad-rules', type=Path, metavar='FILE',
                        help='opt-in ad frame pilot: cross-site frames matching a reviewed host/path rule of FILE '
                             '(JSON, docs/viewer.md) load only near the viewport or when clicked; off by default')
    parser.add_argument('--frame-ad-expanded', action='store_true',
                        help='with --frame-ad-rules: also hold cross-site frames that are display:none or 1x1 out of view, '
                             'and the frames of an ad frame\'s runtime (expanded pilot, docs/viewer.md)')
    parser.add_argument('--frame-policy-script', type=Path, metavar='FILE',
                        help='opt-in scripted frame policy: FILE (JavaScript defining decide(facts), docs/viewer.md) '
                             'says load, defer or pass for each HTTP(S) frame navigation; pass and failures '
                             'fall back to the ad rules above, if any; off by default')
    parser.add_argument('--proxy-resources', action='store_true',
                        help='load the page\'s images, stylesheets, fonts, posters and tracks in the viewer through TabBraid '
                             '(its API process, with the page\'s cookies), so the viewing browser sends no request to the '
                             'page\'s site or any other; a resource that cannot come this way fails to load (docs/viewer.md); '
                             'off by default')
    mcp = parser.add_mutually_exclusive_group()
    mcp.add_argument('--mcp', dest='mcp', action='store_const', const='--mcp',
                        help='serve MCP at /mcp on the viewer origin (docs/mcp.md): the service starts first and stays when '
                             'the page is closed; the URL is optional; the bearer token is written to the session directory. '
                             'Needs Python 3.11+ and the packages in tools/requirements-mcp.txt')
    mcp.add_argument('--mcp-stdio', dest='mcp', action='store_const', const='--mcp-stdio',
                     help='serve MCP on stdin/stdout until the client disconnects; the URL is optional. '
                          'Needs Python 3.11+ and the packages in tools/requirements-mcp.txt')
    parser.add_argument('--mcp-keep-visible', action='store_true',
                        help='with --mcp or --mcp-stdio: calls of the page.* tools keep a page with no viewer attached visible, '
                             'until 5 seconds after the last one, so it does not hibernate between them (docs/mcp.md); '
                             'off by default')
    parser.add_argument('--mcp-files', type=Path, metavar='DIR', action='append', default=[],
                        help='with --mcp or --mcp-stdio: let the page.set_files tool give a page files of this machine, only '
                             'regular files in DIR and its subfolders; repeat it for more folders (docs/mcp.md); '
                             'off by default')
    parser.add_argument('--browser-origins', metavar='JSON', help='restrict the session to an array of exact HTTPS origins; saved sign-ins and site data '
                             'are used only from a profile named with --profile')
    parser.add_argument('--check-browser-origins', action='store_true', help='validate the policy and print the supported version without launching')
    args = parser.parse_args()
    if args.check_browser_origins and args.browser_origins is None:
        parser.error('--check-browser-origins requires --browser-origins')
    if args.browser_origins is not None:
        api = ROOT / 'mrt-api/target/release/mrt-api'
        try:
            probe = subprocess.run([api, '--check-browser-origins'], stdin=subprocess.DEVNULL,
                                   stdout=subprocess.PIPE, timeout=5,
                                   env=dict(os.environ, API_HTTPS_ORIGINS=args.browser_origins))
        except (OSError, subprocess.TimeoutExpired):
            parser.error('browser origin enforcement unavailable')
        if probe.returncode or probe.stdout != b'https-origins-v1\n':
            parser.error('invalid browser origins or enforcement unavailable')
        if args.check_browser_origins:
            print('https-origins-v1')
            return
    if args.frame_ad_expanded and args.frame_ad_rules is None:
        parser.error('--frame-ad-expanded needs --frame-ad-rules')
    if args.mcp_keep_visible and not args.mcp:
        parser.error('--mcp-keep-visible needs --mcp or --mcp-stdio')
    if args.mcp_files and not args.mcp:
        parser.error('--mcp-files needs --mcp or --mcp-stdio')
    for folder in args.mcp_files:
        if not folder.is_dir():
            parser.error(f'--mcp-files: not a folder: {folder}')
    if args.url is None and not args.mcp:
        parser.error('a site URL is required (or --mcp / --mcp-stdio to start with no page)')
    if args.mcp:
        missing = mcp_missing(args.mcp)
        if missing:
            parser.exit(1, missing)
    for binary in (ROOT / 'mrt-js/target/release/realsite', ROOT / 'mrt-api/target/release/mrt-api'):
        if not binary.is_file() or not os.access(binary, os.X_OK):
            parser.exit(1, f'Missing executable: {binary}\nBuild first: python3 {ROOT / "tools/build.py"}\n')
    try:
        environment = args.environment.resolve(strict=True) if args.environment is not None else None
        ad_rules = None
        if args.frame_ad_rules is not None:
            ad_rules = args.frame_ad_rules.resolve(strict=True)
            sys.path.insert(0, str(ROOT / 'bench'))
            import frame_ad_rules
            try:
                frame_ad_rules.load(ad_rules)
            except ValueError as error:
                parser.exit(1, f'Invalid --frame-ad-rules: {error}\n')
        policy_script = None
        if args.frame_policy_script is not None:
            policy_script = args.frame_policy_script.resolve(strict=True)
            sys.path.insert(0, str(ROOT / 'bench'))
            import frame_policy_script
            try:
                frame_policy_script.load(policy_script)
            except ValueError as error:
                parser.exit(1, f'Invalid --frame-policy-script: {error}\n')
        profile = args.profile.resolve()
        profile.mkdir(mode=0o700, parents=True, exist_ok=True)
        lock_fd = os.open(profile / '.viewer.lock', os.O_CREAT | os.O_RDWR, 0o600)
        with os.fdopen(lock_fd, 'a') as lock:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                parser.exit(1, f'Profile already in use: {profile}\nChoose another with --profile DIRECTORY.\n')
            # A restricted session uses saved sign-ins only from a profile its caller named. argparse
            # returns the default object itself, so a --profile naming the same directory is explicit.
            if (args.browser_origins is not None and args.profile is default_profile
                    and any(p.name != '.viewer.lock' for p in profile.iterdir())):
                parser.error('the default profile has saved data; pass --profile DIRECTORY to choose '
                             'the profile a restricted browser uses')
            seed = profile / 'seed'
            seed.mkdir(mode=0o700, exist_ok=True)
            cache = xdg_home('XDG_CACHE_HOME', Path.home() / '.cache')
            sessions = (cache / 'mini-runtime/sessions').absolute()
            sessions.mkdir(mode=0o700, parents=True, exist_ok=True)
            session = Path(tempfile.mkdtemp(prefix='viewer-', dir=sessions))
            # Do not let a benchmark shell select another site, evaluator, browser, replay or
            # environment. Ordinary system/network settings and the public media quota opt-in remain.
            owned = ('API_', 'MRT_', 'REALSITE', 'REPLAY', 'BRIDGE_', 'MINI_', 'FIREFOX_', 'VIEWER_')
            flags = {'ONLY', 'EXTRA_SITES', 'NO_FIREFOX', 'INTERACTIVE', 'INTERACTIVE_S',
                     'INTERACTIVE_DEBUG', 'RENDER', 'HEAP_SCAN', 'WALL_LIMIT', 'INPUT_ACTIONS', 'MARIONETTE_PORT',
                     'GDOC_URL', 'DISPLAY', 'WAYLAND_DISPLAY'}
            env = {k: v for k, v in os.environ.items()
                   if (not k.startswith(owned) and k not in flags) or k in ('VIEWER_MEDIA_REPLAY_UNLIMITED', 'MRT_LOOP_TRACE', 'MRT_DIRECT_FETCH', 'MRT_DIRECT_COOKIE', 'MRT_DIRECT_CRYPTO', 'MRT_DIRECT_WS', 'MRT_DIRECT_STORAGE', 'MRT_DIRECT_IDB', 'MRT_DIRECT_PERMISSIONS', 'MRT_DIRECT_WEBGL', 'MRT_DIRECT_ENV', 'MRT_DIRECT_MEDIA', 'MRT_DIRECT_DOCUMENT', 'MRT_FETCH_TRACE')}
            if os.environ.get('VIEWER_PARENT_ORIGIN'):
                env['VIEWER_PARENT_ORIGIN'] = os.environ['VIEWER_PARENT_ORIGIN']
            env.update(VIEWER_HTTP=f'127.0.0.1:{args.port}', NO_FIREFOX='1', API_PROCESS='all', REALSITES_PROFILE=str(seed),
                       MRT_VIEWER_STORE=str(profile / 'store'), MRT_CONSOLE_DIR=str(session / 'console'),
                       MINI_DIR=str(session), MINI_OUT=str(session / 'report.json'))
            if args.url is not None:
                env.update(ONLY='page', EXTRA_SITES=json.dumps({'page': args.url}))
            if args.mcp == '--mcp':
                env['VIEWER_MCP'] = str(session / 'mcp-token')
            elif args.mcp == '--mcp-stdio':
                env['VIEWER_MCP_STDIO'] = '1'
            if args.mcp_keep_visible:
                env['VIEWER_MCP_KEEP_VISIBLE'] = '1'
            if args.mcp_files:
                env['VIEWER_MCP_FILES'] = json.dumps([str(folder.resolve()) for folder in args.mcp_files])
            if environment is not None:
                env['API_ENV'] = str(environment)
            if ad_rules is not None:
                env['VIEWER_FRAME_AD_RULES'] = str(ad_rules)
                if args.frame_ad_expanded:
                    env['VIEWER_FRAME_AD_EXPANDED'] = '1'
            if policy_script is not None:
                env['VIEWER_FRAME_POLICY_SCRIPT'] = str(policy_script)
            if args.browser_origins is not None:
                env['API_HTTPS_ORIGINS'] = args.browser_origins
            if args.proxy_resources or args.browser_origins is not None:
                env['VIEWER_PROXY_RESOURCES'] = '1'
            output = sys.stderr if args.mcp == '--mcp-stdio' else sys.stdout
            print(f'Profile: {profile}', file=output, flush=True)
            print(f'Session files: {session}', file=output, flush=True)
            # The driver owns service signals/cleanup. Retain the profile lock until it exits,
            # including if its launching terminal dies. API/runtime children close this descriptor.
            os.set_inheritable(lock.fileno(), True)
            # (-S keeps an ordinary run free of site packages; MCP's are in this interpreter's site)
            os.execve(sys.executable, [sys.executable] + ([] if args.mcp else ['-S']) + [str(ROOT / 'bench/mini_realsites.py')], env)
    except OSError as error:
        parser.exit(1, f'Viewer setup failed: {error}\n')


if __name__ == '__main__':
    main()
