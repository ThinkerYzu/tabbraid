# Build and initial setup

The default command downloads the pinned Mozilla source checkout when absent, builds SpiderMonkey locally, then builds the standalone viewer binaries. The source build supports native Linux x86_64 and Apple Silicon on macOS. A separate binary SDK is available for Linux builds. The build compiles SpiderMonkey and the standalone viewer.

## Automatic source checkout and build

From the repository root, run the build script. No environment variables need to be set:

```sh
python3 tools/build.py
```

[tools/engine/source.json](../tools/engine/source.json) pins Mozilla's repository and exact public commit `2839629039f3c910952215d88e1a3565d9dcda29`, compatible with the current SpiderMonkey 154 glue. Setup uses a shallow Git fetch and checks out that exact commit. It includes Mozilla's shared build dependencies outside js/, so the source download still contains more than SpiderMonkey's engine directory. No repository history or browser binary is built.

Source lives at `firefox-source/` in the mini-runtime repository root, regardless of the shell working directory. This Git-ignored path can be an existing checkout or a symlink to one. If absent, setup fetches the pinned Mozilla commit there. A broken symlink is refused and preserved. Engine outputs are stored separately under `${XDG_CACHE_HOME:-$HOME/.cache}/mini-runtime/spidermonkey/<revision>/`; build tools also use this cache. Expect several gigabytes of source/build storage and a substantial initial engine compile. The command rechecks existing source and runs an incremental build on later invocations. Partial downloads are staged and never installed as a usable checkout. A modified or wrong-revision checkout is refused rather than switched or cleaned.

To reuse a local clean checkout at the pinned revision, run from the repository root:

```sh
ln -s /path/to/clean/pinned/mozilla-checkout firefox-source
python3 tools/build.py
```

The symlink resolves to its physical checkout path for engine builds. Setup never switches an existing checkout to the pin. `--cache` changes object/tool storage, not the default source location. Explicit `--source` requires an existing checkout.

```sh
python3 tools/build.py --fetch-only             # acquire source, no compilation
python3 tools/build.py --jobs 4                 # limit engine compilation concurrency
python3 tools/build.py --cache /path/to/cache   # choose object/tool storage
python3 tools/build.py --source /path/to/source # existing clean checkout at the pinned revision
python3 tools/build.py --engine-only           # build the pinned SpiderMonkey engine only
python3 tools/build.py --objdir /path/to/obj-js # compatible engine already built
python3 tools/build.py --sdk /path/to/sdk       # optional SDK, no source download or engine compile
```

The source build uses a generated mozconfig outside the source tree, with an explicit object directory, an optimized non-debug shared engine and Mozilla's automatic toolchain bootstrap disabled. It uses declared Clang/Rust/system tools, never installs OS packages, and reports missing prerequisites. If no compatible cbindgen is supplied through CBINDGEN or PATH, it installs pinned cbindgen0.29.4 with Cargo into the cache, then reuses it. No global Cargo tool installation is modified. `CC`/`CXX` can select explicit compilers. Run setup under the Python interpreter you want mach to use. Existing running viewer services are not restarted.

After the engine build, the command selects the existing `MRT_ENGINE_SOURCE=1` integration and invokes Cargo with its lockfiles from the correct crate directories. Source-mode binaries load the shared engine from that cached object directory; retain it while using them. The optional SDK mode retains its relocatable staged lib/ behavior described below. Neither mode needs manifest editing or private Cargo configuration.

## Native prerequisites

- Rust 1.93.0 (tested), Cargo, a current Clang C++20 compiler with GNU libstdc++ ABI for the engine build, Git, make (GNU make 3.81 or newer), ar, pkg-config and Python 3 with venv support. SDK-only consumer compilation also works with GCC 15.2. Mozilla may require additional compiler/linker development tools; missing prerequisites fail explicitly.
- Brotli development headers/libraries (`brotlienc`, `brotlidec`), EGL/OpenGL ES development libraries (`libEGL`, `libGLESv2`), Fontconfig and fonts. Mesa llvmpipe is the tested software renderer.
- Engine runtime requirements are recorded in `sdk.json`: glibc >= 2.18, GLIBCXX >= 3.4.21, CXXABI >= 1.3, and the listed system SONAMEs. The application and other system libraries may require newer versions. Clean consumer acceptance was run on Ubuntu 26.04; the manual CI job targets Ubuntu 24.04.
- Optional for comparison recordings and automated browser tests: an installed Firefox executable, the pinned Python automation dependencies and Xvfb without a display. The standalone viewer needs none of these.

