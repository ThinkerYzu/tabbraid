#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Build a platform wheel from the compiled standalone viewer."""
import argparse
import ast
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile

from build import engine_library, validate_source

ROOT = Path(__file__).resolve().parents[1]
REALSITE = Path("mrt-js/target/release/realsite")
APPLICATION = REALSITE.with_name("application")
API = Path("mrt-api/target/release/mrt-api")
MACOS_TARGET = "15.0"
SOURCE_URL = "https://github.com/ThinkerYzu/tabbraid"
FILES = (
    "tools/view.py",
    "tools/application.py",
    "tools/requirements-mcp.txt",
    "bench/browser_env.js",
    "bench/crypto_bridge.js",
    "bench/firefox_exit.py",
    "bench/firefox_process_files.py",
    "bench/frame_ad_rules.py",
    "bench/frame_policy_script.py",
    "bench/heap_compress.py",
    "bench/http_viewer.py",
    "bench/idb_bridge.js",
    "bench/kept_files.py",
    "bench/mcp_service.py",
    "bench/mini_realsites.py",
    "bench/replay.py",
    "bench/runtime_control.js",
    "bench/runtime_control.py",
    "bench/viewer_asgi.py",
    "bench/viewer_windows.py",
    "bench/webgl_bridge.js",
    "bench/webgl_dummy.py",
    "bench/http-viewer/adopted.js",
    "bench/http-viewer/canvas2d.js",
    "bench/http-viewer/index.html",
    "bench/http-viewer/media.js",
    "bench/http-viewer/viewer.js",
    "bench/http-viewer/webgl.js",
    "mrt-js/glue/clone_codec.js",
)


def linked_libraries(binary):
    # Use the artifact's own loader configuration to select the engine.
    env = {key: value for key, value in os.environ.items() if not key.startswith("LD_")}
    output = subprocess.check_output(["ldd", binary], text=True, env=env)
    libraries = {}
    for line in output.splitlines():
        name, arrow, target = line.strip().partition(" => ")
        if arrow:
            if target == "not found":
                raise ValueError(f"{binary.name}: missing shared library {name}")
            libraries[name] = Path(target.rsplit(" (", 1)[0])
    return libraries


def copy_file(source, target):
    target.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(source, target)


def stage_binaries(package, engine, soname):
    for relative in (REALSITE, API, APPLICATION):
        if not os.access(ROOT / relative, os.X_OK):
            raise ValueError(f"missing executable {relative}; run python3 tools/build.py first")
        copy_file(ROOT / relative, package / relative)
    bundled_engine = package / REALSITE.parent / "lib" / soname
    copy_file(engine, bundled_engine)
    subprocess.run(["strip", "--strip-debug", package / REALSITE, package / API, bundled_engine], check=True)
    subprocess.run(["patchelf", "--set-rpath", "$ORIGIN/lib", package / REALSITE], check=True)
    selected = linked_libraries(package / REALSITE).get(soname)
    if selected is None or selected.resolve() != bundled_engine.resolve():
        raise ValueError("staged realsite did not resolve the bundled SpiderMonkey")
    worker = package / APPLICATION
    subprocess.run(["strip", "--strip-debug", worker], check=True)
    subprocess.run(["patchelf", "--set-rpath", "$ORIGIN/lib", worker], check=True)
    if linked_libraries(worker).get(soname) != bundled_engine:
        raise ValueError("application did not resolve bundled SpiderMonkey")
    linked_libraries(package / API)


def macos_dependencies(binary):
    output = subprocess.check_output(["otool", "-L", binary], text=True)
    return [line.strip().split(" (", 1)[0] for line in output.splitlines()[1:]]


