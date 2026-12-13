#[cfg(target_os = "linux")]
mod linux {
    use mrt_js::mrt_style::mrt_dom::Dom;
    use mrt_js::{CheckpointFixtureListener, Page};
    use serde_json::{Value, json};
    use std::ffi::OsStr;
    use std::io::Read;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const FACTORY: &str = include_str!("checkpoint/factory.js");
    const CAPTURE: &str = include_str!("checkpoint/capture.js");
    const RESTORE: &str = include_str!("checkpoint/restore.js");
    const VERSION: u64 = 2;
    const MAX_IMAGE_BYTES: u64 = 96 * 1024;

    fn build_id() -> String {
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        let engine = maps
            .lines()
            .filter_map(|line| line.find('/').map(|start| &line[start..]))
            .find(|path| {
                Path::new(path)
                    .file_name()
                    .and_then(OsStr::to_str)
                    .is_some_and(|name| name.starts_with("libmozjs-") && name.ends_with(".so"))
            })
            .expect("mapped SpiderMonkey library");
        let output = Command::new("sha256sum")
            .arg("--")
            .arg(std::env::current_exe().unwrap())
            .arg(engine)
            .output()
            .expect("sha256sum");
        assert!(output.status.success(), "{:?}", output);
        let output = String::from_utf8(output.stdout).unwrap();
        let digests: Vec<&str> = output
            .lines()
            .map(|line| line.split_whitespace().next().unwrap())
            .collect();
        assert_eq!(digests.len(), 2);
        digests.join(":")
    }