Typical Debian/Ubuntu development packages: `build-essential clang lld llvm python3 python3-venv git pkg-config libbrotli-dev libegl1-mesa-dev libgles2-mesa-dev fontconfig fonts-dejavu-core xvfb`. Rust is installed separately. Clean isolation tests additionally use `bubblewrap` and `binutils`.

## Install and select the SDK

**Optional:** no public binary SDK download is published yet. Use automatic source setup above unless you already have a compatible archive. The SDK identity, producer revision and manifest SHA-256 are pinned in [sdk.lock.json](../tools/sdk/sdk.lock.json). A manifest binds every header, shared library and notice to a content checksum. Do not substitute arbitrary system libmozjs packages.

From the repository root, install a producer-supplied archive using its reviewed SHA-256:

```sh
python3 tools/sdk/sdk.py install /path/to/sdk.tar \
  --sha256 REVIEWED_ARCHIVE_SHA256 --output /absolute/path/to/mrt-sdk
export MRT_SDK_DIR=/absolute/path/to/mrt-sdk
python3 tools/sdk/sdk.py validate "$MRT_SDK_DIR"
```

The installer verifies the archive digest before extraction, rejects traversal, links, devices and duplicate entries, then validates the pinned manifest and full inventory. SDK v1 contains only regular files and directories; exported headers are dereferenced during production. Missing or corrupt SDKs and incompatible metadata/targets fail before JS/parser compilation. SDK mode ignores old `JS`, `MRT_JS_OBJDIR` and `FIREFOX_SRC` settings and never consults `.mozbuild`. `MRT_ENGINE_SOURCE=1` and `MRT_SDK_DIR` are mutually exclusive.

## Build mini-runtime and the API process

Use the same build script for either engine input:

```sh
python3 tools/build.py                         # source checkout and engine build
# Or, after installing the optional SDK:
python3 tools/build.py --sdk /absolute/path/to/mrt-sdk
```

The script selects the engine input, validates it and builds both binaries with locked Cargo dependencies. It runs Cargo inside each crate so the checked-in prefix configuration is loaded automatically. No shell environment setup or manifest editing is required. See the maintainer alternative below for direct Cargo commands.

Compression uses exact public libz-rs-sys/zlib-rs 0.6.8 crates with the existing prefix/features and three small source-local C interface headers; see [provenance](../vendor/zlib-PROVENANCE.md). Other Rust sources are locked registry dependencies and mrt-api's pinned public mp4parse Git dependency. The first fetch needs network access. There is no root Cargo workspace.

Both modes produce `mrt-js/target/release/realsite` and `mrt-api/target/release/mrt-api`. Source builds load the engine from the cached object directory, which must be retained. SDK builds also stage `mrt-js/target/release/lib/libmozjs-154a1.so`; their JS binaries and tests load that engine via `$ORIGIN/lib:$ORIGIN/../lib`, without an SDK/producer absolute loader path. For SDK builds, keep `realsite` and its `lib/` directory together when moving them; `mrt-api` does not link libmozjs. The runtime does not need the SDK headers after compilation. An ordinary browser displays the viewer, with its own codecs and playback policies.

Cargo compiles the C++ of `mrt-js` with [a makefile](../mrt-js/glue/Makefile), which `mrt-js/build.rs` calls. A build compiles only the files whose source, headers (the engine's and the system's too), options or compiler changed, in parallel within Cargo's job limit (`-j` or `CARGO_BUILD_JOBS`). The objects are in `glue/` in Cargo's output directory for `mrt-js`. Cargo does not notice a compiler that was upgraded in place, at the same path: `touch mrt-js/build.rs` to compile everything with it at once.

Parser and HarfBuzz objects are built automatically. Parser compiler failures stop the build; its objects live in Cargo's output directory. The build script uses Clang by default for source builds; `CC`/`CXX` can override the compilers. SDK builds use `CXX` or `c++`. A rebuilt executable does not replace a running service; restart a service when you want it to use new code.

## Build and test on Apple Silicon

Use Xcode 26.5 (it includes make) with the macOS 26.5 SDK, a native arm64 Rust toolchain, Python 3.13, and Homebrew. Xcode 26.5 requires macOS Tahoe 26.2 or later. The executable deployment target is macOS 15.0. Install the build tools and the Fontconfig CLI used for font lookup.

```sh
brew install brotli fontconfig nasm cbindgen llvm lld
export PATH="$(brew --prefix lld)/bin:$(brew --prefix llvm)/bin:$PATH"
CC=/usr/bin/clang CXX=/usr/bin/clang++ MACOSX_DEPLOYMENT_TARGET=15.0 python3 tools/build.py
```