def stage_macos_binaries(package, engine, soname):
    for relative in (REALSITE, API):
        copy_file(ROOT / relative, package / relative)
    realsite, api = package / REALSITE, package / API
    bundled_engine = realsite.parent / "lib" / soname
    copy_file(engine, bundled_engine)
    subprocess.run(["install_name_tool", "-rpath", engine.parent, "@loader_path/lib", realsite], check=True)

    expected_engine = "@rpath/" + soname
    for binary in (realsite, api, bundled_engine):
        arch = subprocess.check_output(["lipo", "-archs", binary], text=True).strip()
        if arch != "arm64":
            raise ValueError(f"{binary.name}: expected only arm64, found {arch}")
        info = subprocess.check_output(["vtool", "-show-build", binary], text=True)
        minimum = next((line.split()[1] for line in info.splitlines() if line.strip().startswith("minos ")), None)
        target = tuple(map(int, MACOS_TARGET.split("."))) + (0,)
        if not minimum:
            raise ValueError(f"{binary.name}: missing minimum macOS version")
        version = tuple(map(int, minimum.split(".")))
        if version + (0,) * (len(target) - len(version)) > target:
            raise ValueError(f"{binary.name}: minimum macOS version {minimum} exceeds {MACOS_TARGET}")
        commands = subprocess.check_output(["otool", "-l", binary], text=True)
        rpaths = re.findall(r"cmd LC_RPATH\s+cmdsize \d+\s+path (.+?) \(offset", commands)
        if rpaths != (["@loader_path/lib"] if binary == realsite else []):
            raise ValueError(f"{binary.name}: unexpected loader search paths {rpaths}")
        dependencies = macos_dependencies(binary)
        if binary in (realsite, bundled_engine) and expected_engine not in dependencies:
            raise ValueError(f"{binary.name}: missing expected {expected_engine}")
        external = [link for link in dependencies
                    if link != expected_engine and not link.startswith(("/usr/lib/", "/System/Library/"))]
        if external:
            raise ValueError(f"{binary.name}: wheel has external dependencies {external}")
        subprocess.run(["strip", "-S", binary], check=True)
        subprocess.run(["codesign", "--force", "--sign", "-", binary], check=True)
        subprocess.run(["codesign", "--verify", binary], check=True)
        print(f"{binary.name}: {arch}, minimum macOS {minimum}, links {', '.join(dependencies)}")
    # The missing-argument diagnostic proves dyld loaded the staged engine before main ran.
    probe = subprocess.run([realsite], capture_output=True, check=False, timeout=10)
    if b"usage: realsite" not in probe.stderr:
        raise ValueError(probe.stderr.decode(errors="replace"))

def file_digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def engine_notices(args, engine, pin):
    if args.sdk:
        subprocess.run([sys.executable, ROOT / "tools/sdk/sdk.py", "validate", args.sdk], check=True)
        manifest = json.loads((args.sdk / "sdk.json").read_text())
        if file_digest(engine) != manifest["files"][f"lib/{pin['soname']}"]:
            raise ValueError("realsite does not link the engine from the supplied SDK")
        notices = args.sdk / "share/licenses"
        source = f"Mozilla SDK engine revision: {manifest['engine_revision']} (see the SDK producer for source)"
        return source, notices / "Firefox-LICENSE", notices / "license.html"

    # Read the build's configured source path as data, without executing config.status.
    config = engine.parent.parent.parent / "config.status"
    if not config.is_file():
        raise ValueError("linked engine has no Mozilla config.status; build from pinned source or supply --sdk")
    for statement in ast.parse(config.read_text()).body:
        if isinstance(statement, ast.Assign) and any(
            isinstance(target, ast.Name) and target.id == "topsrcdir" for target in statement.targets
        ):
            source = Path(ast.literal_eval(statement.value)).resolve(strict=True)
            break
    else:
        raise ValueError("Mozilla config.status has no topsrcdir")
    if args.mozilla_source and args.mozilla_source.resolve(strict=True) != source:
        raise ValueError("--mozilla-source does not match the linked build's configured source")
    validate_source(source, pin)
    engine_url = pin["repository"].removesuffix(".git") + "/tree/" + pin["revision"]
    return f"Mozilla engine source: {engine_url}", source / "LICENSE", source / "toolkit/content/license.html"


def stage_notices(stage, args, engine, pin):
    engine_source, mozilla_license, mozilla_notices = engine_notices(args, engine, pin)
    copy_file(ROOT / "LICENSE", stage / "LICENSE")
    notices = stage / "licenses"
    copy_file(mozilla_license, notices / "Firefox-LICENSE")
    copy_file(mozilla_notices, notices / "license.html")
    copy_file(ROOT / "mrt-text/vendor/harfbuzz/COPYING", notices / "HarfBuzz-COPYING")
    if args.additional_licenses:
        for file in sorted(args.additional_licenses.rglob("*")):
            if file.is_file():
                target = notices / file.relative_to(args.additional_licenses)
                if target.exists():
                    raise ValueError(f"duplicate wheel license file: {target.relative_to(notices)}")
                copy_file(file, target)
    source = SOURCE_URL
    if (ROOT / ".git").exists():
        checkout = subprocess.check_output(["git", "-C", ROOT, "rev-parse", "HEAD"], text=True).strip()
        source += "/tree/" + checkout
    (notices / "source-locations.txt").write_text(
        f"TabBraid wheel assembly checkout: {source}\n"
        f"{engine_source}\n"
        "TabBraid's original source code is licensed under MPL 2.0.\n"
        "Third-party components retain their applicable license terms.\n"
    )


