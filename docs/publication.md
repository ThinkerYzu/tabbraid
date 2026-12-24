# Publication hygiene

This repository starts from a reviewed source snapshot with fresh Git history. It includes runtime code, build inputs, source-local documentation, tools and synthetic test fixtures. Historical benchmark reports and the development repository's Git history are not included. Selected source scripts and synthetic fixtures under `bench/` are public, including the internal viewer driver; the user-facing entry point is `tools/view.py URL`.

## Data to keep local

Keep browser profiles, cookies, access tokens, login data, page captures, screenshots, network replays, console/request logs, environment recordings and measurement outputs out of public commits. Record your own benchmark inputs locally when opting into recorded-data checks. The launcher keeps native profiles under the XDG data directory and session files under the XDG cache directory, outside the repository. Keep those private too. The `.gitignore` rules restrict generated files under `bench/`; ignore rules do not remove already tracked files or historical commits.

The owner-requested [Wikipedia session demo](assets/README.md#wikipedia-session-demo) is a selected public capture under `docs/assets/`. Its private viewer URL is redacted, it uses a fresh profile with no account login, and its credits and recording context accompany the GIF. This exception covers the finished demo asset only; raw footage, profiles, session links and diagnostic captures stay local.

`tools/publication-files.txt` lists the initial approved files. Run `python3 tools/check-publication.py` before publishing changes. Add a new source or synthetic fixture to that manifest only after reviewing its contents, on a line of its own; the order of the lines does not matter. When two branches add lines, Git keeps those of both (`merge=union` in `.gitattributes`), so the manifest needs no merging by hand. If one branch removes a line, check after the merge that it is still gone: the script names a listed file that does not exist. A file being small, synthetic-looking or ignored by a test does not establish that it contains no private data.

## Configurable inputs

- The default `tools/build.py` setup fetches public Mozilla source at the pinned revision into the runtime-root `firefox-source/` directory, with engine objects/tools in the separate cache. Optional SDK consumer builds select `MRT_SDK_DIR`; source builds explicitly select `MRT_ENGINE_SOURCE=1` and `MRT_JS_OBJDIR`. No Cargo manifest paths refer to Firefox. SDK artifacts remain separate from the source repository.
- Set `FIREFOX_BIN` for browser recording and comparison tools.
- Set `GDOC_URL` to your own document when selecting the optional Google Docs benchmark. There is no embedded personal document URL.
- Android experiments need an external harness selected with `MRT_PHONE_SUPPORT`; that harness is not included or needed for the standalone HTTP viewer.

## Checks before sharing

Review both the working files and the commits being published. The initial snapshot was checked with a credential scanner, personal-path/account/URL pattern checks, fixture metadata inspection and source review. These checks reduce risk but cannot guarantee the absence of every sensitive value. Third-party author names, email attribution and public specification links are retained where they belong to upstream code or license notices.

For a repeatable credential check, install Gitleaks from its official distribution and run:

```sh
gitleaks dir --redact=100 .
gitleaks git --redact=100 .
```

Do not commit scanner reports containing matched content. The initial commit uses a neutral contributor identity instead of importing private development commit metadata. The public source remote is [ThinkerYzu/tabbraid](https://github.com/ThinkerYzu/tabbraid); the private development history was not imported.

## Licensing

TabBraid's original source code is subject to the Mozilla Public License, version 2.0. Files with their own notices carry the terms identified in those notices. Existing third-party license and copyright notices are retained, including Firefox and Stylo notices, HarfBuzz's `COPYING`, and the deterministic helper's license. [MPL 2.0](../LICENSE)

The viewer wheel declares license files for TabBraid, Mozilla and HarfBuzz, and includes a source-locations notice. For a public release, build the binaries from the source revision identified with the release, review the complete inventory of bundled components and retain their applicable notices. Tell recipients how to obtain the MPL-covered source used to build the wheel, including any modifications. [MPL 2.0 responsibilities](https://www.mozilla.org/en-US/MPL/2.0/#responsibilities)

For a release candidate, `tools/wheel-notices.py` collects notices and exact Cargo package locations from the two locked runtime builds. It adds Rust standard library notices and the Ubuntu Brotli copyright file for the libraries relocated by auditwheel. The upstream `alloc-stdlib` and `void` license texts in `tools/wheel-licenses/` cover notices that their crate archives omit. [alloc-stdlib notice](https://github.com/dropbox/rust-alloc-no-stdlib/blob/ae42d22078b98549e987d2f03d12df7b984fde47/LICENSE) · [void source license declaration](https://github.com/reem/rust-void/blob/ab2f4dbb7c95c144ccba2fa8afd11e155aa91133/README.md#license) · [void license text](https://github.com/reem/rust-void/blob/ea5a2526d7a81ff45960525b62a3dbfd34c1703c/LICENSE-MIT)

The candidate also retains licenses from vendored SpiderMonkey C++ components and Rust crates identified by the engine build's dependency files. The upstream MIT notices for `core_maths` and `wasm-tools` cover notices absent from Mozilla's vendored crate directories. [core_maths notice](https://github.com/robertbastian/core_maths/blob/aebff7f21370a6ce79bd49f4ceaf7c4bdd27849f/LICENSE) · [wasm-tools MIT notice](https://github.com/bytecodealliance/wasm-tools/blob/d4e317f22c3bace76cb3205003bcc34b4929037d/LICENSE-MIT)

Before publishing the GitHub release, review the dependency inventories and notices for both wheel candidates and verify that their exact TabBraid commit is publicly reachable. The release workflow publishes the tested wheels to PyPI, verifies their digests there, and attaches the same files to the GitHub release. [Release instructions](build.md#publish-release-wheels)

## Initial snapshot validation

The sanitized source built both release binaries with a compatible engine. Validation passed: 35 HTTP viewer tests (including 11 Firefox 157 browser cases), 14 standalone tests, four isolated recorded-data policy tests, and 26 API unit tests with one fixture-dependent test ignored by default. Temporary build outputs and test captures were removed from the publication directory afterwards. Credential scans used Gitleaks 8.30.1 with redacted reports kept outside this repository.

## SDK artifacts

SDK manifests record only public provenance, toolchain versions, target/ABI requirements and content hashes. Engine/header/license inventories are pinned independently of archive transport. Keep personal environment recordings and profiles out of SDKs and source commits. See [production and release gates](sdk-build-plan.md#release-checks). The current local SDK is not a public release: the existing producer engine includes source-path diagnostic strings. A controlled build with remapped paths and an updated reviewed pin is required before binary publication.