If you use a rustup installation whose proxy confuses Mozilla configure, point it directly to the selected toolchain with `export RUSTC="$(rustup which rustc)" CARGO="$(rustup which cargo)"`. The hosted build uses Rust 1.95.0 this way.

Keep the engine cache while running source-built binaries. The macOS build links system libc++ and static Brotli, and loads the pinned SpiderMonkey dylib from the source build's object directory. Optional `MRT_BROTLI_PREFIX` selects a development installation outside Homebrew.

Run the [macOS Apple Silicon workflow](../.github/workflows/macos.yml) to build on GitHub's arm64 macOS 26 runner with the pinned source's required SDK. The workflow checks MCP stdio with a local fixture, uses Firefox to exercise shared MCP and viewer control across tab closure and reconnection, and audits a `macosx_15_0_arm64` wheel. The macOS 15 runner downloads the artifact and reruns both checks through `uvx` outside the checkout.

### Install the macOS wheel from GitHub Actions

Use macOS 15 or later on Apple Silicon with Python 3.11 or newer and Fontconfig. Install the stable wheel with `uvx tabbraid --mcp-stdio`. The release workflow also attaches the wheel to the GitHub release and provides a `tabbraid-macos-arm64-wheel` build artifact. To install from the GitHub release, download the wheel for the version you want. [GitHub releases](https://github.com/ThinkerYzu/tabbraid/releases)

```sh
brew install fontconfig
version=0.1.5
wheel="tabbraid-${version}-py3-none-macosx_15_0_arm64.whl"
gh release download "v${version}" --repo ThinkerYzu/tabbraid --pattern "$wheel"
uvx --from "./$wheel" tabbraid --mcp-stdio
```

For a different run, use its run ID and the filename of its extracted wheel.

The wheel includes SpiderMonkey and links the remaining native dependencies from macOS. The API process's EGL/GLES WebGL backend and the Linux memory-analysis tools (USS/PSS, glibc arena reports, and forced pageout) are unavailable on macOS. The viewer can use system fonts found by Fontconfig.

## Build a viewer wheel for uvx

For the published wheel, see [Run from PyPI with uvx](mcp.md#run-from-pypi-with-uvx).

On Linux x86_64, build the release binaries with the source or SDK instructions above. Then use Python 3.11 or newer, `uv`, GNU `strip`, and `patchelf` to assemble a local wheel.

```sh
python3 tools/build-wheel.py --version 0.1.0
uvx --from "$PWD/dist/tabbraid-0.1.0-py3-none-linux_x86_64.whl" tabbraid --mcp-stdio
```

If you built against an SDK, pass `--sdk /path/to/sdk`. The builder validates the SDK, checks that its engine matches the linked library, and records the SDK engine revision. In source mode, it reads the linked build's Mozilla configuration, verifies the checkout against the public pin, and records the matching public source URL. Use `--mozilla-source` to explicitly check a supplied checkout. Both modes include license notices. `--out-dir` selects the wheel destination. The builder stages the engine beside `realsite` and verifies that the copied binary loads it by a relative path.

Install the wheel on a Linux x86_64 host with a compatible glibc and C++ runtime and the system libraries used by the native build, including Brotli, EGL and GLESv2. The wheel uses the `linux_x86_64` tag. Its compatibility depends on the native build host. The local wheel works independently of the source checkout. The first `uvx` launch may download the pinned Python dependencies. TabBraid also installs `mini-runtime-viewer` and `mini-runtime` as launcher aliases. [MCP stdio configuration](mcp.md#connect-over-stdio)

## Run the standalone viewer

After building, open a site with the URL launcher:

```sh
python3 tools/view.py https://en.wikipedia.org/wiki/Main_Page
```

Open the printed `VIEWER_URL` in an ordinary browser. The launcher uses a built-in environment and a persistent native profile, so no installed Firefox, automation packages or recording is needed. See [launcher and profiles](viewer.md#launcher-and-profiles) for profile locations, ports, session files and stopping the service.

## Recording the browser environment

This is optional for compatibility comparisons with Firefox. Normal standalone viewing uses the built-in mini-runtime desktop environment and needs no recording or Firefox installation. For the launcher, use `--environment /path/to/recording.json`; omit that option to use defaults. Direct harness commands select a recording with `API_ENV`. Standalone mode does not discover local recordings automatically.

Create a normal Python virtual environment for recording and browser tests:

```sh
python3 -m venv .venv
.venv/bin/pip install -r tools/sdk/requirements-browser.txt
export FIREFOX_BIN=/absolute/path/to/firefox
xvfb-run -a .venv/bin/python bench/record_env.py \
  --output "$PWD/bench/realsites-env/local.json"
python3 tools/view.py --environment bench/realsites-env/local.json \
  https://en.wikipedia.org/wiki/Main_Page
```

Omit `xvfb-run -a` on a desktop display. The complete Python dependency set is version pinned; it was tested in a fresh Python 3.14 environment. The recorder launches an installed Firefox in a fresh temporary profile, serves synthetic local context pages, and records insecure, secure and secure-plus-isolated contexts. It checks each actual context before saving; insecure plus isolated is not a browser-supported combination. It does not start the runtime, read personal profiles or require the demo server. The file contains `firefox`, `viewport` and `entries` keyed by `secure=0|1,isolated=0|1`, using the same capture code as the browser bridge.

The output path is explicit and must not already exist. `--port` selects another Marionette port if an automation session is already using 2828. These are browser/profile-specific values, not a universal compatibility preset. Record your own environment and keep it private. The launcher uses its dedicated native profile; `--profile` chooses another. Direct harness runs can separately use `REALSITES_PROFILE` to seed from a Firefox profile. Login-site profile seeding remains optional and local.

With this explicit comparison override, standalone execution uses Python's standard library, the binaries, and the recording. It starts no Firefox and imports no Marionette. Missing context entries fail explicitly. The historical harness can still record environment values from a site's actual profile, using this virtual environment rather than `mach python`.

Continue with [the demo](../README.md#2-open-wikipedia-in-the-standalone-http-viewer).

## Maintainer source-build alternative

A producer needs the compatible Firefox revision and a standalone shared SpiderMonkey build. The downloadable engine source is pinned to public Mozilla revision `2839629039f3c910952215d88e1a3565d9dcda29`. The existing local SDK records producer checkout `a8d334e3bde6e6572e3d162db5202def666e6206`, which includes two local Gecko-only commits on that base; that commit must not be used for automatic downloads. Layout/HarfBuzz provenance files describe other translated components, not engine compatibility. The configuration is:

```sh
ac_add_options --enable-project=js
ac_add_options --enable-optimize
ac_add_options --disable-debug
ac_add_options --disable-jemalloc
mk_add_options MOZ_OBJDIR=@TOPSRCDIR@/obj-js
```

Use Mozilla's [source setup](https://firefox-source-docs.mozilla.org/setup/linux_build.html) and `MOZCONFIG=... ./mach build` from that source tree. Shared libmozjs is required; its static archive contains a conflicting Rust standard library.

To build against the object directory explicitly instead of an SDK:

```sh
unset MRT_SDK_DIR
export MRT_ENGINE_SOURCE=1
export MRT_JS_OBJDIR=/absolute/path/to/firefox/obj-js
export CXX=/usr/bin/c++
(cd mrt-js && cargo build --release --locked --bin realsite)
(cd mrt-api && cargo build --release --locked)
```

This mode retains the producer library's absolute runtime path. It is a development alternative, not the consumer distribution. Compression sources no longer come from Firefox in either mode. The Android helper selects source mode explicitly; SDK v1 does not support Android.

See [SDK production and release checks](sdk-build-plan.md) and [testing](testing.md).

## Troubleshooting

| Symptom | Check |
|---|---|
| Missing SDK or manifest checksum mismatch | Obtain the exact SDK matching the checked-in lock. Do not edit the pin to bypass a failure. |
| SDK integrity failure or symlinks | Reinstall the intact archive with its reviewed digest; never copy unresolved dist/include links. |
| libmozjs cannot be loaded | Keep realsite next to its staged lib/ directory; inspect `ldd` and `readelf -d`. |
| Undefined MOZ_Z_ symbols | Run Cargo inside mrt-js so its prefix configuration is loaded. |
| C++ compilation failure | Use the declared C++20 GNU-ABI toolchain and complete pinned SDK; the first compiler error is now fatal. |
| Missing EGL/GLES, Brotli or fonts | Install their development/runtime packages and check `fc-match serif`. |
| Explicit environment recording is invalid or lacks a context | Omit --environment (or unset API_ENV for direct harness commands) to use defaults, or make a complete recording with record_env.py. |
| Profile already in use | Reconnect to the existing viewer URL, stop that service, or choose another --profile directory. |
| Marionette import or port failure | Use the pinned virtual environment; select an unused `--port`. |
| Port busy or stale viewer code | Choose another VIEWER_HTTP port, or restart the intended service with the new executable. |

## Build a Linux release candidate

Run the [Release wheels workflow](../.github/workflows/wheel.yml) with a PEP 440 version and leave `publish` off. The Linux job builds from the public SpiderMonkey pin in a clean Ubuntu 24.04 x86_64 container, runs the stdio acceptance tests in a separate Ubuntu 24.04 container, and saves the candidate wheel as a GitHub Actions artifact. By default, the same run also builds and tests the Apple Silicon wheel. Choose `linux` or `macos` for `platforms` to build only one.

The equivalent local build uses a clean Ubuntu 24.04 x86_64 environment with the workflow's compiler, Rust and other packages.

```sh
bash tools/release-wheel.sh 0.1.0rc1 /path/to/candidate-wheel
```

The release script remaps build paths, includes the Cargo and Rust toolchain notices, and uses `auditwheel` to bundle Brotli and verify the `manylinux_2_39_x86_64` tag. The first supported baseline is Ubuntu 24.04 x86_64 with Python 3.11 or newer, Fontconfig and installed fonts. WebGL uses the host's EGL and GLES libraries and a compatible driver. Core viewer and MCP features work without a graphics driver. On Ubuntu, install `libegl1`, `libgles2` and `libegl-mesa0` for the Mesa backend.

### Release test suite

A published GitHub release starts the [Release wheels workflow](../.github/workflows/wheel.yml). `RELEASE_PLATFORMS` in the workflow says which platforms it builds: `both`, `linux` or `macos`. Each chosen platform's jobs must pass before the workflow uploads any wheel to PyPI. To run the jobs without publishing, dispatch the workflow with `publish` off and download the candidate artifacts.

| Platform | Required checks before PyPI publication |
|---|---|
| Linux x86_64 | Build and audit the wheel on Ubuntu 24.04, check distribution metadata with `twine check --strict`, and run the MCP stdio suite against the installed wheel in a separate Ubuntu 24.04 container. |
| Apple Silicon | Build on macOS 26 and check the WebGL fallback, MCP stdio, and Firefox viewer reconnect. Audit the wheel and check its distribution metadata, then install it through `uvx` on macOS 15 and repeat the stdio and reconnect checks outside the checkout. |

On both platforms, the stdio suite covers modern and legacy MCP sessions, opening and controlling a page, launching with both frame-policy flags, and cleanup when stdin closes. The [broader runtime regression suites](testing.md) run separately.

With Docker and `uv` installed, run the Linux installed-wheel checks locally from the repository root:

```sh
bash tools/smoke-wheel.sh --wheel /absolute/path/to/candidate.whl
```

After upload, CI checks that PyPI serves the tested wheel digests and, for a run with Linux, reruns the MCP stdio suite against the published version. It then attaches those same wheels to the GitHub release. [TabBraid 0.1.3 workflow run](https://github.com/ThinkerYzu/tabbraid/actions/runs/48482504599)

## Publish release wheels

In [PyPI account publishing](https://pypi.org/manage/account/publishing/), add a pending GitHub Trusted Publisher with project `tabbraid`, owner `ThinkerYzu`, repository `tabbraid`, workflow `wheel.yml`, and environment `pypi`. Use an existing project publisher after the first release. [PyPI setup](https://docs.pypi.org/trusted-publishers/creating-a-project-through-oidc/)

Choose a stable version, push a matching `vMAJOR.MINOR.PATCH` tag on a reviewed commit from public `master` that includes the release workflow, then publish its GitHub release. After the [release checks](#release-test-suite) pass on the platforms in `RELEASE_PLATFORMS`, the workflow uploads the wheels through PyPI Trusted Publishing.

To add the wheel of a platform that a release left out, dispatch the workflow from the release's tag with `publish` enabled. It leaves the published wheel alone. PyPI accepts new files for a version for [14 days](https://blog.pypi.org/posts/2026-07-22-releases-now-reject-new-files-after-14-days/). After that, publish a new version. For example, to add the macOS wheel:

```sh
gh workflow run wheel.yml --ref "v${version}" -f "version=${version}" -f platforms=macos -f publish=true
```

Manual runs default to building and testing candidates for both platforms. The wheels are available as GitHub Actions artifacts. A run with `publish` enabled needs the tag's GitHub release, because it attaches the wheels to it.

If publishing or attachment fails after the builds passed, rerun the failed jobs in the same workflow run to reuse the tested wheels. The workflow accepts an existing file with the same digest and fails if the same wheel filename has a different digest.