def stage_metadata(stage, version, macos):
    requirements = (ROOT / "tools/requirements-mcp.txt").read_text().splitlines()
    dependencies = [line for line in requirements if line and not line.startswith("#")]
    license_files = ["LICENSE", *sorted(
        path.relative_to(stage).as_posix()
        for path in (stage / "licenses").rglob("*")
        if path.is_file()
    )]
    wheel_platform = "macosx_15_0_arm64" if macos else "linux_x86_64"
    baseline = f"macOS {MACOS_TARGET} or newer on Apple Silicon" if macos else "Linux x86_64 with glibc 2.39 or newer"
    (stage / "README.md").write_text(f"""# TabBraid

<!-- mcp-name: io.github.ThinkerYzu/tabbraid -->

TabBraid lets you and an AI agent work on the same live web page. The agent
opens, inspects, clicks and types through a Model Context Protocol (MCP)
server while you watch or step in from a browser viewer.

Run the stdio server with `uvx tabbraid --mcp-stdio`. The wheel supports
{baseline} and Python 3.11 or newer. Install
Fontconfig and system fonts for text layout.

See the [source repository](https://github.com/ThinkerYzu/tabbraid) for
MCP client configuration, viewer usage and build instructions.
""")
    # JSON strings and these arrays have the same syntax in TOML.
    (stage / "pyproject.toml").write_text(f"""\
[build-system]
requires = ["hatchling==1.27.0"]
build-backend = "hatchling.build"

[project]
name = "tabbraid"
version = {json.dumps(version)}
description = "Share a live web page with your AI agent: MCP page control plus a browser viewer."
readme = "README.md"
requires-python = ">=3.11"
dependencies = {json.dumps(dependencies)}
license-files = {json.dumps(license_files)}

[project.urls]
Source = "{SOURCE_URL}"

[project.scripts]
tabbraid = "mini_runtime.tools.view:main"
mini-runtime-viewer = "mini_runtime.tools.view:main"
mini-runtime = "mini_runtime.tools.view:main"

[tool.hatch.build.targets.wheel]
packages = ["mini_runtime"]

[tool.hatch.build.targets.wheel.hooks.custom]
""")
    (stage / "hatch_build.py").write_text(f"""\
from hatchling.builders.hooks.plugin.interface import BuildHookInterface


class CustomBuildHook(BuildHookInterface):
    def initialize(self, version, build_data):
        build_data["pure_python"] = False
        build_data["tag"] = "py3-none-{wheel_platform}"
""")


def build(args):
    pin = json.loads((ROOT / "tools/engine/source.json").read_text())
    macos = sys.platform == "darwin"
    soname = engine_library(pin)
    engine = args.engine_objdir / "dist/bin" / soname if macos else linked_libraries(ROOT / REALSITE).get(soname)
    if engine is None or not engine.is_file():
        raise ValueError(f"{REALSITE} requires the pinned engine {soname}")
    with tempfile.TemporaryDirectory(prefix="mini-runtime-wheel-") as temp:
        stage = Path(temp)
        package = stage / "mini_runtime"
        for relative in FILES:
            copy_file(ROOT / relative, package / relative)
        (package / "__init__.py").touch()
        (package / "tools/__init__.py").touch()

        stage_notices(stage, args, engine, pin)
        if macos:
            stage_macos_binaries(package, engine, soname)
        else:
            stage_binaries(package, engine, soname)
        stage_metadata(stage, args.version, macos)
        subprocess.run(["uv", "build", "--no-config", "--wheel", "--no-create-gitignore",
                        "--out-dir", args.out_dir.resolve(), stage], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True, help="PEP 440 version for this wheel")
    parser.add_argument("--out-dir", type=Path, default=ROOT / "dist", help="wheel output directory")
    parser.add_argument("--additional-licenses", type=Path, help="reviewed third-party notice directory to include in the wheel")
    notices = parser.add_mutually_exclusive_group()
    notices.add_argument("--mozilla-source", type=Path, help="verify this checkout against the linked engine's configured source")
    notices.add_argument("--sdk", type=Path, help="the pinned SDK used to build realsite")
    parser.add_argument("--engine-objdir", type=lambda path: Path(path).resolve(),
                        help="the configured SpiderMonkey object directory used by the macOS build")
    args = parser.parse_args()
    host = (platform.system(), platform.machine())
    if host not in {("Linux", "x86_64"), ("Darwin", "arm64")}:
        parser.error("wheel assembly supports native Linux x86_64 and macOS arm64")
    if host[0] == "Darwin" and (not args.engine_objdir or args.sdk):
        parser.error("macOS wheel assembly requires --engine-objdir from the pinned source build")
    if host[0] == "Linux" and args.engine_objdir:
        parser.error("Linux wheel assembly discovers the engine from realsite")
    if args.additional_licenses and not args.additional_licenses.is_dir():
        parser.error("--additional-licenses must point to a directory")
    try:
        build(args)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Wheel build failed: {error}\n")


if __name__ == "__main__":
    main()
