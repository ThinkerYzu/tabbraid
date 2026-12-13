//! The persistent checkpoint through the runtime entry point (mrt_js::checkpoint): the fixture
//! saved by one process and restored by fresh ones, admission refusals, publication faults and
//! rejected images, and a page script's closures, scopes and weak collections (the realm walk).
//! Linux only; tasks 3b5d3, c4a7e, 7669b, 797f5 and ed86e.
#[cfg(target_os = "linux")]
mod linux {
    use mrt_js::Page;
    use mrt_js::checkpoint::{self, Config, Error, Fault};
    use mrt_js::mrt_style::mrt_dom::Dom;
    use serde_json::{Value, json};
    use std::ffi::OsStr;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const FACTORY: &str = include_str!("checkpoint/factory.js");
    const SCRIPT: &str = include_str!("checkpoint/script.js");
    const PROFILE: &str = "checkpoint-test-profile";

    /// The embedder's side of the entry point: this test's profile.
    fn config(fault: Fault) -> Config {
        Config { profile: PROFILE.into(), fault }
    }

    /// A page opted in to checkpoints: its bootstrap recorded before its scripts run.
    fn prepared(dom: Dom) -> Page {
        let mut page = Page::new(dom);
        checkpoint::prepare(&mut page).expect("bootstrap baseline");
        page
    }

    fn capture(path: &Path, with_dom: bool) -> [usize; 4] {
        let mut page = fixture(with_dom);
        save(&mut page, path)
    }

    /// The source page of the fixture after its setup, ready to save.
    fn fixture(with_dom: bool) -> Page {
        fixture_page(with_dom, true)
    }

