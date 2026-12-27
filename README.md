# TabBraid

[![TabBraid MCP server](https://glama.ai/mcp/servers/ThinkerYzu/tabbraid/badges/score.svg)](https://glama.ai/mcp/servers/ThinkerYzu/tabbraid)

TabBraid is a standalone browser runtime for working on live web pages with an AI agent. It loads pages, runs their JavaScript with SpiderMonkey, and keeps their DOM and JavaScript state in its own runtime process on your machine.

The agent uses MCP to navigate, inspect, click, and type in that runtime. You can open a viewer in your browser to see and interact with the same page. Close the viewer and reconnect later to pick up where you left off.

The Linux x86_64 wheel is about **32 MiB** to download, including the native runtime and SpiderMonkey. [PyPI release files](https://pypi.org/project/tabbraid/#files)

## Work together on a page

1. Connect Codex, Claude Code, or another MCP client. [Set up your client](#run-from-pypi-with-uvx)
2. Ask the agent to open a page. The `runtime.open` tool returns a `viewer_url`.
3. Open the complete viewer URL in a browser on the same machine. You can inspect the result, scroll, or edit a form before asking the agent to continue from the current page.
4. Close the viewer tab when you’re done watching. Open the same URL to reconnect while the service is running. Ending the stdio MCP session stops the service.

You can try this prompt with your agent.

> Open Wikipedia, look up Quicksort, and give me the viewer URL. Wait while I review the page.

![Wikipedia demo: browse, search for Quicksort, close the viewer tab, reopen it, and continue an unfinished search.](docs/assets/wikipedia-session-v2.gif)

The demo shows the same page surviving a viewer disconnect, including the unfinished search. [Demo details and credits](docs/assets/README.md#wikipedia-session-demo)

## Control a page over MCP

Connect a [Model Context Protocol (MCP)](https://modelcontextprotocol.io/) client to TabBraid to give your agent tools to open, inspect, and interact with pages. Clients using MCP 2026-07-28 can also subscribe to child-tab changes. [Tab subscriptions](docs/mcp.md#subscribe-to-new-tabs)

### Run from PyPI with uvx

PyPI has wheels for Linux x86_64 with glibc 2.39 or newer and Apple Silicon on macOS 15 or later. Both wheels require Python 3.11 or newer, Fontconfig, and system fonts. [macOS wheel instructions](docs/build.md#install-the-macos-wheel-from-github-actions)

```sh
uvx tabbraid --mcp-stdio
```

**Codex**

```sh
codex mcp add tabbraid -- uvx tabbraid --mcp-stdio
```

**Claude Code**

```sh
claude mcp add --transport stdio tabbraid -- uvx tabbraid --mcp-stdio
```

Run the command for your client, then start a new session to use TabBraid. [PyPI package](https://pypi.org/project/tabbraid/) · [Host requirements](docs/build.md#build-a-linux-release-candidate)

For a locally built wheel, pass its absolute path with `--from`.

```json
["--from", "/path/to/tabbraid-0.1.0-py3-none-linux_x86_64.whl", "tabbraid", "--mcp-stdio"]
```

`uvx` installs the wheel and its Python dependencies into an isolated environment. [Build the wheel and check host requirements](docs/build.md#build-a-viewer-wheel-for-uvx)

### MCP over stdio

For a source checkout, install the MCP dependencies, then configure your client to launch `tools/view.py --mcp-stdio`. Replace both paths below with absolute paths on your machine. [Install the MCP dependencies](docs/mcp.md#install-and-launch)

```json
{
  "mcpServers": {
    "tabbraid": {
      "command": "/path/to/mcp-venv/bin/python",
      "args": ["/path/to/tabbraid/tools/view.py", "--mcp-stdio"]
    }
  }
}
```

### Streamable HTTP

Run `tools/view.py --mcp` with the MCP environment's Python to serve `/mcp` on the viewer's loopback origin. [HTTP client setup](docs/mcp.md#connect-a-client)

## Listings

TabBraid is listed in the [official MCP Registry](https://registry.modelcontextprotocol.io/v0.1/servers?search=tabbraid) as `io.github.ThinkerYzu/tabbraid` and on [Glama](https://glama.ai/mcp/servers/ThinkerYzu/tabbraid), where you can browse its tools, check its quality score and try it in the [MCP Inspector](https://glama.ai/mcp/inspector).

## What you can try

- Click, type and scroll, then close and reopen the viewer without restarting the current document.
- Follow links and forms, jump to page anchors, and use the viewer toolbar's **Back**, **Forward** and **Reload** buttons.
- Play video/audio through the attached browser, including supported MediaSource video streams.
- Display WebGL drawing, with native graphics execution continuing while the viewer is detached.
- Disconnect the viewer so the runtime can discard rebuildable style/layout data while retaining the page's DOM and JavaScript state.

Loading another document creates a new runtime for that document. Closing the viewer preserves the current page; stopping the service ends the session.

## Quick start

The default build targets Linux x86_64. Install Rust, a current Clang/C++20 toolchain, Python 3, Git, make/ar/pkg-config, Brotli development libraries, EGL/OpenGL ES development libraries, Fontconfig and fonts. The build script downloads pinned Mozilla source and builds SpiderMonkey and the two runtime binaries. The first run needs internet access, several gigabytes of disk space and time to compile the engine.

An ordinary browser displays the viewer. No Firefox installation or browser environment recording is required.

### 1. Build the two binaries

Clone the source repository and run the build script from its root.

```sh
git clone https://github.com/ThinkerYzu/tabbraid.git
cd tabbraid
python3 tools/build.py
```

Outputs are `mrt-js/target/release/realsite` and `mrt-api/target/release/mrt-api`. Keep the cached engine object directory while using these binaries.

See [build setup](docs/build.md) for prerequisites and other build options.

### 2. Open Wikipedia in the standalone HTTP viewer

From the repository root:

```sh
python3 tools/view.py https://en.wikipedia.org/wiki/Main_Page
```

Open the complete printed **`VIEWER_URL`**, including its access token, in your browser. Wikipedia runs in the standalone runtime; the browser displays its HTTP viewer. Follow an article link, scroll, and use the viewer toolbar's **Back** and **Forward** buttons. Close the viewer tab and open the same URL again to reconnect to the current page.

Try searching for **Quicksort**, opening its animated sorting image, and closing it with the top-right **X** to return to the article. See [Wikipedia interactions](docs/viewer.md#wikipedia-interactions) for the remaining focus limitation.

The launcher uses the built-in desktop environment and a dedicated native profile. Native cookies and persistent storage survive service restarts. It prints the profile and session-file locations, followed by a **`VIEWER_URL`** with an automatically selected loopback port. Press Ctrl+C in the service terminal to stop it. If a second launch reports `Profile already in use`, see [how to reconnect or relaunch](docs/viewer.md#profile-already-in-use).

## Open another page

Pass any HTTP(S) URL to the launcher:

```sh
python3 tools/view.py https://example.com/
```

Use the viewer toolbar's **Back** and **Forward** buttons for runtime history. The browser's own history buttons operate the viewer service page. See [viewer options](docs/viewer.md#launcher-and-profiles) for profiles, ports and comparison environments, or the [local demo](docs/viewer.md#local-demo-service) for a synthetic page.

When embedding the viewer from this checkout, use `?transport=parent` to carry its API calls over the host application's connection. The guide covers same-origin and cross-origin setup. [Embed a viewer with a parent relay](docs/viewer.md#embed-a-viewer-with-a-parent-relay)

## How it works

The project explores how much state and memory a page needs when its execution is separated from the browser that displays it. The runtime uses Firefox's SpiderMonkey JavaScript engine and HTML parser, Stylo for CSS, and its own DOM and layout integration. A native API process supplies network access, cookies, storage, cryptography and WebGL. A Python driver connects these components and serves the viewer.

The viewer displays a sandboxed copy of the page. The standalone runtime executes the page's scripts and keeps its DOM and JavaScript state alive while the viewer is detached. The service runs independently of Firefox. An installed Firefox is optional for compatibility comparisons and automated browser tests. [Architecture](docs/architecture.md)

TabBraid is experimental and supports selected live-site flows and local demos. [Current limits](#current-limits)

## Media replay quota

The viewer retains media commands so it can rebuild supported video streams after reconnect. Retention defaults to 32 MiB and 10,000 commands. Add `VIEWER_MEDIA_REPLAY_UNLIMITED=1` to the service launch command to disable both retention quotas for that new session. Unset or `0` keeps the defaults.

Unlimited retention allows memory to grow without bound. Browser decoder, transport and reconstruction limits still apply, so it does not guarantee every video can reconnect. See [media behavior and limits](docs/viewer.md#media-and-replay-quota).

## Current limits

The viewer listens on IPv4 loopback only. Keep the printed token private: it authorizes viewing, input and stopping the runtime. The displayed copy has the viewer service's origin; images and styles may load with the viewer browser's cookies rather than the runtime's cookie store.

New windows, downloads, nested frame rendering, reading 2D canvas pixels back, camera/microphone capture, WebRTC calls and the origin-private file system are not implemented. Cross-document Back/Forward reloads a URL rather than restoring a cached document. Media support depends on the attached browser. Full rich editing, input methods and live-site compatibility remain incomplete. [Viewer operation](docs/viewer.md) explains these limits in more detail.

Google search follows startup redirects, and isolated result-click/Back trials pass. Searches can still reach Google's unusual-traffic check, whose CAPTCHA requires nested-frame display that the viewer does not yet support. See [Google Search](docs/viewer.md#google-search) for the tested behavior and remaining limitations.

Discord channel browsing and plain-text message sending have been verified in the standalone viewer. [Discord setup and tested behavior](docs/viewer.md#discord)

## Tests and further reading

Recorded-data benchmark checks are disabled by default. To use them, record your own inputs and opt in as described in [measurement tools](docs/measurements.md). The standard Rust tests do not read recorded benchmark data.

After building, run the self-contained local checks without a browser:

```sh
python3 tools/test_view.py
python3 bench/test_recorded_tests.py
python3 bench/test_no_firefox.py
python3 bench/test_http_viewer.py
```

The viewer command skips its optional real-browser tests by default. [Testing](docs/testing.md) explains how to run the full suite.

- [Documentation index](docs/README.md): guides for users and contributors.
- [Build setup](docs/build.md): dependencies, optional build inputs and comparison recordings, and troubleshooting.
- [Architecture](docs/architecture.md): processes, mirroring, navigation and hibernation.
- [Source layout](docs/source-layout.md): crates, adapters and where to change code.
- [Viewer operation](docs/viewer.md): configuration, services, media and known limits.
- [Measurement tools](docs/measurements.md): memory comparisons, layout experiments and parser maintenance.

For handling recordings and preparing future releases, see [publication hygiene](docs/publication.md).

## License

TabBraid's original source code is licensed under the Mozilla Public License, version 2.0. Third-party components and files with their own notices retain their applicable terms. [MPL 2.0](LICENSE) · [Third-party and wheel notices](docs/publication.md#licensing)
