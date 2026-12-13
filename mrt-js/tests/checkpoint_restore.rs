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

    /// SHA-256 digests of the test executable and the loaded SpiderMonkey library, computed once.
    fn build_id() -> String {
        static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        ID.get_or_init(compute_build_id).clone()
    }

    fn compute_build_id() -> String {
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
        let mut page = fixture(with_dom);
        save(&mut page, path, with_dom)
    }

    /// The source page of the fixture after its setup, ready to save.
    fn fixture(with_dom: bool) -> Page {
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
        page
    }

    /// Failed saves of the DOM fixture, each followed by use of the same source page, then a save
    /// that publishes. The first failure is an unsupported live resource (a pending timer), the
    /// second a failure after the temporary image is written. Neither changes what `path` holds.
    fn capture_after_failed_saves(path: &Path) -> [usize; 4] {
        let published = std::fs::read(path).ok();
        let unchanged = |what: &str| {
            assert_eq!(
                std::fs::read(path).ok(),
                published,
                "{what} changed the published image"
            );
            assert!(!temporary(path).exists(), "{what} left a temporary image");
        };
        let mut page = fixture(true);
        assert!(page.eval(
            "globalThis.checkpointTimer = setTimeout(() => {}, 60000);",
            "driver"
        ));
        let error = try_save(&mut page, path, true, Fault::None).unwrap_err();
        assert_eq!(error, "pending-tasks");
        unchanged("an ineligible save");
        assert!(page.eval(
            "clearTimeout(checkpointTimer); delete globalThis.checkpointTimer;",
            "driver"
        ));
        let error = try_save(&mut page, path, true, Fault::FailBeforePublish).unwrap_err();
        assert_eq!(error, "save failed before publication");
        unchanged("a failed save");
        // The source keeps running: its closure, buffer, node and listener still work.
        assert!(page.eval(
            r#"{
              const graph = checkpointRoot;
              const node = document.getElementById("checkpoint-target");
              const data = new Uint8Array(graph.buffer);
              if (node !== graph.node || node.checkpoint !== graph || data[1] !== 24) {
                throw Error("source state after a failed save");
              }
              node.dispatchEvent(new Event("click"));
              if (data[1] !== 50) throw Error("source listener after a failed save");
            }"#,
            "checkpoint-source-reuse",
        ));
        save(&mut page, path, true)
    }

    /// Where a save stops early, for the lifecycle checks.
    #[derive(Clone, Copy, PartialEq)]
    enum Fault {
        None,
        /// The save fails after writing the temporary image, before publication.
        FailBeforePublish,
        /// The process ends without cleanup after writing the temporary image, before publication.
        ExitBeforePublish,
    }

    /// The temporary image a save writes before publishing it at `path`.
    fn temporary(path: &Path) -> PathBuf {
        let mut name = path.file_name().unwrap().to_os_string();
        name.push(".tmp");
        path.with_file_name(name)
    }

    /// Publish a complete image at `path`, or leave whatever was published there unchanged.
    ///
    /// The image is written and synced under a temporary name in the same directory, then renamed
    /// over `path`, and the directory is synced. A reader of `path` sees the old image or the new
    /// one, never a partial one. On a failed save the temporary file is removed.
    fn publish(path: &Path, bytes: &[u8], fault: Fault) -> Result<(), String> {
        use std::io::Write;
        let tmp = temporary(path);
        let mut file = std::fs::File::create(&tmp).map_err(|err| err.to_string())?;
        file.write_all(bytes).map_err(|err| err.to_string())?;
        file.sync_all().map_err(|err| err.to_string())?;
        drop(file);
        match fault {
            Fault::None => {}
            Fault::FailBeforePublish => {
                let _ = std::fs::remove_file(&tmp);
                return Err("save failed before publication".into());
            }
            // No destructors, no engine shutdown, no atexit handlers: as if the process were killed.
            Fault::ExitBeforePublish => unsafe { libc::_exit(86) },
        }
        std::fs::rename(&tmp, path).map_err(|err| err.to_string())?;
        std::fs::File::open(path.parent().unwrap())
            .and_then(|dir| dir.sync_all())
            .map_err(|err| err.to_string())
    }

    fn save(page: &mut Page, path: &Path, with_dom: bool) -> [usize; 4] {
        try_save(page, path, with_dom, Fault::None).expect("checkpoint save")
    }

    /// Save the fixture to `path`. An error leaves the source page running and `path` unchanged.
    fn try_save(
        page: &mut Page,
        path: &Path,
        with_dom: bool,
        fault: Fault,
    ) -> Result<[usize; 4], String> {
        // A temporary image is never read. One left by an interrupted save is discarded.
        let _ = std::fs::remove_file(temporary(path));
        // Evict the nursery before sampling source addresses.
        page.checkpoint_fixture_census()?;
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
        publish(path, &serde_json::to_vec(&image).unwrap(), fault)?;
        Ok(addresses)
    }

    fn restore(path: &Path, recapture: Option<&Path>) -> Result<[usize; 4], &'static str> {
        let (dom, record, literal) = open_image(path, recapture.is_some())?;
        let result = {
            let mut page = Page::new(dom);
            restore_graph(&mut page, &literal, record, recapture)
        };
        mrt_js::shutdown();
        result
    }

    /// The validated parts of the image at `path`: its DOM arena, its native listener record and
    /// its JS graph as a JS string literal. No page exists yet when this fails.
    fn open_image(
        path: &Path,
        recapture: bool,
    ) -> Result<(Dom, Option<CheckpointFixtureListener>, String), &'static str> {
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
            if !image["arena"].is_null() || recapture {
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
        Ok((dom, record, serde_json::to_string(&graph).unwrap()))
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

        let mut image: Value =
            serde_json::from_slice(&std::fs::read(&checkpoint).unwrap()).unwrap();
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

        // A source process that ends after writing the temporary image leaves the published one.
        let published = std::fs::read(&checkpoint).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([OsStr::new("capture-dom-exit"), checkpoint.as_os_str()])
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(86));
        assert_eq!(std::fs::read(&checkpoint).unwrap(), published);
        assert!(temporary(&checkpoint).exists());
        run("restore", &checkpoint, Some(&next));
        println!("an interrupted save left the published checkpoint restorable");

        // Failed saves leave the source usable; its next save publishes the state it reached.
        run("capture-dom-retry", &checkpoint, None);
        assert_ne!(std::fs::read(&checkpoint).unwrap(), published);
        assert!(!temporary(&checkpoint).exists());
        run("restore", &checkpoint, None);
        println!("failed saves left the source usable and its next save restored");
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
        fn visible() -> Page {
            let mut page = fixture(true);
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
            let mut page = visible();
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
            build_id();
            let mut page = visible();
            let (visible_rss, _, visible_private) = memory();
            let start = Instant::now();
            try_save(&mut page, path, true, Fault::None).unwrap();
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
            build_id();
            let build = ms(start);
            let start = Instant::now();
            let (dom, record, literal) = open_image(path, false).unwrap();
            let open = ms(start);
            let start = Instant::now();
            let mut page = Page::new(dom);
            let runtime = ms(start);
            let start = Instant::now();
            assert!(page.eval(
                &format!("{RESTORE}(JSON.parse({literal}), {FACTORY});"),
                "checkpoint-restore"
            ));
            assert!(page.checkpoint_fixture_restore_listener(record.unwrap()));
            assert!(page.eval(
                "globalThis.checkpointRoot = checkpointStaging; delete globalThis.checkpointStaging;",
                "driver",
            ));
            let graph = ms(start);
            let start = Instant::now();
            first_input(&mut page);
            let input = ms(start);
            let total = ms(main);
            let (rss, peak, private) = memory();
            json!({
                "build_id_ms": build,
                "read_validate_ms": open,
                "runtime_ms": runtime,
                "graph_listener_ms": graph,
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
            let mut page = fixture(true);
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
                let _ = try_save(&mut page, &path, true, Fault::ExitBeforePublish);
                unreachable!("the save exits before publication");
            }
            Some("capture-dom-retry") => {
                let addresses = capture_after_failed_saves(&PathBuf::from(args.next().unwrap()));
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