    /// The fixture page, opted in to checkpoints or not (in-process hibernation and a cold reload
    /// need no baseline).
    fn fixture_page(with_dom: bool, opted_in: bool) -> Page {
        let (dom, setup) = if with_dom {
            (
                Dom::parse("<!doctype html><button id='checkpoint-target'>Click</button>"),
                r#"
                const node = document.getElementById("checkpoint-target");
                graph.node = node;
                node.checkpoint = graph;
                node.setAttribute("data-saved", "runtime");
                node.addEventListener("click", graph.update);
                node.removeEventListener("click", graph.update);
                node.addEventListener("click", graph.update, {capture: true, passive: true});
                node.addEventListener("dblclick", graph.update);
                node.removeEventListener("dblclick", graph.update);
                "#,
            )
        } else {
            (Dom::new(), "")
        };
        let mut page = if opted_in { prepared(dom) } else { Page::new(dom) };
        // factory.js is ordinary page code: its closure is saved from its source and scopes.
        assert!(page.eval(
            &format!(
                r#"{{
                  const fixture = ({FACTORY})();
                  const data = new Uint8Array(4096);
                  for (let i = 0; i < data.length; i++) data[i] = (7 + i * 17) & 255;
                  const buffer = data.buffer;
                  fixture.bind(40, buffer);
                  const graph = {{buffer, alias: buffer, update: fixture.function, aliasUpdate: fixture.function}};
                  graph.self = graph;
                  globalThis.checkpointRoot = graph;
                  if (graph.update() !== 48 || graph.update() !== 49) throw Error("setup");
                  {setup}
                }}"#
            ),
            "checkpoint-setup",
        ));
        page
    }

    /// The script fixture: a page whose script makes closures over shared scopes, aliases and
    /// weak and strong collections (script.js), saved after it ran.
    fn script_fixture() -> Page {
        let mut page = prepared(Dom::parse("<!doctype html><body><p>script fixture</p></body>"));
        assert!(page.eval(SCRIPT, "script.js"));
        page
    }

    /// Check the script fixture's state on a restored page and advance it. `counters.expected` is
    /// the count the page saved; each call increments it, so a recapture carries on from there.
    fn verify_script(page: &mut Page) {
        assert!(page.eval(
            r#"{
              const { a, b } = counters;
              const fail = what => { throw Error("script fixture: " + what); };
              if (counters.alias !== a || document.body.counters !== counters) fail("aliases");
              if (a.get() !== counters.expected) fail("saved count " + a.get());
              const before = total, hits = a.shared.hits;
              if (a.inc() !== counters.expected + 2 || a.get() !== counters.expected + 2) fail("shared binding");
              if (total !== before + 1 || a.shared.hits !== hits + 1) fail("global lexical or object state");
              if (counters.doubled !== a.get() * 2) fail("accessor");
              const entry = registry.get(a);
              if (!entry || entry.label !== "a" || entry.buffer !== checkpointRoot.buffer) fail("WeakMap entry");
              if (registry.get(b.shared) !== "b-shared" || registry.has({})) fail("WeakMap keys");
              if (lookup.get(a) !== "first" || lookup.get("key") !== b || [...lookup.keys()][0] !== a) fail("Map");
              if (!seen.has(b) || seen.has(a) || !tags.has(a.inc) || !tags.has(7)) fail("Set or WeakSet");
              const list = counters.list;
              if (list[0] !== a.inc || list[1] !== b.inc || list.length !== 13 || 9 in list || list[12] !== "sparse" ||
                  !Object.is(list[6], -0) || !Number.isNaN(list[7]) || list[5] !== undefined || !(5 in list)) fail("array");
              if (push !== Array.prototype.push || Button !== HTMLButtonElement || Format !== Intl.NumberFormat) {
                fail("built-in references");
              }
              if (!Object.isFrozen(frozen) || frozen.inner.deep[1] !== 2) fail("frozen object");
              const hidden = Object.getOwnPropertyDescriptor(counters, "hidden");
              if (hidden.enumerable || hidden.writable || hidden.value !== "not enumerable") fail("attributes");
              if (checkpointRoot.update !== a.inc) fail("closure identity");
              // A scope made by the restored function is a fresh one; it still reads the global lexical.
              const fresh = makeCounter(1);
              if (fresh.inc() !== 1 || fresh.get() !== 1 || total !== before + 2) fail("restored function");
              (function () { "use strict"; })();
              if (Object.getOwnPropertyDescriptor(globalThis, "makeCounter").configurable) fail("global attributes");
              counters.expected = a.get();
            }"#,
            "checkpoint-script-verify",
        ));
    }

    /// The published image at `path` and no temporary image beside it.
    fn assert_published(path: &Path, published: &Option<Vec<u8>>, what: &str) {
        assert_eq!(&std::fs::read(path).ok(), published, "{what} changed the published image");
        assert!(!checkpoint::temporary(path).exists(), "{what} left a temporary image");
    }

    /// Click the fixture node in a source page whose save failed: its closure, buffer, node and
    /// listener still work, and the click advances the saved state.
    fn assert_source_usable(page: &mut Page, before: u32) {
        assert!(page.eval(
            &format!(
                r#"{{
                  const graph = checkpointRoot;
                  const node = document.getElementById("checkpoint-target");
                  const data = new Uint8Array(graph.buffer);
                  if (node !== graph.node || node.checkpoint !== graph || data[1] !== {before}) {{
                    throw Error("source state after a failed save");
                  }}
                  if (typeof checkpointReflectors !== "undefined" || typeof checkpointListener !== "undefined") {{
                    throw Error("writer state left");
                  }}
                  node.dispatchEvent(new Event("click"));
                  if (data[1] === {before}) throw Error("source listener after a failed save");
                }}"#
            ),
            "checkpoint-source-reuse",
        ));
    }

    /// Failed saves of the DOM fixture, each followed by use of the same source page, then a save
    /// that publishes. The first failure is an unsupported live resource (a pending timer), the
    /// second a failure after the temporary image is written. Neither changes what `path` holds.
    fn capture_after_failed_saves(path: &Path) -> [usize; 4] {
        let published = std::fs::read(path).ok();
        let mut page = fixture(true);
        assert!(page.eval("globalThis.checkpointTimer = setTimeout(() => {}, 60000);", "driver"));
        let error = checkpoint::save(&mut page, path, &config(Fault::None)).unwrap_err();
        assert_eq!(error, Error::Ineligible("pending-tasks".into()));
        assert_published(path, &published, "an ineligible save");
        assert!(page.eval("clearTimeout(checkpointTimer); delete globalThis.checkpointTimer;", "driver"));
        let error = checkpoint::save(&mut page, path, &config(Fault::FailBeforePublish)).unwrap_err();
        assert_eq!(error.reason(), "save failed before publication");
        assert_published(path, &published, "a failed save");
        // The source keeps running: its closure, buffer, node and listener still work.
        assert_source_usable(&mut page, 24);
        save(&mut page, path)
    }

    /// Native state the registry cannot save, each set up in its own fixture page. Every save is
    /// refused before anything is written, the published image stays, and the source page keeps
    /// working. Run in a child process; prints the reasons.
    fn refuse_unsupported(path: &Path) {
        let published = std::fs::read(path).ok();
        let cases = [
            ("globalThis.held = new AbortController();", "unsupported native state: AbortController (task e39c6)"),
            ("globalThis.held = document.querySelectorAll('button');", "unsupported native state: NodeList (task 0f662)"),
            ("globalThis.held = document.implementation;", "unsupported native state: DOMImplementation (task 4d3d8)"),
            ("globalThis.held = new Event('x');", "unsupported native state: Event (task 4d3d8)"),
            ("globalThis.held = new Proxy({}, {});", "unsupported native state: scripted Proxy (task a6bb2)"),
            ("customElements.define('x-held', class extends HTMLElement {});", "custom-elements"),
            // A second listener list, on the window: the codec saves one on a node reflector.
            (
                "globalThis.held = () => {}; addEventListener('click', held);",
                "unsupported native state: 2 ListenerList objects, 1 saved or rebuilt",
            ),
            // Two lists on preserved reflectors: the native record holds one.
            ("document.body.addEventListener('click', () => {});", "ListenerList objects, 0 saved or rebuilt"),
            // JS state the realm walk cannot save yet, reached from a global.
            ("checkpointRoot.held = new Date();", "unsupported JS state: Date (task a6bb2)"),
            ("checkpointRoot.held = function () {}.bind(null);", "unsupported JS state: bound function (task a6bb2)"),
            ("checkpointRoot.held = class {};", "unsupported JS state: class (task a6bb2)"),
            ("checkpointRoot.held = { m() {} }.m;", "unsupported JS state: method or accessor function m"),
            ("checkpointRoot.held = Symbol('held');", "unsupported JS state: unsupported value: symbol"),
            ("checkpointRoot.held = (function () { return () => this; })();", "arrow function using this or arguments"),
            ("checkpointRoot.held = (() => { const f = () => late; return f; let late; })();", "uninitialized binding late"),
            ("var held = { m() { return () => 1; } }.m();", "closure of a method or class"),
            // A changed built-in is page state the bootstrap does not hold.
            ("Array.prototype.held = 1;", "unsupported JS state: modified built-in: Array"),
            ("Math.max = Math.min;", "unsupported JS state: modified built-in: Math"),
        ];
        for (setup, expected) in cases {
            let mut page = fixture(true);
            assert!(page.eval(setup, "checkpoint-unsupported"), "{setup}");
            let error = checkpoint::save(&mut page, path, &config(Fault::None)).unwrap_err();
            assert!(matches!(error, Error::Ineligible(_)), "{setup}: {error:?}");
            assert!(error.reason().contains(expected), "{setup}: {}", error.reason());
            assert_published(path, &published, setup);
            assert_source_usable(&mut page, 24);
            println!("refused: {}", error.reason());
        }
        // A page that was not prepared when it was made has no baseline to compare built-ins with.
        let mut page = Page::new(Dom::new());
        let error = checkpoint::save(&mut page, path, &config(Fault::None)).unwrap_err();
        assert_eq!(error, Error::Ineligible("no bootstrap baseline".into()));
        assert_published(path, &published, "an unprepared page");
    }

    fn save(page: &mut Page, path: &Path) -> [usize; 4] {
        checkpoint::save(page, path, &config(Fault::None)).expect("checkpoint save");
        page.checkpoint_fixture_addresses().expect("source addresses")
    }

    fn restore(path: &Path, recapture: Option<&Path>) -> Result<[usize; 4], String> {
        let result = match checkpoint::restore(path, &config(Fault::None)) {
            Ok(mut page) => Ok(verify_restored(&mut page, recapture)),
            Err(error) => Err(error.reason()),
        };
        mrt_js::shutdown();
        result
    }

    /// Check a restored page, after GC too, and return its addresses. With `recapture`, save the
    /// restored page there after one click.
    fn verify_restored(page: &mut Page, recapture: Option<&Path>) -> [usize; 4] {
        if page.eval_number("typeof counters === 'object' ? 1 : 0", "checkpoint-kind") == 1.0 {
            let addresses = page.checkpoint_fixture_addresses().expect("restored script addresses");
            verify_script(page);
            // The census runs a minor collection; the shrinking full GC compacts.
            page.checkpoint_fixture_census().expect("minor GC census");
            verify_script(page);
            page.shrink_gc();
            verify_script(page);
            if let Some(path) = recapture {
                save(page, path);
            }
            return addresses;
        }
        if page.checkpoint_fixture_listener().is_some() {
            let record = page.checkpoint_fixture_listener();
            page.checkpoint_fixture_census().expect("minor GC census");
            page.shrink_gc();
            assert_eq!(page.checkpoint_fixture_listener(), record);
            let addresses = page.checkpoint_fixture_addresses().expect("restored DOM addresses");
            verify_dom(page, recapture.is_some());
            if let Some(path) = recapture {
                save(page, path);
            } else {
                assert!(page.checkpoint_fixture_listener().is_none());
                assert!(page.eval("delete checkpointRoot.node;", "checkpoint-drop-node"));
                page.shrink_gc();
                assert!(page.eval(
                    r#"if (document.getElementById("checkpoint-target").checkpoint !== checkpointRoot) {
                        throw Error("preserved wrapper lost the expando");
                    }"#,
                    "checkpoint-preserved-wrapper",
                ));
            }
            return addresses;
        }
        verify(page, 50);
        // The root census runs a minor collection. The shrinking full GC enables compaction.
        page.checkpoint_fixture_census().expect("minor GC census");
        let addresses = page.checkpoint_fixture_addresses().expect("restored addresses");
        verify(page, 51);
        page.shrink_gc();
        verify(page, 52);
        addresses
    }

    fn verify_dom(page: &mut Page, recapture: bool) {
        let (before_click, after_click) = if recapture { (24, 50) } else { (50, 51) };
        let removal = if recapture {
            ""
        } else {
            r#"
            node.removeEventListener("click", graph.update, true);
            node.dispatchEvent(new Event("click"));
            if (data[1] !== 51) throw Error("listener removal");
            if (node.getBoundingClientRect().width <= 0) throw Error("restored layout");
            "#
        };
        assert!(page.eval(
            &format!(
                r#"{{
                  const graph = checkpointRoot;
                  const node = document.getElementById("checkpoint-target");
                  if (node !== graph.node || node.checkpoint !== graph ||
                      node.getAttribute("data-saved") !== "runtime") throw Error("DOM identity or state");
                  const data = new Uint8Array(graph.buffer);
                  if (data[1] !== {before_click}) throw Error("saved buffer state");
                  node.removeEventListener("click", graph.update, false);
                  node.dispatchEvent(new Event("click"));
                  if (data[1] !== {after_click}) throw Error("native listener or closure state");
                  {removal}
                }}"#
            ),
            "checkpoint-dom-verify",
        ));
    }

    fn verify(page: &mut Page, expected: u32) {
        assert!(page.eval(
            &format!(
                r#"{{
                  const graph = checkpointRoot;
                  if (graph.self !== graph || graph.alias !== graph.buffer ||
                      graph.aliasUpdate !== graph.update) throw Error("identity");
                  const data = new Uint8Array(graph.buffer);
                  if (data.length !== 4096 || !data.every((b, i) => b === ((7 + i * 17) & 255))) {{
                    throw Error("buffer bytes");
                  }}
                  data[0] = 19;
                  if (graph.update() !== {expected} + 12) throw Error("closure state or buffer identity");
                  data[0] = 7;
                }}"#
            ),
            "checkpoint-verify",
        ));
    }

    /// Every embedding class in glue/ has a native registry entry: the registry refuses unknown
    /// state only for the classes it names, so a new JSClass must be classified before it ships.
    fn registry_covers_glue() {
        let glue = Path::new(env!("CARGO_MANIFEST_DIR")).join("glue");
        let mut descriptors = 0;
        let mut names = std::collections::BTreeSet::new();
        for entry in std::fs::read_dir(&glue).unwrap() {
            let path = entry.unwrap().path();
            if !matches!(path.extension().and_then(OsStr::to_str), Some("cpp" | "h")) {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for (at, _) in text.match_indices("JSClass ") {
                let rest = &text[at + "JSClass ".len()..];
                let ident = rest.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap();
                let Some(value) = rest[ident..].trim_start().strip_prefix('=') else { continue };
                let value = value.trim_start();
                let value = value.strip_prefix("PROXY_CLASS_DEF(").unwrap_or(value).trim_start();
                let value = value.strip_prefix('{').unwrap_or(value).trim_start();
                let Some(value) = value.strip_prefix('"') else { continue };
                descriptors += 1;
                names.insert(value[..value.find('"').unwrap()].to_string());
            }
        }
        assert_eq!(descriptors, 45, "the native state audit's descriptor count changed");
        for name in &names {
            let entry = checkpoint::registry_entry(name).unwrap_or_else(|| panic!("{name} has no registry entry"));
            assert!(entry.native, "{name}");
        }
        let mut ids: Vec<u16> = checkpoint::REGISTRY.iter().map(|entry| entry.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), checkpoint::REGISTRY.len(), "duplicate type IDs");
        println!("registry covers {} glue classes ({descriptors} descriptors)", names.len());
    }

    struct TestDir(PathBuf);

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn parent() {
        registry_covers_glue();
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("mrt-checkpoint-{}-{unique}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let dir = TestDir(dir);
        let checkpoint = dir.0.join("state.json");
        let run = |mode: &str, path: &Path, recapture: Option<&Path>| {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([OsStr::new(mode), path.as_os_str()])
                .args(recapture)
                .output()
                .unwrap();
            assert!(output.status.success(), "{:?}", output);
            String::from_utf8(output.stdout).unwrap()
        };
        // Command::output waits for the capture process to exit before restore starts.
        let before = run("capture", &checkpoint, None);
        let after = run("restore", &checkpoint, None);
        let source: [usize; 4] = serde_json::from_str(&before).unwrap();
        let destination: [usize; 4] = serde_json::from_str(&after).unwrap();
        assert!(source.iter().zip(destination).all(|(a, b)| *a != b));
        println!("source addresses: {source:x?}; restored addresses: {destination:x?}");

        // Each changed image is refused with the given reason, before the page exists or before
        // the restored root is published.
        let invalid = dir.0.join("invalid.json");
        let image: Value = serde_json::from_slice(&std::fs::read(&checkpoint).unwrap()).unwrap();
        let rejects = |image: &Value, expected: &str| {
            std::fs::write(&invalid, serde_json::to_vec(image).unwrap()).unwrap();
            assert_eq!(run("restore", &invalid, None).trim(), expected, "{image}");
        };
        let changed = |pointer: &str, value: Value| {
            let mut image = image.clone();
            *image.pointer_mut(pointer).unwrap() = value;
            image
        };
        rejects(&changed("/build", json!("exe:00;mozjs:00")), "incompatible build");
        rejects(&changed("/version", json!(2)), "incompatible format");
        rejects(&changed("/format", json!("other")), "incompatible format");
        rejects(&changed("/registry", json!(0)), "incompatible type registry");
        rejects(&changed("/profile", json!("another-profile")), "other profile");
        let records = image["graph"]["records"].as_array().unwrap();
        let typed = |kind: u16| records.iter().position(|record| record["type"] == kind).unwrap();
        let object = typed(checkpoint::types::OBJECT);
        rejects(&changed(&format!("/graph/records/{object}/props/0/2"), json!(["r", 99999])), "invalid graph");
        rejects(&changed(&format!("/graph/records/{object}/props/0/2"), json!(["q", 1])), "invalid graph");
        rejects(&changed(&format!("/graph/records/{}/type", typed(checkpoint::types::ARRAY_BUFFER)), json!(99)), "unknown record type");
        // Typed references: a function's scope must be an environment record.
        let function = typed(checkpoint::types::FUNCTION);
        let scope = typed(checkpoint::types::ENVIRONMENT);
        rejects(&changed(&format!("/graph/records/{function}/env"), json!(object)), "invalid graph");
        rejects(&changed(&format!("/graph/records/{scope}/parent"), json!(scope)), "invalid graph");
        rejects(&changed(&format!("/graph/records/{scope}/bindings/0/0"), json!("let")), "invalid graph");
        rejects(&changed(&format!("/graph/records/{scope}/bindings/0/0"), json!("a b")), "invalid graph");
        // Saved code is only ever a function expression: anything that would run is refused.
        let source = format!("/graph/records/{function}/source");
        rejects(&changed(&source, json!("(globalThis.ran = 1, function () {})")), "invalid function source");
        rejects(&changed(&source, json!("function () {}\n), globalThis.ran = (1")), "invalid function source");
        rejects(&changed("/bootstrap/base", json!("0000000000000000")), "incompatible bootstrap");
        let many = vec![json!({"type": 1, "proto": ["z"], "extensible": true, "props": []}); checkpoint::MAX_RECORDS + 1];
        rejects(&changed("/graph/records", json!(many)), "invalid graph");
        let buffer = typed(checkpoint::types::ARRAY_BUFFER);
        let big = vec![0; checkpoint::MAX_BUFFER_BYTES + 1];
        rejects(&changed(&format!("/graph/records/{buffer}/bytes"), json!(big)), "invalid graph");
        rejects(&changed("/arena", json!(vec![0; 64])), "invalid DOM arena");
        std::fs::write(&invalid, b"{").unwrap();
        assert_eq!(run("restore", &invalid, None).trim(), "invalid image");
        std::fs::write(&invalid, vec![b' '; checkpoint::MAX_IMAGE_BYTES as usize + 1]).unwrap();
        assert_eq!(run("restore", &invalid, None).trim(), "image too large");
        println!("fresh-process checkpoint fixture passed");

        let next = dir.0.join("next.json");
        let dom_source: [usize; 4] =
            serde_json::from_str(&run("capture-dom", &checkpoint, None)).unwrap();
        let middle: [usize; 4] =
            serde_json::from_str(&run("restore", &checkpoint, Some(&next))).unwrap();
        let last: [usize; 4] = serde_json::from_str(&run("restore", &next, None)).unwrap();
        assert!(dom_source.iter().zip(middle).all(|(a, b)| *a != b));
        assert!(middle.iter().zip(last).all(|(a, b)| *a != b));
        println!("fresh-process DOM checkpoint fixture passed two restore cycles");

        let image: Value = serde_json::from_slice(&std::fs::read(&checkpoint).unwrap()).unwrap();
        let changed = |pointer: &str, value: Value| {
            let mut image = image.clone();
            *image.pointer_mut(pointer).unwrap() = value;
            image
        };
        let listener = &image["graph"]["listener"];
        rejects(&changed("/graph/listener/callback", listener["target"].clone()), "invalid graph");
        rejects(&changed("/graph/listener/flags", json!(255)), "invalid native listener");
        rejects(&changed("/graph/listener/type", json!(checkpoint::types::OBJECT)), "invalid native listener");
        let node = listener["node"].as_u64().unwrap();
        rejects(&changed("/graph/listener/node", json!(node + 1)), "invalid native listener");
        // The same node ID in the listener and the node record, but the document, not an element.
        let target = listener["target"].as_u64().unwrap();
        let mut moved = changed("/graph/listener/node", json!(1));
        moved["graph"]["records"][target as usize]["node"] = json!(1);
        rejects(&moved, "invalid node record");
        rejects(&changed("/arena", json!(null)), "invalid DOM arena");
        let mut arena = image.clone();
        arena["arena"][0] = json!(0);
        rejects(&arena, "invalid DOM arena");

        // A source process that ends after writing the temporary image leaves the published one.
        let published = std::fs::read(&checkpoint).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([OsStr::new("capture-dom-exit"), checkpoint.as_os_str()])
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(86));
        assert_eq!(std::fs::read(&checkpoint).unwrap(), published);
        assert!(checkpoint::temporary(&checkpoint).exists());
        run("restore", &checkpoint, Some(&next));
        println!("an interrupted save left the published checkpoint restorable");

        // Unsupported native and JS state is refused before anything is written.
        print!("{}", run("refuse", &checkpoint, None));
        assert_eq!(std::fs::read(&checkpoint).unwrap(), published);
        println!("unsupported state was refused and left the published checkpoint");

        // Failed saves leave the source usable; its next save publishes the state it reached.
        run("capture-dom-retry", &checkpoint, None);
        assert_ne!(std::fs::read(&checkpoint).unwrap(), published);
        assert!(!checkpoint::temporary(&checkpoint).exists());
        run("restore", &checkpoint, None);
        println!("failed saves left the source usable and its next save restored");

        // A page script's closures, scopes, aliases and collections across two fresh-process
        // restores, the second from the restored page's own save.
        let script = dir.0.join("script.json");
        let script_next = dir.0.join("script-next.json");
        let script_source: [usize; 4] = serde_json::from_str(&run("capture-script", &script, None)).unwrap();
        let middle: [usize; 4] = serde_json::from_str(&run("restore", &script, Some(&script_next))).unwrap();
        let last: [usize; 4] = serde_json::from_str(&run("restore", &script_next, None)).unwrap();
        assert!(script_source.iter().zip(middle).all(|(a, b)| *a != b));
        assert!(middle.iter().zip(last).all(|(a, b)| *a != b));
        let image: Value = serde_json::from_slice(&std::fs::read(&script).unwrap()).unwrap();
        let lazy = image["bootstrap"]["lazy"].as_array().unwrap();
        assert!(lazy.iter().any(|name| name == "HTMLButtonElement") && lazy.iter().any(|name| name == "Intl"), "{lazy:?}");
        let mut changed = image.clone();
        changed["bootstrap"]["hashes"]["HTMLButtonElement"] = json!("0000000000000000");
        rejects(&changed, "incompatible bootstrap");
        println!(
            "fresh-process script checkpoint passed two restore cycles ({} records, {} bytes)",
            image["graph"]["records"].as_array().unwrap().len(),
            std::fs::metadata(&script).unwrap().len()
        );
    }

    /// Timing and memory of the DOM fixture's three wake paths (task 7669b): in-process
    /// hibernation, a checkpoint saved by one process and restored by a fresh one, and a cold
    /// reload. Each path runs in its own processes, so their memory numbers do not mix.
    mod measure {
        use super::*;
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;
        use std::time::Instant;

        /// This process's resident memory in KiB: (VmRSS, VmHWM, private resident bytes).
        ///
        /// The private part (Private_Clean + Private_Dirty) is what the kernel frees when the
        /// process exits; the rest of VmRSS is shared, mostly the engine library's pages.
        fn memory() -> (u64, u64, u64) {
            let field = |text: &str, name: &str| -> u64 {
                text.lines()
                    .find_map(|line| line.strip_prefix(name))
                    .and_then(|value| value.split_whitespace().next()?.parse().ok())
                    .unwrap()
            };
            let status = std::fs::read_to_string("/proc/self/status").unwrap();
            let rollup = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap();
            (
                field(&status, "VmRSS:"),
                field(&status, "VmHWM:"),
                field(&rollup, "Private_Clean:") + field(&rollup, "Private_Dirty:"),
            )
        }

        /// Reset VmHWM to the current VmRSS, so it reports the peak of what follows.
        fn reset_peak() {
            std::fs::write("/proc/self/clear_refs", "5").unwrap();
        }

        fn ms(start: Instant) -> f64 {
            start.elapsed().as_secs_f64() * 1000.0
        }

        /// glibc configured as realsite configures it, with one malloc arena (SPEC decision 24).
        fn production_malloc() {
            const M_ARENA_MAX: i32 = -8;
            unsafe { libc::mallopt(M_ARENA_MAX, 1) };
        }

        /// The page's first usable input: a layout read of the node, then a click whose listener
        /// runs the closure.
        fn first_input(page: &mut Page) {
            assert!(page.eval(
                r#"{
                  const node = document.getElementById("checkpoint-target");
                  if (!(node.getBoundingClientRect().width > 0)) throw Error("no layout");
                  const data = new Uint8Array(checkpointRoot.buffer);
                  const before = data[1];
                  node.dispatchEvent(new Event("click"));
                  if (data[1] === before) throw Error("the click ran no listener");
                }"#,
                "checkpoint-first-input",
            ));
        }

        /// The fixture as a shown tab before it goes to the background: its layout built.
        fn visible(opted_in: bool) -> Page {
            let mut page = fixture_page(true, opted_in);
            assert!(page.eval(
                r#"if (!(document.getElementById("checkpoint-target").getBoundingClientRect().width > 0)) {
                    throw Error("no layout");
                }"#,
                "driver",
            ));
            page
        }

        /// In-process hibernation as realsite's interactive loop does it (Page::hibernate, then
        /// malloc_trim), and the wake to the first input in the same process.
        pub fn hibernate() -> Value {
            production_malloc();
            let mut page = visible(false);
            let (visible_rss, _, visible_private) = memory();
            let start = Instant::now();
            page.hibernate();
            unsafe { libc::malloc_trim(0) };
            let pause = ms(start);
            let (hibernated_rss, _, hibernated_private) = memory();
            reset_peak();
            let start = Instant::now();
            page.wake();
            first_input(&mut page);
            let wake = ms(start);
            let (_, peak, _) = memory();
            json!({
                "save_pause_ms": pause,
                "wake_to_input_ms": wake,
                "visible_rss_kib": visible_rss,
                "visible_private_kib": visible_private,
                "hibernated_rss_kib": hibernated_rss,
                "hibernated_private_kib": hibernated_private,
                "reclaimed_rss_kib": visible_rss as i64 - hibernated_rss as i64,
                "reclaimed_private_kib": visible_private as i64 - hibernated_private as i64,
                "wake_peak_rss_kib": peak,
            })
        }

        /// The checkpoint's source process: the visible fixture saved to `path`, then exit. What
        /// it holds at exit is what its exit gives back.
        pub fn save(path: &Path) -> Value {
            production_malloc();
            // A source knows its build before it is asked to save.
            checkpoint::build_id().unwrap();
            let mut page = visible(true);
            let (visible_rss, _, visible_private) = memory();
            let start = Instant::now();
            checkpoint::save(&mut page, path, &config(Fault::None)).unwrap();
            let pause = ms(start);
            let (exit_rss, peak, exit_private) = memory();
            json!({
                "save_pause_ms": pause,
                "bytes": std::fs::metadata(path).unwrap().len(),
                "visible_rss_kib": visible_rss,
                "visible_private_kib": visible_private,
                "exit_rss_kib": exit_rss,
                "exit_private_kib": exit_private,
                "source_peak_rss_kib": peak,
            })
        }

        /// The checkpoint's restore process, from its first line to the first input on the
        /// restored page. Its VmHWM is the restore's peak, as the process does nothing else.
        pub fn restore(path: &Path) -> Value {
            let main = Instant::now();
            production_malloc();
            let start = Instant::now();
            checkpoint::build_id().unwrap();
            let build = ms(start);
            let start = Instant::now();
            let mut page = checkpoint::restore(path, &config(Fault::None)).unwrap();
            let restore = ms(start);
            let start = Instant::now();
            first_input(&mut page);
            let input = ms(start);
            let total = ms(main);
            let (rss, peak, private) = memory();
            json!({
                "build_id_ms": build,
                "restore_ms": restore,
                "first_input_ms": input,
                "main_to_input_ms": total,
                "rss_kib": rss,
                "private_kib": private,
                "peak_rss_kib": peak,
            })
        }

        /// A cold reload in a fresh process: parse the page, run its setup, first input.
        pub fn cold() -> Value {
            let main = Instant::now();
            production_malloc();
            let start = Instant::now();
            let mut page = fixture_page(true, false);
            let load = ms(start);
            let start = Instant::now();
            first_input(&mut page);
            let input = ms(start);
            let total = ms(main);
            let (rss, peak, private) = memory();
            json!({
                "load_ms": load,
                "first_input_ms": input,
                "main_to_input_ms": total,
                "rss_kib": rss,
                "private_kib": private,
                "peak_rss_kib": peak,
            })
        }

        /// Run this executable in `mode`; the time from spawn to its JSON line, and the line.
        fn timed(mode: &str, path: Option<&Path>) -> (f64, Value) {
            let start = Instant::now();
            let mut child = Command::new(std::env::current_exe().unwrap())
                .arg(mode)
                .args(path)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut line = String::new();
            BufReader::new(child.stdout.take().unwrap())
                .read_line(&mut line)
                .unwrap();
            let elapsed = ms(start);
            assert!(child.wait().unwrap().success(), "{mode}: {line}");
            (
                elapsed,
                serde_json::from_str(&line).unwrap_or_else(|err| panic!("{err}: {line}")),
            )
        }

        /// Run the three paths `runs` times, interleaved, and print every sample and a summary.
        pub fn parent(runs: usize) {
            let dir =
                std::env::temp_dir().join(format!("mrt-checkpoint-measure-{}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let dir = TestDir(dir);
            let path = dir.0.join("state.json");
            let mut samples = Vec::new();
            for _ in 0..runs {
                let (_, hibernate) = timed("measure-hibernate", None);
                // `timed` waits for the source process to exit before the restore starts.
                let (_, save) = timed("measure-save", Some(&path));
                let (spawn, mut restore) = timed("measure-restore", Some(&path));
                restore["spawn_to_input_ms"] = json!(spawn);
                let (spawn, mut cold) = timed("measure-cold", None);
                cold["spawn_to_input_ms"] = json!(spawn);
                let sample =
                    json!({"hibernate": hibernate, "save": save, "restore": restore, "cold": cold});
                println!("sample {sample}");
                samples.push(sample);
            }
            println!("summary over {runs} runs: min median max");
            for (path, fields) in samples[0].as_object().unwrap() {
                for field in fields.as_object().unwrap().keys() {
                    let mut values: Vec<f64> = samples
                        .iter()
                        .map(|s| s[path][field].as_f64().unwrap())
                        .collect();
                    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
                    let (min, median, max) = (
                        values[0],
                        values[values.len() / 2],
                        values[values.len() - 1],
                    );
                    println!("{path}.{field}: {min:.1} {median:.1} {max:.1}");
                }
            }
        }
    }

    pub fn run() {
        let mut args = std::env::args_os().skip(1);
        match args.next().as_deref().and_then(OsStr::to_str) {
            Some("measure") => {
                let runs = args
                    .next()
                    .map_or(7, |n| n.to_str().unwrap().parse().unwrap());
                measure::parent(runs);
            }
            Some(
                mode @ ("measure-hibernate" | "measure-save" | "measure-restore" | "measure-cold"),
            ) => {
                let path = args.next().map(PathBuf::from);
                let result = match mode {
                    "measure-hibernate" => measure::hibernate(),
                    "measure-save" => measure::save(path.as_deref().unwrap()),
                    "measure-restore" => measure::restore(path.as_deref().unwrap()),
                    _ => measure::cold(),
                };
                println!("{result}");
                mrt_js::shutdown();
            }
            Some("capture-dom-exit") => {
                let mut page = fixture(true);
                let path = PathBuf::from(args.next().unwrap());
                let _ = checkpoint::save(&mut page, &path, &config(Fault::ExitBeforePublish));
                unreachable!("the save exits before publication");
            }
            Some("capture-dom-retry") => {
                let addresses = capture_after_failed_saves(&PathBuf::from(args.next().unwrap()));
                mrt_js::shutdown();
                println!("{}", json!(addresses));
            }
            Some("refuse") => {
                refuse_unsupported(&PathBuf::from(args.next().unwrap()));
                mrt_js::shutdown();
            }
            Some("capture-script") => {
                let mut page = script_fixture();
                let addresses = save(&mut page, &PathBuf::from(args.next().unwrap()));
                drop(page);
                mrt_js::shutdown();
                println!("{}", json!(addresses));
            }
            Some(mode @ ("capture" | "capture-dom")) => {
                let addresses =
                    capture(&PathBuf::from(args.next().unwrap()), mode == "capture-dom");
                mrt_js::shutdown();
                println!("{}", json!(addresses));
            }
            Some("restore") => {
                let path = PathBuf::from(args.next().unwrap());
                let recapture = args.next().map(PathBuf::from);
                match restore(&path, recapture.as_deref()) {
                    Ok(addresses) => println!("{}", json!(addresses)),
                    Err(error) => println!("{error}"),
                }
            }
            _ => parent(),
        }
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    linux::run();
}
