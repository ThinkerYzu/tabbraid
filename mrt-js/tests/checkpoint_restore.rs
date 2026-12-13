#[cfg(target_os = "linux")]
mod linux {
    use mrt_js::Page;
    use mrt_js::mrt_style::mrt_dom::Dom;
    use serde_json::{Value, json};
    use std::ffi::OsStr;
    use std::io::Read;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const FACTORY: &str = include_str!("checkpoint/factory.js");
    const CAPTURE: &str = include_str!("checkpoint/capture.js");
    const RESTORE: &str = include_str!("checkpoint/restore.js");
    const VERSION: u64 = 1;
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

    fn capture(path: &Path) -> [usize; 4] {
        let mut page = Page::new(Dom::new());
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
                }}"#
            ),
            "checkpoint-setup",
        ));
        // Evict the nursery before sampling source addresses.
        page.checkpoint_fixture_census()
            .expect("fixture eligibility");
        let capture_source = serde_json::to_string(&format!("{CAPTURE}({FACTORY})")).unwrap();
        let graph = page.eval_string(&format!("__mrtDebuggerEval({capture_source})"), "driver");
        let graph: Value =
            serde_json::from_str(&graph).unwrap_or_else(|err| panic!("{err}: {graph}"));
        let addresses = page
            .checkpoint_fixture_addresses()
            .expect("source addresses");
        let image = json!({ "version": VERSION, "build": build_id(), "graph": graph });
        std::fs::write(path, serde_json::to_vec(&image).unwrap()).unwrap();
        addresses
    }

    fn restore(path: &Path) -> Result<[usize; 4], &'static str> {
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
        let graph = serde_json::to_string(&image["graph"]).unwrap();
        let literal = serde_json::to_string(&graph).unwrap();
        let result = restore_graph(&mut Page::new(Dom::new()), &literal);
        mrt_js::shutdown();
        result
    }

    fn restore_graph(page: &mut Page, literal: &str) -> Result<[usize; 4], &'static str> {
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
        let run = |mode: &str, path: &Path| {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([OsStr::new(mode), path.as_os_str()])
                .output()
                .unwrap();
            assert!(output.status.success(), "{:?}", output);
            String::from_utf8(output.stdout).unwrap()
        };
        // Command::output waits for the capture process to exit before restore starts.
        let before = run("capture", &checkpoint);
        let after = run("restore", &checkpoint);
        let source: [usize; 4] = serde_json::from_str(&before).unwrap();
        let destination: [usize; 4] = serde_json::from_str(&after).unwrap();
        assert!(source.iter().zip(destination).all(|(a, b)| *a != b));
        println!("source addresses: {source:x?}; restored addresses: {destination:x?}");

        let invalid = dir.0.join("invalid.json");
        let mut image: Value = serde_json::from_slice(&std::fs::read(checkpoint).unwrap()).unwrap();
        let wrong_build = image["build"].take();
        std::fs::write(&invalid, serde_json::to_vec(&image).unwrap()).unwrap();
        assert_eq!(
            run("restore", &invalid).trim(),
            "incompatible build or format"
        );
        image["build"] = wrong_build;
        image["graph"]["records"][0]["edges"][0][1] = json!(64);
        std::fs::write(&invalid, serde_json::to_vec(&image).unwrap()).unwrap();
        assert_eq!(run("restore", &invalid).trim(), "invalid graph");
        std::fs::write(&invalid, b"{").unwrap();
        assert_eq!(run("restore", &invalid).trim(), "invalid image");
        println!("fresh-process checkpoint fixture passed");
    }

    pub fn run() {
        let mut args = std::env::args_os().skip(1);
        match args.next().as_deref().and_then(OsStr::to_str) {
            Some("capture") => {
                let addresses = capture(&PathBuf::from(args.next().unwrap()));
                mrt_js::shutdown();
                println!("{}", json!(addresses));
            }
            Some("restore") => {
                let result = restore(&PathBuf::from(args.next().unwrap()));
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
