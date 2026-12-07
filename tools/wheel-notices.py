#!/usr/bin/env python3
# SPDX-License-Identifier: MPL-2.0
"""Collect notices and exact source locations for the native viewer wheel."""
import argparse
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
TARGET = "aarch64-apple-darwin" if sys.platform == "darwin" else "x86_64-unknown-linux-gnu"
NOTICE = re.compile(r"^(license|copying|copyright|notice|unlicense)([._-].*|$)", re.I)


def dependencies():
    packages = {}
    for crate in ("mrt-js", "mrt-api"):
        metadata = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--locked", "--offline", "--filter-platform", TARGET, "--format-version", "1"],
            cwd=ROOT / crate,
        ))
        graph = metadata["resolve"]
        nodes = {node["id"]: node for node in graph["nodes"]}
        pending = [graph["root"]]
        reached = set()
        while pending:
            node = pending.pop()
            if node in reached:
                continue
            reached.add(node)
            pending.extend(dep["pkg"] for dep in nodes[node]["deps"]
                           if any(kind["kind"] != "dev" for kind in dep["dep_kinds"]))
        packages.update({pkg["id"]: pkg for pkg in metadata["packages"]
                         if pkg["source"] and pkg["id"] in reached})
    return sorted(packages.values(), key=lambda package: (package["name"], package["version"]))


def copy(source, destination):
    destination.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, destination)


def copy_package_notices(directory, target, identity, license_expression, declared=None):
    files = set()
    for path in directory.rglob("*"):
        relative = path.relative_to(directory)
        if path.is_file() and (NOTICE.match(path.name) or relative.parts[0].lower() in ("license", "licenses")):
            files.add(path)
    if declared:
        files.add(directory / declared)
    for path in sorted(files):
        # A workspace package can declare a license in its parent directory.
        resolved = path.resolve()
        relative = resolved.relative_to(directory.resolve()) if resolved.is_relative_to(directory.resolve()) else Path(path.name)
        copy(path, target / relative)
    if not files:
        fallback = {"wast-244.0.0": "wasm-tools-d4e317f2", "wasm-encoder-0.244.0": "wasm-tools-d4e317f2"}
        upstream_notice = ROOT / "tools/wheel-licenses" / fallback.get(identity, identity)
        if upstream_notice.is_file():
            copy(upstream_notice, target / "LICENSE")
        elif license_expression == "MPL-2.0":
            copy(ROOT / "LICENSE", target / "LICENSE")
        else:
            raise ValueError(f"missing upstream license text for {identity}")


def collect_engine(output, source, objdir):
    for relative in ("third_party/fmt/LICENSE", "third_party/gemmology/LICENSE",
                     "third_party/xsimd/LICENSE", "modules/fdlibm/src/LICENSE",
                     "js/src/xsum/LICENSE", "js/src/irregexp/LICENSE.v8"):
        copy(source / relative, output / "spidermonkey" / relative)

    vendor = source / "third_party/rust"
    pattern = re.compile(re.escape(str(vendor)) + r"/([^/\s]+)/")
    names = set()
    for depfile in (objdir / TARGET / "release/deps").glob("*.d"):
        names.update(pattern.findall(depfile.read_text()))
    if not names:
        raise ValueError("missing SpiderMonkey Rust dependency information")
    for name in sorted(names):
        directory = vendor / name
        manifest = tomllib.loads((directory / "Cargo.toml").read_text())["package"]
        identity = f"{manifest['name']}-{manifest['version']}"
        copy_package_notices(directory, output / "spidermonkey/rust" / identity, identity,
                             manifest.get("license"), manifest.get("license-file"))
    print(f"Collected notices for {len(names)} vendored SpiderMonkey Rust crates.")


def collect(output):
    sources = []
    for package in dependencies():
        name, version = package["name"], package["version"]
        identity = f"{name}-{version}"
        license_expression = package["license"] or "See license file"
        source = package["source"]
        if source.startswith("registry+"):
            url = f"https://crates.io/api/v1/crates/{name}/{version}/download"
        else:
            repository, revision = source.removeprefix("git+").rsplit("#", 1)
            url = repository.split("?")[0].removesuffix(".git") + "/tree/" + revision
        sources.append(f"{identity}\t{license_expression}\t{url}")

        directory = Path(package["manifest_path"]).parent
        copy_package_notices(directory, output / "cargo" / identity, identity, license_expression,
                             package["license_file"])

    (output / "cargo-sources.tsv").write_text("Package\tDeclared license\tSource\n" + "\n".join(sources) + "\n")
    rust = Path(subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()) / "share/doc/rust"
    copy(rust / "COPYRIGHT-library.html", output / "rust-stdlib/COPYRIGHT-library.html")
    for path in sorted((rust / "licenses").glob("*.txt")):
        copy(path, output / "rust-stdlib/licenses" / path.name)
    (output / "rust-stdlib/source.txt").write_text(
        subprocess.check_output(["rustc", "--version"], text=True)
        + "Rust source: https://github.com/rust-lang/rust/tree/"
        + subprocess.check_output(["rustc", "--version", "--verbose"], text=True).split("commit-hash: ")[1].splitlines()[0]
        + "/library\n"
    )
    if sys.platform == "darwin":
        brotli = Path(subprocess.check_output(["brew", "--prefix", "brotli"], text=True).strip())
        copy(brotli / "LICENSE", output / "Brotli-LICENSE")
        (output / "Brotli-source.txt").write_text(
            subprocess.check_output(["brew", "list", "--versions", "brotli"], text=True)
            + "Source: https://github.com/google/brotli\n"
        )
    else:
        copy(Path("/usr/share/doc/libbrotli1/copyright"), output / "Ubuntu-Brotli-copyright")
    print(f"Collected notices and source locations for {len(sources)} Cargo dependencies.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--mozilla-source", type=Path, required=True)
    parser.add_argument("--engine-objdir", type=Path, required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    collect(args.output)
    collect_engine(args.output, args.mozilla_source.resolve(), args.engine_objdir)