    fn capture(path: &Path, with_dom: bool) -> [usize; 4] {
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
        let mut page = Page::new(dom);
        assert!(page.eval(
            &format!(
                r#"{{
                  const fixture = ({FACTORY})();
                  const data = new Uint8Array(4096);
                  for (let i = 0; i < data.length; i++) data[i] = (7 + i * 17) & 255;
                  const buffer = data.buffer;
                  fixture.bind(40, buffer);
                  const graph = {{buffer, alias: buffer, update: fixture.update, aliasUpdate: fixture.update}};
                  graph.self = graph;
                  globalThis.checkpointRoot = graph;
                  if (graph.update() !== 48 || graph.update() !== 49) throw Error("setup");
                  {setup}
                }}"#
            ),
            "checkpoint-setup",
        ));
        save(&mut page, path, with_dom)
    }

    fn save(page: &mut Page, path: &Path, with_dom: bool) -> [usize; 4] {
        // Evict the nursery before sampling source addresses.
        page.checkpoint_fixture_census()
            .expect("fixture eligibility");
        let listener = with_dom.then(|| {
            let entry = page
                .checkpoint_fixture_listener()
                .expect("single native click listener");
            json!({
                "node": entry.node,
                "flags": entry.flags,
                "id": entry.id,
                "nextId": entry.next_id,
            })
        });
        let listener = serde_json::to_string(&listener).unwrap();
        let capture_source =
            serde_json::to_string(&format!("{CAPTURE}({FACTORY}, {listener})")).unwrap();
        let graph = page.eval_string(&format!("__mrtDebuggerEval({capture_source})"), "driver");
        let graph: Value =
            serde_json::from_str(&graph).unwrap_or_else(|err| panic!("{err}: {graph}"));
        let addresses = page
            .checkpoint_fixture_addresses()
            .expect("source addresses");
        let arena = with_dom.then(|| page.dom().to_bytes());
        let image =
            json!({ "version": VERSION, "build": build_id(), "graph": graph, "arena": arena });
        std::fs::write(path, serde_json::to_vec(&image).unwrap()).unwrap();
        addresses
    }

    fn restore(path: &Path, recapture: Option<&Path>) -> Result<[usize; 4], &'static str> {
        let mut input = Vec::new();
        std::fs::File::open(path)
            .map_err(|_| "open failed")?
            .take(MAX_IMAGE_BYTES + 1)
            .read_to_end(&mut input)
            .map_err(|_| "read failed")?;
        if input.len() as u64 > MAX_IMAGE_BYTES {
            return Err("image too large");
        }
        let image: Value = serde_json::from_slice(&input).map_err(|_| "invalid image")?;
        if image["version"].as_u64() != Some(VERSION)
            || image["build"].as_str() != Some(build_id().as_str())
        {
            return Err("incompatible build or format");
        }
        let listener = &image["graph"]["listener"];
        let (dom, record) = if listener.is_null() {
            if !image["arena"].is_null() || recapture.is_some() {
                return Err("unexpected DOM state");
            }
            (Dom::new(), None)
        } else {
            let field = |name: &str| {
                listener[name]
                    .as_u64()
                    .and_then(|value| u32::try_from(value).ok())
                    .ok_or("invalid native listener")
            };
            let record = CheckpointFixtureListener {
                node: field("node")?,
                flags: field("flags")?,
                id: field("id")?,
                next_id: field("nextId")?,
            };
            let bytes: Vec<u8> =
                serde_json::from_value(image["arena"].clone()).map_err(|_| "invalid DOM arena")?;
            // Cap the arena headers before handing this small fixture to the shared decoder.
            let counts = bytes.get(8..32).ok_or("invalid DOM arena")?;
            if counts
                .chunks_exact(4)
                .any(|n| u32::from_le_bytes(n.try_into().unwrap()) as usize > bytes.len())
            {
                return Err("invalid DOM arena");
            }
            let dom = Dom::from_bytes(&bytes).ok_or("invalid DOM arena")?;
            (dom, Some(record))
        };
        let graph = serde_json::to_string(&image["graph"]).unwrap();
        let literal = serde_json::to_string(&graph).unwrap();
        let result = {
            let mut page = Page::new(dom);
            restore_graph(&mut page, &literal, record, recapture)
        };
        mrt_js::shutdown();
        result
    }

    fn restore_graph(
        page: &mut Page,
        literal: &str,
        record: Option<CheckpointFixtureListener>,
        recapture: Option<&Path>,
    ) -> Result<[usize; 4], &'static str> {
        if !page.eval(
            &format!("{RESTORE}(JSON.parse({literal}), {FACTORY});"),
            "checkpoint-restore",
        ) {
            assert_eq!(
                page.eval_number("typeof checkpointRoot === 'undefined' ? 1 : 0", "driver"),
                1.0
            );
            return Err("invalid graph");
        }
        if let Some(record) = record {
            if !page.checkpoint_fixture_restore_listener(record) {
                assert_eq!(
                    page.eval_number("typeof checkpointRoot === 'undefined' ? 1 : 0", "driver"),
                    1.0
                );
                return Err("invalid native listener");
            }
        }
        assert!(page.eval(
            "globalThis.checkpointRoot = checkpointStaging; delete globalThis.checkpointStaging;",
            "driver",
        ));
        if let Some(record) = record {
            page.checkpoint_fixture_census().expect("minor GC census");
            page.shrink_gc();
            assert_eq!(page.checkpoint_fixture_listener(), Some(record));
            let addresses = page
                .checkpoint_fixture_addresses()
                .expect("restored DOM addresses");
            verify_dom(page, recapture.is_some());
            if let Some(path) = recapture {
                save(page, path, true);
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
            return Ok(addresses);
        }
        verify(page, 50);
        // The root census runs a minor collection. The shrinking full GC enables compaction.
        page.checkpoint_fixture_census().expect("minor GC census");
        let addresses = page
            .checkpoint_fixture_addresses()
            .expect("restored addresses");
        verify(page, 51);
        page.shrink_gc();
        verify(page, 52);
        Ok(addresses)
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

    struct TestDir(PathBuf);

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn parent() {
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

        let invalid = dir.0.join("invalid.json");
        let mut image: Value =
            serde_json::from_slice(&std::fs::read(&checkpoint).unwrap()).unwrap();
        let wrong_build = image["build"].take();
        std::fs::write(&invalid, serde_json::to_vec(&image).unwrap()).unwrap();
        assert_eq!(
            run("restore", &invalid, None).trim(),
            "incompatible build or format"
        );
        image["build"] = wrong_build;
        image["graph"]["records"][0]["edges"][0][1] = json!(64);
        std::fs::write(&invalid, serde_json::to_vec(&image).unwrap()).unwrap();
        assert_eq!(run("restore", &invalid, None).trim(), "invalid graph");
        std::fs::write(&invalid, b"{").unwrap();
        assert_eq!(run("restore", &invalid, None).trim(), "invalid image");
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

        let mut image: Value = serde_json::from_slice(&std::fs::read(checkpoint).unwrap()).unwrap();
        let callback = image["graph"]["listener"]["callback"].take();
        image["graph"]["listener"]["callback"] = image["graph"]["listener"]["target"].clone();
        std::fs::write(&invalid, serde_json::to_vec(&image).unwrap()).unwrap();
        assert_eq!(run("restore", &invalid, None).trim(), "invalid graph");
        image["graph"]["listener"]["callback"] = callback;
        let flags = image["graph"]["listener"]["flags"].clone();
        image["graph"]["listener"]["flags"] = json!(255);
        std::fs::write(&invalid, serde_json::to_vec(&image).unwrap()).unwrap();
        assert_eq!(
            run("restore", &invalid, None).trim(),
            "invalid native listener"
        );
        image["graph"]["listener"]["flags"] = flags;
        let node_record = image["graph"]["listener"]["target"].as_u64().unwrap() as usize;
        image["graph"]["listener"]["node"] = json!(0);
        image["graph"]["records"][node_record]["node"] = json!(0);
        std::fs::write(&invalid, serde_json::to_vec(&image).unwrap()).unwrap();
        assert_eq!(
            run("restore", &invalid, None).trim(),
            "invalid native listener"
        );
        image["arena"][0] = json!(0);
        std::fs::write(&invalid, serde_json::to_vec(&image).unwrap()).unwrap();
        assert_eq!(run("restore", &invalid, None).trim(), "invalid DOM arena");
    }

    pub fn run() {
        let mut args = std::env::args_os().skip(1);
        match args.next().as_deref().and_then(OsStr::to_str) {
            Some(mode @ ("capture" | "capture-dom")) => {
                let addresses =
                    capture(&PathBuf::from(args.next().unwrap()), mode == "capture-dom");
                mrt_js::shutdown();
                println!("{}", json!(addresses));
            }
            Some("restore") => {
                let path = PathBuf::from(args.next().unwrap());
                let recapture = args.next().map(PathBuf::from);
                let result = restore(&path, recapture.as_deref());
                match result {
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
